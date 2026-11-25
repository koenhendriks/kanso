use std::collections::HashMap;

use jiff::Timestamp;

use crate::domain::{BoardLayout, Issue, IssueKey, Me, Scope};
use crate::jira::JiraSnapshot;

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
