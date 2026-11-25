use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// A keyboard-driven cockpit for Jira, GitLab and Claude Code.
#[derive(Debug, Parser)]
#[command(version)]
pub struct Cli {
    /// Config file to use instead of ~/.config/kanso/config.toml
    #[arg(long, env = "KANSO_CONFIG", global = true)]
    pub config: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Inspect the configuration
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Print the ticket context Kanso hands to Claude, e.g. `kanso context PROJ-123`
    Context { key: String },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print the config file path
    Path,
    /// Validate the config, resolve secrets and test the Jira connection
    Check,
}
