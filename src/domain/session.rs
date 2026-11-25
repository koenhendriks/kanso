use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::issue::IssueKey;

/// The link between a ticket and the Claude Code conversation about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeSession {
    pub key: IssueKey,
    pub repo: String,
    pub cwd: PathBuf,
    pub branch: Option<String>,
    pub session_id: String,
    /// tmux window (`@3`) or pane (`%7`) id while Claude runs in tmux.
    pub tmux_target: Option<String>,
    pub created_at: Timestamp,
    pub last_used_at: Timestamp,
}
