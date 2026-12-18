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

    /// Started at login by the autostart entry (`[ui] start_at_login`)
    #[arg(long, hide = true)]
    pub login: bool,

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
    /// Outlook mail over IMAP: sign in, and read, search, archive and flag
    /// mail (`--json` for scripts and Claude)
    #[command(subcommand)]
    Mail(MailCommand),
    /// Go back to where you were in the running Kanso, as alt-left does
    /// (for a mouse's back button)
    Back,
    /// Go forward again in the running Kanso, as alt-right does
    Forward,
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
pub enum MailCommand {
    /// Sign in with a code in the browser; keeps the refresh token in the
    /// keyring
    Login,
    /// The folders, with their role (archive, sent, trash, ...)
    Folders {
        #[arg(long)]
        json: bool,
    },
    /// The newest messages, optionally only those matching every filter
    #[command(visible_alias = "search")]
    List {
        #[command(flatten)]
        filter: MailFilter,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// One message with its text
    Show {
        uid: u32,
        #[arg(long, default_value = "INBOX")]
        folder: String,
        #[arg(long)]
        json: bool,
    },
    /// The conversation a message is in, oldest first, from this folder and
    /// Sent, each message without the history it quotes
    Thread {
        uid: u32,
        #[arg(long, default_value = "INBOX")]
        folder: String,
        /// Keep the quoted history in each message
        #[arg(long)]
        full: bool,
        #[arg(long)]
        json: bool,
    },
    /// Move messages to the archive folder
    Archive(MailUids),
    /// Move messages to another folder
    Move {
        #[command(flatten)]
        uids: MailUids,
        #[arg(long)]
        to: String,
    },
    /// Mark messages read
    Read(MailUids),
    /// Mark messages unread
    Unread(MailUids),
    /// Flag messages
    Flag(MailUids),
    /// Take the flag off messages
    Unflag(MailUids),
    /// Install the kanso-mail skill for Claude Code in ~/.claude/skills, or
    /// print it with --print
    Skill {
        #[arg(long)]
        print: bool,
    },
}

#[derive(Debug, clap::Args)]
pub struct MailFilter {
    #[arg(long, default_value = "INBOX")]
    pub folder: String,
    /// Sender name or address contains this
    #[arg(long)]
    pub from: Option<String>,
    /// A recipient name or address contains this
    #[arg(long)]
    pub to: Option<String>,
    #[arg(long)]
    pub subject: Option<String>,
    /// Anywhere in the headers or the text
    #[arg(long)]
    pub text: Option<String>,
    /// On or after this day (YYYY-MM-DD)
    #[arg(long)]
    pub since: Option<jiff::civil::Date>,
    /// Before this day (YYYY-MM-DD)
    #[arg(long)]
    pub before: Option<jiff::civil::Date>,
    #[arg(long)]
    pub unread: bool,
    #[arg(long)]
    pub flagged: bool,
}

#[derive(Debug, clap::Args)]
pub struct MailUids {
    #[arg(required = true)]
    pub uids: Vec<u32>,
    #[arg(long, default_value = "INBOX")]
    pub folder: String,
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
    /// The week's meetings, over Exchange when mail is signed in, else from
    /// the feed
    Events {
        /// Any day of the week to list (YYYY-MM-DD); this week by default
        #[arg(long)]
        week: Option<String>,
        /// How many weeks from there
        #[arg(long, default_value_t = 1)]
        weeks: u32,
        /// Each meeting's description too
        #[arg(long)]
        full: bool,
        #[arg(long)]
        json: bool,
    },
    /// Answer an invitation; the organizer gets your answer by mail
    Respond {
        /// The meeting's id, from `kanso outlook events --json`
        id: String,
        #[arg(value_enum)]
        answer: RsvpArg,
        /// A note to the organizer
        #[arg(long)]
        note: Option<String>,
        /// The whole series, not this one occurrence
        #[arg(long)]
        series: bool,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum RsvpArg {
    Accept,
    Tentative,
    Decline,
}
