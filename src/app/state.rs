use std::collections::{HashMap, HashSet};

use jiff::Timestamp;

use crate::claude::Intent;
use crate::config::RepoConfig;
use crate::domain::{BoardLayout, ClaudeSession, Issue, IssueKey, Me, Scope};
use crate::jira::JiraSnapshot;

const MAX_LAUNCH_LOG_LINES: usize = 200;

/// A text input that compares by its value, so modals stay comparable in tests.
#[derive(Debug, Clone, Default)]
pub struct TextField(pub tui_input::Input);

impl PartialEq for TextField {
    fn eq(&self, other: &Self) -> bool {
        self.0.value() == other.0.value()
    }
}

impl Eq for TextField {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modal {
    AddRepo {
        key: IssueKey,
        input: TextField,
        error: Option<String>,
        intent: Intent,
    },
    PickRepo {
        key: IssueKey,
        /// Indices into `State::repos`.
        options: Vec<usize>,
        cursor: usize,
        intent: Intent,
    },
    ResumeOrNew {
        key: IssueKey,
    },
    Launch(LaunchProgress),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchProgress {
    pub title: String,
    pub lines: Vec<String>,
    pub error: Option<String>,
}

impl LaunchProgress {
    pub fn push(&mut self, line: String) {
        if self.lines.len() == MAX_LAUNCH_LOG_LINES {
            self.lines.remove(0);
        }
        self.lines.push(line);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
}

impl Notice {
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            error: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Board,
    Detail,
}

#[derive(Debug, Default)]
pub struct SyncStatus {
    pub in_flight: bool,
    pub last_ok: Option<Timestamp>,
    /// True while the board shows data loaded from the cache rather than a live sync.
    pub from_cache: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnView {
    pub name: String,
    pub keys: Vec<IssueKey>,
    pub row: usize,
}

#[derive(Debug, Default)]
pub struct BoardView {
    pub columns: Vec<ColumnView>,
    pub col: usize,
}

impl BoardView {
    pub fn selected_key(&self) -> Option<&IssueKey> {
        let column = self.columns.get(self.col)?;
        column.keys.get(column.row)
    }
}

#[derive(Debug)]
pub struct State {
    pub mode: Mode,
    pub me: Option<Me>,
    pub layout: Option<BoardLayout>,
    pub issues: HashMap<IssueKey, Issue>,
    pub scope: Scope,
    pub board: BoardView,
    pub preview: bool,
    pub detail_scroll: u16,
    pub sync: SyncStatus,
    pub repos: Vec<RepoConfig>,
    pub sessions: HashMap<IssueKey, ClaudeSession>,
    /// tmux window and pane ids that currently exist.
    pub tmux_live: HashSet<String>,
    pub modal: Option<Modal>,
    pub notice: Option<Notice>,
    pub spinner: usize,
    pub dirty: bool,
    pub quit: bool,
}

impl State {
    pub fn new(scope: Scope) -> Self {
        Self {
            mode: Mode::Board,
            me: None,
            layout: None,
            issues: HashMap::new(),
            scope,
            board: BoardView::default(),
            preview: false,
            detail_scroll: 0,
            sync: SyncStatus::default(),
            repos: Vec::new(),
            sessions: HashMap::new(),
            tmux_live: HashSet::new(),
            modal: None,
            notice: None,
            spinner: 0,
            dirty: true,
            quit: false,
        }
    }

    pub fn selected_issue(&self) -> Option<&Issue> {
        self.board
            .selected_key()
            .and_then(|key| self.issues.get(key))
    }

    pub fn animating(&self) -> bool {
        self.sync.in_flight || matches!(&self.modal, Some(Modal::Launch(p)) if p.error.is_none())
    }

    pub fn session_is_live(&self, key: &IssueKey) -> bool {
        self.sessions
            .get(key)
            .and_then(|s| s.tmux_target.as_ref())
            .is_some_and(|t| self.tmux_live.contains(t))
    }

    pub fn visible_issue_count(&self) -> usize {
        self.board.columns.iter().map(|c| c.keys.len()).sum()
    }

    pub fn apply_snapshot(&mut self, snapshot: JiraSnapshot) {
        self.me = Some(snapshot.me);
        self.layout = Some(snapshot.layout);
        self.issues = snapshot
            .issues
            .into_iter()
            .map(|issue| (issue.key.clone(), issue))
            .collect();
        self.rebuild_board();
    }

    /// Recomputes the columns after data or filter changes. The selection is
    /// tracked by issue key, so a refresh that reorders cards or moves the
    /// selected ticket to another column keeps the same ticket selected.
    pub fn rebuild_board(&mut self) {
        let Some(layout) = &self.layout else {
            self.board = BoardView::default();
            return;
        };

        let selected = self.board.selected_key().cloned();
        let previous: HashMap<&str, (usize, Option<&IssueKey>)> = self
            .board
            .columns
            .iter()
            .map(|c| (c.name.as_str(), (c.row, c.keys.get(c.row))))
            .collect();

        let scope = self.scope;
        let me = self.me.as_ref();
        let grouped = layout.group(self.issues.values().filter(|i| scope.matches(i, me)));

        let columns: Vec<ColumnView> = layout
            .columns
            .iter()
            .zip(grouped)
            .map(|(def, keys)| {
                let row = match previous.get(def.name.as_str()) {
                    Some((row, key)) => key
                        .and_then(|k| keys.iter().position(|x| x == k))
                        .unwrap_or(*row),
                    None => 0,
                };
                let row = row.min(keys.len().saturating_sub(1));
                ColumnView {
                    name: def.name.clone(),
                    keys,
                    row,
                }
            })
            .collect();

        let mut col = self.board.col.min(columns.len().saturating_sub(1));
        let mut columns = columns;
        if let Some(key) = selected {
            for (index, column) in columns.iter_mut().enumerate() {
                if let Some(row) = column.keys.iter().position(|k| *k == key) {
                    col = index;
                    column.row = row;
                    break;
                }
            }
        }

        self.board = BoardView { columns, col };
    }
}
