use std::collections::HashMap;
use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::issue::IssueKey;
use crate::claude::prompt::PromptKind;

/// A Claude Code conversation Kanso started for a ticket or merge request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeSession {
    /// The item it is about: a ticket's key, or a merge request's id
    /// (`group/api!482`) for merge request work.
    pub key: IssueKey,
    pub repo: String,
    pub cwd: PathBuf,
    pub branch: Option<String>,
    pub session_id: String,
    /// Where it runs: the name of its session on Kanso's own tmux server,
    /// or, for sessions started before the Claude view, a window (`@3`)
    /// or pane (`%7`) id of the user's tmux.
    pub tmux_target: Option<String>,
    pub created_at: Timestamp,
    pub last_used_at: Timestamp,
    /// What it was started for; unknown for sessions recorded before Kanso
    /// kept it.
    #[serde(default)]
    pub kind: Option<PromptKind>,
    /// `KAN-1`, `Round VAT per invoice !482`, `job phpunit api!476`, ...
    #[serde(default)]
    pub label: String,
    /// Marked finished in the Claude view (`x`): listed apart, and `c`
    /// starts afresh rather than continuing it.
    #[serde(default)]
    pub finished_at: Option<Timestamp>,
}

impl ClaudeSession {
    /// Runs on Kanso's own tmux server rather than in a window of the user's.
    pub fn in_kanso_tmux(&self) -> bool {
        self.tmux_target
            .as_deref()
            .is_some_and(|target| !target.starts_with(['@', '%']))
    }

    /// As Claude Code has it, renames included; sessions recorded before
    /// Kanso kept it go by their item.
    pub fn name(&self) -> &str {
        if self.label.is_empty() {
            &self.key.0
        } else {
            &self.label
        }
    }

    /// What the session is doing, as the Claude view lists it.
    pub fn doing(&self) -> &'static str {
        match self.kind {
            Some(kind) => kind.doing(),
            None if self.key.0.contains('!') => "working on a merge request",
            None => "working on the ticket",
        }
    }
}

/// A Claude Code process running on this machine that Kanso did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherSession {
    pub pid: u32,
    pub cwd: PathBuf,
    /// From Claude Code's record of the process, else from `--resume` or
    /// `--session-id` on its command line, else the newest transcript of
    /// its folder.
    pub session_id: Option<String>,
    pub branch: Option<String>,
    /// The ticket its branch names, when one does.
    pub ticket: Option<IssueKey>,
    /// Its terminal, where the user can find it (`/dev/pts/3`).
    pub tty: Option<String>,
    /// What Claude Code calls it (`ORB-17823 (2)`), when it says.
    pub name: Option<String>,
    /// A background session (`claude --bg`): it runs on Claude's daemon,
    /// and `claude attach` opens it in any terminal, Kanso's included.
    pub background: bool,
    /// The short id `claude attach` takes (`9879c15c`), from Claude's
    /// record; Claude Code 2.1.351 and later refuse the full session id.
    pub job: Option<String>,
}

impl OtherSession {
    /// The session on Kanso's tmux server that shows it, with
    /// `claude attach`; `None` for one that is not a background session.
    pub fn attach_name(&self) -> Option<String> {
        let id = self.session_id.as_deref().filter(|_| self.background)?;
        Some(format!("attach-{id}"))
    }

    /// What `claude attach` is given: the short id when Claude records one,
    /// else the session id, which versions before it took.
    pub fn attach_id(&self) -> Option<String> {
        self.job.clone().or_else(|| self.session_id.clone())
    }
}

/// Every session Kanso started, by session id. An item can have several:
/// a review, a fix for a failed job and an answer to a thread of the same
/// merge request each get their own.
#[derive(Debug, Clone, Default)]
pub struct Sessions(HashMap<String, ClaudeSession>);

impl Sessions {
    pub fn insert(&mut self, session: ClaudeSession) {
        self.0.insert(session.session_id.clone(), session);
    }

    pub fn get(&self, id: &str) -> Option<&ClaudeSession> {
        self.0.get(id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut ClaudeSession> {
        self.0.get_mut(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ClaudeSession> {
        self.0.values()
    }

    /// The item's sessions, the most recently used first.
    pub fn for_item(&self, key: &IssueKey) -> Vec<&ClaudeSession> {
        let mut sessions: Vec<&ClaudeSession> = self.0.values().filter(|s| s.key == *key).collect();
        sessions.sort_by_key(|s| std::cmp::Reverse(s.last_used_at));
        sessions
    }

    pub fn has(&self, key: &IssueKey) -> bool {
        self.0.values().any(|s| s.key == *key)
    }

    /// The session `c` would continue for this kind of work on the item:
    /// the latest of that kind, or of no known kind, that is not finished.
    pub fn resumable(&self, key: &IssueKey, kind: PromptKind) -> Option<&ClaudeSession> {
        self.for_item(key)
            .into_iter()
            .filter(|s| s.finished_at.is_none())
            .find(|s| s.kind.is_none_or(|k| k == kind))
    }
}

impl FromIterator<ClaudeSession> for Sessions {
    fn from_iter<T: IntoIterator<Item = ClaudeSession>>(iter: T) -> Self {
        let mut sessions = Self::default();
        for session in iter {
            sessions.insert(session);
        }
        sessions
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn session(key: &str, id: &str, kind: Option<PromptKind>, used: i64) -> ClaudeSession {
        ClaudeSession {
            key: key.into(),
            repo: "api".into(),
            cwd: "/code/api".into(),
            branch: Some(format!("{key}-x")),
            session_id: id.into(),
            tmux_target: None,
            created_at: Timestamp::UNIX_EPOCH,
            last_used_at: Timestamp::from_second(used).unwrap(),
            kind,
            label: key.into(),
            finished_at: None,
        }
    }

    #[test]
    fn an_item_keeps_a_session_per_kind_of_work() {
        let sessions: Sessions = [
            session("api!4", "review", Some(PromptKind::Review), 10),
            session("api!4", "job", Some(PromptKind::FailedJob), 20),
            session("KAN-1", "old", None, 5),
        ]
        .into_iter()
        .collect();
        let ids = |list: Vec<&ClaudeSession>| -> Vec<String> {
            list.iter().map(|s| s.session_id.clone()).collect()
        };
        assert_eq!(ids(sessions.for_item(&"api!4".into())), ["job", "review"]);
        assert_eq!(
            sessions
                .resumable(&"api!4".into(), PromptKind::Review)
                .map(|s| s.session_id.as_str()),
            Some("review")
        );
        assert_eq!(
            sessions
                .resumable(&"KAN-1".into(), PromptKind::Ticket)
                .map(|s| s.session_id.as_str()),
            Some("old"),
            "a session of unknown kind still resumes"
        );
        assert!(
            sessions
                .resumable(&"api!4".into(), PromptKind::Ticket)
                .is_none()
        );
    }

    #[test]
    fn sessions_in_the_users_tmux_are_told_apart() {
        let mut legacy = session("KAN-1", "a", None, 0);
        legacy.tmux_target = Some("@3".into());
        assert!(!legacy.in_kanso_tmux());
        legacy.tmux_target = Some("kanso-a".into());
        assert!(legacy.in_kanso_tmux());
        assert_eq!(legacy.doing(), "working on the ticket");
    }
}
