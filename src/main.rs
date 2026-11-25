mod app;
mod cli;
mod config;
mod domain;
mod jira;
mod paths;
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
        None => {
            paths
                .create_dirs()
                .wrap_err("creating cache/state directories")?;
            let _log_guard = init_logging(&paths)?;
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
    Ok(())
}

/// The TUI owns stdout, so logs only ever go to a file.
fn init_logging(paths: &Paths) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.log_file())
        .wrap_err("opening log file")?;
    let (writer, guard) = tracing_appender::non_blocking(file);
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("KANSO_LOG").unwrap_or_else(|_| EnvFilter::new("kanso=info")),
        )
        .with_writer(writer)
        .with_ansi(false)
        .init();
    Ok(guard)
}
