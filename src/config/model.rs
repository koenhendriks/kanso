use std::path::PathBuf;

use serde::Deserialize;

use super::secret::SecretSource;
use crate::domain::notify::EventKind;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub jira: JiraConfig,
    #[serde(default)]
    pub gitlab: GitlabConfig,
    #[serde(default)]
    pub repos: Vec<RepoConfig>,
    #[serde(default)]
    pub worktree: WorktreeConfig,
    #[serde(default)]
    pub claude: ClaudeConfig,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub notifications: NotificationsConfig,
    #[serde(default)]
    pub slack: SlackConfig,
    #[serde(default)]
    pub outlook: OutlookConfig,
    /// Action name to key, replacing the action's own keys.
    #[serde(default)]
    pub keys: std::collections::BTreeMap<String, String>,
}

/// Desktop notifications about my tickets and merge requests.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    pub enabled: bool,
    /// Which kinds to show; leave one out to silence it.
    pub events: Vec<EventKind>,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            events: EventKind::ALL.to_vec(),
        }
    }
}

impl NotificationsConfig {
    pub fn wants(&self, kind: EventKind) -> bool {
        self.enabled && self.events.contains(&kind)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GitlabConfig {
    /// Empty turns the GitLab integration off.
    pub host: String,
    pub token: Option<SecretSource>,
    /// Projects (`group/name`) to watch for merge requests, on top of the
    /// ones found in the `origin` remotes of `[[repos]]`.
    pub projects: Vec<String>,
}

impl GitlabConfig {
    pub fn enabled(&self) -> bool {
        !self.host.trim().is_empty() && self.token.is_some()
    }
}

/// Slack, through the session of the user's own browser login: no app can
/// be installed in the workspace, and only a session can post as the user.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SlackConfig {
    /// False when Slack was skipped in the setup or turned off.
    pub enabled: bool,
    /// The `xoxc-` token the Slack web client sends with every call.
    pub token: Option<SecretSource>,
    /// The browser's `d` cookie, which the token is only valid with.
    pub cookie: Option<SecretSource>,
    /// Sections of the Slack view's list, above Direct messages and
    /// Channels, made with `a` there.
    pub groups: Vec<SlackGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SlackGroup {
    pub name: String,
    /// `#channel`, `@handle` for a direct message, or a conversation id.
    #[serde(default)]
    pub conversations: Vec<String>,
}

impl Default for SlackConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            token: None,
            cookie: None,
            groups: Vec::new(),
        }
    }
}

impl SlackConfig {
    pub fn active(&self) -> bool {
        self.enabled && self.token.is_some() && self.cookie.is_some()
    }
}

/// Microsoft 365 Outlook calendar, reached over Microsoft Graph with an OAuth
/// refresh token from the device code flow (see `docs/OUTLOOK.md`). Only the
/// refresh token persists; the access token is kept in memory.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OutlookConfig {
    /// False when Outlook was skipped in the setup or turned off.
    pub enabled: bool,
    /// The public client id used for the device code flow. Absent reuses the
    /// Microsoft Graph Command Line Tools app, which needs no app registration.
    pub client_id: Option<String>,
    /// The tenant the sign-in goes through. Absent uses `organizations`, which
    /// covers work and school accounts without naming the tenant.
    pub tenant: Option<String>,
    /// The OAuth refresh token, normally `{ keyring = "outlook-refresh" }`.
    pub refresh: Option<SecretSource>,
}

impl OutlookConfig {
    pub fn active(&self) -> bool {
        self.enabled && self.refresh.is_some()
    }

    pub fn client_id(&self) -> &str {
        self.client_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(crate::outlook::auth::DEFAULT_CLIENT_ID)
    }

    pub fn tenant(&self) -> &str {
        self.tenant
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(crate::outlook::auth::DEFAULT_TENANT)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RepoConfig {
    pub name: String,
    pub path: String,
    #[serde(default, rename = "match")]
    pub matches: RepoMatch,
    #[serde(default)]
    pub default: bool,
    /// Overrides `worktree.strategy` for this repo.
    #[serde(default)]
    pub strategy: Option<WorktreeStrategy>,
    /// Shell commands run inside a freshly created worktree.
    #[serde(default)]
    pub post_worktree: Vec<String>,
    /// Other names tickets use for it, such as `rf`: in a summary, a
    /// component or a label they count as the repo's name.
    #[serde(default)]
    pub aliases: Vec<String>,
}

impl RepoConfig {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name.as_str()).chain(self.aliases.iter().map(String::as_str))
    }
}

impl JiraConfig {
    pub fn team(&self) -> Option<&str> {
        self.team
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
    }

    pub fn backlog_sprint(&self) -> Option<String> {
        match self.backlog_sprint.as_deref().map(str::trim) {
            Some("") => None,
            Some(name) => Some(name.to_owned()),
            None => self.team().map(|team| format!("{team} Backlog")),
        }
    }
}

impl RepoConfig {
    pub fn path(&self) -> PathBuf {
        expand_tilde(&self.path)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RepoMatch {
    pub projects: Vec<String>,
    pub components: Vec<String>,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorktreeStrategy {
    #[default]
    Worktree,
    Checkout,
    None,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WorktreeConfig {
    pub strategy: WorktreeStrategy,
    /// Empty means `<repo parent>/<repo dir name>.worktrees`.
    pub root: String,
    pub branch_template: String,
}

impl Default for WorktreeConfig {
    fn default() -> Self {
        Self {
            strategy: WorktreeStrategy::Worktree,
            root: String::new(),
            branch_template: "{key}-{slug}".into(),
        }
    }
}

/// `launcher`, where Claude opened before the Claude view, is ignored in
/// files that still have it.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ClaudeConfig {
    pub binary: String,
    pub extra_args: Vec<String>,
    /// Superseded by `prompts/ticket.md`; a customised value only seeds
    /// that file when it does not exist yet.
    pub initial_prompt: String,
    pub context_budget_chars: usize,
}

impl Default for ClaudeConfig {
    fn default() -> Self {
        Self {
            binary: "claude".into(),
            extra_args: vec![],
            initial_prompt: "We're working on {key}: {summary}. The ticket is in your system \
                prompt. Check the current state of this branch, then propose a plan before \
                changing code."
                .into(),
            context_budget_chars: 12_000,
        }
    }
}

pub fn expand_tilde(path: &str) -> PathBuf {
    let home = || directories::BaseDirs::new().map(|d| d.home_dir().to_owned());
    match path.strip_prefix("~/") {
        Some(rest) => home().map_or_else(|| PathBuf::from(path), |h| h.join(rest)),
        None if path == "~" => home().unwrap_or_else(|| PathBuf::from(path)),
        None => PathBuf::from(path),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct JiraConfig {
    pub host: String,
    pub email: String,
    pub token: SecretSource,
    pub board_id: u64,
    #[serde(default = "default_true")]
    pub only_active_sprint: bool,
    /// Active sprints whose name contains this (e.g. "otter") are shown by
    /// default. Empty or absent shows every active sprint.
    #[serde(default)]
    pub team: Option<String>,
    /// Name of the inactive sprint the team uses as its backlog, shown in a
    /// lane at the bottom of the board. Absent means "<team> Backlog";
    /// empty turns the lane off.
    #[serde(default)]
    pub backlog_sprint: Option<String>,
    /// Done tickets older than this many days are left off the board.
    #[serde(default = "default_done_days")]
    pub done_days: u32,
    #[serde(default)]
    pub jql_extra: Option<String>,
    #[serde(default)]
    pub hidden_columns: Vec<String>,
    /// Replaces the board's own column configuration when non-empty.
    #[serde(default)]
    pub columns: Vec<ColumnConfig>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ColumnConfig {
    pub name: String,
    /// Status names, matched case-insensitively.
    pub statuses: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    pub jira_interval_secs: u64,
    pub gitlab_interval_secs: u64,
    /// Used instead while a watched pipeline is running, so results show up fast.
    pub gitlab_active_interval_secs: u64,
    /// Calendars change slowly, so this polls far less often than the rest.
    pub outlook_interval_secs: u64,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            jira_interval_secs: 60,
            gitlab_interval_secs: 30,
            gitlab_active_interval_secs: 10,
            outlook_interval_secs: 120,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub default_scope: ScopeConfig,
    pub theme: ThemeConfig,
    /// Plain ASCII for borders, arrows and marks, for fonts without them.
    pub ascii: bool,
    /// How the Claude view starts its section of sessions Kanso did not start.
    pub other_claude_sessions: OthersConfig,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OthersConfig {
    #[default]
    Folded,
    Open,
    /// Not looked for or listed at all.
    Hidden,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeConfig {
    /// The active Omarchy theme when there is one, otherwise the terminal's colors.
    #[default]
    Auto,
    /// The terminal's own ANSI palette.
    Terminal,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ScopeConfig {
    #[default]
    MineUnassigned,
    Mine,
    All,
}

fn default_true() -> bool {
    true
}

fn default_done_days() -> u32 {
    14
}
