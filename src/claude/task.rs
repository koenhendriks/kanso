use super::prompt::PromptKind;
use crate::domain::{Comments, Issue, IssueKey, MergeRequest, MrDetail};

/// What a Claude session is started for: everything `c` needs from the
/// screen it was pressed on.
#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    /// Sessions are kept per key: the ticket's key, or the merge request's
    /// id (`group/api!482`) for merge request tasks.
    pub key: IssueKey,
    /// Session name and modal title, e.g. `KAN-1 Export invoices` or `Round VAT per invoice !482`.
    pub label: String,
    pub kind: PromptKind,
    /// Values for the prompt file's `{name}` variables.
    pub vars: Vec<(String, String)>,
    pub subject: Subject,
    /// The prompt as edited with `C`; `None` renders the prompt file.
    pub prompt: Option<String>,
    /// A directory typed in `C`'s field: Claude starts there, as a new
    /// session, and no worktree is made.
    pub cwd: Option<std::path::PathBuf>,
    /// `--model` and `--effort` as picked in `C`; `None` leaves Claude's own.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Started with `Ctrl-c` or `Ctrl-Shift-c`: Claude starts without the
    /// Claude view opening on it.
    pub stay: bool,
}

/// What `--effort` accepts, lowest first.
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq)]
pub enum Subject {
    Ticket {
        issue: Box<Issue>,
        /// The ticket's merge requests, open first.
        mrs: Vec<MergeRequest>,
        /// Fetched at launch when not loaded yet.
        comments: Option<Comments>,
    },
    MergeRequest {
        mr: Box<MergeRequest>,
        /// Fetched at launch when not loaded yet.
        detail: Option<MrDetail>,
        ticket: Option<Box<Issue>>,
        /// For a failed job: its id, and its log when already loaded.
        job: Option<JobLog>,
    },
    /// A new chat about no ticket or merge request: it runs in the repo
    /// itself, without a worktree, and Claude gets no context.
    Unlinked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLog {
    pub id: Option<u64>,
    pub name: String,
    pub lines: Option<Vec<String>>,
}

impl Task {
    /// Starting it again may continue the earlier session. A thread or a
    /// failed job asks for something specific, so it always starts afresh.
    pub fn resumable(&self) -> bool {
        self.prompt.is_none()
            && matches!(
                self.kind,
                PromptKind::Ticket | PromptKind::Review | PromptKind::Feedback
            )
    }

    pub fn issue(&self) -> Option<&Issue> {
        match &self.subject {
            Subject::Ticket { issue, .. } => Some(issue),
            Subject::MergeRequest { ticket, .. } => ticket.as_deref(),
            Subject::Unlinked => None,
        }
    }
}
