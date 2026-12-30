use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::KeyEvent;
use jiff::Timestamp;

use crate::claude::launch::LaunchSpec;
use crate::domain::{ClaudeSession, Issue, IssueKey, MergeRequest, MrDetail, MrId, Transition};
use crate::gitlab::GitlabSnapshot;
use crate::jira::JiraSnapshot;

#[derive(Debug)]
pub enum Msg {
    Key(KeyEvent),
    /// New notifications, for the Notifications view. The desktop shows them
    /// too, unless Kanso's window was the active one.
    Sent {
        sent: Vec<crate::domain::notify::Sent>,
        window: crate::singleton::Window,
    },
    /// A desktop notification was opened or put away: it is read.
    NotificationRead(String),
    /// A desktop notification was clicked: Kanso goes where it is about.
    OpenNotification(crate::domain::notify::Opens),
    Resize,
    Mouse(crossterm::event::MouseEvent),
    Drawn(crate::ui::Drawn),
    /// Text pasted with bracketed paste: arrives whole, not as key presses.
    Paste(String),
    Tick,
    Quit,
    /// Back (-1) or forward (1) through where you have been, from `kanso
    /// back` and `kanso forward`.
    Navigate(isize),
    /// Whether quitting hides Kanso behind its tray icon, as the panel that
    /// shows it comes and goes.
    QuitToTray(bool),
    /// Quit, then start again in the same place (`singleton::restart`).
    Restart,
    Sync(SyncEvent),
    Gitlab(GitlabEvent),
    Slack(SlackEvent),
    Outlook(OutlookEvent),
    Sentry(SentryEvent),
    Summary(SummaryEvent),
    Mail(MailEvent),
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
    /// For `Cmd::AddComment`; the body comes back to be written again when
    /// Jira refused it.
    CommentAdded {
        key: IssueKey,
        body: String,
        result: Result<(), String>,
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
    /// An image attached to a ticket, by its Jira attachment URL.
    TicketImage {
        url: String,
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
    /// I was added as assignee or reviewer of a merge request (or it failed).
    MrPeopleSet {
        id: MrId,
        role: crate::domain::mr::MrRole,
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
    /// The same for a launch the user stayed where they were for (`Ctrl-c`).
    LaunchStaying {
        label: String,
        event: LaunchEvent,
    },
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
    VerdictGiven {
        mr: MrId,
        label: String,
        verdict: crate::domain::Verdict,
        result: Result<(), String>,
    },
    TmuxLive(HashSet<String>),
    Terminal(TermEvent),
    /// What can be created in `project`, for the palette's create commands.
    IssueTypes {
        project: String,
        result: Result<Vec<crate::domain::issue::IssueType>, String>,
    },
    IssueCreated(Result<Created, CreateFailure>),
    /// What the palette found in all of Jira and GitLab for `query`.
    PaletteFound {
        query: String,
        tickets: Result<Vec<Issue>, String>,
        mrs: Result<Vec<MergeRequest>, String>,
    },
    /// Claude Code sessions running on this machine, Kanso's own included.
    ClaudeProcesses(Vec<crate::domain::OtherSession>),
    /// What each Claude session in tmux is doing, from its transcript.
    /// By session id.
    ClaudeActivity(std::collections::HashMap<String, crate::claude::transcript::Activity>),
    /// Every Claude session on this PC, read for the Claude view's search.
    LocalSessions(std::sync::Arc<crate::domain::local_session::LocalSessions>),
    /// The name each Claude session has in Claude Code (`--name`, or
    /// `/rename` since). By session id.
    ClaudeTitles(std::collections::HashMap<String, String>),
    /// The model and effort each Claude session runs with, from its
    /// transcript. By session id.
    ClaudeModels(std::collections::HashMap<String, crate::claude::transcript::Model>),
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
    /// It runs in a window of the user's tmux, started before the Claude
    /// view, and that window is focused now.
    Focused {
        key: IssueKey,
    },
    /// It runs on Kanso's tmux server already.
    Running {
        session_id: String,
    },
    /// Claude started detached on Kanso's tmux server.
    Started {
        key: IssueKey,
        session_id: String,
    },
}

#[derive(Debug)]
pub struct Created {
    pub key: String,
    /// Created, but not put into the sprint asked for.
    pub warning: Option<String>,
}

#[derive(Debug)]
pub enum CreateFailure {
    /// Jira requires fields Kanso has no form for, by name.
    NeedsJira(Vec<String>),
    Failed(String),
}

/// The Claude session shown in the Claude view.
#[derive(Debug)]
pub enum TermEvent {
    Attached {
        session_id: String,
        screen: crate::term::embed::Screen,
    },
    /// It printed something.
    Output,
    /// Its tmux client ended without Kanso ending it: Claude exited.
    Closed {
        session_id: String,
    },
    Failed {
        session_id: String,
        error: String,
    },
}

/// Where each conversation stands, by id, and conversations the directory
/// did not have yet.
pub type Counts = (
    Vec<(String, crate::domain::slack::Activity)>,
    Vec<crate::domain::slack::Conversation>,
);

#[derive(Debug)]
pub enum SlackEvent {
    Directory(Result<crate::domain::slack::Directory, String>),
    /// The message's permalink, or why it was not sent.
    Sent {
        item: String,
        to: crate::domain::slack::Recipient,
        result: Result<String, String>,
    },
    /// Every few seconds while Slack is set up, to poll what is shown.
    Tick,
    Counts(Result<Counts, String>),
    History {
        channel: String,
        result: Result<Vec<crate::domain::slack::Message>, String>,
    },
    Replies {
        channel: String,
        thread: String,
        result: Result<Vec<crate::domain::slack::Message>, String>,
    },
    /// The posted message's `ts`, or why it was not posted.
    Posted {
        channel: String,
        thread: Option<String>,
        /// The message changed, when it was an edit.
        edit: Option<String>,
        result: Result<String, String>,
    },
    Deleted {
        channel: String,
        thread: Option<String>,
        ts: String,
        result: Result<(), String>,
    },
    Image {
        url: String,
        result: Result<super::state::ImageData, String>,
    },
}

#[derive(Debug)]
pub enum OutlookEvent {
    /// The events of the week starting on `week_start`, kept for that week
    /// even when another is shown by the time it arrives.
    Finished {
        week_start: jiff::civil::Date,
        events: Vec<crate::domain::outlook::CalendarEvent>,
        at: Timestamp,
    },
    Failed {
        week_start: jiff::civil::Date,
        error: String,
    },
    /// The answer to a meeting went out, or Exchange refused it.
    Responded {
        id: String,
        rsvp: crate::domain::outlook::Rsvp,
        before: crate::domain::outlook::Response,
        result: Result<(), String>,
    },
    /// Who the directory has for `query`, typed in the colleague picker.
    Colleagues {
        query: String,
        result: Result<Vec<crate::domain::outlook::Colleague>, String>,
    },
    ColleagueWeek {
        email: String,
        week_start: jiff::civil::Date,
        at: Timestamp,
        result: Result<
            (
                Vec<crate::domain::outlook::CalendarEvent>,
                crate::domain::outlook::Sharing,
            ),
            String,
        >,
    },
    /// The poll: refetch the shown week if the view is up.
    Tick,
    /// A new minute began: the line marking the present moves.
    Minute,
}

#[derive(Debug)]
pub enum MailEvent {
    Listed(Result<crate::domain::mail::MailList, String>),
    /// A picture in a message, fetched from the web or decoded from the
    /// message.
    Image {
        src: String,
        result: Result<super::state::ImageData, String>,
    },
    Thread {
        conversation: String,
        result: Result<crate::domain::mail::Thread, String>,
    },
    Changed {
        conversation: String,
        change: crate::domain::mail::MailChange,
        /// The messages as they were, to put back when the server refuses.
        before: Vec<crate::domain::mail::MailMessage>,
        /// The folder archived to, on success.
        result: Result<String, String>,
    },
    /// The poll: list again.
    Tick,
}

#[derive(Debug)]
pub enum SummaryEvent {
    /// Every 30 seconds, to write the day's summary when it is due.
    Tick,
    Done(Result<Box<crate::domain::summary::DailySummary>, String>),
}

#[derive(Debug)]
pub enum SentryEvent {
    Listed(Result<crate::domain::sentry::SentryList, String>),
    /// An issue with its latest event; the issue comes back too, as fresh
    /// as the list's.
    Detail {
        short_id: String,
        result: Result<
            Box<(
                crate::domain::sentry::SentryIssue,
                crate::domain::sentry::SentryDetail,
            )>,
            String,
        >,
    },
    StatusSet {
        short_id: String,
        change: crate::domain::sentry::StatusChange,
        /// What it was, to go back to when Sentry refuses.
        before: String,
        result: Result<(), String>,
    },
    /// The poll: list again.
    Tick,
}

#[derive(Debug)]
pub enum SettingsEvent {
    /// The config file's text per settings field.
    Loaded(Result<Vec<Option<String>>, String>),
    Saved(Result<Saved, String>),
    Tested(Result<Vec<crate::doctor::Check>, String>),
    Boards(Result<Vec<(u64, String)>, String>),
    /// For `Cmd::FetchMatchValues`: values with what they say about
    /// themselves.
    MatchValues {
        field: crate::config::settings::RepoField,
        projects: Vec<String>,
        result: Result<Vec<(String, String)>, String>,
    },
    PromptRead {
        kind: crate::claude::prompt::PromptKind,
        result: Result<String, String>,
    },
    PromptSaved {
        kind: crate::claude::prompt::PromptKind,
        result: Result<(), String>,
    },
    /// The user's own notification sounds, by name.
    Sounds(Vec<String>),
    /// A sound played from the settings, or why it was not.
    Played(Result<(), String>),
}

#[derive(Debug)]
pub struct Saved {
    /// The file as it is now, per settings field.
    pub file: Vec<Option<String>>,
    /// Labels of the saved settings that apply after a restart.
    pub on_restart: Vec<&'static str>,
}
