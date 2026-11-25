use serde::Deserialize;

use super::secret::SecretSource;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub jira: JiraConfig,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub ui: UiConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct JiraConfig {
    pub host: String,
    pub email: String,
    pub token: SecretSource,
    pub board_id: u64,
    #[serde(default = "default_true")]
    pub only_active_sprint: bool,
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
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            jira_interval_secs: 60,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub default_scope: ScopeConfig,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScopeConfig {
    #[default]
    Mine,
    All,
}

fn default_true() -> bool {
    true
}

fn default_done_days() -> u32 {
    14
}
