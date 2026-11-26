mod app;
mod claude;
mod cli;
mod config;
mod domain;
mod git;
mod gitlab;
mod jira;
mod paths;
mod setup;
mod store;
mod sync;
mod term;
mod ui;

use clap::Parser;
use color_eyre::eyre::{Result, WrapErr};
use tracing_subscriber::EnvFilter;

use cli::{Cli, Command, ConfigCommand};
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
        Some(Command::Config(ConfigCommand::Check)) => check_config(&paths).await,
        Some(Command::Context { key }) => print_context(&paths, &key).await,
        Some(Command::Log) => {
            println!("{}", paths.log_file().display());
            Ok(())
        }
        None => {
            paths
                .create_dirs()
                .wrap_err("creating cache/state directories")?;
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
    if let Ok(store) = store::Store::open(&paths.cache_db()).await {
        if let Ok(Some(board)) = store.load_board().await {
            state.apply_snapshot(board.snapshot);
        }
        if let Ok(Some((snapshot, _))) = store.load_gitlab().await {
            state.apply_gitlab(snapshot);
        }
    }
    let issue = match state.issues.get(&key) {
        Some(issue) => issue.clone(),
        None => {
            let token = config.jira.token.resolve().wrap_err("jira.token")?;
            let client = jira::JiraClient::new(&config.jira.host, &config.jira.email, token)?;
            let raw = client
                .search(&format!("key = \"{key}\""))
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| color_eyre::eyre::eyre!("{key} not found in Jira"))?;
            jira::map::issue(raw, 0, client.host())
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
                gitlab::fetch_detail(client, mr).await.ok()
            }
            _ => None,
        };
        mrs.push((mr.clone(), detail));
    }
    print!(
        "{}",
        claude::context::build(&issue, &mrs, config.claude.context_budget_chars)
    );
    Ok(())
}

/// The TUI owns stdout, so logs only ever go to a file.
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
