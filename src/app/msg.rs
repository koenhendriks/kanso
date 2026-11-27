use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::KeyEvent;
use jiff::Timestamp;

use crate::claude::launch::{LaunchSpec, Launcher};
use crate::domain::{ClaudeSession, Issue, IssueKey, MergeRequest, MrDetail, MrId, Transition};
use crate::gitlab::GitlabSnapshot;
use crate::jira::JiraSnapshot;

#[derive(Debug)]
pub enum Msg {
    Key(KeyEvent),
    Resize,
    /// Text pasted with bracketed paste: arrives whole, not as key presses.
    Paste(String),
    Tick,
    Quit,
    Sync(SyncEvent),
    Gitlab(GitlabEvent),
    /// `updated_at`, `updated` and `status` below say which version a
    /// request was made for; an answer for an older one is dropped, so a
    /// slow reply never overwrites a newer one.
    MrDetail {
        id: MrId,
        updated_at: Timestamp,
        result: Result<MrDetail, String>,
    },
    Issue {
        key: IssueKey,
        result: Result<Box<Issue>, String>,
    },
    Comments {
        key: IssueKey,
        updated: Timestamp,
        result: Result<crate::domain::Comments, String>,
    },
    Transitions {
        key: IssueKey,
        status: String,
        result: Result<Vec<Transition>, String>,
    },
    Transitioned {
        key: IssueKey,
        to: String,
        result: Result<(), String>,
    },
    /// An image of a description, by its `src`.
    Image {
        src: String,
        result: Result<crate::app::state::ImageData, String>,
    },
    JobLog {
        job_id: u64,
        result: Result<Vec<String>, String>,
    },
    Assigned {
        key: IssueKey,
        result: Result<(), String>,
    },
    /// The move into `sprint`, then the assignment when one was asked for.
    TakenIntoSprint {
        key: IssueKey,
        sprint: String,
        moved: Result<(), String>,
        assigned: Option<Result<(), String>>,
    },
    /// My merged merge requests, as many as `limit` asked for, and whether
    /// GitLab has more.
    Merged {
        limit: usize,
        result: Result<(Vec<MergeRequest>, bool), String>,
    },
    Launch(LaunchEvent),
    Chat {
        key: IssueKey,
        event: crate::claude::chat::ChatEvent,
    },
    /// The task's prompt, rendered from its file, to edit before launching.
    PromptLoaded {
        task: Box<crate::claude::task::Task>,
        text: String,
    },
    Settings(SettingsEvent),
    Copied {
        what: String,
        result: Result<(), String>,
    },
    ThreadWritten {
        target: Box<super::thread::ThreadTarget>,
        write: super::thread::Write,
        result: Result<(), String>,
    },
    TmuxLive(HashSet<String>),
    /// What each Claude session in tmux is doing, from its transcript.
    ClaudeActivity(std::collections::HashMap<IssueKey, crate::claude::transcript::Activity>),
    Theme(crate::ui::theme::Theme),
    Error(String),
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

#[derive(Debug)]
pub enum GitlabEvent {
    Started,
    Finished {
        snapshot: Box<GitlabSnapshot>,
        at: Timestamp,
    },
    Failed {
        error: String,
        retry_in: Duration,
    },
}

#[derive(Debug)]
pub enum LaunchEvent {
    Log(String),
    Failed(String),
    Ready {
        spec: Box<LaunchSpec>,
        session: Box<ClaudeSession>,
        launcher: Launcher,
        warnings: Vec<String>,
    },
    /// A chat's process can start: its worktree and context are ready.
    ChatReady {
        spec: Box<LaunchSpec>,
        session: Box<ClaudeSession>,
        warnings: Vec<String>,
    },
    WorktreeReady {
        key: IssueKey,
        path: PathBuf,
        warnings: Vec<String>,
    },
    Focused {
        key: IssueKey,
    },
    TmuxStarted {
        key: IssueKey,
        target: String,
    },
    Exited {
        key: IssueKey,
        code: Option<i32>,
    },
}

#[derive(Debug)]
pub enum SettingsEvent {
    /// The config file's text per settings field.
    Loaded(Result<Vec<Option<String>>, String>),
    Saved(Result<Saved, String>),
    Tested(Result<Vec<crate::doctor::Check>, String>),
    Boards(Result<Vec<(u64, String)>, String>),
    PromptRead {
        kind: crate::claude::prompt::PromptKind,
        result: Result<String, String>,
    },
    PromptSaved {
        kind: crate::claude::prompt::PromptKind,
        result: Result<(), String>,
    },
}

#[derive(Debug)]
pub struct Saved {
    /// The file as it is now, per settings field.
    pub file: Vec<Option<String>>,
    /// Labels of the saved settings that apply after a restart.
    pub on_restart: Vec<&'static str>,
}
