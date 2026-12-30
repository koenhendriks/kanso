use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use jiff::Timestamp;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use super::msg::{
    CreateFailure, Created, LaunchEvent, MailEvent, Msg, OutlookEvent, Saved, SentryEvent,
    SettingsEvent, SlackEvent, SummaryEvent, TermEvent,
};
use crate::claude::chat::{self, ChatEvent, ChatProcess};
use crate::claude::launch::LaunchSpec;
use crate::claude::prompt::PromptKind;
use crate::claude::task::Task;
use crate::claude::{self, Intent, Prepared, tmux};
use crate::config::{Config, ConfigDoc, RepoConfig, settings};
use crate::domain::ClaudeSession;
use crate::domain::ignored::{Ignored, Target};
use crate::domain::mr::MrRole;
use crate::domain::notify::{Notification, Sent};
use crate::domain::{IssueKey, MergeRequest, MrId};
use crate::gitlab::{self, GitlabClient, GitlabSnapshot};
use crate::jira::JiraSnapshot;
use crate::jira::{self, JiraClient};
use crate::singleton::Window;
use crate::store::{LanePrefs, Store};
use crate::term::embed::Embedded;

#[derive(Debug)]
pub enum Cmd {
    Refresh,
    SaveBoard {
        snapshot: Box<JiraSnapshot>,
        at: Timestamp,
    },
    Launch {
        task: Box<Task>,
        repo: String,
        intent: Intent,
        previous: Option<Box<ClaudeSession>>,
    },
    CancelLaunch,
    /// Starts a chat's `claude -p` process.
    StartChat(Box<LaunchSpec>),
    ChatSend {
        key: IssueKey,
        text: String,
    },
    /// Ends a chat's process, if it runs.
    ChatClose(IssueKey),
    /// Desktop notifications, each shown once and only when configured.
    Notify(Vec<Notification>),
    /// A notification sound tried in the settings, at a volume of 0 to 100.
    PlaySound {
        sound: String,
        volume: u8,
    },
    /// A notification shown from the settings with its sound, to see and
    /// hear what one looks like.
    TestNotification {
        title: String,
        body: String,
        sound: String,
        volume: u8,
    },
    /// Renders the task's prompt file for editing before the launch (`C`).
    LoadPrompt(Box<Task>),
    /// `Ctrl-z`; handled by the app loop, which owns the terminal.
    Suspend,
    /// Starts Claude detached on Kanso's tmux server.
    StartClaude(Box<LaunchSpec>),
    /// The same, answered with `Msg::LaunchStaying`.
    StartClaudeStaying {
        label: String,
        spec: Box<LaunchSpec>,
    },
    /// Continues an ended session there, in the folder it worked in,
    /// without preparing a worktree or context again.
    ResumeClaude(Box<ClaudeSession>),
    /// Shows a session of Kanso's tmux server in the Claude view, instead
    /// of the one shown before.
    Attach(String),
    /// Stops showing it; it keeps running.
    Detach,
    /// Keys typed into the session shown.
    TermInput(Vec<u8>),
    /// Opens the link at this cell of the session shown, counted from 0.
    OpenTermLink {
        column: u16,
        row: u16,
    },
    /// Switches the user's tmux to a window or pane where a session
    /// started before the Claude view runs.
    FocusTmux(String),
    /// Ends a session running on Kanso's tmux server.
    StopClaude(String),
    /// Reads every Claude transcript on this PC into the search's index.
    IndexLocalSessions,
    /// Continues a session found on this PC in the background
    /// (`claude --bg --resume`), then shows it as `AttachBackground` does.
    ResumeBackground {
        name: String,
        session_id: String,
        cwd: std::path::PathBuf,
    },
    /// Starts `claude attach` for a background session Kanso did not
    /// start, as tmux session `name` on Kanso's server, to show it.
    AttachBackground {
        name: String,
        /// What `claude attach` takes: `OtherSession::attach_id`.
        id: String,
        cwd: std::path::PathBuf,
    },
    SaveSession(Box<ClaudeSession>),
    OpenUrl(String),
    AddRepo(Box<RepoConfig>),
    RemoveRepo(String),
    /// What Jira has for a `RepoField::listed_by_jira` field; components of
    /// these projects.
    FetchMatchValues {
        field: crate::config::settings::RepoField,
        projects: Vec<String>,
    },
    /// Writes one field of the repo with this name to the config.
    UpdateRepo {
        repo: Box<RepoConfig>,
        field: crate::config::settings::RepoField,
    },
    SaveLanePrefs(LanePrefs),
    /// What the palette was last used on.
    SaveRecents(Vec<super::palette::Target>),
    /// Everyone and every conversation on Slack, for the Send modal.
    SlackDirectory,
    /// A message to Slack, as the user.
    SlackSend {
        item: String,
        to: crate::domain::slack::Recipient,
        text: String,
    },
    SaveSlack {
        recents: Vec<crate::domain::slack::Target>,
        shares: Vec<crate::domain::slack::Share>,
    },
    /// Where Slack's conversations stand; `known` are the ids the directory
    /// has, so ones it lacks are looked up.
    SlackCounts {
        known: Vec<String>,
    },
    SlackHistory(String),
    SlackReplies {
        channel: String,
        thread: String,
    },
    /// A new message, or my message `edit` changed to `text`.
    SlackPost {
        channel: String,
        thread: Option<String>,
        text: String,
        edit: Option<String>,
    },
    SlackDelete {
        channel: String,
        thread: Option<String>,
        ts: String,
    },
    SlackMark {
        channel: String,
        ts: String,
    },
    FetchSlackImage(String),
    /// Read up to `ts`, so what follows is unread: in the thread when given.
    SlackMarkUnread {
        channel: String,
        thread: Option<String>,
        ts: String,
    },
    /// The Slack list's groups, into `[[slack.groups]]` in the config.
    SaveSlackGroups(Vec<crate::config::SlackGroup>),
    SaveSlackFolds(Vec<crate::app::state::SlackSection>),
    /// This week's calendar events from the Outlook feed, for the week
    /// starting on `week_start`.
    OutlookFetch {
        week_start: jiff::civil::Date,
    },
    /// The people this names in the organization's directory, after a pause
    /// in typing; an earlier search still under way is dropped.
    FindColleagues(String),
    FetchColleagueWeek {
        email: String,
        week_start: jiff::civil::Date,
    },
    /// Opens an online meeting: a Teams link in the Teams app when one is set
    /// up to open `msteams:` links, else in the browser.
    JoinMeeting(String),
    /// The current week's events, for the view to open on next time.
    SaveOutlookWeek(Box<crate::domain::outlook::OutlookWeek>),
    /// Writes the daily summary: Slack's unread messages fetched, then
    /// `claude -p`; answers with `SummaryEvent::Done`.
    GenerateSummary(Box<super::summary::Job>),
    SaveSummary(Box<crate::domain::summary::DailySummary>),
    SaveNotificationsSeen(jiff::Timestamp),
    /// Notifications already kept, changed (read).
    KeepSent(Vec<Sent>),
    /// Answers a meeting invitation over Exchange.
    OutlookRespond {
        id: String,
        item: crate::domain::outlook::ItemRef,
        rsvp: crate::domain::outlook::Rsvp,
        note: String,
        series: bool,
        before: crate::domain::outlook::Response,
    },
    MailList,
    /// A conversation with its text, found from one of its inbox messages.
    MailThread {
        conversation: String,
        uid: u32,
    },
    SaveMail(Box<crate::domain::mail::MailList>),
    /// A picture a mail shows from the web.
    FetchMailImage(String),
    MailChange {
        conversation: String,
        change: crate::domain::mail::MailChange,
        before: Vec<crate::domain::mail::MailMessage>,
    },
    SentryList,
    /// An issue's latest event, by its short id.
    SentryDetail(String),
    SaveSentry(Box<crate::domain::sentry::SentryList>),
    SentryStatus {
        short_id: String,
        change: crate::domain::sentry::StatusChange,
        before: String,
    },
    /// All of Jira and GitLab, for what the palette's query finds, after a
    /// pause in typing; a newer one replaces it.
    /// `projects` are the GitLab projects Kanso knows, where a bare merge
    /// request number is looked up.
    PaletteSearch {
        query: String,
        projects: Vec<String>,
    },
    /// What can be created in a project.
    FetchIssueTypes(String),
    CreateIssue(Box<super::create::CreateRequest>),
    /// Remembers an item set aside with `i`, or forgets it again.
    Ignore(Box<Ignored>),
    Unignore(Target),
    SaveGitlab {
        snapshot: Box<GitlabSnapshot>,
        at: Timestamp,
    },
    FetchMrDetail(Box<MergeRequest>),
    /// My last merged merge requests, this many.
    FetchMerged(usize),
    /// The end of a failed job's log, fetched when the job is opened.
    FetchJobLog {
        project: String,
        job_id: u64,
    },
    /// Where a ticket can move from `status`, the status it has now.
    FetchTransitions {
        key: IssueKey,
        status: String,
    },
    /// A ticket that is not on the board.
    FetchIssue(IssueKey),
    /// Adds a comment to a ticket, written as Markdown.
    AddComment {
        key: IssueKey,
        body: String,
    },
    /// The latest comments of a ticket, for its detail, as of its `updated`.
    /// `images` resolves the attachments a comment's Markdown references.
    FetchComments {
        key: IssueKey,
        updated: Timestamp,
        images: HashMap<String, String>,
    },
    /// An image from a description of a merge request in `project`.
    FetchImage {
        project: String,
        src: String,
    },
    /// An image attached to a ticket, by its Jira attachment URL.
    FetchTicketImage {
        url: String,
    },
    /// Assigns the issue to this account, or unassigns it with `None`.
    Assign {
        key: IssueKey,
        account_id: Option<String>,
    },
    /// Sets a merge request's assignees or reviewers (the whole list, by
    /// numeric id), to add me without dropping the others.
    SetMrPeople {
        id: MrId,
        project: String,
        iid: u64,
        role: MrRole,
        ids: Vec<u64>,
    },
    /// Moves a ticket into a sprint, then assigns it to this account when
    /// `account_id` is given.
    TakeIntoSprint {
        key: IssueKey,
        sprint: crate::domain::Sprint,
        account_id: Option<String>,
    },
    Transition {
        key: IssueKey,
        transition_id: String,
        /// Target status name, for the notice once Jira answers.
        to: String,
    },
    /// Tells the GitLab sync which Jira-linked merge requests to fetch.
    WatchMrs(Vec<MrId>),
    /// Reads the transcripts of these sessions for whether they are done.
    CheckClaude(Vec<ClaudeSession>),
    LoadSettings,
    /// Writes the settings changes (field index, new text) to the config
    /// file; the ones that apply right away also take effect here.
    SaveSettings(Vec<(usize, Option<String>)>),
    /// Signs in to Jira and GitLab with the config these changes make,
    /// without saving them.
    TestSettings(Vec<(usize, Option<String>)>),
    /// The Jira boards the account these changes make can see.
    FetchBoards(Vec<(usize, Option<String>)>),
    /// A reply to a review thread (`body`), or resolving it.
    WriteThread {
        target: Box<super::thread::ThreadTarget>,
        write: super::thread::Write,
        body: String,
    },
    /// Approves a merge request or requests changes on it.
    GiveVerdict {
        mr: MrId,
        project: String,
        iid: u64,
        /// `project!iid`, for the log and the notice.
        label: String,
        verdict: crate::domain::Verdict,
    },
    /// Puts `text` on the clipboard; `what` names it in the notice.
    Copy {
        text: String,
        what: String,
    },
    /// `title` linking to `url`, for apps that paste rich text; the bare
    /// `url` for the rest.
    CopyLink {
        title: String,
        url: String,
        what: String,
    },
    /// A prompt file, to edit on the settings screen.
    ReadPrompt(PromptKind),
    SavePrompt {
        kind: PromptKind,
        text: String,
    },
}

/// Where the palette's recents are kept in the store.
pub const RECENTS_KEY: &str = "ui.palette_recents";
pub const SLACK_DIRECTORY_KEY: &str = "slack.directory";
pub const SLACK_RECENTS_KEY: &str = "slack.recents";
pub const SLACK_SHARES_KEY: &str = "slack.shares";
pub const SLACK_FOLDS_KEY: &str = "slack.folded";
pub const OUTLOOK_WEEK_KEY: &str = "outlook.week";
pub const SUMMARY_KEY: &str = "summary.daily";
pub const SENTRY_KEY: &str = "sentry.issues";
pub const MAIL_KEY: &str = "mail.inbox";

pub struct Executor {
    pub store: Option<Store>,
    /// One per sync task; `r` wakes them all.
    pub refresh: Vec<Arc<Notify>>,
    pub config: Arc<Config>,
    pub config_path: PathBuf,
    pub sessions_dir: PathBuf,
    pub prompts_dir: PathBuf,
    /// The file `Cmd::IndexLocalSessions` keeps its index in.
    pub claude_index: PathBuf,
    pub tx: UnboundedSender<Msg>,
    pub launch_task: Option<JoinHandle<()>>,
    pub gitlab: Option<GitlabClient>,
    pub slack: Option<crate::slack::SlackClient>,
    pub outlook: Option<crate::outlook::OutlookClient>,
    pub sentry: Option<crate::sentry::SentryClient>,
    pub mail: Option<crate::mail::MailClient>,
    pub jira: JiraClient,
    pub referenced_mrs: Option<watch::Sender<Vec<MrId>>>,
    /// Running chat processes, by the key of their session.
    pub chats: HashMap<IssueKey, ChatProcess>,
    /// Config file of Kanso's tmux server.
    pub tmux_config: PathBuf,
    pub sounds: crate::sound::Sounds,
    /// The Claude session shown in the Claude view.
    pub embedded: Option<Embedded>,
    /// Columns and rows of the Claude view's terminal, kept by the app loop.
    pub term_size: (u16, u16),
    /// The palette's search that waits for typing to pause, or runs.
    pub palette_search: Option<JoinHandle<()>>,
    pub colleague_search: Option<JoinHandle<()>>,
    pub notified: Arc<std::sync::Mutex<crate::domain::notify::Recent>>,
}

/// How long typing in the palette pauses before Jira and GitLab are asked.
const PALETTE_PAUSE: std::time::Duration = std::time::Duration::from_millis(300);
/// Results the palette asks Jira and GitLab for, each.
const PALETTE_FOUND: usize = 10;

/// One request to Jira or GitLab, logged from start to end: what was asked
/// and how long it took at debug, failures as warnings. A screen that
/// stays empty can then be traced to the request behind it.
struct Request {
    what: String,
    started: Instant,
    /// Changes something in Jira or GitLab: its success is logged at info.
    write: bool,
}

impl Request {
    fn start(what: impl Into<String>) -> Self {
        let what = what.into();
        tracing::debug!(%what, "request started");
        Self {
            what,
            started: Instant::now(),
            write: false,
        }
    }

    fn write(what: impl Into<String>) -> Self {
        Self {
            write: true,
            ..Self::start(what)
        }
    }

    fn finish<T, E: std::fmt::Display>(self, result: Result<T, E>) -> Result<T, String> {
        let ms = self.started.elapsed().as_millis();
        match result {
            Ok(value) => {
                if self.write {
                    tracing::info!(what = %self.what, ms, "request done");
                } else {
                    tracing::debug!(what = %self.what, ms, "request done");
                }
                Ok(value)
            }
            Err(err) => {
                tracing::warn!(what = %self.what, ms, %err, "request failed");
                Err(err.to_string())
            }
        }
    }
}

impl Executor {
    /// A chat for the same key that still runs is replaced.
    fn start_chat(&mut self, spec: LaunchSpec) {
        let key = spec.key.clone();
        if let Some(old) = self.chats.remove(&key) {
            old.close();
        }
        let tx = self.tx.clone();
        let events_key = key.clone();
        let spawned = chat::spawn(&spec, move |event| {
            tx.send(Msg::Chat {
                key: events_key.clone(),
                event,
            })
            .is_ok()
        });
        match spawned {
            Ok(process) => {
                tracing::info!(%key, cwd = %spec.cwd.display(), "chat started");
                self.chats.insert(key, process);
            }
            Err(err) => {
                tracing::warn!(%key, program = %spec.program, %err, "could not start the chat");
                let _ = self.tx.send(Msg::Chat {
                    key,
                    event: ChatEvent::Exited {
                        error: Some(format!("could not run {}: {err}", spec.program)),
                    },
                });
            }
        }
    }
}

/// The desktop entry that opens `msteams:` links (Teams for Linux registers
/// one), or `None` when nothing does and a Teams link should go to the
/// browser. Only Linux is asked; elsewhere Teams' web page offers its app.
fn teams_handler() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let output = std::process::Command::new("xdg-mime")
        .args(["query", "default", "x-scheme-handler/msteams"])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let handler = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            (!handler.is_empty()).then_some(handler)
        }
        Ok(_) => None,
        Err(err) => {
            tracing::debug!(%err, "xdg-mime not run; joining in the browser");
            None
        }
    }
}

async fn launch_in_tmux(
    config: &std::path::Path,
    spec: &LaunchSpec,
    size: (u16, u16),
) -> LaunchEvent {
    match tmux::start(config, spec, &spec.session_id, size).await {
        Ok(()) => {
            tracing::info!(key = %spec.key, session = %spec.session_id, cwd = %spec.cwd.display(), "Claude started");
            LaunchEvent::Started {
                key: spec.key.clone(),
                session_id: spec.session_id.clone(),
            }
        }
        Err(err) => {
            tracing::warn!(key = %spec.key, %err, "could not start Claude in Kanso's tmux");
            LaunchEvent::Failed(err)
        }
    }
}

/// `claude --bg --resume <id>` in the folder the session ran in, which
/// answers `backgrounded · <short id>`: the id `claude attach` takes.
async fn resume_in_background(
    program: &str,
    id: &str,
    cwd: &std::path::Path,
) -> Result<String, String> {
    let out = tokio::process::Command::new(program)
        .args(["--bg", "--resume", id])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|err| format!("could not run {program}: {err}"))?;
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let short = stdout
        .lines()
        .chain(stderr.lines())
        .find_map(|line| line.trim().strip_prefix("backgrounded · "))
        .and_then(|rest| rest.split_whitespace().next());
    match short {
        Some(short) if out.status.success() => Ok(short.to_owned()),
        _ => Err(stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("claude did not say why")
            .to_owned()),
    }
}

/// Talks to the desktop's notification daemon, then waits until the
/// notification is clicked or closed. A click brings Kanso to what it is
/// about, and its window up when it is the Kanso in its own session (one
/// started with `--here` is already in a terminal of its own).
fn show_notification(notification: &Notification, tx: &UnboundedSender<Msg>) {
    let handle = match show(&notification.title, &notification.body, notification.urgent) {
        Ok(handle) => handle,
        Err(err) => {
            tracing::warn!(id = %notification.id, %err, "could not show a notification");
            return;
        }
    };
    tracing::info!(id = %notification.id, "notified");
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use notify_rust::{CloseReason, NotificationResponse};
        let shown_at = std::time::Instant::now();
        let id = notification.id.clone();
        let result = handle.wait_for_response(|response: &NotificationResponse| match response {
            NotificationResponse::Default => clicked(notification, tx),
            NotificationResponse::Action(action) if action == CLICKED => clicked(notification, tx),
            // A right click in Omarchy, or a dismiss key elsewhere. One closed
            // at once was put away by the shell itself (do not disturb, or a
            // repeat replacing it), not by the user.
            NotificationResponse::Closed(CloseReason::Dismissed)
                if shown_at.elapsed() >= PUT_AWAY_BY_HAND =>
            {
                tracing::info!(%id, "notification dismissed");
                let _ = tx.send(Msg::NotificationRead(id.clone()));
            }
            NotificationResponse::Closed(reason) => {
                tracing::debug!(%id, ?reason, "notification closed");
            }
            _ => {}
        });
        if let Err(err) = result {
            tracing::debug!(id = %notification.id, %err, "stopped waiting on a notification");
        }
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    let _ = (handle, tx);
}

#[cfg(all(unix, not(target_os = "macos")))]
fn clicked(notification: &Notification, tx: &UnboundedSender<Msg>) {
    tracing::info!(id = %notification.id, "notification clicked");
    if crate::singleton::inside() {
        crate::singleton::show();
    }
    let _ = tx.send(Msg::NotificationRead(notification.id.clone()));
    let _ = tx.send(Msg::OpenNotification(notification.opens.clone()));
}

#[cfg(all(unix, not(target_os = "macos")))]
const PUT_AWAY_BY_HAND: std::time::Duration = std::time::Duration::from_secs(1);

/// The action a click on the notification itself invokes.
const CLICKED: &str = "default";

fn show(title: &str, body: &str, urgent: bool) -> Result<notify_rust::NotificationHandle, String> {
    let mut shown = notify_rust::Notification::new();
    shown
        .appname("kanso")
        .summary(title)
        .body(body)
        .action(CLICKED, "Open in Kanso");
    #[cfg(all(unix, not(target_os = "macos")))]
    if urgent {
        shown.urgency(notify_rust::Urgency::Critical);
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    let _ = urgent;
    shown
        .show()
        .map_err(|err| format!("no notification shown: {err}"))
}

/// Each session's activity; one whose transcript is missing or unreadable
/// is left out, as if it was still working.
/// Asks Jira which fields the type needs first: ones the form does not
/// have make Jira refuse with less to go on. Then creates the ticket and
/// moves it into the sprint asked for.
async fn create_issue(
    jira: &JiraClient,
    create: &super::create::CreateRequest,
) -> Result<Created, CreateFailure> {
    let new = &create.new;
    match jira
        .create_fields(&new.project_key, &new.issue_type_id)
        .await
    {
        Ok(fields) => {
            let missing = jira::map::fields_to_fill(fields);
            if !missing.is_empty() {
                tracing::info!(project = %new.project_key, ?missing, "ticket left to Jira: fields Kanso cannot fill");
                return Err(CreateFailure::NeedsJira(missing));
            }
        }
        // Without the fields Jira's own answer to the create says what is wrong.
        Err(err) => {
            tracing::warn!(project = %new.project_key, %err, "creating without knowing the required fields")
        }
    }
    let request = Request::write(format!(
        "create a {} in {}",
        create.type_name, new.project_key
    ));
    let key = request
        .finish(jira.create_issue(new).await)
        .map_err(CreateFailure::Failed)?;
    let warning = match create.sprint {
        Some(sprint) => match jira.move_to_sprint(sprint, &key).await {
            Ok(()) => None,
            Err(err) => {
                tracing::warn!(%key, sprint, %err, "created, but not moved into the sprint");
                Some(format!("it is not in the sprint: {err}"))
            }
        },
        None => None,
    };
    Ok(Created { key, warning })
}

/// The context file a resumed session gets again: its own, or the one per
/// item that sessions shared before each had its own. Claude needs the
/// file to exist, so without either an empty one is written.
fn resume_context(sessions_dir: &std::path::Path, session: &ClaudeSession) -> PathBuf {
    let own = claude::context_path(sessions_dir, &session.key, &session.session_id);
    if own.is_file() {
        return own;
    }
    let shared = own.with_file_name("context.md");
    if shared.is_file() {
        return shared;
    }
    let written = own
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&own, ""));
    if let Err(err) = written {
        tracing::warn!(path = %own.display(), %err, "could not write an empty context for a resumed session");
    }
    own
}

/// What each session is doing, what it is called and the model it runs
/// on, by session id.
fn claude_activity(
    sessions: &[ClaudeSession],
) -> (
    HashMap<String, crate::claude::transcript::Activity>,
    HashMap<String, String>,
    HashMap<String, crate::claude::transcript::Model>,
) {
    use crate::claude::transcript;

    let Some(projects) = transcript::projects_dir() else {
        return Default::default();
    };
    // Claude Code's own status catches a turn that looks finished in the
    // transcript but is still busy (a background agent, a permission prompt).
    let statuses = crate::claude::processes::session_statuses();
    let mut activity = HashMap::new();
    let mut titles = HashMap::new();
    let mut models = HashMap::new();
    for session in sessions {
        let Some(path) = transcript::find(&projects, &session.cwd, &session.session_id) else {
            tracing::debug!(key = %session.key, session = %session.session_id, "no Claude transcript found");
            continue;
        };
        if let Some(title) = transcript::title(&path) {
            titles.insert(session.session_id.clone(), title);
        }
        match transcript::read_tail(&path) {
            Ok(tail) => {
                if let Some(now) = transcript::activity(&tail) {
                    let status = statuses.get(&session.session_id).map(String::as_str);
                    activity.insert(session.session_id.clone(), now.with_status(status));
                }
                if let Some(model) = transcript::model(&tail) {
                    models.insert(session.session_id.clone(), model);
                }
            }
            Err(err) => {
                tracing::debug!(path = %path.display(), %err, "could not read the Claude transcript")
            }
        }
    }
    (activity, titles, models)
}

/// The config the file would make with `changes`, which are not saved.
fn edited_config(
    path: &std::path::Path,
    changes: &[(usize, Option<String>)],
) -> Result<Config, String> {
    let mut doc = ConfigDoc::open(path).map_err(|e| e.to_string())?;
    settings::apply(&mut doc, changes)
}

async fn boards(config: &Config) -> Result<Vec<(u64, String)>, String> {
    let token = config
        .jira
        .token
        .resolve()
        .map_err(|e| format!("the Jira token: {e}"))?;
    let client =
        JiraClient::new(&config.jira.host, &config.jira.email, token).map_err(|e| e.to_string())?;
    let mut boards: Vec<(u64, String)> = client
        .boards()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|board| {
            let place = board
                .location
                .and_then(|l| l.project_key)
                .map(|project| format!("  ({project})"))
                .unwrap_or_default();
            (board.id, format!("{}{place}", board.name))
        })
        .collect();
    boards.sort_by_key(|(_, name)| name.to_lowercase());
    Ok(boards)
}

/// Without GitLab set up there is nobody to ask; answering keeps the
/// screen from waiting forever.
const NO_GITLAB: &str = "GitLab is not set up";

/// Comments a ticket's detail shows, the newest ones.
pub const COMMENTS_SHOWN: usize = 20;

impl Executor {
    pub fn run(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Refresh => self.refresh.iter().for_each(|r| r.notify_one()),
            Cmd::SaveBoard { snapshot, at } => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_board(*snapshot, at).await {
                        tracing::warn!(%err, "could not write board cache");
                    }
                });
            }
            Cmd::SaveSession(session) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_session(*session).await {
                        tracing::warn!(%err, "could not save Claude session");
                    }
                });
            }
            Cmd::Launch {
                task,
                repo,
                intent,
                previous,
            } => self.launch(*task, &repo, intent, previous.map(|p| *p)),
            Cmd::LoadPrompt(task) => {
                let (dir, tx) = (self.prompts_dir.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let template = claude::prompt::load(&dir, task.kind);
                    let text = claude::prompt::render(&template, &task.vars);
                    let _ = tx.send(Msg::PromptLoaded { task, text });
                });
            }
            Cmd::Notify(changes) => {
                let settings = &self.config.notifications;
                let wanted: Vec<Notification> = changes
                    .into_iter()
                    .filter(|n| settings.wants(n.kind))
                    .collect();
                if wanted.is_empty() {
                    return;
                }
                let (store, recent) = (self.store.clone(), self.notified.clone());
                let tx = self.tx.clone();
                let (sounds, settings) = (self.sounds.clone(), settings.clone());
                tokio::spawn(async move {
                    let ids: Vec<String> = wanted.iter().map(|n| n.id.clone()).collect();
                    // Without the cache there is no memory of what was shown;
                    // showing twice beats never showing.
                    let fresh = match &store {
                        Some(store) => store.mark_notified(ids).await.unwrap_or_else(|err| {
                            tracing::warn!(%err, "could not record notifications");
                            wanted.iter().map(|n| n.id.clone()).collect()
                        }),
                        None => ids,
                    };
                    let now = jiff::Timestamp::now().as_second();
                    let shown: Vec<Notification> = {
                        let mut recent = recent.lock().unwrap_or_else(|e| e.into_inner());
                        wanted
                            .into_iter()
                            .filter(|n| fresh.contains(&n.id))
                            .filter(|n| {
                                let news = recent.admit(n, now);
                                if !news {
                                    tracing::debug!(id = %n.id, "already told about it");
                                }
                                news
                            })
                            .collect()
                    };
                    // Several at once ring once, with the sound of the first
                    // that plays one.
                    let ringing = shown
                        .iter()
                        .map(|n| (n.kind, settings.sound(n.kind)))
                        .find(|(_, (sound, _))| *sound != crate::sound::OFF);
                    if let Some((kind, (sound, volume))) = ringing {
                        let sound = sound.to_owned();
                        tokio::task::spawn_blocking(move || {
                            if let Err(err) = sounds.play(&sound, volume) {
                                tracing::warn!(?kind, %sound, %err, "could not play the notification sound");
                            }
                        });
                    }
                    if shown.is_empty() {
                        return;
                    }
                    let window = tokio::task::spawn_blocking(crate::singleton::window)
                        .await
                        .unwrap_or(Window::Shown);
                    let at = jiff::Timestamp::now();
                    let sent: Vec<Sent> = shown.iter().map(|n| Sent::new(n, at)).collect();
                    if let Some(store) = &store
                        && let Err(err) = store.log_sent(sent.clone()).await
                    {
                        tracing::warn!(%err, "could not keep the notifications shown");
                    }
                    let _ = tx.send(Msg::Sent { sent, window });
                    if window == Window::Active {
                        for notification in &shown {
                            tracing::info!(id = %notification.id, "not shown on the desktop: Kanso is the active window");
                        }
                        return;
                    }
                    // A thread of its own, not `spawn_blocking`: it waits until the
                    // notification is closed, and quitting would wait for it too.
                    for notification in shown {
                        let tx = tx.clone();
                        let spawned = std::thread::Builder::new()
                            .name("notification".into())
                            .spawn(move || show_notification(&notification, &tx));
                        if let Err(err) = spawned {
                            tracing::warn!(%err, "no thread to show a notification on");
                        }
                    }
                });
            }
            Cmd::StartChat(spec) => self.start_chat(*spec),
            Cmd::ChatSend { key, text } => {
                let Some(process) = self.chats.get(&key) else {
                    tracing::debug!(%key, "no chat process to send to");
                    let _ = self.tx.send(Msg::Chat {
                        key,
                        event: ChatEvent::Exited {
                            error: Some("the chat is not running".into()),
                        },
                    });
                    return;
                };
                let (sender, tx) = (process.sender(), self.tx.clone());
                tokio::spawn(async move {
                    if let Err(err) = sender.send(&text).await {
                        tracing::warn!(%key, %err, "could not write to the chat");
                        let _ = tx.send(Msg::Chat {
                            key,
                            event: ChatEvent::Exited {
                                error: Some(format!("could not send the message: {err}")),
                            },
                        });
                    }
                });
            }
            Cmd::ChatClose(key) => {
                if let Some(process) = self.chats.remove(&key) {
                    process.close();
                    tracing::info!(%key, "chat closed");
                }
            }
            Cmd::CancelLaunch => {
                // kill_on_drop on every child means aborting also stops git.
                if let Some(task) = self.launch_task.take() {
                    task.abort();
                }
            }
            Cmd::StartClaude(spec) => self.start_claude(*spec),
            Cmd::StartClaudeStaying { label, spec } => {
                let (tx, config, size) =
                    (self.tx.clone(), self.tmux_config.clone(), self.term_size);
                tokio::spawn(async move {
                    let event = launch_in_tmux(&config, &spec, size).await;
                    let _ = tx.send(Msg::LaunchStaying { label, event });
                });
            }
            Cmd::ResumeClaude(session) => {
                if !session.cwd.is_dir() {
                    let _ = self.tx.send(Msg::Launch(LaunchEvent::Failed(format!(
                        "{} is gone, so the session cannot continue there",
                        session.cwd.display()
                    ))));
                    return;
                }
                let context = resume_context(&self.sessions_dir, &session);
                let mode = claude::launch::SessionMode::Resume(session.session_id.clone());
                let ticket = (!session.key.0.contains('!') && !session.key.is_chat())
                    .then_some(&session.key);
                let spec = claude::launch::spec(
                    &self.config.claude,
                    claude::launch::SpecInput {
                        key: &session.key,
                        name: &session.label,
                        ticket,
                        mode: &mode,
                        context_file: &context,
                        cwd: &session.cwd,
                        prompt: "",
                        model: None,
                        effort: None,
                    },
                );
                self.start_claude(spec);
            }
            Cmd::Attach(session_id) => {
                // The client shown before ends first; its session keeps running.
                self.embedded = None;
                let event = match Embedded::attach(
                    &self.tmux_config,
                    &session_id,
                    self.term_size,
                    self.tx.clone(),
                ) {
                    Ok(embedded) => {
                        let screen = embedded.screen();
                        self.embedded = Some(embedded);
                        TermEvent::Attached { session_id, screen }
                    }
                    Err(error) => {
                        tracing::warn!(session = %session_id, %error, "could not show the Claude session");
                        TermEvent::Failed { session_id, error }
                    }
                };
                let _ = self.tx.send(Msg::Terminal(event));
            }
            Cmd::Detach => self.embedded = None,
            Cmd::IndexLocalSessions => {
                let (tx, cache) = (self.tx.clone(), self.claude_index.clone());
                tokio::spawn(async move {
                    match tokio::task::spawn_blocking(move || crate::claude::index::load(&cache))
                        .await
                    {
                        Ok(sessions) => {
                            let _ = tx.send(Msg::LocalSessions(Arc::new(sessions)));
                        }
                        Err(err) => {
                            tracing::warn!(%err, "reading the Claude sessions on this PC failed");
                            let _ = tx.send(Msg::LocalSessions(Arc::default()));
                        }
                    }
                });
            }
            Cmd::ResumeBackground {
                name,
                session_id,
                cwd,
            } => {
                let (tx, config, size) =
                    (self.tx.clone(), self.tmux_config.clone(), self.term_size);
                let program = self.config.claude.binary.clone();
                tokio::spawn(async move {
                    let event = match resume_in_background(&program, &session_id, &cwd).await {
                        Ok(short) => {
                            tracing::info!(session = %session_id, %short, "continued a session from this PC in the background");
                            let spec = claude::launch::LaunchSpec {
                                key: crate::domain::IssueKey(name.clone()),
                                session_id: name,
                                program,
                                args: vec!["attach".to_owned(), short],
                                cwd,
                                env: vec![],
                            };
                            launch_in_tmux(&config, &spec, size).await
                        }
                        Err(err) => {
                            tracing::warn!(session = %session_id, %err, "could not continue the session in the background");
                            LaunchEvent::Failed(format!("Could not continue the session: {err}"))
                        }
                    };
                    let _ = tx.send(Msg::Launch(event));
                });
            }
            Cmd::AttachBackground { name, id, cwd } => {
                let spec = claude::launch::LaunchSpec {
                    key: crate::domain::IssueKey(name.clone()),
                    session_id: name,
                    program: self.config.claude.binary.clone(),
                    args: vec!["attach".to_owned(), id],
                    cwd,
                    env: vec![],
                };
                self.start_claude(spec);
            }
            Cmd::StopClaude(session_id) => {
                if self
                    .embedded
                    .as_ref()
                    .is_some_and(|e| e.session_id == session_id)
                {
                    self.embedded = None;
                }
                let (tx, config) = (self.tx.clone(), self.tmux_config.clone());
                tokio::spawn(async move {
                    match tmux::stop(&config, &session_id).await {
                        Ok(()) => tracing::info!(session = %session_id, "Claude stopped"),
                        Err(err) => {
                            tracing::warn!(session = %session_id, %err, "could not stop Claude");
                            let _ = tx.send(Msg::Error(format!("Could not stop Claude: {err}")));
                        }
                    }
                });
            }
            Cmd::FocusTmux(target) => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    if let Err(err) = tmux::focus(&target).await {
                        tracing::warn!(%target, %err, "could not switch tmux to the Claude session");
                        let _ = tx.send(Msg::Error(err));
                    }
                });
            }
            Cmd::TermInput(bytes) => {
                if let Some(embedded) = &mut self.embedded {
                    embedded.write(&bytes);
                }
            }
            Cmd::OpenTermLink { column, row } => {
                let Some(embedded) = &self.embedded else {
                    return;
                };
                let session = embedded.session_id.clone();
                let (tx, config) = (self.tx.clone(), self.tmux_config.clone());
                tokio::spawn(async move {
                    let line = match tmux::capture_row(&config, &session, row).await {
                        Ok(line) => line,
                        Err(err) => {
                            let _ = tx.send(Msg::Error(err));
                            return;
                        }
                    };
                    let Some(url) = crate::ui::links::at(&line, column) else {
                        tracing::debug!(%session, column, row, "no link where Claude was Ctrl-clicked");
                        return;
                    };
                    if let Err(err) = open::that_detached(&url) {
                        let _ = tx.send(Msg::Error(format!("could not open the browser: {err}")));
                    }
                });
            }
            Cmd::OpenUrl(url) => {
                if let Err(err) = open::that_detached(&url) {
                    tracing::warn!(%err, url, "could not open browser");
                }
            }
            Cmd::SaveGitlab { snapshot, at } => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_gitlab(*snapshot, at).await {
                        tracing::warn!(%err, "could not write GitLab cache");
                    }
                });
            }
            Cmd::FetchMrDetail(mr) => {
                let (gitlab, tx) = (self.gitlab.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!("details of {}", mr.id));
                    let result = match gitlab {
                        Some(client) => gitlab::fetch_detail(&client, &mr)
                            .await
                            .map_err(|e| e.to_string()),
                        None => Err(NO_GITLAB.to_owned()),
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::MrDetail {
                        id: mr.id.clone(),
                        updated_at: mr.updated_at,
                        result,
                    });
                });
            }
            Cmd::FetchJobLog { project, job_id } => {
                let (gitlab, tx) = (self.gitlab.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!("log of job {job_id} in {project}"));
                    let result = match gitlab {
                        Some(client) => gitlab::fetch_job_log(&client, &project, job_id)
                            .await
                            .map_err(|e| e.to_string()),
                        None => Err(NO_GITLAB.to_owned()),
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::JobLog { job_id, result });
                });
            }
            Cmd::FetchMerged(limit) => {
                let (gitlab, tx) = (self.gitlab.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!("my last {limit} merged merge requests"));
                    let result = match gitlab {
                        Some(client) => gitlab::fetch_merged(&client, limit)
                            .await
                            .map_err(|e| e.to_string()),
                        None => Err(NO_GITLAB.to_owned()),
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::Merged { limit, result });
                });
            }
            Cmd::SetMrPeople {
                id,
                project,
                iid,
                role,
                ids,
            } => {
                let (gitlab, tx) = (self.gitlab.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let verb = match role {
                        MrRole::Assignee => "assign",
                        MrRole::Reviewer => "add a reviewer to",
                    };
                    let request = Request::write(format!("{verb} {project}!{iid}"));
                    let result = match &gitlab {
                        Some(client) => gitlab::set_people(client, (&project, iid), role, &ids)
                            .await
                            .map_err(|e| e.to_string()),
                        None => Err(NO_GITLAB.to_owned()),
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::MrPeopleSet { id, role, result });
                });
            }
            Cmd::Assign { key, account_id } => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::write(match &account_id {
                        Some(_) => format!("assign {key} to me"),
                        None => format!("unassign {key}"),
                    });
                    let result = request.finish(jira.assign(&key.0, account_id.as_deref()).await);
                    let _ = tx.send(Msg::Assigned { key, result });
                });
            }
            Cmd::FetchImage { project, src } => {
                let (gitlab, tx) = (self.gitlab.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!("image {src} of {project}"));
                    let result = match gitlab {
                        Some(client) => gitlab::fetch_image(&client, &project, &src)
                            .await
                            .map(|image| crate::app::state::ImageData(Arc::new(image))),
                        None => Err(NO_GITLAB.to_owned()),
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::Image { src, result });
                });
            }
            Cmd::FetchTicketImage { url } => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!("ticket image {url}"));
                    let result = jira::fetch_image(&jira, &url)
                        .await
                        .map(|image| crate::app::state::ImageData(Arc::new(image)));
                    let result = request.finish(result);
                    let _ = tx.send(Msg::TicketImage { url, result });
                });
            }
            Cmd::FetchIssue(key) => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!("ticket {key}"));
                    // Keys come from IssueKey parsing: letters, digits and a dash.
                    let jql = format!("key = {}", key.0);
                    let result = match jira.search(&jql).await {
                        Ok(found) => found
                            .into_iter()
                            .next()
                            .map(|raw| crate::jira::map::issue(raw, 0, jira.host()))
                            .ok_or_else(|| format!("{key} was not found in Jira")),
                        Err(error) => Err(error.to_string()),
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::Issue {
                        key,
                        result: result.map(Box::new),
                    });
                });
            }
            Cmd::AddComment { key, body } => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::write(format!("comment on {key}"));
                    let adf = crate::jira::adf::from_markdown(&body);
                    let result = request.finish(jira.add_comment(&key.0, adf).await);
                    let _ = tx.send(Msg::CommentAdded { key, body, result });
                });
            }
            Cmd::FetchComments {
                key,
                updated,
                images,
            } => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let images = crate::jira::adf::Attachments::new(images);
                    let request = Request::start(format!("comments of {key}"));
                    let result = request
                        .finish(jira.comments(&key.0, COMMENTS_SHOWN).await)
                        .map(|page| crate::jira::map::comments(page, &images));
                    let _ = tx.send(Msg::Comments {
                        key,
                        updated,
                        result,
                    });
                });
            }
            Cmd::FetchTransitions { key, status } => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!("transitions of {key}"));
                    let result = request
                        .finish(jira.transitions(&key.0).await)
                        .map(|list| list.into_iter().map(crate::jira::map::transition).collect());
                    let _ = tx.send(Msg::Transitions {
                        key,
                        status,
                        result,
                    });
                });
            }
            Cmd::TakeIntoSprint {
                key,
                sprint,
                account_id,
            } => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::write(format!("move {key} into {}", sprint.name));
                    let moved = request.finish(jira.move_to_sprint(sprint.id, &key.0).await);
                    let assigned = match (&moved, account_id) {
                        (Ok(()), Some(account_id)) => {
                            let request = Request::write(format!("assign {key} to me"));
                            Some(request.finish(jira.assign(&key.0, Some(&account_id)).await))
                        }
                        _ => None,
                    };
                    let _ = tx.send(Msg::TakenIntoSprint {
                        key,
                        sprint: sprint.name,
                        moved,
                        assigned,
                    });
                });
            }
            Cmd::Transition {
                key,
                transition_id,
                to,
            } => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::write(format!("move {key} to {to}"));
                    let result = request.finish(jira.transition(&key.0, &transition_id).await);
                    let _ = tx.send(Msg::Transitioned { key, to, result });
                });
            }
            Cmd::WatchMrs(ids) => {
                if let Some(sender) = &self.referenced_mrs {
                    sender.send_if_modified(|current| {
                        let changed = *current != ids;
                        *current = ids;
                        changed
                    });
                }
            }
            Cmd::PaletteSearch { query, projects } => {
                if let Some(task) = self.palette_search.take() {
                    task.abort();
                }
                let (jira, gitlab, tx) = (self.jira.clone(), self.gitlab.clone(), self.tx.clone());
                self.palette_search = Some(tokio::spawn(async move {
                    tokio::time::sleep(PALETTE_PAUSE).await;
                    let request = Request::start(format!("palette search for {query:?}"));
                    let tickets = async {
                        jira::search_anywhere(&jira, &query, PALETTE_FOUND)
                            .await
                            .map_err(|e| e.to_string())
                    };
                    let mrs = async {
                        match &gitlab {
                            Some(client) => gitlab::search_merge_requests(
                                client,
                                &query,
                                PALETTE_FOUND,
                                &projects,
                            )
                            .await
                            .map_err(|e| e.to_string()),
                            None => Ok(vec![]),
                        }
                    };
                    let (tickets, mrs) = tokio::join!(tickets, mrs);
                    let _ =
                        request.finish(tickets.as_ref().map(|_| ()).and(mrs.as_ref().map(|_| ())));
                    let _ = tx.send(Msg::PaletteFound {
                        query,
                        tickets,
                        mrs,
                    });
                }));
            }
            Cmd::FetchIssueTypes(project) => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!("issue types of {project}"));
                    let result = request
                        .finish(jira.issue_types(&project).await)
                        .map(|types| types.into_iter().map(jira::map::issue_type).collect());
                    let _ = tx.send(Msg::IssueTypes { project, result });
                });
            }
            Cmd::CreateIssue(create) => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let result = create_issue(&jira, &create).await;
                    let _ = tx.send(Msg::IssueCreated(result));
                });
            }
            Cmd::SlackDirectory => {
                let tx = self.tx.clone();
                let (Some(client), store) = (self.slack.clone(), self.store.clone()) else {
                    tracing::debug!("Slack directory asked for without a Slack client");
                    let _ = tx.send(Msg::Slack(SlackEvent::Directory(Err(
                        "Slack is not set up".into(),
                    ))));
                    return;
                };
                tokio::spawn(async move {
                    let request = Request::start("Slack people and channels");
                    let result = request.finish(crate::slack::directory(&client).await);
                    if let (Ok(directory), Some(store)) = (&result, store) {
                        tracing::info!(
                            users = directory.users.len(),
                            conversations = directory.conversations.len(),
                            "Slack directory loaded"
                        );
                        if let Err(err) = store
                            .save_value(SLACK_DIRECTORY_KEY, directory.clone())
                            .await
                        {
                            tracing::warn!(%err, "could not cache the Slack directory");
                        }
                    }
                    let _ = tx.send(Msg::Slack(SlackEvent::Directory(result)));
                });
            }
            Cmd::SlackSend { item, to, text } => {
                let tx = self.tx.clone();
                let Some(client) = self.slack.clone() else {
                    tracing::debug!(%item, "Slack send without a Slack client");
                    let _ = tx.send(Msg::Slack(SlackEvent::Sent {
                        item,
                        to,
                        result: Err("Slack is not set up".into()),
                    }));
                    return;
                };
                tokio::spawn(async move {
                    let request = Request::write(format!("send {item} to {} on Slack", to.label));
                    let result =
                        request.finish(crate::slack::send(&client, &to.target, &text).await);
                    let _ = tx.send(Msg::Slack(SlackEvent::Sent { item, to, result }));
                });
            }
            Cmd::SlackCounts { known } => {
                let Some(client) = self.slack.clone() else {
                    tracing::debug!("Slack counts asked for without a Slack client");
                    let _ = self.tx.send(Msg::Slack(SlackEvent::Counts(Err(
                        "Slack is not set up".into(),
                    ))));
                    return;
                };
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    // Polled every half minute, so only failures are logged.
                    let result = match crate::slack::counts(&client).await {
                        Ok(counts) => {
                            // A handful per poll, so a workspace full of
                            // unknown channels does not hit the rate limit.
                            const LOOKUPS: usize = 10;
                            let mut found = Vec::new();
                            let unknown = counts
                                .iter()
                                .map(|(id, _)| id)
                                .filter(|id| !known.contains(id))
                                .take(LOOKUPS);
                            for id in unknown {
                                match crate::slack::info(&client, id).await {
                                    Ok(conversation) => found.push(conversation),
                                    Err(err) => {
                                        tracing::debug!(%id, %err, "Slack conversation not looked up")
                                    }
                                }
                            }
                            Ok((counts, found))
                        }
                        Err(err) => Err(err.to_string()),
                    };
                    let _ = tx.send(Msg::Slack(SlackEvent::Counts(result)));
                });
            }
            Cmd::SlackHistory(channel) => {
                let Some(client) = self.slack.clone() else {
                    tracing::debug!(%channel, "Slack history asked for without a Slack client");
                    let _ = self.tx.send(Msg::Slack(SlackEvent::History {
                        channel,
                        result: Err("Slack is not set up".into()),
                    }));
                    return;
                };
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let result = crate::slack::history(&client, &channel)
                        .await
                        .map_err(|err| err.to_string());
                    if let Err(error) = &result {
                        tracing::debug!(%channel, %error, "Slack history not read");
                    }
                    let _ = tx.send(Msg::Slack(SlackEvent::History { channel, result }));
                });
            }
            Cmd::SlackReplies { channel, thread } => {
                let Some(client) = self.slack.clone() else {
                    tracing::debug!(%channel, "Slack thread asked for without a Slack client");
                    let _ = self.tx.send(Msg::Slack(SlackEvent::Replies {
                        channel,
                        thread,
                        result: Err("Slack is not set up".into()),
                    }));
                    return;
                };
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let result = crate::slack::replies(&client, &channel, &thread)
                        .await
                        .map_err(|err| err.to_string());
                    if let Err(error) = &result {
                        tracing::debug!(%channel, %thread, %error, "Slack thread not read");
                    }
                    let _ = tx.send(Msg::Slack(SlackEvent::Replies {
                        channel,
                        thread,
                        result,
                    }));
                });
            }
            Cmd::SlackPost {
                channel,
                thread,
                text,
                edit,
            } => {
                let Some(client) = self.slack.clone() else {
                    tracing::debug!(%channel, "Slack post without a Slack client");
                    let _ = self.tx.send(Msg::Slack(SlackEvent::Posted {
                        channel,
                        thread,
                        edit,
                        result: Err("Slack is not set up".into()),
                    }));
                    return;
                };
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let what = match (&edit, &thread) {
                        (Some(ts), _) => format!("edit Slack message {channel} {ts}"),
                        (None, Some(thread)) => {
                            format!("reply in Slack thread {channel} {thread}")
                        }
                        (None, None) => format!("post to Slack conversation {channel}"),
                    };
                    let request = Request::write(what);
                    let result = match &edit {
                        Some(ts) => crate::slack::update(&client, &channel, ts, &text).await,
                        None => {
                            crate::slack::post(&client, &channel, thread.as_deref(), &text).await
                        }
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::Slack(SlackEvent::Posted {
                        channel,
                        thread,
                        edit,
                        result,
                    }));
                });
            }
            Cmd::SlackDelete {
                channel,
                thread,
                ts,
            } => {
                let Some(client) = self.slack.clone() else {
                    tracing::debug!(%channel, "Slack delete without a Slack client");
                    let _ = self.tx.send(Msg::Slack(SlackEvent::Deleted {
                        channel,
                        thread,
                        ts,
                        result: Err("Slack is not set up".into()),
                    }));
                    return;
                };
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let request = Request::write(format!("delete Slack message {channel} {ts}"));
                    let result = request.finish(crate::slack::delete(&client, &channel, &ts).await);
                    let _ = tx.send(Msg::Slack(SlackEvent::Deleted {
                        channel,
                        thread,
                        ts,
                        result,
                    }));
                });
            }
            Cmd::SlackMark { channel, ts } => {
                let Some(client) = self.slack.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = crate::slack::mark(&client, &channel, &ts).await {
                        tracing::debug!(%channel, %err, "Slack conversation not marked read");
                    }
                });
            }
            Cmd::SlackMarkUnread {
                channel,
                thread,
                ts,
            } => {
                let Some(client) = self.slack.clone() else {
                    tracing::debug!(%channel, "Slack mark unread without a Slack client");
                    return;
                };
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let (what, result) = match &thread {
                        Some(thread) => (
                            format!("mark Slack thread {channel} {thread} unread"),
                            crate::slack::mark_thread_unread(&client, &channel, thread, &ts).await,
                        ),
                        None => (
                            format!("mark Slack conversation {channel} unread"),
                            crate::slack::mark(&client, &channel, &ts).await,
                        ),
                    };
                    if let Err(err) = Request::write(what).finish(result) {
                        let _ = tx.send(Msg::Error(format!("Not marked unread on Slack: {err}")));
                    }
                });
            }
            Cmd::FetchSlackImage(url) => {
                let Some(client) = self.slack.clone() else {
                    tracing::debug!(%url, "Slack image asked for without a Slack client");
                    let _ = self.tx.send(Msg::Slack(SlackEvent::Image {
                        url,
                        result: Err("Slack is not set up".into()),
                    }));
                    return;
                };
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let request = Request::start(format!("Slack image {url}"));
                    let result = request.finish(
                        crate::slack::image(&client, &url)
                            .await
                            .map(|image| crate::app::state::ImageData(Arc::new(image))),
                    );
                    let _ = tx.send(Msg::Slack(SlackEvent::Image { url, result }));
                });
            }
            Cmd::SaveSlackGroups(groups) => {
                let mut config = (*self.config).clone();
                config.slack.groups = groups.clone();
                self.config = Arc::new(config);

                let path = self.config_path.clone();
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result =
                        ConfigDoc::open(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|mut doc| {
                                doc.set_slack_groups(&groups);
                                doc.save().map_err(|e| e.to_string())
                            });
                    match result {
                        Ok(()) => {
                            tracing::info!(
                                groups = groups.len(),
                                "Slack groups saved to the config"
                            )
                        }
                        Err(err) => {
                            tracing::warn!(%err, "could not save the Slack groups to the config");
                            let _ = tx.send(Msg::Error(format!(
                                "could not save the Slack groups to {}: {err}",
                                path.display()
                            )));
                        }
                    }
                });
            }
            Cmd::SaveSlackFolds(folded) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_value(SLACK_FOLDS_KEY, folded).await {
                        tracing::warn!(%err, "could not save which Slack sections are folded");
                    }
                });
            }
            Cmd::MailList => {
                let tx = self.tx.clone();
                let Some(client) = self.mail.clone() else {
                    tracing::debug!("mail list without a client");
                    let _ = tx.send(Msg::Mail(MailEvent::Listed(Err(
                        "Mail is not signed in".into()
                    ))));
                    return;
                };
                let limit = self.config.mail.limit;
                tokio::spawn(async move {
                    let request = Request::start("mail inbox".to_owned());
                    let result = request.finish(
                        client
                            .list("INBOX", &crate::mail::Query::default(), limit)
                            .await,
                    );
                    let result = result.map(|messages| crate::domain::mail::MailList {
                        messages,
                        at: jiff::Timestamp::now(),
                    });
                    let _ = tx.send(Msg::Mail(MailEvent::Listed(result)));
                });
            }
            Cmd::MailThread { conversation, uid } => {
                let tx = self.tx.clone();
                let Some(client) = self.mail.clone() else {
                    let _ = tx.send(Msg::Mail(MailEvent::Thread {
                        conversation,
                        result: Err("Mail is not signed in".into()),
                    }));
                    return;
                };
                tokio::spawn(async move {
                    let request = Request::start(format!("mail thread of {uid}"));
                    let result = request.finish(client.thread("INBOX", uid).await);
                    let inline: Vec<(String, std::sync::Arc<Vec<u8>>)> = match &result {
                        Ok(thread) => thread
                            .iter()
                            .flat_map(|(_, body)| body.inline.iter().cloned())
                            .collect(),
                        Err(_) => vec![],
                    };
                    let _ = tx.send(Msg::Mail(MailEvent::Thread {
                        conversation,
                        result,
                    }));
                    for (id, bytes) in inline {
                        let result = tokio::task::spawn_blocking(move || decode_image(&bytes))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                        let _ = tx.send(Msg::Mail(MailEvent::Image {
                            src: format!("cid:{id}"),
                            result,
                        }));
                    }
                });
            }
            Cmd::MailChange {
                conversation,
                change,
                before,
            } => {
                use crate::domain::mail::MailChange;
                let tx = self.tx.clone();
                let Some(client) = self.mail.clone() else {
                    let _ = tx.send(Msg::Mail(MailEvent::Changed {
                        conversation,
                        change,
                        before,
                        result: Err("Mail is not signed in".into()),
                    }));
                    return;
                };
                tokio::spawn(async move {
                    let uids: Vec<u32> = before.iter().map(|m| m.uid).collect();
                    let request = Request::write(format!(
                        "{} {} mail messages",
                        change.doing().to_lowercase(),
                        uids.len()
                    ));
                    let result = match change {
                        MailChange::Archive => client.archive("INBOX", &uids).await,
                        other => {
                            let flag = match other {
                                MailChange::Read => crate::mail::FlagChange::Read,
                                MailChange::Unread => crate::mail::FlagChange::Unread,
                                MailChange::Flag => crate::mail::FlagChange::Flag,
                                _ => crate::mail::FlagChange::Unflag,
                            };
                            client
                                .set_flags("INBOX", &uids, flag)
                                .await
                                .map(|()| String::new())
                        }
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::Mail(MailEvent::Changed {
                        conversation,
                        change,
                        before,
                        result,
                    }));
                });
            }
            Cmd::FetchMailImage(url) => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let request = Request::start(format!("mail picture {url}"));
                    let result = request.finish(fetch_image(&url).await);
                    let _ = tx.send(Msg::Mail(MailEvent::Image { src: url, result }));
                });
            }
            Cmd::SaveMail(list) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_value(MAIL_KEY, *list).await {
                        tracing::warn!(%err, "could not cache the mail inbox");
                    }
                });
            }
            Cmd::SentryList => {
                let tx = self.tx.clone();
                let Some(client) = self.sentry.clone() else {
                    tracing::debug!("Sentry list without a client");
                    let _ = tx.send(Msg::Sentry(SentryEvent::Listed(Err(
                        "Sentry is turned off".into(),
                    ))));
                    return;
                };
                tokio::spawn(async move {
                    let request = Request::start("Sentry issues".to_owned());
                    let result = request.finish(client.issues().await);
                    let result = result.map(|issues| crate::domain::sentry::SentryList {
                        issues,
                        at: jiff::Timestamp::now(),
                    });
                    let _ = tx.send(Msg::Sentry(SentryEvent::Listed(result)));
                });
            }
            Cmd::SentryDetail(short_id) => {
                let tx = self.tx.clone();
                let Some(client) = self.sentry.clone() else {
                    let _ = tx.send(Msg::Sentry(SentryEvent::Detail {
                        short_id,
                        result: Err("Sentry is turned off".into()),
                    }));
                    return;
                };
                tokio::spawn(async move {
                    let request = Request::start(format!("Sentry issue {short_id}"));
                    let result = request.finish(client.detail(&short_id).await).map(Box::new);
                    let _ = tx.send(Msg::Sentry(SentryEvent::Detail { short_id, result }));
                });
            }
            Cmd::SentryStatus {
                short_id,
                change,
                before,
            } => {
                let tx = self.tx.clone();
                let Some(client) = self.sentry.clone() else {
                    let _ = tx.send(Msg::Sentry(SentryEvent::StatusSet {
                        short_id,
                        change,
                        before,
                        result: Err("Sentry is turned off".into()),
                    }));
                    return;
                };
                tokio::spawn(async move {
                    let request = Request::write(format!(
                        "{} Sentry issue {short_id}",
                        change.label().to_lowercase()
                    ));
                    let result = request.finish(client.set_status(&short_id, change).await);
                    let _ = tx.send(Msg::Sentry(SentryEvent::StatusSet {
                        short_id,
                        change,
                        before,
                        result,
                    }));
                });
            }
            Cmd::SaveSentry(list) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_value(SENTRY_KEY, *list).await {
                        tracing::warn!(%err, "could not cache the Sentry issues");
                    }
                });
            }
            Cmd::OutlookFetch { week_start } => {
                let tx = self.tx.clone();
                let Some(client) = self.outlook.clone() else {
                    tracing::debug!("Outlook fetch without a feed");
                    let _ = tx.send(Msg::Outlook(OutlookEvent::Failed {
                        week_start,
                        error: "The calendar is not set up".into(),
                    }));
                    return;
                };
                tokio::spawn(async move {
                    let tz = jiff::tz::TimeZone::system();
                    let window = crate::outlook::Window::week_of(week_start);
                    let request =
                        Request::start(format!("Outlook events for the week of {week_start}"));
                    let result = request.finish(client.fetch_events(window, &tz).await);
                    let msg = match result {
                        Ok(events) => OutlookEvent::Finished {
                            week_start,
                            events,
                            at: jiff::Timestamp::now(),
                        },
                        Err(err) => OutlookEvent::Failed {
                            week_start,
                            error: err.to_string(),
                        },
                    };
                    let _ = tx.send(Msg::Outlook(msg));
                });
            }
            Cmd::FindColleagues(query) => {
                if let Some(task) = self.colleague_search.take() {
                    task.abort();
                }
                let (client, tx) = (self.outlook.clone(), self.tx.clone());
                self.colleague_search = Some(tokio::spawn(async move {
                    tokio::time::sleep(PALETTE_PAUSE).await;
                    let request = Request::start(format!("colleagues named {query:?}"));
                    let result = request.finish(match &client {
                        Some(client) => client.colleagues(&query).await.map_err(|e| e.to_string()),
                        None => Err("The calendar is not set up".to_owned()),
                    });
                    let _ = tx.send(Msg::Outlook(OutlookEvent::Colleagues { query, result }));
                }));
            }
            Cmd::FetchColleagueWeek { email, week_start } => {
                let (client, tx) = (self.outlook.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let tz = jiff::tz::TimeZone::system();
                    let window = crate::outlook::Window::week_of(week_start);
                    let request = Request::start(format!("a colleague's week of {week_start}"));
                    let result = request.finish(match &client {
                        Some(client) => client
                            .colleague_events(&email, window, &tz)
                            .await
                            .map_err(|e| e.to_string()),
                        None => Err("The calendar is not set up".to_owned()),
                    });
                    let _ = tx.send(Msg::Outlook(OutlookEvent::ColleagueWeek {
                        email,
                        week_start,
                        at: jiff::Timestamp::now(),
                        result,
                    }));
                });
            }
            Cmd::JoinMeeting(url) => {
                tokio::task::spawn_blocking(move || {
                    let app = crate::domain::outlook::teams_app_link(&url)
                        .and_then(|link| teams_handler().map(|handler| (link, handler)));
                    let target = match app {
                        Some((link, handler)) => {
                            tracing::info!(%handler, "joining the meeting in the Teams app");
                            link
                        }
                        None => {
                            tracing::info!("joining the meeting in the browser");
                            url
                        }
                    };
                    if let Err(err) = open::that_detached(&target) {
                        tracing::warn!(%err, "could not open the meeting");
                    }
                });
            }
            Cmd::OutlookRespond {
                id,
                item,
                rsvp,
                note,
                series,
                before,
            } => {
                let tx = self.tx.clone();
                let Some(client) = self.outlook.clone() else {
                    tracing::debug!(%id, "an answer to a meeting without a calendar");
                    let _ = tx.send(Msg::Outlook(OutlookEvent::Responded {
                        id,
                        rsvp,
                        before,
                        result: Err("The calendar is not set up".into()),
                    }));
                    return;
                };
                tokio::spawn(async move {
                    let request = Request::write(format!(
                        "{} a meeting{}",
                        rsvp.label(),
                        if series { ", the whole series" } else { "" }
                    ));
                    let result = request.finish(client.respond(&item, rsvp, &note, series).await);
                    let _ = tx.send(Msg::Outlook(OutlookEvent::Responded {
                        id,
                        rsvp,
                        before,
                        result,
                    }));
                });
            }
            Cmd::GenerateSummary(job) => {
                let binary = self.config.claude.binary.clone();
                let config = self.config.summary.clone();
                let prompts_dir = self.prompts_dir.clone();
                let slack = self.slack.clone();
                let mail = self.mail.clone();
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let request = Request::start(format!(
                        "daily summary with {} at {} effort",
                        config.model, config.effort
                    ));
                    let result =
                        write_summary(&binary, &config, &prompts_dir, slack, mail, *job).await;
                    let result = request.finish(result).map(Box::new);
                    let _ = tx.send(Msg::Summary(SummaryEvent::Done(result)));
                });
            }
            Cmd::SaveNotificationsSeen(at) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    let key = super::notifications_view::SEEN_KEY;
                    if let Err(err) = store.save_value(key, at).await {
                        tracing::warn!(%err, "could not save when the notifications were seen");
                    }
                });
            }
            Cmd::KeepSent(sent) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.log_sent(sent).await {
                        tracing::warn!(%err, "could not keep a notification read");
                    }
                });
            }
            Cmd::SaveSummary(summary) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_value(SUMMARY_KEY, *summary).await {
                        tracing::warn!(%err, "could not cache the daily summary");
                    }
                });
            }
            Cmd::SaveOutlookWeek(week) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_value(OUTLOOK_WEEK_KEY, *week).await {
                        tracing::warn!(%err, "could not cache the Outlook week");
                    }
                });
            }
            Cmd::SaveSlack { recents, shares } => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_value(SLACK_RECENTS_KEY, recents).await {
                        tracing::warn!(%err, "could not save Slack's recent recipients");
                    }
                    if let Err(err) = store.save_value(SLACK_SHARES_KEY, shares).await {
                        tracing::warn!(%err, "could not save what was sent to Slack");
                    }
                });
            }
            Cmd::SaveRecents(recents) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_value(RECENTS_KEY, recents).await {
                        tracing::warn!(%err, "could not save the palette's recents");
                    }
                });
            }
            Cmd::SaveLanePrefs(prefs) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_lane_prefs(prefs).await {
                        tracing::warn!(%err, "could not save lane preferences");
                    }
                });
            }
            Cmd::Ignore(ignored) => {
                tracing::info!(item = %ignored.target.id(), "ignored");
                let Some(store) = self.store.clone() else {
                    tracing::warn!("no cache database: the ignored item is forgotten on restart");
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_ignored(*ignored).await {
                        tracing::warn!(%err, "could not save an ignored item");
                    }
                });
            }
            Cmd::Unignore(target) => {
                tracing::info!(item = %target.id(), "unignored");
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.delete_ignored(target).await {
                        tracing::warn!(%err, "could not forget an ignored item");
                    }
                });
            }
            Cmd::AddRepo(repo) => {
                let mut config = (*self.config).clone();
                config.repos.push((*repo).clone());
                self.config = Arc::new(config);

                let path = self.config_path.clone();
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result =
                        ConfigDoc::open(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|mut doc| {
                                doc.add_repo(&repo.name, &repo.path);
                                doc.save().map_err(|e| e.to_string())
                            });
                    match result {
                        Ok(()) => {
                            tracing::info!(repo = %repo.name, path = %repo.path, "repo added to the config")
                        }
                        Err(err) => {
                            tracing::warn!(repo = %repo.name, %err, "could not save the repo to the config");
                            let _ = tx.send(Msg::Error(format!(
                                "could not save repo to {}: {err}",
                                path.display()
                            )));
                        }
                    }
                });
            }
            Cmd::CheckClaude(sessions) => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let (activity, titles, models) = claude_activity(&sessions);
                    let _ = tx.send(Msg::ClaudeActivity(activity));
                    let _ = tx.send(Msg::ClaudeTitles(titles));
                    let _ = tx.send(Msg::ClaudeModels(models));
                });
            }
            Cmd::RemoveRepo(name) => {
                let mut config = (*self.config).clone();
                config.repos.retain(|r| r.name != name);
                self.config = Arc::new(config);

                let path = self.config_path.clone();
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = ConfigDoc::open(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|mut doc| {
                            if !doc.remove_repo(&name) {
                                tracing::debug!(repo = %name, "repo to remove was not in the config file");
                            }
                            doc.save().map_err(|e| e.to_string())
                        });
                    match result {
                        Ok(()) => tracing::info!(repo = %name, "repo removed from the config"),
                        Err(err) => {
                            tracing::warn!(repo = %name, %err, "could not remove the repo from the config");
                            let _ = tx.send(Msg::Error(format!(
                                "could not remove repo from {}: {err}",
                                path.display()
                            )));
                        }
                    }
                });
            }
            Cmd::UpdateRepo { repo, field } => {
                let mut config = (*self.config).clone();
                if let Some(entry) = config.repos.iter_mut().find(|r| r.name == repo.name) {
                    *entry = (*repo).clone();
                }
                self.config = Arc::new(config);

                let path = self.config_path.clone();
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result =
                        ConfigDoc::open(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|mut doc| {
                                if !doc.set_repo_field(&repo, field) {
                                    return Err(format!("{} is not in the config file", repo.name));
                                }
                                doc.save().map_err(|e| e.to_string())
                            });
                    let name = &repo.name;
                    match result {
                        Ok(()) => tracing::info!(repo = %name, ?field, "repo setting saved"),
                        Err(err) => {
                            tracing::warn!(repo = %name, ?field, %err, "could not save a repo setting");
                            let _ = tx.send(Msg::Error(format!(
                                "could not save {} of {name}: {err}",
                                field.label()
                            )));
                        }
                    }
                });
            }
            Cmd::FetchMatchValues { field, projects } => {
                let (jira, tx) = (self.jira.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request = Request::start(format!(
                        "{} from Jira for the settings",
                        field.label().to_lowercase()
                    ));
                    let result = request.finish(jira::match_values(&jira, field, &projects).await);
                    let _ = tx.send(Msg::Settings(SettingsEvent::MatchValues {
                        field,
                        projects,
                        result,
                    }));
                });
            }
            Cmd::LoadSettings => {
                let (path, tx) = (self.config_path.clone(), self.tx.clone());
                let sounds = self.sounds.clone();
                tokio::task::spawn_blocking(move || {
                    let result = ConfigDoc::open(&path)
                        .map(|doc| settings::read(&doc))
                        .map_err(|e| e.to_string());
                    if let Err(err) = &result {
                        tracing::warn!(path = %path.display(), %err, "could not read the config for the settings");
                    }
                    let _ = tx.send(Msg::Settings(SettingsEvent::Loaded(result)));
                    // After Loaded, which makes the screen they go on.
                    let _ = tx.send(Msg::Settings(SettingsEvent::Sounds(sounds.user_names())));
                });
            }
            Cmd::TestNotification {
                title,
                body,
                sound,
                volume,
            } => {
                let (sounds, tx) = (self.sounds.clone(), self.tx.clone());
                tokio::task::spawn_blocking(move || {
                    let shown = show(&title, &body, false).map(|_| ());
                    let played = sounds.play(&sound, volume);
                    let result = shown.and(played);
                    match &result {
                        Ok(()) => tracing::info!(%sound, volume, "test notification shown"),
                        Err(err) => tracing::warn!(%sound, %err, "test notification"),
                    }
                    let _ = tx.send(Msg::Settings(SettingsEvent::Played(result)));
                });
            }
            Cmd::PlaySound { sound, volume } => {
                let (sounds, tx) = (self.sounds.clone(), self.tx.clone());
                tokio::task::spawn_blocking(move || {
                    let result = sounds.play(&sound, volume);
                    if let Err(err) = &result {
                        tracing::warn!(%sound, %err, "could not play a sound from the settings");
                    }
                    let _ = tx.send(Msg::Settings(SettingsEvent::Played(result)));
                });
            }
            // Written here, not in a task, so the config the executor holds
            // changes in the same step as the file.
            Cmd::SaveSettings(changes) => {
                let result = self.save_settings(&changes);
                let _ = self.tx.send(Msg::Settings(SettingsEvent::Saved(result)));
            }
            Cmd::TestSettings(changes) => {
                let (path, tx) = (self.config_path.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let result = match edited_config(&path, &changes) {
                        Ok(config) => {
                            let request = Request::start("connection test from the settings");
                            let (jira, gitlab, slack) = tokio::join!(
                                crate::doctor::check_jira(&config),
                                crate::doctor::check_gitlab(&config),
                                crate::doctor::check_slack(&config)
                            );
                            let _ = request.finish(Ok::<(), String>(()));
                            for check in [&jira, &gitlab, &slack] {
                                tracing::info!(name = check.name, verdict = ?check.verdict, detail = %check.detail, "settings test");
                            }
                            Ok(vec![jira, gitlab, slack])
                        }
                        Err(err) => Err(err),
                    };
                    let _ = tx.send(Msg::Settings(SettingsEvent::Tested(result)));
                });
            }
            Cmd::FetchBoards(changes) => {
                let (path, tx) = (self.config_path.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let result = match edited_config(&path, &changes) {
                        Ok(config) => {
                            let request = Request::start("boards for the settings");
                            request.finish(boards(&config).await)
                        }
                        Err(err) => Err(err),
                    };
                    let _ = tx.send(Msg::Settings(SettingsEvent::Boards(result)));
                });
            }
            Cmd::WriteThread {
                target,
                write,
                body,
            } => {
                let (gitlab, tx) = (self.gitlab.clone(), self.tx.clone());
                tokio::spawn(async move {
                    use super::thread::Write;
                    let request = Request::write(match write {
                        Write::Reply => format!("reply to thread {}", target.label),
                        Write::Resolve => format!("resolve thread {}", target.label),
                    });
                    let at = (
                        target.project.as_str(),
                        target.iid,
                        target.discussion.as_str(),
                    );
                    let result = match (&gitlab, write) {
                        (Some(client), Write::Reply) => gitlab::reply(client, at, &body)
                            .await
                            .map_err(|e| e.to_string()),
                        (Some(client), Write::Resolve) => {
                            gitlab::resolve(client, at).await.map_err(|e| e.to_string())
                        }
                        (None, _) => Err(NO_GITLAB.to_owned()),
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::ThreadWritten {
                        target,
                        write,
                        result,
                    });
                });
            }
            Cmd::CopyLink { title, url, what } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::clipboard::copy_link(&title, &url);
                    match &result {
                        Ok(how) => tracing::debug!(%what, how, "copied"),
                        Err(err) => tracing::warn!(%what, %err, "could not copy"),
                    }
                    let _ = tx.send(Msg::Copied {
                        what,
                        result: result.map(|_| ()),
                    });
                });
            }
            Cmd::GiveVerdict {
                mr,
                project,
                iid,
                label,
                verdict,
            } => {
                let (gitlab, tx) = (self.gitlab.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let request =
                        Request::write(format!("{} {label}", verdict.label().to_lowercase()));
                    let result = match &gitlab {
                        Some(client) => gitlab::give_verdict(client, (&project, iid), verdict)
                            .await
                            .map_err(|e| e.to_string()),
                        None => Err(NO_GITLAB.to_owned()),
                    };
                    let result = request.finish(result);
                    let _ = tx.send(Msg::VerdictGiven {
                        mr,
                        label,
                        verdict,
                        result,
                    });
                });
            }
            Cmd::Copy { text, what } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::clipboard::copy(&text);
                    match &result {
                        Ok(how) => tracing::debug!(%what, how, "copied"),
                        Err(err) => tracing::warn!(%what, %err, "could not copy"),
                    }
                    let _ = tx.send(Msg::Copied {
                        what,
                        result: result.map(|_| ()),
                    });
                });
            }
            Cmd::ReadPrompt(kind) => {
                let (dir, tx) = (self.prompts_dir.clone(), self.tx.clone());
                tokio::task::spawn_blocking(move || {
                    let result = claude::prompt::read(&dir, kind).map_err(|err| {
                        tracing::warn!(file = kind.file_name(), %err, "could not read the prompt");
                        format!("could not read prompts/{}: {err}", kind.file_name())
                    });
                    let _ = tx.send(Msg::Settings(SettingsEvent::PromptRead { kind, result }));
                });
            }
            Cmd::SavePrompt { kind, text } => {
                let (dir, tx) = (self.prompts_dir.clone(), self.tx.clone());
                tokio::task::spawn_blocking(move || {
                    let result = match claude::prompt::save(&dir, kind, &text) {
                        Ok(()) => {
                            tracing::info!(file = kind.file_name(), "prompt saved");
                            Ok(())
                        }
                        Err(err) => {
                            tracing::warn!(file = kind.file_name(), %err, "could not save the prompt");
                            Err(format!(
                                "could not write prompts/{}: {err}",
                                kind.file_name()
                            ))
                        }
                    };
                    let _ = tx.send(Msg::Settings(SettingsEvent::PromptSaved { kind, result }));
                });
            }
            Cmd::Suspend => {
                unreachable!("the app loop handles this, it owns the terminal")
            }
        }
    }

    fn start_claude(&self, spec: LaunchSpec) {
        let (tx, config, size) = (self.tx.clone(), self.tmux_config.clone(), self.term_size);
        tokio::spawn(async move {
            let event = launch_in_tmux(&config, &spec, size).await;
            let _ = tx.send(Msg::Launch(event));
        });
    }

    /// The Claude view's terminal changed size: the session shown follows,
    /// and sessions started from now on get it.
    pub fn resize_term(&mut self, size: (u16, u16)) {
        if size == self.term_size {
            return;
        }
        self.term_size = size;
        if let Some(embedded) = &mut self.embedded {
            embedded.resize(size);
        }
    }

    /// A token typed in plain goes to the system keyring and the file
    /// points there; without a keyring it is written to the file itself.
    fn save_settings(&mut self, changes: &[(usize, Option<String>)]) -> Result<Saved, String> {
        let names: Vec<String> = changes
            .iter()
            .filter_map(|(index, _)| settings::FIELDS.get(*index))
            .map(|field| format!("{}.{}", field.table, field.key))
            .collect();
        let mut to_keyring = Vec::new();
        let mut written = changes.to_vec();
        for (index, change) in &mut written {
            if let Some(text) = change.as_deref()
                && settings::is_plain_secret(text)
                && let Some(entry) = settings::FIELDS
                    .get(*index)
                    .and_then(settings::keyring_entry)
            {
                to_keyring.push((entry, text.to_owned(), *index));
                *change = Some(format!("keyring:{entry}"));
            }
        }
        let open = || ConfigDoc::open(&self.config_path).map_err(|e| e.to_string());
        let mut doc = open()?;
        // Checked before anything is stored, so a refused change leaves the
        // keyring as it was too.
        let mut config = settings::apply(&mut doc, &written)?;
        let mut in_file = false;
        for (entry, token, index) in &to_keyring {
            if let Err(err) = crate::config::store_in_keyring(entry, token) {
                tracing::warn!(entry, %err, "no keyring; the token goes into the config file");
                if let Some(change) = written.iter_mut().find(|(i, _)| i == index) {
                    change.1 = Some(token.clone());
                }
                in_file = true;
            }
        }
        if in_file {
            doc = open()?;
            config = settings::apply(&mut doc, &written)?;
        }
        doc.save()
            .map_err(|err| format!("could not write {}: {err}", self.config_path.display()))?;
        tracing::info!(changed = ?names, "settings saved");
        if let Err(err) = crate::autostart::sync(config.ui.start_at_login) {
            tracing::warn!(%err, "could not update the autostart entry");
        }
        self.config = Arc::new(config);
        Ok(Saved {
            file: settings::read(&doc),
            on_restart: settings::on_restart(changes),
        })
    }

    fn launch(&mut self, task: Task, repo: &str, intent: Intent, previous: Option<ClaudeSession>) {
        let tx = self.tx.clone();
        let staying = task.stay.then(|| task.label.clone());
        let answer = move |event| match &staying {
            Some(label) => Msg::LaunchStaying {
                label: label.clone(),
                event,
            },
            None => Msg::Launch(event),
        };
        let Some(repo) = self.config.repos.iter().find(|r| r.name == repo).cloned() else {
            let _ = tx.send(answer(LaunchEvent::Failed(format!(
                "repo {repo:?} is no longer in the config"
            ))));
            return;
        };
        let stays = task.stay;
        let request = claude::Request {
            task,
            repo,
            worktree: self.config.worktree.clone(),
            claude: self.config.claude.clone(),
            sessions_dir: self.sessions_dir.clone(),
            prompts_dir: self.prompts_dir.clone(),
            intent,
            previous,
            gitlab: self.gitlab.clone(),
            jira: self.jira.clone(),
        };
        let preparing = async move {
            let key = request.task.key.clone();
            let log_tx = tx.clone();
            let log_answer = answer.clone();
            // The progress lines (git commands and their output) go to the
            // log too, where they outlive the launch window.
            let log_key = key.clone();
            let log = move |line: String| {
                tracing::debug!(key = %log_key, %line, "launch");
                let _ = log_tx.send(log_answer(LaunchEvent::Log(line)));
            };
            let event = match claude::prepare(request, &log).await {
                Ok(Prepared::Claude {
                    spec,
                    session,
                    warnings,
                }) => LaunchEvent::Ready {
                    spec,
                    session,
                    warnings,
                },
                Ok(Prepared::Running { session_id }) => LaunchEvent::Running { session_id },
                Ok(Prepared::Worktree(workspace)) => {
                    tracing::info!(%key, path = %workspace.cwd.display(), created = workspace.created, "worktree ready");
                    LaunchEvent::WorktreeReady {
                        key,
                        path: workspace.cwd,
                        warnings: workspace.warnings,
                    }
                }
                Ok(Prepared::Chat {
                    spec,
                    session,
                    warnings,
                }) => LaunchEvent::ChatReady {
                    spec,
                    session,
                    warnings,
                },
                Ok(Prepared::Focused) => {
                    tracing::debug!(%key, "focused the running Claude session");
                    LaunchEvent::Focused { key }
                }
                Err(err) => {
                    tracing::warn!(%key, %err, "could not start Claude");
                    LaunchEvent::Failed(err)
                }
            };
            let _ = tx.send(answer(event));
        };
        // No window to cancel it from, and the next launch leaves it be.
        if stays {
            tokio::spawn(preparing);
            return;
        }
        if let Some(task) = self.launch_task.take() {
            task.abort();
        }
        self.launch_task = Some(tokio::spawn(preparing));
    }
}

/// A picture, made small enough to keep: the largest side at most 1600.
fn decode_image(bytes: &[u8]) -> Result<crate::app::state::ImageData, String> {
    const MAX_SIDE: u32 = 1600;
    let image = image::load_from_memory(bytes).map_err(|e| format!("not a picture ({e})"))?;
    let image = if image.width().max(image.height()) > MAX_SIDE {
        image.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    Ok(crate::app::state::ImageData(Arc::new(image)))
}

/// A picture a mail links to, fetched without cookies or the mail sign-in.
async fn fetch_image(url: &str) -> Result<crate::app::state::ImageData, String> {
    const MAX_BYTES: usize = 5 * 1024 * 1024;
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("not a web address".into());
    }
    let http = crate::mail::http().map_err(|e| e.to_string())?;
    let response = http
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    if response
        .content_length()
        .is_some_and(|n| n as usize > MAX_BYTES)
    {
        return Err("too large".into());
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("too large".into());
    }
    tokio::task::spawn_blocking(move || decode_image(&bytes))
        .await
        .map_err(|e| e.to_string())?
}

/// The Slack part fetched, the prompt filled in, and Claude's answer made
/// into the day's summary.
async fn write_summary(
    binary: &str,
    config: &crate::config::SummaryConfig,
    prompts_dir: &std::path::Path,
    slack: Option<crate::slack::SlackClient>,
    mail: Option<crate::mail::MailClient>,
    job: super::summary::Job,
) -> Result<crate::domain::summary::DailySummary, String> {
    let mut snapshot = job.snapshot;
    if let (Some(asks), Some(client)) = (&job.slack, &slack) {
        let mut fetched = Vec::with_capacity(asks.len());
        for ask in asks {
            fetched.push(match crate::slack::history(client, &ask.id).await {
                Ok(messages) => Some(messages),
                Err(err) => {
                    tracing::debug!(id = %ask.id, %err, "Slack messages for the summary");
                    None
                }
            });
        }
        snapshot.push_str(&super::summary::slack_section(asks, &fetched, &job.names));
    }
    if let Some(asks) = &job.mail {
        let uids: Vec<u32> = asks.iter().filter_map(|a| a.uid).collect();
        let texts = match &mail {
            Some(client) => client.texts("INBOX", &uids).await.unwrap_or_else(|err| {
                tracing::warn!(%err, "the summary reads mail without its text");
                HashMap::new()
            }),
            None => {
                tracing::debug!("the summary reads mail without its text: no mail client");
                HashMap::new()
            }
        };
        snapshot.push_str(&super::summary::mail_section(asks, &texts));
    }
    let template = claude::prompt::load(prompts_dir, PromptKind::Daily);
    let mut vars = job.vars;
    vars.push(("snapshot".to_owned(), snapshot));
    let prompt = claude::prompt::render(&template, &vars);
    let (answer, model) = claude::summary::write(binary, config, &prompt).await?;
    let model = if model.is_empty() {
        config.model.clone()
    } else {
        model
    };
    Ok(crate::domain::summary::DailySummary::new(
        job.day,
        Timestamp::now(),
        model,
        answer,
    ))
}
