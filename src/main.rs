mod app;
mod claude;
mod cli;
mod clipboard;
mod config;
mod demo;
mod doctor;
mod domain;
mod git;
mod gitlab;
mod jira;
mod mail;
mod outlook;
mod paths;
mod sentry;
mod setup;
mod singleton;
mod slack;
mod sound;
mod store;
mod sync;
mod term;
mod tray;
mod ui;

use clap::Parser;
use color_eyre::eyre::{Result, WrapErr};
use tracing_subscriber::EnvFilter;

use cli::{Cli, Command, ConfigCommand, MailCommand, OutlookCommand, SlackCommand};
use paths::Paths;

#[tokio::main]
async fn main() -> Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();
    let paths = Paths::resolve(cli.config)?;

    match cli.command {
        Some(Command::Config(ConfigCommand::Path)) => {
            println!("{}", paths.config.display());
            Ok(())
        }
        Some(Command::Config(ConfigCommand::Check)) => {
            init_stderr_logging(cli.debug);
            check_config(&paths).await
        }
        Some(Command::Context { key }) => {
            init_stderr_logging(cli.debug);
            print_context(&paths, &key).await
        }
        Some(Command::Log) => {
            println!("{}", paths.log_file().display());
            Ok(())
        }
        Some(Command::Doctor) => {
            init_stderr_logging(cli.debug);
            let checks = doctor::run(&paths).await;
            print!("{}", doctor::report(&checks));
            if !doctor::healthy(&checks) {
                std::process::exit(1);
            }
            Ok(())
        }
        Some(Command::Demo) => demo::run().await,
        Some(Command::Slack(SlackCommand::Login)) => {
            paths
                .create_dirs()
                .wrap_err("creating cache/state directories")?;
            let _log_guard = init_logging(&paths, cli.debug)?;
            let mut doc = config::ConfigDoc::open(&paths.config)?;
            if setup::run(&mut doc, config::Missing::slack_only()).await?
                == setup::Outcome::Completed
                && doc.to_config().is_ok_and(|c| c.slack.active())
            {
                println!("Slack: logged in. A running Kanso picks it up when restarted.");
            }
            Ok(())
        }
        Some(Command::Outlook(OutlookCommand::Login { url })) => {
            paths
                .create_dirs()
                .wrap_err("creating cache/state directories")?;
            let _log_guard = init_logging(&paths, cli.debug)?;
            outlook_login(&paths, url).await
        }
        Some(Command::Outlook(OutlookCommand::Events)) => {
            init_stderr_logging(cli.debug);
            print_outlook_week(&paths).await
        }
        Some(Command::Mail(MailCommand::Login)) => {
            init_stderr_logging(cli.debug);
            mail::cli::login(&paths).await
        }
        Some(Command::Mail(command)) => {
            init_stderr_logging(cli.debug);
            mail::cli::run(&paths, command).await
        }
        Some(Command::ServeLink { title, url }) => {
            clipboard::serve_link(&title, &url).map_err(|err| color_eyre::eyre::eyre!(err))
        }
        None => {
            paths
                .create_dirs()
                .wrap_err("creating cache/state directories")?;
            if !cli.here {
                singleton::enter(&paths.cache_dir.join("tmux-ui.conf"), cli.take)
                    .wrap_err("starting Kanso in its tmux session")?;
            }
            let _log_guard = init_logging(&paths, cli.debug)?;
            let mut doc = config::ConfigDoc::open(&paths.config)?;
            // Before the wizard, so it is themed too. The typed config does
            // not exist yet at this point, hence reading the raw document.
            if doc.str("ui", "theme") != Some("terminal")
                && let Some(theme) = ui::theme::load_omarchy()
            {
                ui::theme::set(theme);
            }
            let missing = doc.missing();
            if missing.needs_setup() && setup::run(&mut doc, missing).await? == setup::Outcome::Quit
            {
                return Ok(());
            }
            let config = config::load(&paths.config)?;
            if app::run(config, &paths).await? == app::Exit::Restart {
                tracing::info!("restarting");
                drop(_log_guard);
                return Err(singleton::restart()).wrap_err("restarting Kanso");
            }
            Ok(())
        }
    }
}

/// Stores the published calendar feed URL in the keyring, after checking it
/// fetches as an iCalendar document.
async fn outlook_login(paths: &Paths, url: Option<String>) -> Result<()> {
    use secrecy::SecretString;

    let url = match url {
        Some(url) => url,
        None => {
            print!("Published calendar feed URL: ");
            std::io::Write::flush(&mut std::io::stdout())?;
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            line.trim().to_owned()
        }
    };
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(color_eyre::eyre::eyre!(
            "that does not look like a feed URL; it should start with https://"
        ));
    }

    // Fetch before saving, so a wrong URL is caught now rather than silently
    // showing an empty calendar later.
    let client = outlook::OutlookClient::new(SecretString::from(url.to_owned()))
        .map_err(|e| color_eyre::eyre::eyre!(e.to_string()))?;
    let count = client
        .event_count()
        .await
        .map_err(|e| color_eyre::eyre::eyre!(e.to_string()))?;

    config::store_in_keyring(config::OUTLOOK_ICS_KEYRING_ENTRY, url)?;
    let mut doc = config::ConfigDoc::open(&paths.config)?;
    doc.set_bool("outlook", "enabled", true);
    doc.set_secret(
        "outlook",
        "ics_url",
        &config::SecretSource::Keyring {
            keyring: config::OUTLOOK_ICS_KEYRING_ENTRY.to_owned(),
        },
    );
    doc.save().wrap_err("saving the config")?;

    println!("Outlook: feed stored, {count} events in it.");
    println!("A running Kanso picks it up when restarted.");
    Ok(())
}

/// Prints this week's events from the feed: a check that fetching, parsing and
/// recurrence expansion all work against the real calendar.
async fn print_outlook_week(paths: &Paths) -> Result<()> {
    use jiff::Timestamp;
    use jiff::tz::TimeZone;

    use crate::domain::outlook::group_by_day;
    use crate::outlook::Window;

    let config = config::load(&paths.config)?;
    let client = match outlook::client(&config.outlook) {
        Ok(Some(client)) => client,
        Ok(None) => return Err(color_eyre::eyre::eyre!("Outlook is off or has no feed URL")),
        Err(err) => return Err(color_eyre::eyre::eyre!(err)),
    };
    let tz = TimeZone::system();
    let today = Timestamp::now().to_zoned_datetime(tz.clone()).date();
    let window = Window::week_of(today);
    let events = client
        .fetch_events(window, &tz)
        .await
        .map_err(|e| color_eyre::eyre::eyre!(e.to_string()))?;

    println!("Week of {} ({} events):", window.start, events.len());
    for (day, items) in group_by_day(&events) {
        println!("\n{}", day.strftime("%a %b %d"));
        for e in items {
            let status = match e.status {
                crate::domain::outlook::ShowAs::Busy => String::new(),
                other => format!(" [{}]", other.label()),
            };
            let online = if e.online_join_url.is_some() {
                " (online)"
            } else {
                ""
            };
            println!("  {:>13}  {}{status}{online}", e.time_range(), e.subject);
        }
    }
    Ok(())
}

async fn check_config(paths: &Paths) -> Result<()> {
    let config = config::load(&paths.config)?;
    println!("config: {} parses", paths.config.display());
    let token = config.jira.token.resolve().wrap_err("jira.token")?;
    let client = jira::JiraClient::new(&config.jira.host, &config.jira.email, token)?;
    let me = client.myself().await?;
    println!("jira:   authenticated as {}", me.display_name);
    let board = client.board_configuration(config.jira.board_id).await?;
    println!(
        "jira:   board {} \"{}\" with {} columns",
        config.jira.board_id,
        board.name,
        board.column_config.columns.len()
    );
    match (&config.gitlab.token, config.gitlab.enabled()) {
        (Some(token), true) => {
            let token = token.resolve().wrap_err("gitlab.token")?;
            let client = gitlab::GitlabClient::new(config.gitlab.host.trim(), token)?;
            let me = gitlab::current_user(&client).await?;
            println!("gitlab: authenticated as {} ({})", me.name, me.username);
        }
        _ => println!("gitlab: not configured"),
    }
    Ok(())
}

/// Prints what Claude would get for a ticket: from the cache when the
/// ticket is on the board (with its merge requests), else straight from Jira.
async fn print_context(paths: &Paths, key: &str) -> Result<()> {
    let config = config::load(&paths.config)?;
    let key = domain::IssueKey(key.to_uppercase());
    let mut state = app::state::State::new(domain::Scope::All);
    // Without the cache, merge requests are missing and the ticket comes
    // straight from Jira: worth a warning, not a failure.
    match store::Store::open(&paths.cache_db()).await {
        Ok(store) => {
            match store.load_board().await {
                Ok(Some(board)) => state.apply_snapshot(board.snapshot),
                Ok(None) => tracing::debug!("no cached board yet"),
                Err(err) => tracing::warn!(%err, "could not read the cached board"),
            }
            match store.load_gitlab().await {
                Ok(Some((snapshot, _))) => state.apply_gitlab(snapshot),
                Ok(None) => tracing::debug!("no cached merge requests yet"),
                Err(err) => tracing::warn!(%err, "could not read the cached merge requests"),
            }
        }
        Err(err) => tracing::warn!(%err, "could not open the cache"),
    }
    let token = config.jira.token.resolve().wrap_err("jira.token")?;
    let client = jira::JiraClient::new(&config.jira.host, &config.jira.email, token)?;
    let issue = match state.issues.get(&key) {
        Some(issue) => issue.clone(),
        None => {
            let raw = client
                .search(&format!("key = \"{key}\""))
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| color_eyre::eyre::eyre!("{key} not found in Jira"))?;
            jira::map::issue(raw, 0, client.host())
        }
    };
    let comments = match client.comments(&key.0, 10).await {
        Ok(page) => Some(jira::map::comments(
            page,
            &jira::adf::Attachments::default(),
        )),
        Err(err) => {
            tracing::warn!(%key, %err, "leaving out the comments");
            None
        }
    };

    let gitlab = match (&config.gitlab.token, config.gitlab.enabled()) {
        (Some(token), true) => Some(gitlab::GitlabClient::new(
            config.gitlab.host.trim(),
            token.resolve()?,
        )?),
        _ => None,
    };
    let mut mrs = Vec::new();
    for mr in state.linked_mrs(&key) {
        let detail = match &gitlab {
            Some(client) if mr.state == domain::MrState::Opened && !mr.partial => {
                match gitlab::fetch_detail(client, mr).await {
                    Ok(detail) => Some(detail),
                    Err(err) => {
                        tracing::warn!(mr = %mr.id, %err, "leaving out its review threads");
                        None
                    }
                }
            }
            _ => None,
        };
        mrs.push((mr.clone(), detail));
    }
    print!(
        "{}",
        claude::context::build(
            &issue,
            &mrs,
            comments.as_ref(),
            config.claude.context_budget_chars
        )
    );
    Ok(())
}

/// The TUI owns stdout, so logs only ever go to a file.
/// Commands that print their result log to stderr, keeping stdout clean
/// for the result: warnings by default, everything with `--debug`.
fn init_stderr_logging(verbose: bool) {
    let default = if verbose { "kanso=debug" } else { "kanso=warn" };
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("KANSO_LOG").unwrap_or_else(|_| EnvFilter::new(default)),
        )
        .with_writer(std::io::stderr)
        .without_time()
        .init();
}

/// `KANSO_LOG` (an `EnvFilter`, e.g. `kanso=trace`) wins over `--debug`.
fn init_logging(
    paths: &Paths,
    verbose: bool,
) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.log_file())
        .wrap_err("opening log file")?;
    let (writer, guard) = tracing_appender::non_blocking(file);
    let default = if verbose { "kanso=debug" } else { "kanso=info" };
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("KANSO_LOG").unwrap_or_else(|_| EnvFilter::new(default)),
        )
        .with_writer(writer)
        .with_ansi(false)
        .init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        verbose,
        "kanso started"
    );
    Ok(guard)
}
