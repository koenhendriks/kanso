use std::time::Duration;

use crossterm::event::KeyEvent;
use jiff::Timestamp;

use crate::jira::JiraSnapshot;

#[derive(Debug)]
pub enum Msg {
    Key(KeyEvent),
    Resize,
    Tick,
    Quit,
    Sync(SyncEvent),
}

#[derive(Debug)]
pub enum SyncEvent {
    Started,
    Finished {
        snapshot: Box<JiraSnapshot>,
        at: Timestamp,
    },
    Failed {
        error: String,
        retry_in: Duration,
    },
}
