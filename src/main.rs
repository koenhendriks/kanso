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
mod outlook;
mod paths;
mod setup;
mod singleton;
mod slack;
mod store;
mod sync;
mod term;
mod ui;

use clap::Parser;
use color_eyre::eyre::{Result, WrapErr};
use tracing_subscriber::EnvFilter;

use cli::{Cli, Command, ConfigCommand, OutlookCommand, SlackCommand};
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
        Some(Command::Outlook(OutlookCommand::Login)) => {
            paths
                .create_dirs()
                .wrap_err("creating cache/state directories")?;
            let _log_guard = init_logging(&paths, cli.debug)?;
            outlook_login(&paths).await
        }
        Some(Command::ServeLink { title, url }) => {
            clipboard::serve_link(&title, &url).map_err(|err| color_eyre::eyre::eyre!(err))
        }
        None => {
            paths
                .create_dirs()
                .wrap_err("creating cache/state directories")?;
            if !cli.here {
                singleton::enter(&paths.cache_dir.join("tmux-ui.conf"))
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
            app::run(config, &paths).await
        }
    }
}

/// Signs in to Microsoft 365 with the device code flow and stores the refresh
/// token, straight in the terminal rather than through the TUI wizard.
async fn outlook_login(paths: &Paths) -> Result<()> {
    use secrecy::ExposeSecret;

    let mut doc = config::ConfigDoc::open(&paths.config)?;
    let client_id = doc
        .str("outlook", "client_id")
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(outlook::auth::AZURE_CLI_CLIENT_ID)
        .to_owned();
    let tenant = doc
        .str("outlook", "tenant")
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(outlook::auth::DEFAULT_TENANT)
        .to_owned();

    let tokens = outlook::device_login(&client_id, &tenant, |prompt| {
        match &prompt.message {
            // Microsoft's own message spells out the URL and code.
            Some(message) => println!("{message}"),
            None => {
                println!("To sign in to Outlook:");
                println!("  1. open {}", prompt.verification_uri);
                println!("  2. enter the code {}", prompt.user_code);
            }
        }
        println!("\nWaiting for you to authorize in the browser...");
        let _ = open::that_detached(&prompt.verification_uri);
    })
    .await
    .map_err(|e| color_eyre::eyre::eyre!(e.to_string()))?;

    config::store_in_keyring(
        config::OUTLOOK_REFRESH_KEYRING_ENTRY,
        tokens.refresh.expose_secret(),
    )?;

    // Confirm the token works before writing the config on.
    let client = outlook::OutlookClient::new(
        client_id.clone(),
        tenant.clone(),
        tokens.refresh.clone(),
        true,
    )
    .map_err(|e| color_eyre::eyre::eyre!(e.to_string()))?;
    let me = outlook::me(&client)
        .await
        .map_err(|e| color_eyre::eyre::eyre!(e.to_string()))?;

    doc.set_bool("outlook", "enabled", true);
    doc.set_secret(
        "outlook",
        "refresh",
        &config::SecretSource::Keyring {
            keyring: config::OUTLOOK_REFRESH_KEYRING_ENTRY.to_owned(),
        },
    );
    if tenant != outlook::auth::DEFAULT_TENANT {
        doc.set_str("outlook", "tenant", &tenant);
    }
    if client_id != outlook::auth::AZURE_CLI_CLIENT_ID {
        doc.set_str("outlook", "client_id", &client_id);
    }
    doc.save().wrap_err("saving the config")?;

    println!("\nOutlook: signed in as {}.", me.label());
    println!("A running Kanso picks it up when restarted.");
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
