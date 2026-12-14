use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// A keyboard-driven cockpit for Jira, GitLab and Claude Code.
#[derive(Debug, Parser)]
#[command(version)]
pub struct Cli {
    /// Config file to use instead of ~/.config/kanso/config.toml
    #[arg(long, env = "KANSO_CONFIG", global = true)]
    pub config: Option<PathBuf>,

    /// Log every request to Jira and GitLab, not only failures (see `kanso log`)
    #[arg(long)]
    pub debug: bool,

    /// Run in this terminal rather than in Kanso's own tmux session, where
    /// starting `kanso` again finds it
    #[arg(long)]
    pub here: bool,

    /// Show Kanso in this terminal even when another window shows it,
    /// rather than focusing that window
    #[arg(long)]
    pub take: bool,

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
    /// Print the log file path, e.g. `tail -f "$(kanso log)"`
    Log,
    /// Check everything Kanso depends on: config, Jira, GitLab, repos, git,
    /// claude, tmux, notifications and the cache
    Doctor,
    /// Open the board on made-up tickets and merge requests, without Jira or GitLab
    Demo,
    /// Slack: log in with the session of your browser
    #[command(subcommand)]
    Slack(SlackCommand),
    /// Outlook: store the published calendar feed URL for the calendar view
    #[command(subcommand)]
    Outlook(OutlookCommand),
    /// Holds a link on the clipboard, as rich text, until something else is
    /// copied; Kanso starts it when it copies a link
    #[command(hide = true)]
    ServeLink {
        #[arg(long)]
        title: String,
        #[arg(long)]
        url: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print the config file path
    Path,
    /// Validate the config, resolve secrets and test the Jira connection
    Check,
}

#[derive(Debug, Subcommand)]
pub enum SlackCommand {
    /// Store the token and cookie of your Slack login in the browser, after
    /// checking them
    Login,
}

#[derive(Debug, Subcommand)]
pub enum OutlookCommand {
    /// Store the published calendar feed URL (from Outlook on the web:
    /// Settings, Calendar, Shared calendars, Publish a calendar), after
    /// checking it fetches. Pass the URL, or omit it to be prompted.
    Login {
        /// The `.ics` feed URL. Omit to be prompted (keeps it out of shell history).
        url: Option<String>,
    },
    /// Print this week's events from the feed, to check parsing
    Events,
}
