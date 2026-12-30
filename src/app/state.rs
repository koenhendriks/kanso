use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use image::DynamicImage;
use jiff::Timestamp;

use super::textarea::TextArea;
use crate::claude::Intent;
use crate::claude::prompt::PromptKind;
use crate::claude::task::Task;
use crate::config::RepoConfig;
use crate::config::settings::RepoField;
use crate::domain::filter::{TextFilter, is_mine};
use crate::domain::ignored::{Ignored, Target};
use crate::domain::link::link;
use crate::domain::markdown::{ImageRef, images_in};
use crate::domain::mr::{FailedJob, ReviewThread};
use crate::domain::{
    BoardLayout, ClaudeSession, Comments, GitlabUser, Issue, IssueKey, JiraMrRef, Me, MergeRequest,
    MrDetail, MrId, MrState, MyReview, Person, Scope, Sessions, Sprint, Status, Transition,
};
use crate::gitlab::GitlabSnapshot;
use crate::jira::JiraSnapshot;
use crate::store::LanePrefs;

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
pub enum Loadable<T> {
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    OpenDetail,
    MoveTo,
    Claude,
    Worktree,
    OpenJira,
    OpenMr,
    AssignToMe,
    UnassignMe,
    /// A backlog ticket: assign it to me and move it into the sprint.
    TakeIntoSprint,
    CopyLink,
    CopyParentLink,
    /// Its merge request's title, linking to it, as rich text.
    CopyMrLink,
    /// Assign its merge request to me (GitLab).
    AssignMrToMe,
    /// Add me as a reviewer of its merge request (GitLab).
    ReviewMr,
    Ignore,
    ClaudeSessions,
    /// The ticket's merge request: approve it or request changes.
    Verdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    /// Shortcut shown on the right; pressing it picks the item.
    pub key: Option<char>,
    pub action: MenuAction,
    pub submenu: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submenu {
    Move {
        cursor: usize,
    },
    /// The ticket's merge requests, to do `action` to the one picked.
    Mrs {
        cursor: usize,
        action: MrAction,
    },
}

/// What picking a merge request in the ticket menu's submenu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MrAction {
    Open,
    CopyLink,
    AssignToMe,
    ReviewMe,
}

/// The dropdown Enter opens on a ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionMenu {
    pub key: IssueKey,
    pub items: Vec<MenuItem>,
    pub cursor: usize,
    pub submenu: Option<Submenu>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveTarget {
    pub transition: Transition,
    /// The board column the target status shows in; `None` takes the card
    /// off the board.
    pub column: Option<String>,
    pub order: usize,
}

/// A move made here that Jira's search may not reflect yet.
#[derive(Debug, Clone)]
pub struct PendingMove {
    pub from: Status,
    pub to: Status,
    pub since: std::time::Instant,
}

/// A chat with Claude inside Kanso (`a`), one per ticket or merge request,
/// keyed like its Claude session.
#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    /// What it was started for; `Ctrl-o` continues it in Claude Code.
    pub task: Box<Task>,
    pub entries: Vec<ChatEntry>,
    /// The reply being written, until its block is finished.
    pub streaming: String,
    pub status: ChatStatus,
    pub input: TextField,
    /// Messages typed before the process was up, sent once it is.
    pub queued: Vec<String>,
    /// The latest step while preparing, e.g. a git command.
    pub progress: String,
    /// Rows scrolled up from the end; 0 follows the conversation.
    pub from_bottom: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChatEntry {
    You(String),
    Claude(String),
    Tool { name: String, detail: String },
    Note { text: String, error: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChatStatus {
    /// The worktree and context are being prepared.
    Preparing,
    /// Waiting for the next message.
    Ready,
    Replying {
        thinking: bool,
    },
    /// The process is gone; `a` starts it again on the same session.
    Ended {
        error: Option<String>,
    },
}

impl Chat {
    pub fn new(task: Task) -> Self {
        Self {
            task: Box::new(task),
            entries: Vec::new(),
            streaming: String::new(),
            status: ChatStatus::Preparing,
            input: TextField::default(),
            queued: Vec::new(),
            progress: String::new(),
            from_bottom: 0,
        }
    }
}

/// A list's `/` filter: the board, the dashboard, the merge requests, the
/// Claude sessions and the settings each have their own.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ListFilter {
    #[default]
    Off,
    /// The query being typed; the list filters as it is typed.
    Typing(TextField),
    /// A query kept with Enter; Esc on the list clears it.
    Applied(String),
}

impl ListFilter {
    pub fn query(&self) -> &str {
        match self {
            Self::Off => "",
            Self::Typing(input) => input.0.value(),
            Self::Applied(query) => query,
        }
    }

    /// Whole words, for every list but the board, whose filter is fuzzy
    /// (`State::rebuild_board`). `None` while it filters nothing.
    pub fn matcher(&self) -> Option<TextFilter> {
        TextFilter::words(self.query())
    }
}

/// Per source, whether a live sync has set the baseline notifications are
/// compared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Armed {
    pub jira: bool,
    pub gitlab: bool,
}

/// Which neighbouring board column `H` and `L` move a ticket to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Previous,
    Next,
}

/// An assignment made here that Jira's search may not reflect yet.
#[derive(Debug, Clone)]
pub struct PendingAssign {
    pub from: Option<Person>,
    pub to: Option<Person>,
    pub since: std::time::Instant,
}

/// A ticket moved into a sprint here, until Jira reports it there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSprint {
    pub from: Option<Sprint>,
    pub to: Sprint,
    pub since: std::time::Instant,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Modal {
    Actions(ActionMenu),
    AddRepo {
        task: Box<Task>,
        input: TextField,
        error: Option<String>,
        intent: Intent,
    },
    PickRepo {
        task: Box<Task>,
        /// Indices into `State::repos`.
        options: Vec<usize>,
        /// At `options.len()`: the row to type a directory in.
        cursor: usize,
        intent: Intent,
        dir: TextField,
        /// Why the typed directory was refused.
        error: Option<String>,
        choices: ClaudeChoices,
        field: PickField,
    },
    ResumeOrNew {
        task: Box<Task>,
    },
    /// `C`: the prompt, editable, before Claude starts, and where.
    Prompt {
        task: Box<Task>,
        editor: TextArea,
        /// The directory Claude starts in; left as `suggested` (or empty),
        /// Kanso picks it as `c` does.
        dir: TextField,
        suggested: String,
        choices: ClaudeChoices,
        field: PromptField,
    },
    Launch(LaunchProgress),
    /// `?`: every key of the screen under it; any key closes it.
    Help,
    /// Ctrl+K: search everything, and act on what is found.
    Palette(Box<super::palette::Palette>),
    /// `v`: approve the merge request or request changes on it.
    Verdict {
        mr: MrId,
        cursor: usize,
    },
    /// A comment on a Jira ticket, being written (`M`).
    Comment {
        key: IssueKey,
        editor: TextArea,
    },
    /// A reply to the open review thread, being written (`r`).
    Reply {
        target: Box<super::thread::ThreadTarget>,
        editor: TextArea,
    },
    /// `f` / `F`: the ticket or merge request in view, to Slack.
    Send(Box<SendModal>),
    /// `a` in the Slack list: which group the conversation goes in.
    SlackGroup(Box<GroupPicker>),
    /// `⏎` on a Slack message: what can be done with it.
    SlackMenu(Box<MessageMenu>),
    MeetingMenu(Box<MeetingMenu>),
    /// `p` in the Calendar: whose calendar to look at.
    Colleague(Box<ColleaguePicker>),
    /// `d` on a Slack message of mine: asked before it is deleted.
    SlackDelete(Box<DeleteMessage>),
    /// Resolving, archiving or reopening a Sentry issue.
    SentryStatus {
        short_id: String,
        cursor: usize,
    },
    /// `x` in the Outlook view: accepting, tentatively accepting or
    /// declining a meeting.
    Rsvp(Box<RsvpMenu>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RsvpMenu {
    /// The meeting, by its event id.
    pub id: String,
    pub cursor: usize,
    /// Sent with the answer to the organizer.
    pub note: TextField,
    /// Keys go to the note while true.
    pub typing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MessageMenu {
    /// What each item says, the key that does the same, and that action.
    pub items: Vec<(String, String, super::keymap::Action)>,
    pub cursor: usize,
}

/// What `⏎` drops down from a meeting: the palette's actions for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingMenu {
    pub id: String,
    /// What each item does, says, and the key that picks it.
    pub items: Vec<(super::palette::Do, &'static str, &'static str)>,
    pub cursor: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColleaguePicker {
    pub query: TextField,
    pub cursor: usize,
    /// What the directory has for `query`; `None` while too little is typed.
    pub found: Option<ColleaguesFound>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColleaguesFound {
    pub query: String,
    pub people: Loadable<Vec<crate::domain::outlook::Colleague>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteMessage {
    pub channel: String,
    pub thread: Option<String>,
    pub ts: String,
    /// The start of the message, to see which one goes.
    pub preview: String,
}

/// What Claude is started with as `--model` and `--effort`, picked in `C`'s
/// editor and the repo picker: 0 for Claude's own default, else one past the
/// index into `State::claude_models` or `claude::task::EFFORTS`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClaudeChoices {
    pub model: usize,
    pub effort: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Model,
    Effort,
}

/// What has the keys in the repo picker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PickField {
    /// The repos and the directory row.
    #[default]
    Place,
    Choice(Choice),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PromptField {
    #[default]
    Prompt,
    Directory,
    Choice(Choice),
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupPicker {
    pub conversation: String,
    /// `#otter-dev` or the person, for the title.
    pub label: String,
    /// A group's name to find, or a new group's.
    pub input: TextField,
    /// Into [`crate::app::slack_view::group_choices`].
    pub cursor: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SendModal {
    pub item: crate::domain::slack::Item,
    /// The people on the item, offered before anything is typed.
    pub people: Vec<crate::domain::slack::ItemPerson>,
    /// `F`: the message opens in the editor before it is sent.
    pub edit: bool,
    pub stage: SendStage,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SendStage {
    /// Choosing who or where; `cursor` counts recipients, not headings.
    Pick { query: TextField, cursor: usize },
    Edit {
        to: crate::domain::slack::Recipient,
        editor: TextArea,
    },
    Sending {
        to: crate::domain::slack::Recipient,
        text: String,
    },
    Failed {
        to: crate::domain::slack::Recipient,
        text: String,
        error: String,
    },
}

impl SendStage {
    pub fn pick() -> Self {
        Self::Pick {
            query: TextField::default(),
            cursor: 0,
        }
    }
}

/// Slack as the app knows it.
#[derive(Debug, Default)]
pub enum Slack {
    /// Not set up, or turned off.
    #[default]
    Off,
    /// Set up, but the login could not be read.
    Broken(String),
    On(Box<SlackOn>),
}

#[derive(Debug)]
pub struct SlackOn {
    pub directory: Loadable<crate::domain::slack::Directory>,
    /// Where each conversation stands, by id; empty until Slack answered.
    pub activity: HashMap<String, crate::domain::slack::Activity>,
    /// The latest messages of each conversation opened, by id.
    pub history: HashMap<String, Loadable<Vec<crate::domain::slack::Message>>>,
    /// Threads opened, by conversation id and the thread's `ts`.
    pub threads: HashMap<(String, String), Loadable<Vec<crate::domain::slack::Message>>>,
    /// Images in messages, by URL.
    pub images: HashMap<String, Loadable<ImageData>>,
    /// What is being fetched (`SlackOn::COUNTS`, a conversation id, a
    /// thread's `ts`), so a poll does not ask again before the answer.
    pub fetching: HashSet<String>,
    /// A message on its way: the conversation and thread it goes to.
    pub posting: Option<(String, Option<String>)>,
    /// Polls since the start, to ask for the counts every few.
    pub ticks: u32,
    /// The list's own sections, as in `[[slack.groups]]`.
    pub groups: Vec<crate::config::SlackGroup>,
    pub folded: HashSet<SlackSection>,
    /// The counts failed and that was warned about; set back on success.
    pub counts_failing: bool,
    /// Who was last sent to, most recent first.
    pub recents: Vec<crate::domain::slack::Target>,
    /// What was sent, most recent first.
    pub shares: Vec<crate::domain::slack::Share>,
}

impl SlackOn {
    pub const COUNTS: &str = "counts";

    pub fn new(directory: Loadable<crate::domain::slack::Directory>) -> Self {
        Self {
            directory,
            activity: HashMap::new(),
            history: HashMap::new(),
            threads: HashMap::new(),
            images: HashMap::new(),
            fetching: HashSet::new(),
            posting: None,
            ticks: 0,
            groups: Vec::new(),
            folded: HashSet::new(),
            counts_failing: false,
            recents: Vec::new(),
            shares: Vec::new(),
        }
    }

    pub fn directory(&self) -> Option<&crate::domain::slack::Directory> {
        match &self.directory {
            Loadable::Ready(directory) => Some(directory),
            _ => None,
        }
    }
}

impl Slack {
    pub fn on_mut(&mut self) -> Option<&mut SlackOn> {
        match self {
            Self::On(on) => Some(&mut **on),
            _ => None,
        }
    }

    pub fn on(&self) -> Option<&SlackOn> {
        match self {
            Self::On(on) => Some(&**on),
            _ => None,
        }
    }

    /// Where `item` (`ORB-1`, `kestrel!812`) was sent, most recent first.
    pub fn shares_of<'a>(
        &'a self,
        item: &'a str,
    ) -> impl Iterator<Item = &'a crate::domain::slack::Share> {
        self.on()
            .into_iter()
            .flat_map(|on| on.shares.iter())
            .filter(move |share| share.item == item)
    }
}

/// Sentry issues, listed with the `sentry` CLI.
#[derive(Debug, Default)]
pub enum Sentry {
    /// Turned off in the config.
    #[default]
    Off,
    /// On, but the CLI cannot run.
    Broken(String),
    On(Box<SentryOn>),
}

#[derive(Debug)]
pub struct SentryOn {
    /// Loading until the first listing, or the one cached last run, is in.
    pub issues: Loadable<Vec<crate::domain::sentry::SentryIssue>>,
    /// When the shown list was fetched.
    pub at: Option<Timestamp>,
    pub fetching: bool,
    /// Why the last refresh failed, while an older list still shows.
    pub error: Option<String>,
    /// Each issue's latest event, by short id.
    pub details: HashMap<String, Loadable<crate::domain::sentry::SentryDetail>>,
    /// The one detail being fetched: each runs the CLI for about a second,
    /// so moving down the list asks for one at a time, the selected last.
    pub detail_fetching: Option<String>,
}

impl SentryOn {
    pub fn new() -> Self {
        Self {
            issues: Loadable::Loading,
            at: None,
            fetching: false,
            error: None,
            details: HashMap::new(),
            detail_fetching: None,
        }
    }

    pub fn issues(&self) -> &[crate::domain::sentry::SentryIssue] {
        match &self.issues {
            Loadable::Ready(issues) => issues,
            _ => &[],
        }
    }
}

impl Sentry {
    pub fn on(&self) -> Option<&SentryOn> {
        match self {
            Self::On(on) => Some(&**on),
            Self::Off | Self::Broken(_) => None,
        }
    }

    pub fn on_mut(&mut self) -> Option<&mut SentryOn> {
        match self {
            Self::On(on) => Some(&mut **on),
            Self::Off | Self::Broken(_) => None,
        }
    }

    pub fn issue(&self, short_id: &str) -> Option<&crate::domain::sentry::SentryIssue> {
        self.on()?.issues().iter().find(|i| i.short_id == short_id)
    }
}

/// The daily summary on the Dashboard (`app/summary.rs`).
#[derive(Debug, Default)]
pub enum Summary {
    #[default]
    Off,
    On(Box<SummaryOn>),
}

#[derive(Debug, Default)]
pub struct SummaryOn {
    /// The last one written, today's or an older day's until today's is.
    pub shown: Option<crate::domain::summary::DailySummary>,
    pub run: SummaryRun,
    /// The day it was last written or tried, so a failure is not retried
    /// on its own until tomorrow.
    pub tried: Option<jiff::civil::Date>,
    /// `SummaryEvent::Tick`s since the start.
    pub ticks: u32,
    /// Down to its headline (`z`).
    pub folded: bool,
}

#[derive(Debug, Default)]
pub enum SummaryRun {
    #[default]
    Idle,
    Generating {
        since: std::time::Instant,
        /// Asked for with `S`, so its end is told in a notice.
        asked: bool,
    },
    Failed(String),
}

impl Summary {
    pub fn on(&self) -> Option<&SummaryOn> {
        match self {
            Self::On(on) => Some(on),
            Self::Off => None,
        }
    }
}

/// Outlook mail over IMAP (see `docs/MAIL.md`).
#[derive(Debug, Default)]
pub enum Mail {
    /// Not signed in, or turned off.
    #[default]
    Off,
    /// Signed in, but the client cannot be made.
    Broken(String),
    On(Box<MailOn>),
}

#[derive(Debug)]
pub struct MailOn {
    /// The newest inbox messages; Loading until the first listing, or the
    /// one cached last run, is in.
    pub messages: Loadable<Vec<crate::domain::mail::MailMessage>>,
    pub at: Option<Timestamp>,
    pub fetching: bool,
    /// Why the last refresh failed, while an older list still shows.
    pub error: Option<String>,
    /// Each conversation's messages with their text, oldest first, by
    /// conversation id.
    pub threads: HashMap<
        String,
        Loadable<
            Vec<(
                crate::domain::mail::MailMessage,
                crate::domain::mail::MailBody,
            )>,
        >,
    >,
    /// The one thread being fetched, so moving down the list asks for one
    /// at a time, the selected last.
    pub thread_fetching: Option<String>,
    pub user: String,
    /// Where Claude works on mail: a folder whose CLAUDE.md explains the
    /// `kanso mail` commands.
    pub workspace: Option<std::path::PathBuf>,
    /// Pictures in the messages shown, by their source: an address, or
    /// `cid:` and the Content-ID of one the message carries.
    pub images: HashMap<String, Loadable<ImageData>>,
    /// Whether pictures from the web are fetched (`[mail] remote_images`).
    pub remote_images: bool,
}

impl MailOn {
    pub fn new(user: String) -> Self {
        Self {
            messages: Loadable::Loading,
            at: None,
            fetching: false,
            error: None,
            threads: HashMap::new(),
            thread_fetching: None,
            user,
            workspace: None,
            images: HashMap::new(),
            remote_images: true,
        }
    }

    pub fn messages(&self) -> &[crate::domain::mail::MailMessage] {
        match &self.messages {
            Loadable::Ready(messages) => messages,
            _ => &[],
        }
    }
}

impl Mail {
    pub fn on(&self) -> Option<&MailOn> {
        match self {
            Self::On(on) => Some(&**on),
            Self::Off | Self::Broken(_) => None,
        }
    }

    pub fn on_mut(&mut self) -> Option<&mut MailOn> {
        match self {
            Self::On(on) => Some(&mut **on),
            Self::Off | Self::Broken(_) => None,
        }
    }
}

/// The Mail view's cursor: the whole inbox (`None`) or a conversation, by
/// its id so it survives a refresh.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MailView {
    pub filter: ListFilter,
    pub selected: Option<String>,
    pub pane: MailPane,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MailPane {
    #[default]
    List,
    /// The selected conversation has the keys, scrolled this far.
    Thread { scroll: u16 },
}

/// The Sentry view's cursor, kept by short id so it survives a refresh.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SentryView {
    pub filter: ListFilter,
    pub selected: Option<String>,
    pub pane: SentryPane,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SentryPane {
    #[default]
    List,
    /// The selected issue's details have the keys, scrolled this far.
    Detail { scroll: u16 },
}

/// The Outlook calendar as the app knows it. Read-only, from a published ICS
/// feed (see `docs/OUTLOOK.md`).
#[derive(Debug, Default)]
pub enum Outlook {
    /// Not set up, or turned off.
    #[default]
    Off,
    /// Set up, but the feed URL could not be read.
    Broken(String),
    On(Box<OutlookOn>),
}

#[derive(Debug)]
pub struct OutlookOn {
    /// The Monday of the week shown, which `H`/`L` move.
    pub week_start: jiff::civil::Date,
    /// Every week fetched this run, and the one cached from the last, by its
    /// Monday: going back to one shows it at once while it refreshes. A week
    /// not in here is still loading.
    pub weeks: HashMap<jiff::civil::Date, Loadable<crate::domain::outlook::OutlookWeek>>,
    /// Weeks with a fetch under way, so a tick or a revisit does not pile
    /// another on.
    pub fetching: HashSet<jiff::civil::Date>,
    /// How long before a meeting it is reminded of; zero for never.
    pub remind: jiff::SignedDuration,
    /// Meetings reminded of this run, so each minute does not ask again.
    pub reminded: HashSet<String>,
    /// My mailbox when the calendar is read over Exchange, which looking at
    /// a colleague's needs.
    pub me: Option<String>,
    /// The colleague whose calendar shows in place of mine.
    pub colleague: Option<Box<ColleagueCalendar>>,
    /// Those looked at this run, the last first.
    pub recent_colleagues: Vec<crate::domain::outlook::Colleague>,
}

/// A colleague's calendar while it is looked at. It has its own week, so mine
/// is where I left it afterwards.
#[derive(Debug)]
pub struct ColleagueCalendar {
    pub who: crate::domain::outlook::Colleague,
    pub week_start: jiff::civil::Date,
    pub weeks: HashMap<jiff::civil::Date, Loadable<crate::domain::outlook::OutlookWeek>>,
    pub fetching: HashSet<jiff::civil::Date>,
    /// How much of it I may see; `None` until a week is in.
    pub sharing: Option<crate::domain::outlook::Sharing>,
    /// My own calendar's cursor and filter, put back on leaving.
    pub back: OutlookView,
}

impl OutlookOn {
    pub fn new(week_start: jiff::civil::Date) -> Self {
        Self {
            week_start,
            weeks: HashMap::new(),
            fetching: HashSet::new(),
            remind: jiff::SignedDuration::ZERO,
            reminded: HashSet::new(),
            me: None,
            colleague: None,
            recent_colleagues: vec![],
        }
    }

    /// The Monday of the week on screen, mine or the colleague's.
    pub fn week(&self) -> jiff::civil::Date {
        self.colleague
            .as_ref()
            .map_or(self.week_start, |c| c.week_start)
    }

    pub fn go_to(&mut self, week: jiff::civil::Date) {
        match &mut self.colleague {
            Some(colleague) => colleague.week_start = week,
            None => self.week_start = week,
        }
    }

    /// Whether the week on screen is being fetched.
    pub fn updating(&self) -> bool {
        match &self.colleague {
            Some(colleague) => colleague.fetching.contains(&colleague.week_start),
            None => self.fetching.contains(&self.week_start),
        }
    }

    /// The week on screen, mine or the colleague's.
    pub fn shown(&self) -> Option<&Loadable<crate::domain::outlook::OutlookWeek>> {
        match &self.colleague {
            Some(colleague) => colleague.weeks.get(&colleague.week_start),
            None => self.weeks.get(&self.week_start),
        }
    }

    /// The shown week's events, once they are loaded.
    pub fn events(&self) -> Option<&[crate::domain::outlook::CalendarEvent]> {
        match self.shown() {
            Some(Loadable::Ready(week)) => Some(&week.events),
            _ => None,
        }
    }
}

impl Outlook {
    pub fn on(&self) -> Option<&OutlookOn> {
        match self {
            Self::On(on) => Some(&**on),
            _ => None,
        }
    }

    pub fn on_mut(&mut self) -> Option<&mut OutlookOn> {
        match self {
            Self::On(on) => Some(&mut **on),
            _ => None,
        }
    }
}

/// The Outlook view's own cursor and filter, kept by event id so it survives
/// a refetch.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutlookView {
    pub filter: ListFilter,
    pub selected: Option<String>,
    pub pane: OutlookPane,
    pub layout: OutlookLayout,
}

/// How the week is drawn; `w` switches, and the choice is remembered
/// (`LanePrefs::outlook_agenda`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutlookLayout {
    /// A column per day with the hours down the side, as Outlook on the web.
    #[default]
    Grid,
    /// A list of the meetings grouped by day, which reads better when narrow.
    Agenda,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutlookPane {
    #[default]
    List,
    /// The selected meeting's detail, scrolled this far.
    Event { scroll: u16 },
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

/// Settings' Alt+number, whatever else is turned off.
const SETTINGS_NUMBER: usize = 9;

/// The Alt+number of the tab `at` places in, Settings left out: from 1,
/// and the ninth, which would be Settings' 9, is 0.
fn number_of(at: usize) -> Option<usize> {
    match at + 1 {
        SETTINGS_NUMBER => Some(0),
        n if n < SETTINGS_NUMBER => Some(n),
        _ => None,
    }
}

/// A top-level screen, picked with Alt+number from the tabs in the title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Dashboard,
    Board,
    MergeRequests,
    Claude,
    Slack,
    Settings,
    Outlook,
    Sentry,
    Mail,
    Notifications,
}

impl View {
    /// The focus of its list, which `/` filters: what `Focus::Filter`
    /// stands in front of.
    pub fn list_focus(self) -> Focus {
        match self {
            Self::Dashboard => Focus::Dashboard,
            Self::Board => Focus::Board,
            Self::MergeRequests => Focus::Mr(MrPane::List),
            Self::Claude => Focus::Claude(ClaudeFocus::List),
            Self::Slack => Focus::Slack(SlackFocus::List),
            Self::Settings => Focus::Settings(SettingsFocus::List),
            Self::Outlook => Focus::Outlook(OutlookFocus::List),
            Self::Sentry => Focus::Sentry(SentryFocus::List),
            Self::Mail => Focus::Mail(MailFocus::List),
            Self::Notifications => Focus::Notifications,
        }
    }

    /// Tab order. Views of what is turned off are left out
    /// (`State::views`), and Alt+number counts the ones shown. Adding a
    /// view means adding it here and giving it a renderer in `ui::view`.
    pub const ALL: [Self; 10] = [
        Self::Dashboard,
        Self::Board,
        Self::MergeRequests,
        Self::Claude,
        Self::Slack,
        Self::Outlook,
        Self::Sentry,
        Self::Mail,
        Self::Notifications,
        Self::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Board => "Board",
            Self::MergeRequests => "Merge requests",
            Self::Claude => "Claude",
            Self::Slack => "Slack",
            Self::Settings => "Settings",
            Self::Outlook => "Calendar",
            Self::Sentry => "Sentry",
            Self::Mail => "Mail",
            Self::Notifications => "Notifications",
        }
    }
}

/// The screen keys go to when no modal is open, derived from the state.
/// What the status bar suggests (`ui::statusbar`) and what `c` starts
/// Claude for (`app::claude_task`) are decided per focus, by exhaustive
/// matches: a new screen is a new variant here or in a pane enum, and the
/// compiler then asks for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Dashboard,
    Board,
    /// Typing a list's `/` filter: keys go to the query and the list
    /// follows. Only from a view's list, with nothing open beside it.
    Filter(View),
    Ticket(TicketPane),
    Mr(MrPane),
    Claude(ClaudeFocus),
    Slack(SlackFocus),
    Settings(SettingsFocus),
    Outlook(OutlookFocus),
    Sentry(SentryFocus),
    Mail(MailFocus),
    Notifications,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailFocus {
    List,
    Thread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SentryFocus {
    List,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlookFocus {
    List,
    Grid,
    Event,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackFocus {
    List,
    Conversation,
    Thread,
    /// The message box under a conversation or thread has the keys.
    Writing,
    /// An image of the conversation or thread over the view.
    Image,
}

/// The Slack view: the conversations, and one of them (or a thread in it)
/// beside the list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SlackView {
    pub filter: ListFilter,
    pub selected: Option<SlackKey>,
    pub pane: SlackPane,
}

impl SlackView {
    /// The selected conversation's id; none while a section's title is.
    pub fn conversation(&self) -> Option<&str> {
        match &self.selected {
            Some(SlackKey::Conversation(id)) => Some(id),
            _ => None,
        }
    }
}

/// A row of the Slack list, by what it shows, so the cursor stays on it
/// while the list reorders.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SlackKey {
    Section(SlackSection),
    Conversation(String),
}

/// A foldable part of the Slack list.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SlackSection {
    /// What has news, from every other section, on top.
    Unread,
    /// The few read conversations with the latest activity, from every other
    /// section, under Unread.
    Recent,
    /// One of `[[slack.groups]]`, by name.
    Group(String),
    /// Direct messages with one person.
    Direct,
    /// Direct messages with several people, apart so a search for a person
    /// finds the one with them first.
    Groups,
    Channels,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum SlackPane {
    #[default]
    List,
    Conversation {
        id: String,
        reading: Reading,
    },
    Thread {
        id: String,
        /// The `ts` of the thread's first message.
        thread: String,
        reading: Reading,
        /// The conversation's cursor and New line, to return to.
        from: Reading,
    },
    /// One of the images of the conversation or thread `back`, full size.
    Image {
        back: Box<SlackPane>,
        /// Into `slack_view::images`, the images of `back` in order.
        index: usize,
    },
}

/// Where in a conversation or thread the keys are.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    /// `None` follows the newest message.
    pub selected: Option<Spot>,
    /// The message box under it, kept while the keys are elsewhere.
    pub writing: Writing,
    pub keys: KeysIn,
    /// What was read up to when the conversation was opened, for the New
    /// line: opening it marks everything read straight away.
    pub new_from: Option<String>,
    /// Rows scrolled when last drawn, so moving the cursor scrolls only
    /// once it leaves the view.
    pub scroll: Option<u16>,
}

/// Where the keys go while a conversation or thread is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KeysIn {
    #[default]
    Messages,
    /// The message box: what is typed goes in it.
    Box,
}

/// A message being written, or one of mine being edited.
#[derive(Debug, Clone, PartialEq)]
pub struct Writing {
    pub editor: TextArea,
    /// The `ts` of my message it replaces.
    pub edits: Option<String>,
}

impl Default for Writing {
    fn default() -> Self {
        Self {
            editor: TextArea::new(""),
            edits: None,
        }
    }
}

/// A message, or one of its images, as the cursor stops on both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub ts: String,
    /// Its place among the message's images.
    pub image: Option<usize>,
}

impl Spot {
    pub fn message(ts: &str) -> Self {
        Self {
            ts: ts.to_owned(),
            image: None,
        }
    }
}

impl SlackPane {
    /// The conversation or thread under a full-size image; itself otherwise.
    pub fn base(&self) -> &SlackPane {
        match self {
            Self::Image { back, .. } => back.base(),
            pane => pane,
        }
    }

    pub fn reading(&self) -> Option<&Reading> {
        match self {
            Self::List => None,
            Self::Conversation { reading, .. } | Self::Thread { reading, .. } => Some(reading),
            Self::Image { back, .. } => back.reading(),
        }
    }

    pub fn reading_mut(&mut self) -> Option<&mut Reading> {
        match self {
            Self::List => None,
            Self::Conversation { reading, .. } | Self::Thread { reading, .. } => Some(reading),
            Self::Image { back, .. } => back.reading_mut(),
        }
    }

    /// The conversation shown, and the thread when one is open.
    pub fn open(&self) -> Option<(&str, Option<&str>)> {
        match self {
            Self::List => None,
            Self::Conversation { id, .. } => Some((id, None)),
            Self::Thread { id, thread, .. } => Some((id, Some(thread))),
            Self::Image { back, .. } => back.open(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeFocus {
    /// No session open: the list fills the view.
    List,
    /// A session is open beside the list, and the list has the keys.
    Sidebar,
    /// A session is open, or opening, and has the keys: they go to Claude,
    /// except Alt+number and Ctrl-].
    Session,
}

/// The Claude view: the sessions, or one of them shown in the view.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeView {
    /// Id (`claude_view::Row::id`) of the selected row.
    pub selected: Option<String>,
    /// Its row, for when it is gone.
    pub row: usize,
    pub others: Others,
    /// The section of finished sessions is unfolded.
    pub finished_open: bool,
    /// A running session `x` was pressed on once: the next `x` on it stops
    /// it. Any other key forgets it.
    pub confirm_stop: Option<String>,
    pub pane: ClaudePane,
    pub filter: ListFilter,
    /// The `/` search also looks through Claude's replies in the sessions
    /// on this PC (`ctrl-d` while typing).
    pub deep: bool,
    /// The sessions on this PC the `/` search found, best first; those
    /// already listed are left out. Kept as the query changes, since
    /// searching every transcript at each draw would be too slow.
    pub found: Vec<crate::domain::local_session::Found>,
    /// Where the open session was last drawn `(x, y, width, height)`, so a
    /// mouse event can be placed inside its grid and sent to Claude.
    pub session_rect: Option<(u16, u16, u16, u16)>,
}

/// Every Claude session on this PC, read from the transcripts for the
/// Claude view's `/` search.
#[derive(Debug, Clone, Default)]
pub enum LocalIndex {
    #[default]
    NotRead,
    /// Being read; what was read before stays searchable meanwhile.
    Reading(Option<std::sync::Arc<crate::domain::local_session::LocalSessions>>),
    Read {
        sessions: std::sync::Arc<crate::domain::local_session::LocalSessions>,
        at: Timestamp,
    },
}

impl LocalIndex {
    pub fn sessions(&self) -> Option<&crate::domain::local_session::LocalSessions> {
        match self {
            Self::NotRead | Self::Reading(None) => None,
            Self::Reading(Some(sessions)) | Self::Read { sessions, .. } => Some(sessions),
        }
    }
}

/// The Claude view's section of sessions Kanso did not start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Others {
    /// Not looked for or listed (the `ui.other_claude_sessions` setting).
    Hidden,
    /// Only its title, with how many there are.
    #[default]
    Folded,
    Open,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ClaudePane {
    #[default]
    List,
    /// Waiting for its tmux client to start; the list is beside it.
    Opening { session_id: String, side: Side },
    Shown {
        session_id: String,
        screen: crate::term::embed::Screen,
        side: Side,
    },
}

/// Which half of the Claude view has the keys while a session is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Session,
    Sidebar,
}

impl ClaudePane {
    pub fn session_id(&self) -> Option<&str> {
        match self {
            Self::List => None,
            Self::Opening { session_id, .. } | Self::Shown { session_id, .. } => Some(session_id),
        }
    }

    /// The same session, its half `side` having the keys.
    pub fn focus(&mut self, to: Side) {
        if let Self::Opening { side, .. } | Self::Shown { side, .. } = self {
            *side = to;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationsCursor {
    /// The row above the list that marks all of it read.
    MarkAll,
    /// A notification, and its row for when that one is filtered out.
    Sent { id: Option<String>, row: usize },
}

impl Default for NotificationsCursor {
    fn default() -> Self {
        Self::Sent { id: None, row: 0 }
    }
}

/// The Notifications view: what Kanso showed, newest first, and its cursor
/// kept on its notification as new ones arrive on top.
#[derive(Debug, Clone, Default)]
pub struct NotificationsView {
    pub sent: Vec<crate::domain::notify::Sent>,
    pub cursor: NotificationsCursor,
    pub filter: ListFilter,
    /// The newest notification when the view was last opened; newer ones
    /// are counted on its tab.
    pub seen: Option<jiff::Timestamp>,
    /// `seen` as it was when the view was opened this time: newer ones are
    /// marked new in the list.
    pub marked_since: Option<jiff::Timestamp>,
}

/// The Dashboard's cursor, kept on its item when the list changes, and
/// what its notifications compare with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DashboardView {
    /// The id (`dashboard::Entry::id`) of the selected entry.
    pub selected: Option<String>,
    /// Its row, for when that item is gone.
    pub row: usize,
    /// The items there were at the last notification check; `None` until
    /// both syncs are live.
    pub seen: Option<HashSet<String>>,
    /// The Claude sessions have been looked at once.
    pub claude_checked: bool,
    /// The merge request whose panel is open beside the list (`⏎`). The
    /// panel is the Merge requests view's own, so it is open while that
    /// view's selection is this merge request and its pane is not the list.
    pub panel: Option<MrId>,
    pub filter: ListFilter,
    pub pane: DashboardPane,
}

/// Which part of the Dashboard has the keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DashboardPane {
    #[default]
    List,
    /// The daily summary (`Tab`): its `item`th focus item as a whole, or
    /// the `reference`th of that item's references. They stay put until
    /// the summary is written again.
    Summary {
        item: usize,
        reference: Option<usize>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsFocus {
    List,
    /// Typing a value: keys go to the field.
    Editing,
    Boards,
    /// Editing a prompt file: keys go to the editor.
    Prompt,
    /// Searching the ignored items: keys go to the search field.
    Ignored,
    /// Typing the path of a repo to add.
    AddRepo,
    /// Asking before a repo leaves the config.
    RemoveRepo,
    /// Moving through the settings of one repo.
    Repo,
    /// Moving through one notification's settings.
    Event,
    /// Picking a notification sound from the list.
    Sound,
    /// Typing the path of a sound file.
    SoundFile,
    /// Typing a repo's Jira projects, components or labels, with what Jira
    /// has to pick from.
    Search,
}

/// A row of the settings screen, in the order `SettingsRow::all` lists
/// them: the config fields by section with the repos after GitLab's, then
/// the prompt files, then the row that opens the ignored items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsRow {
    /// Index into `config::settings::FIELDS`.
    Field(usize),
    /// Index into `State::repos`.
    Repo(usize),
    AddRepo,
    Prompt(PromptKind),
    Ignored,
    /// Shows a notification and plays its sound, as the settings stand.
    TestNotification,
}

impl SettingsRow {
    const REPOS_AFTER: &str = "GitLab";
    const TEST_AFTER: &str = "Notifications";

    pub fn all(repos: usize) -> Vec<Self> {
        use crate::config::settings::FIELDS;
        let mut rows = Vec::new();
        for (index, field) in FIELDS.iter().enumerate() {
            if !field.kind.listed() {
                continue;
            }
            rows.push(Self::Field(index));
            let last_of_section = FIELDS
                .get(index + 1)
                .is_none_or(|next| next.section != field.section);
            if field.section == Self::REPOS_AFTER && last_of_section {
                rows.extend((0..repos).map(Self::Repo));
                rows.push(Self::AddRepo);
            }
            if field.section == Self::TEST_AFTER && last_of_section {
                rows.push(Self::TestNotification);
            }
        }
        rows.extend(PromptKind::ALL.map(Self::Prompt));
        rows.push(Self::Ignored);
        rows
    }

    pub fn section(self) -> &'static str {
        match self {
            Self::Field(index) => crate::config::settings::FIELDS[index].section,
            Self::Repo(_) | Self::AddRepo => "Repositories",
            Self::Prompt(_) => "Prompts",
            Self::Ignored => "Ignored",
            Self::TestNotification => "Notifications",
        }
    }

    /// A number for the palette's recents, which are kept between runs:
    /// fields, then prompts, then the ignored items, as they were before
    /// repos were listed, so recents saved then still open the same row.
    /// A repo has none; the palette names it by its name.
    pub fn id(self) -> Option<usize> {
        let fields = crate::config::settings::FIELDS.len();
        let prompts = PromptKind::ALL.len();
        match self {
            Self::Field(index) => Some(index),
            Self::Prompt(kind) => PromptKind::ALL
                .iter()
                .position(|k| *k == kind)
                .map(|at| fields + at),
            Self::Ignored => Some(fields + prompts),
            Self::AddRepo => Some(fields + prompts + 1),
            Self::TestNotification => Some(fields + prompts + 2),
            Self::Repo(_) => None,
        }
    }

    pub fn from_id(id: usize) -> Option<Self> {
        let fields = crate::config::settings::FIELDS.len();
        let prompts = PromptKind::ALL.len();
        match id.checked_sub(fields) {
            // A field without a row (a notification's own sound) has
            // nothing to open.
            None => crate::config::settings::FIELDS[id]
                .kind
                .listed()
                .then_some(Self::Field(id)),
            Some(at) if at < prompts => Some(Self::Prompt(PromptKind::ALL[at])),
            Some(at) if at == prompts => Some(Self::Ignored),
            Some(at) if at == prompts + 1 => Some(Self::AddRepo),
            Some(at) if at == prompts + 2 => Some(Self::TestNotification),
            Some(_) => None,
        }
    }
}

/// The settings screen: the config file's values, the changes not saved
/// yet, and what is being done to the selected one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsView {
    /// Per `config::settings::FIELDS`, its text in the config file; `None`
    /// where the default applies.
    pub file: Vec<Option<String>>,
    /// Changed fields by index; `None` resets one to its default.
    pub changes: BTreeMap<usize, Option<String>>,
    pub cursor: SettingsRow,
    pub pane: SettingsPane,
    /// The last connection test (`t`).
    pub test: Option<Loadable<Vec<crate::doctor::Check>>>,
    pub filter: ListFilter,
    /// What Jira listed for a repo's match rules, by field and, for
    /// components, the projects asked about; kept while the screen is.
    pub match_values: HashMap<(RepoField, Vec<String>), Loadable<Vec<MatchValue>>>,
    /// The user's own notification sounds, by name.
    pub user_sounds: Vec<String>,
}

/// A Jira project, component or label to match tickets on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchValue {
    pub value: String,
    /// A project's name, a component's project.
    pub detail: String,
    /// Tickets on the board that have it; these come first.
    pub on_board: usize,
}

impl SettingsView {
    pub fn new(file: Vec<Option<String>>) -> Self {
        Self {
            file,
            changes: BTreeMap::new(),
            cursor: SettingsRow::Field(0),
            pane: SettingsPane::List,
            test: None,
            filter: ListFilter::Off,
            match_values: HashMap::new(),
            user_sounds: Vec::new(),
        }
    }

    /// The text that applies to field `index` once saved: the change, or
    /// what the file has.
    pub fn value(&self, index: usize) -> Option<&str> {
        match self.changes.get(&index) {
            Some(change) => change.as_deref(),
            None => self.file.get(index).and_then(Option::as_deref),
        }
    }

    /// Records `text` for field `index`; back to what the file amounts to,
    /// its default included, is no change at all.
    pub fn set(&mut self, index: usize, text: Option<String>) {
        let default = crate::config::settings::FIELDS
            .get(index)
            .map_or("", |field| field.default);
        let file = self.file.get(index).cloned().flatten();
        if file.as_deref().unwrap_or(default) == text.as_deref().unwrap_or(default) {
            self.changes.remove(&index);
        } else {
            self.changes.insert(index, text);
        }
    }

    /// The rows the `/` filter leaves, in screen order, by section, name
    /// and file.
    pub fn shown(&self, repos: &[RepoConfig]) -> Vec<SettingsRow> {
        let all = SettingsRow::all(repos.len());
        let Some(mut filter) = self.filter.matcher() else {
            return all;
        };
        all.into_iter()
            .filter(|&row| {
                let text = match row {
                    SettingsRow::Field(index) => {
                        let field = &crate::config::settings::FIELDS[index];
                        format!(
                            "{} {} {}.{}",
                            field.section, field.label, field.table, field.key
                        )
                    }
                    SettingsRow::Repo(index) => {
                        let repo = &repos[index];
                        format!(
                            "Repositories {} {} {}",
                            repo.name,
                            repo.path,
                            repo.aliases.join(" ")
                        )
                    }
                    SettingsRow::AddRepo => "Repositories Add a repository".to_owned(),
                    SettingsRow::Prompt(kind) => {
                        format!("Prompts {} prompts/{}", kind.title(), kind.file_name())
                    }
                    SettingsRow::Ignored => "Ignored items".to_owned(),
                    SettingsRow::TestNotification => {
                        "Notifications Test notification sound".to_owned()
                    }
                };
                filter.matches_text(&text)
            })
            .collect()
    }

    /// The cursor on a row the filter leaves: where it was, or the first.
    pub fn keep_cursor_shown(&mut self, repos: &[RepoConfig]) {
        let shown = self.shown(repos);
        if !shown.contains(&self.cursor)
            && let Some(first) = shown.first()
        {
            self.cursor = *first;
        }
    }

    pub fn change_list(&self) -> Vec<(usize, Option<String>)> {
        self.changes
            .iter()
            .map(|(index, text)| (*index, text.clone()))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SettingsPane {
    #[default]
    List,
    Editing(TextField),
    /// The Jira boards the account entered can see, to pick one from.
    Boards {
        boards: Loadable<Vec<(u64, String)>>,
        cursor: usize,
    },
    /// A prompt file, written only when saved.
    Prompt {
        kind: PromptKind,
        editor: TextArea,
    },
    /// The ignored items matching `query`, newest first; `cursor` is a row
    /// of that filtered list.
    Ignored {
        query: TextField,
        cursor: usize,
    },
    /// The path of a repo to add; `error` says why the last one typed was
    /// refused.
    AddRepo {
        input: TextField,
        error: Option<String>,
    },
    /// Asking before the repo named `name` leaves the config.
    RemoveRepo {
        name: String,
    },
    /// The settings of the repo named `name`, beside the list, with
    /// `field` selected.
    Repo {
        name: String,
        field: RepoField,
    },
    /// Typing `field` of the repo named `name`; for a field Jira lists
    /// values for, `pick` is the one of those matching that the arrows
    /// chose, if they did (`settings::highlighted`).
    RepoEdit {
        name: String,
        field: RepoField,
        input: TextField,
        pick: Option<usize>,
    },
    /// One notification's settings beside the list, with `field` selected.
    Event {
        kind: crate::domain::notify::EventKind,
        field: EventField,
    },
    Sound(Box<SoundPicker>),
}

/// What `⏎` on a notification changes beside the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventField {
    Show,
    /// Whether it plays a sound at all.
    Play,
    Sound,
    Volume,
}

impl EventField {
    pub const ALL: [Self; 4] = [Self::Show, Self::Play, Self::Sound, Self::Volume];
}

/// The sounds to pick for field `field` (an index into
/// `config::settings::FIELDS`), each moved to played; `cursor` at
/// `options.len()` is the row to type a file in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundPicker {
    pub field: usize,
    /// Values as written; empty is "the sound for all", offered only for a
    /// notification's own.
    pub options: Vec<String>,
    pub cursor: usize,
    pub path: TextField,
    /// Why the typed file was refused.
    pub error: Option<String>,
}

impl SettingsPane {
    pub fn focus(&self) -> SettingsFocus {
        match self {
            Self::List => SettingsFocus::List,
            Self::Editing(_) => SettingsFocus::Editing,
            Self::Boards { .. } => SettingsFocus::Boards,
            Self::Prompt { .. } => SettingsFocus::Prompt,
            Self::Ignored { .. } => SettingsFocus::Ignored,
            Self::AddRepo { .. } => SettingsFocus::AddRepo,
            Self::RemoveRepo { .. } => SettingsFocus::RemoveRepo,
            Self::Repo { .. } => SettingsFocus::Repo,
            Self::RepoEdit { field, .. } if field.listed_by_jira() => SettingsFocus::Search,
            Self::RepoEdit { .. } => SettingsFocus::Editing,
            Self::Event { .. } => SettingsFocus::Event,
            Self::Sound(picker) if picker.cursor == picker.options.len() => {
                SettingsFocus::SoundFile
            }
            Self::Sound(_) => SettingsFocus::Sound,
        }
    }
}

/// What the Board view is showing; follows from `State::detail`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Board,
    Detail,
}

/// The ticket detail beside or over the board. Opening it starts afresh,
/// so nothing carries over from the ticket shown before.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TicketDetail {
    /// A ticket opened from a merge request that the board does not show;
    /// `None` shows the ticket under the board's cursor.
    pub opened: Option<IssueKey>,
    pub scroll: u16,
    pub pane: TicketPane,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailState {
    Loading,
    Ready(MrDetail),
    Failed(String),
}

/// A decoded image, shared between the state and the UI's encoded copies.
#[derive(Clone)]
pub struct ImageData(pub Arc<DynamicImage>);

impl PartialEq for ImageData {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ImageData {}

impl std::fmt::Debug for ImageData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImageData({}x{})", self.0.width(), self.0.height())
    }
}

/// Title of the Merge requests view's section of teammates' work.
pub const TEAM_SECTION: &str = "Team, needs approval";

#[derive(Debug, Default)]
pub struct GitlabState {
    pub enabled: bool,
    pub me: Option<GitlabUser>,
    /// My numeric GitLab id, for assigning merge requests to myself.
    pub me_id: Option<u64>,
    pub mrs: HashMap<MrId, MergeRequest>,
    /// Merge requests Jira links to tickets that GitLab has not provided
    /// (yet): state and URL only.
    pub partial: HashMap<MrId, MergeRequest>,
    /// From Jira's development panel, per ticket.
    pub jira_links: HashMap<IssueKey, Vec<JiraMrRef>>,
    /// Per ticket, its merge requests: open first, then most recent.
    pub links: HashMap<IssueKey, Vec<MrId>>,
    /// Review threads and failed jobs, keyed with the MR's `updated_at` at
    /// fetch time so a changed MR is fetched again.
    pub details: HashMap<MrId, (Timestamp, DetailState)>,
    pub sync: SyncStatus,
    pub warnings: Vec<String>,
    /// Selected row in the Merge requests view.
    pub cursor: usize,
    /// A merge request opened from a ticket. Listed on top of the Merge
    /// requests view when it is not one of mine or waiting for my review.
    pub pinned: Option<(MrId, IssueKey)>,
    /// Where keys go in the Merge requests view.
    pub pane: MrPane,
    /// My most recently merged merge requests, newest merge first. Fetched
    /// on demand (opening the view, r, load more), not on every sync.
    pub merged: Vec<MergeRequest>,
    /// How many merged ones were asked for; load more raises it.
    pub merged_limit: usize,
    /// GitLab has more merged ones than `merged` holds.
    pub merged_more: bool,
    pub merged_loading: bool,
    /// Each section is grouped by project (p in the Merge requests view).
    pub by_project: bool,
    /// Tails of failed job logs by job id, fetched when a job is opened.
    pub job_logs: HashMap<u64, Loadable<Vec<String>>>,
    /// Images of descriptions by their `src`, fetched once the
    /// description is unfolded.
    pub images: HashMap<String, Loadable<ImageData>>,
    /// Which side panel sections are folded, for every merge request.
    pub folds: Folds,
    /// Open merge requests of my Jira teammates: linked to a ticket of
    /// theirs, or written by someone with a teammate's name. Kept up to
    /// date with the links (`State::relink`).
    pub team: HashSet<MrId>,
    /// Merge requests opened from the palette's search of all of GitLab,
    /// which no sync brings: state and link, like the partial ones.
    pub searched: HashMap<MrId, MergeRequest>,
    /// Set aside with `i`: left out of every list here and of the dashboard.
    pub ignored: BTreeMap<MrId, Ignored>,
    /// For each `panel_rows` row, as last drawn: how many lines the panel
    /// can scroll past where the cursor alone puts it before the row's
    /// content is all in view. A long description is read by scrolling
    /// it with j/k before they move on.
    pub panel_rooms: Vec<u16>,
    pub filter: ListFilter,
}

impl GitlabState {
    /// The side panel's selectable rows, in display order: each section's
    /// header, followed by its items when it is unfolded. Merged and closed
    /// merge requests only have a description.
    pub fn panel_rows(&self) -> Vec<PanelRow> {
        let Some(mr) = self.selected() else {
            return vec![];
        };
        let Some(DetailState::Ready(detail)) = self.detail(&mr.id) else {
            return vec![];
        };
        let mut rows = Vec::new();
        if !detail.description.trim().is_empty() {
            rows.push(PanelRow::Section(PanelSection::Description));
            if !self.folds.folded(PanelSection::Description) {
                let images = images_in(&detail.description).len();
                rows.extend((0..images).map(PanelRow::Image));
            }
        }
        if mr.state == MrState::Opened {
            let threads = detail.threads.len();
            let jobs = detail.failed_jobs.len();
            for (section, range) in [
                (PanelSection::Threads, 0..threads),
                (PanelSection::Jobs, threads..threads + jobs),
            ] {
                if range.is_empty() {
                    continue;
                }
                rows.push(PanelRow::Section(section));
                if !self.folds.folded(section) {
                    rows.extend(range.map(PanelRow::Item));
                }
            }
        }
        rows
    }

    /// The images of the selected merge request's description, once loaded.
    pub fn selected_images(&self) -> Vec<ImageRef> {
        let Some(mr) = self.selected() else {
            return vec![];
        };
        match self.detail(&mr.id) {
            Some(DetailState::Ready(detail)) => images_in(&detail.description),
            _ => vec![],
        }
    }

    /// The selected merge request's review threads, then its failed jobs.
    pub fn selected_items(&self) -> Vec<ReviewItem<'_>> {
        self.selected().map(|mr| self.items(mr)).unwrap_or_default()
    }

    /// Only open merge requests with loaded details have items.
    pub fn items<'a>(&'a self, mr: &'a MergeRequest) -> Vec<ReviewItem<'a>> {
        if mr.state != MrState::Opened {
            return vec![];
        }
        match self.detail(&mr.id) {
            Some(DetailState::Ready(detail)) => detail
                .threads
                .iter()
                .map(|t| ReviewItem::Thread(mr, t))
                .chain(detail.failed_jobs.iter().map(|j| ReviewItem::Job(mr, j)))
                .collect(),
            _ => vec![],
        }
    }
}

/// Merged merge requests shown at first, and added per "load more".
pub const MERGED_PAGE: usize = 5;

/// The row the Merge requests view's cursor is on, kept across changes to
/// the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Mr(MrId),
    LoadMore,
}

/// Where keys go in the Merge requests view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MrPane {
    #[default]
    List,
    /// The side panel has focus, on row `cursor` of `GitlabState::panel_rows`;
    /// `scroll` is extra scrolling on top of keeping the cursor in view.
    Panel { cursor: usize, scroll: u16 },
    /// A review thread or failed job opened from the panel; `index` points
    /// into `GitlabState::selected_items`.
    Item(ItemView),
    /// An image of the description shown as large as the view allows;
    /// `index` counts the description's images.
    Image { index: usize },
    /// The chat about the selected merge request; keys go to its input.
    Chat,
}

/// Where keys go in the ticket detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TicketPane {
    /// The ticket itself, scrolled with j/k.
    #[default]
    Ticket,
    /// The cursor on row `cursor` of `State::ticket_rows`: a section title
    /// (Enter folds it) or one of the review threads and failed jobs of the
    /// ticket's merge requests (Enter opens it).
    Picking { cursor: usize },
    /// One of those opened; `index` points into `State::ticket_items`.
    Item(ItemView),
    /// The chat about the ticket; keys go to its input.
    Chat,
}

/// A foldable section of the ticket detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketSection {
    MergeRequests,
    Description,
    Comments,
}

/// A row the cursor can be on in the ticket detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketRow {
    Section(TicketSection),
    /// An index into `State::ticket_items`.
    Item(usize),
}

/// Folded ticket detail sections, the same for every ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TicketFolds {
    pub merge_requests: bool,
    pub description: bool,
    pub comments: bool,
}

impl TicketFolds {
    pub fn folded(&self, section: TicketSection) -> bool {
        match section {
            TicketSection::MergeRequests => self.merge_requests,
            TicketSection::Description => self.description,
            TicketSection::Comments => self.comments,
        }
    }

    pub fn toggle(&mut self, section: TicketSection) {
        let folded = match section {
            TicketSection::MergeRequests => &mut self.merge_requests,
            TicketSection::Description => &mut self.description,
            TicketSection::Comments => &mut self.comments,
        };
        *folded = !*folded;
    }

    /// The detail's rows in display order: the merge requests (when there
    /// are any) with their `items` review threads and failed jobs, the
    /// description, and the comments (when they are fetched).
    pub fn rows(&self, has_mrs: bool, items: usize, has_comments: bool) -> Vec<TicketRow> {
        let mut rows = Vec::new();
        if has_mrs {
            rows.push(TicketRow::Section(TicketSection::MergeRequests));
            if !self.merge_requests {
                rows.extend((0..items).map(TicketRow::Item));
            }
        }
        rows.push(TicketRow::Section(TicketSection::Description));
        if has_comments {
            rows.push(TicketRow::Section(TicketSection::Comments));
        }
        rows
    }
}

/// A review thread or failed job opened in full, in the Merge requests view
/// or the ticket detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemView {
    /// A thread with all its replies.
    Thread { index: usize, scroll: u16 },
    /// A failed job's log; `from_bottom` counts rows up from its end, where
    /// the error usually is.
    Job { index: usize, from_bottom: u16 },
}

impl ItemView {
    pub fn index(self) -> usize {
        match self {
            Self::Thread { index, .. } | Self::Job { index, .. } => index,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelSection {
    Description,
    Threads,
    Jobs,
}

/// A row the cursor can be on in the merge request side panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelRow {
    /// A section header; Enter folds or unfolds it.
    Section(PanelSection),
    /// An image of the description, by its position there.
    Image(usize),
    /// An index into `GitlabState::selected_items`.
    Item(usize),
}

/// Folded side panel sections. Description and threads start folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Folds {
    pub description: bool,
    pub threads: bool,
    pub jobs: bool,
}

impl Default for Folds {
    fn default() -> Self {
        Self {
            description: true,
            threads: true,
            jobs: false,
        }
    }
}

impl Folds {
    pub fn folded(&self, section: PanelSection) -> bool {
        match section {
            PanelSection::Description => self.description,
            PanelSection::Threads => self.threads,
            PanelSection::Jobs => self.jobs,
        }
    }

    pub fn set(&mut self, section: PanelSection, folded: bool) {
        match section {
            PanelSection::Description => self.description = folded,
            PanelSection::Threads => self.threads = folded,
            PanelSection::Jobs => self.jobs = folded,
        }
    }
}

/// Something to pick in a merge request's side panel: its open review
/// threads, then its failed jobs.
#[derive(Debug, Clone, Copy)]
pub enum ReviewItem<'a> {
    Thread(&'a MergeRequest, &'a ReviewThread),
    Job(&'a MergeRequest, &'a FailedJob),
}

impl GitlabState {
    /// My open merge requests, the ones waiting for my review, the ones I
    /// already approved, and the ones I requested changes on that nobody
    /// answered yet. GitLab keeps listing a merge request as
    /// review-requested after I give my verdict, so the verdict is what
    /// separates the last three.
    pub fn my_lists(&self) -> [Vec<&MergeRequest>; 4] {
        let open =
            |mr: &&MergeRequest| mr.state == MrState::Opened && !self.ignored.contains_key(&mr.id);
        let approved_by_me = |mr: &MergeRequest| {
            self.me
                .as_ref()
                .is_some_and(|me| mr.approved_by.contains(&me.username))
        };
        let mut authored: Vec<&MergeRequest> = self
            .mrs
            .values()
            .filter(open)
            .filter(|mr| mr.authored_by_me)
            .collect();
        let (mut approved, waiting): (Vec<&MergeRequest>, Vec<&MergeRequest>) = self
            .mrs
            .values()
            .filter(open)
            .filter(|mr| mr.review_requested && !mr.authored_by_me)
            .partition(|mr| approved_by_me(mr));
        let (mut for_update, mut waiting): (Vec<&MergeRequest>, Vec<&MergeRequest>) = waiting
            .into_iter()
            .partition(|mr| mr.my_review == MyReview::ChangesRequested);
        for list in [&mut authored, &mut waiting, &mut approved, &mut for_update] {
            list.sort_by_key(|mr| std::cmp::Reverse(mr.updated_at));
        }
        [authored, waiting, approved, for_update]
    }

    /// Teammates' merge requests that are ready for review (out of draft)
    /// and still short of approvals, leaving out the ones `listed` already.
    pub fn team_needing_approval(&self, listed: &[&MergeRequest]) -> Vec<&MergeRequest> {
        let mut team: Vec<&MergeRequest> = self
            .team
            .iter()
            .filter_map(|id| self.mrs.get(id))
            .filter(|mr| {
                mr.state == MrState::Opened
                    && !self.ignored.contains_key(&mr.id)
                    && !mr.draft
                    && !mr.partial
                    && !mr.approved
                    && !mr.authored_by_me
                    && !listed.iter().any(|other| other.id == mr.id)
            })
            .collect();
        team.sort_by_key(|mr| std::cmp::Reverse(mr.updated_at));
        team
    }

    /// The Merge requests view's sections, in display order.
    pub fn sections(&self) -> Vec<(String, Vec<&MergeRequest>)> {
        let [authored, waiting, approved, for_update] = self.my_lists();
        let listed: Vec<&MergeRequest> = authored
            .iter()
            .chain(&waiting)
            .chain(&approved)
            .chain(&for_update)
            .copied()
            .collect();
        let team = self.team_needing_approval(&listed);
        let mut sections = Vec::new();
        let mut merged: Vec<&MergeRequest> = self
            .merged
            .iter()
            .filter(|mr| !self.ignored.contains_key(&mr.id))
            .collect();
        merged.sort_by_key(|mr| std::cmp::Reverse(mr.merged_at));
        if let Some((id, key)) = &self.pinned
            && !listed
                .iter()
                .chain(&team)
                .chain(&merged)
                .any(|mr| mr.id == *id)
            && let Some(mr) = self.get(id)
        {
            sections.push((format!("Opened from {key}"), vec![mr]));
        }
        sections.push(("My merge requests".to_owned(), authored));
        sections.push(("Waiting for my review".to_owned(), waiting));
        sections.push(("Waiting for update".to_owned(), for_update));
        sections.push(("Approved by me".to_owned(), approved));
        sections.push((TEAM_SECTION.to_owned(), team));
        if self.by_project {
            // A stable sort keeps the most recent first within each project,
            // and rows() follows the same order, so the cursor matches.
            for (_, mrs) in &mut sections {
                mrs.sort_by(|a, b| a.project.cmp(&b.project));
            }
            // The latest merge stays on top: projects in the order of their
            // latest merge, which `merged` already lists first.
            let mut order: Vec<&str> = Vec::new();
            for mr in &merged {
                if !order.contains(&mr.project.as_str()) {
                    order.push(&mr.project);
                }
            }
            merged.sort_by_key(|mr| order.iter().position(|p| *p == mr.project));
        }
        sections.push(("Recently merged".to_owned(), merged));
        if let Some(mut filter) = self.filter.matcher() {
            for (_, mrs) in &mut sections {
                mrs.retain(|mr| {
                    filter.matches_text(&format!(
                        "{} {} {} {} {}",
                        mr.reference(),
                        mr.title,
                        mr.project,
                        mr.author.name,
                        mr.source_branch
                    ))
                });
            }
        }
        sections
    }

    /// Rows the cursor can be on: every merge request, plus "load more"
    /// after the merged ones while GitLab has more.
    pub fn row_count(&self) -> usize {
        self.rows().len() + usize::from(self.merged_more)
    }

    pub fn on_load_more(&self) -> bool {
        self.merged_more && self.cursor == self.rows().len()
    }

    pub fn rows(&self) -> Vec<&MergeRequest> {
        self.sections()
            .into_iter()
            .flat_map(|(_, mrs)| mrs)
            .collect()
    }

    pub fn selected(&self) -> Option<&MergeRequest> {
        self.rows().get(self.cursor).copied()
    }

    /// What the cursor is on, by identity rather than by row.
    pub fn selection(&self) -> Option<Selection> {
        if self.on_load_more() {
            return Some(Selection::LoadMore);
        }
        self.selected().map(|mr| Selection::Mr(mr.id.clone()))
    }

    /// Puts the cursor back on `before` after the rows changed (a sync,
    /// more merged ones, regrouping). When that merge request is gone, the
    /// cursor keeps its row and the side panel, which showed it, closes.
    /// The cursor on `id`, dropping the `/` filter when that hides it.
    pub fn select_mr(&mut self, id: &MrId) {
        let shown = |gitlab: &Self| gitlab.rows().iter().any(|mr| mr.id == *id);
        if self.filter != ListFilter::Off && !shown(self) {
            tracing::debug!(%id, "merge request filter dropped: it hid the one opened");
            self.filter = ListFilter::Off;
        }
        self.reselect(Some(Selection::Mr(id.clone())));
    }

    pub fn reselect(&mut self, before: Option<Selection>) {
        let rows = self.rows();
        let found = match &before {
            Some(Selection::Mr(id)) => rows.iter().position(|mr| mr.id == *id),
            Some(Selection::LoadMore) => self.merged_more.then_some(rows.len()),
            None => None,
        };
        match found {
            Some(row) => self.cursor = row,
            None => {
                self.cursor = self.cursor.min(self.row_count().saturating_sub(1));
                if before.is_some() && self.selection() != before {
                    self.pane = MrPane::List;
                }
            }
        }
    }

    pub fn detail(&self, id: &MrId) -> Option<&DetailState> {
        self.details.get(id).map(|(_, state)| state)
    }

    /// Any merge request Kanso lists: synced, merged (fetched apart, also
    /// from projects that are not watched) or partial.
    /// Every project a known merge request or Jira link is in, sorted.
    pub fn projects(&self) -> Vec<String> {
        let ids = self
            .mrs
            .keys()
            .chain(self.partial.keys())
            .chain(self.searched.keys())
            .chain(self.merged.iter().map(|mr| &mr.id))
            .chain(self.jira_links.values().flatten().map(|link| &link.id));
        let projects: std::collections::BTreeSet<&str> = ids
            .filter_map(|id| id.0.rsplit_once('!').map(|(project, _)| project))
            .collect();
        projects.into_iter().map(str::to_owned).collect()
    }

    /// A merge request named as `group/api!4`, or as `api!4` or `!4` when
    /// only one known merge request fits.
    pub fn find(&self, reference: &str) -> Option<MrId> {
        let (project, iid) = reference.rsplit_once('!')?;
        let iid: u64 = iid.parse().ok()?;
        let full = MrId::new(project, iid);
        if self.get(&full).is_some() {
            return Some(full);
        }
        let fits = |id: &&MrId| {
            id.0.rsplit_once('!').is_some_and(|(path, number)| {
                number.parse() == Ok(iid)
                    && (project.is_empty() || path.ends_with(&format!("/{project}")))
            })
        };
        let found: std::collections::BTreeSet<&MrId> = self
            .mrs
            .keys()
            .chain(self.partial.keys())
            .chain(self.searched.keys())
            .chain(self.merged.iter().map(|mr| &mr.id))
            .filter(fits)
            .collect();
        match found.len() {
            1 => found.into_iter().next().cloned(),
            _ => None,
        }
    }

    pub fn get(&self, id: &MrId) -> Option<&MergeRequest> {
        self.mrs
            .get(id)
            .or_else(|| self.merged.iter().find(|mr| mr.id == *id))
            .or_else(|| self.partial.get(id))
            .or_else(|| self.searched.get(id))
    }

    /// Every copy of a merge request across the lists that hold it, to
    /// change all at once (an assignee set now, before the next sync).
    pub fn all_mut(&mut self, id: &MrId) -> Vec<&mut MergeRequest> {
        let mut out: Vec<&mut MergeRequest> = Vec::new();
        out.extend(self.mrs.get_mut(id));
        out.extend(self.merged.iter_mut().filter(|mr| mr.id == *id));
        out.extend(self.partial.get_mut(id));
        out.extend(self.searched.get_mut(id));
        out
    }

    /// Ids Jira links that GitLab should fetch even when they are in a
    /// project Kanso does not watch.
    pub fn jira_referenced(&self) -> Vec<MrId> {
        let mut ids: Vec<MrId> = self
            .jira_links
            .values()
            .flatten()
            .map(|r| r.id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }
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
    /// Keys of the expanded lanes, lane after lane.
    pub keys: Vec<IssueKey>,
    /// Where each lane of `BoardView::lanes` starts in `keys`; a collapsed
    /// lane is an empty range.
    pub starts: Vec<usize>,
    pub row: usize,
}

impl ColumnView {
    pub fn lane_range(&self, lane: usize) -> Range<usize> {
        let start = self.starts.get(lane).copied().unwrap_or(self.keys.len());
        let end = self
            .starts
            .get(lane + 1)
            .copied()
            .unwrap_or(self.keys.len());
        start..end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneKind {
    /// The first lane, without a title of its own: it sits right under
    /// the column names and cannot be folded.
    Main,
    /// One assignee's tickets, in the All scope per person.
    Person,
    Unassigned,
    Backlog,
}

/// A horizontal band of the board. Every lane after the first is drawn
/// below a divider carrying its title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    pub kind: LaneKind,
    /// Stays the same across syncs, for keeping the cursor on its title.
    pub id: String,
    pub title: String,
    pub collapsed: bool,
    /// Tickets in the lane across all columns, also when collapsed.
    pub total: usize,
    /// Shown on the divider when the lane cannot be filled.
    pub warning: Option<String>,
}

impl Lane {
    /// Every lane but the main one has a title line, which the cursor can
    /// be on and `Enter` folds.
    pub fn titled(&self) -> bool {
        self.kind != LaneKind::Main
    }
}

/// Where the board's cursor is: on a card (the column's `row`), or on the
/// title line of a lane, by its id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BoardCursor {
    #[default]
    Card,
    Lane(String),
}

/// A place the cursor can go to in a column, top to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardStop {
    /// The title line of lane `n`.
    Lane(usize),
    /// The card at this row of the column.
    Card(usize),
}

#[derive(Debug, Default)]
pub struct BoardView {
    pub columns: Vec<ColumnView>,
    pub col: usize,
    pub lanes: Vec<Lane>,
    pub cursor: BoardCursor,
}

impl BoardView {
    pub fn selected_key(&self) -> Option<&IssueKey> {
        if self.cursor != BoardCursor::Card {
            return None;
        }
        let column = self.columns.get(self.col)?;
        column.keys.get(column.row)
    }

    /// The lane whose title the cursor is on.
    pub fn selected_lane(&self) -> Option<&Lane> {
        match &self.cursor {
            BoardCursor::Lane(id) => self.lanes.iter().find(|lane| lane.id == *id),
            BoardCursor::Card => None,
        }
    }

    /// The current column's stops: each lane's title, then its cards.
    pub fn stops(&self) -> Vec<BoardStop> {
        let Some(column) = self.columns.get(self.col) else {
            return vec![];
        };
        let mut stops = Vec::new();
        for (index, lane) in self.lanes.iter().enumerate() {
            if lane.titled() {
                stops.push(BoardStop::Lane(index));
            }
            stops.extend(column.lane_range(index).map(BoardStop::Card));
        }
        stops
    }

    /// Where the cursor is among `stops`; `None` in a column without cards.
    pub fn stop(&self) -> Option<usize> {
        let stops = self.stops();
        match &self.cursor {
            BoardCursor::Lane(id) => {
                let lane = self.lanes.iter().position(|lane| lane.id == *id)?;
                stops.iter().position(|s| *s == BoardStop::Lane(lane))
            }
            BoardCursor::Card => {
                let row = self.columns.get(self.col)?.row;
                stops.iter().position(|s| *s == BoardStop::Card(row))
            }
        }
    }

    pub fn go(&mut self, stop: BoardStop) {
        match stop {
            BoardStop::Lane(index) => {
                if let Some(lane) = self.lanes.get(index) {
                    self.cursor = BoardCursor::Lane(lane.id.clone());
                }
            }
            BoardStop::Card(row) => {
                if let Some(column) = self.columns.get_mut(self.col) {
                    column.row = row;
                }
                self.cursor = BoardCursor::Card;
            }
        }
    }
}

#[derive(Debug)]
pub struct State {
    pub view: View,
    pub me: Option<Me>,
    pub layout: Option<BoardLayout>,
    pub issues: HashMap<IssueKey, Issue>,
    pub scope: Scope,
    pub sprints: Vec<Sprint>,
    pub team: Option<String>,
    /// Limit the board to the team's sprints; toggled with `S`.
    pub team_only: bool,
    /// Configured name of the team's backlog sprint.
    pub backlog_name: Option<String>,
    /// `[claude] models`, what `C` offers.
    pub claude_models: Vec<String>,
    /// That sprint as found on the board by the last sync.
    pub backlog: Option<Sprint>,
    pub lane_prefs: LanePrefs,
    pub board: BoardView,
    pub preview: bool,
    pub filter: ListFilter,
    /// The ticket detail, while it is open; `None` shows the board.
    pub detail: Option<TicketDetail>,
    /// Tickets that are not on the board, fetched when first opened.
    pub outside: HashMap<IssueKey, Loadable<Issue>>,
    pub sync: SyncStatus,
    pub gitlab: GitlabState,
    pub repos: Vec<RepoConfig>,
    /// GitLab project (`group/name`) to the name of the repo that checks it out.
    pub repo_projects: HashMap<String, String>,
    pub sessions: Sessions,
    /// tmux window and pane ids that currently exist.
    pub tmux_live: HashSet<String>,
    /// The labels of what Claude is starting for with the view staying.
    pub starting: HashSet<String>,
    pub modal: Option<Modal>,
    pub notice: Option<Notice>,
    /// Per ticket: the status the transitions were fetched for, and them.
    pub transitions: HashMap<IssueKey, (String, Loadable<Vec<Transition>>)>,
    /// Per ticket: its `updated` time when the comments were fetched, and
    /// them. A new comment changes `updated`, which fetches them again.
    pub comments: HashMap<IssueKey, (Timestamp, Loadable<Comments>)>,
    /// Images in ticket descriptions, by their attachment URL. Jira's, kept
    /// apart from GitLab's in `GitlabState::images` since they fetch differently.
    pub ticket_images: HashMap<String, Loadable<ImageData>>,
    /// Chats with Claude, by the key of their session.
    pub chats: HashMap<IssueKey, Chat>,
    pub pending_moves: HashMap<IssueKey, PendingMove>,
    pub pending_assigns: HashMap<IssueKey, PendingAssign>,
    pub pending_sprints: HashMap<IssueKey, PendingSprint>,
    /// An `H` or `L` waiting for the transitions of its ticket to load.
    pub queued_step: Option<(IssueKey, Direction)>,
    /// Which syncs notify: the first live one of each only sets the baseline,
    /// so starting Kanso does not replay what happened while it was closed.
    pub armed: Armed,
    /// Read from the config file each time the screen opens without
    /// unsaved changes.
    pub settings: Loadable<SettingsView>,
    pub ticket_folds: TicketFolds,
    pub keymap: super::keymap::Keymap,
    pub dashboard: DashboardView,
    pub claude_view: ClaudeView,
    /// Claude Code processes running that Kanso did not start.
    pub other_sessions: Vec<crate::domain::OtherSession>,
    pub local_sessions: LocalIndex,
    /// What the Claude sessions running in tmux are doing, by session id.
    pub claude: HashMap<String, crate::claude::transcript::Activity>,
    /// The model and effort of each Claude session, by session id; kept when
    /// a later read of the transcript's tail does not show them.
    pub session_models: HashMap<String, crate::claude::transcript::Model>,
    /// Tickets set aside with `i`; the merge requests are in `GitlabState`.
    pub ignored_tickets: BTreeMap<IssueKey, Ignored>,
    /// What the palette was last used on, the latest first.
    pub palette_recents: Vec<super::palette::Target>,
    pub slack: Slack,
    pub slack_view: SlackView,
    pub outlook: Outlook,
    pub outlook_view: OutlookView,
    pub sentry: Sentry,
    pub sentry_view: SentryView,
    pub mail: Mail,
    pub summary: Summary,
    pub mail_view: MailView,
    pub notifications: NotificationsView,
    /// The board's project and the issue types it can create, for the
    /// palette's create commands; fetched when the palette first opens.
    pub create_types: Option<(String, Loadable<Vec<crate::domain::issue::IssueType>>)>,
    pub spinner: usize,
    pub dirty: bool,
    pub quit: bool,
    /// With `quit`: start again once quit.
    pub restart: bool,
    /// Where keys took you, for going back and forward.
    pub history: super::history::History,
    /// `quit` only closes the terminal, leaving Kanso behind its tray icon;
    /// a quit asked from the tray, a signal or the palette clears it.
    pub quit_to_tray: bool,
}

impl State {
    /// Whether `view` is in the tabs: Slack, Outlook, Sentry and Mail only
    /// while turned on (set up, even if failing, so the error shows).
    pub fn shows(&self, view: View) -> bool {
        match view {
            View::Slack => !matches!(self.slack, Slack::Off),
            View::Outlook => !matches!(self.outlook, Outlook::Off),
            View::Sentry => !matches!(self.sentry, Sentry::Off),
            View::Mail => !matches!(self.mail, Mail::Off),
            View::Dashboard
            | View::Board
            | View::MergeRequests
            | View::Claude
            | View::Notifications
            | View::Settings => true,
        }
    }

    /// The tabs, in order; position + 1 is the Alt+number shortcut.
    pub fn views(&self) -> Vec<View> {
        View::ALL.into_iter().filter(|v| self.shows(*v)).collect()
    }

    /// Its Alt+number: the tabs shown counted from 1, except Settings,
    /// which is always 9.
    pub fn view_number(&self, view: View) -> Option<usize> {
        if view == View::Settings {
            return Some(SETTINGS_NUMBER);
        }
        self.views()
            .iter()
            .filter(|v| **v != View::Settings)
            .position(|v| *v == view)
            .and_then(number_of)
    }

    pub fn view_at(&self, number: usize) -> Option<View> {
        if number == SETTINGS_NUMBER {
            return Some(View::Settings);
        }
        self.views()
            .into_iter()
            .filter(|v| *v != View::Settings)
            .enumerate()
            .find(|(at, _)| number_of(*at) == Some(number))
            .map(|(_, view)| view)
    }

    /// The tab `by` places from the current one, wrapping around (`[`
    /// and `]`).
    pub fn step_view(&self, by: isize) -> View {
        let views = self.views();
        let at = views.iter().position(|v| *v == self.view).unwrap_or(0) as isize;
        views[(at + by).rem_euclid(views.len() as isize) as usize]
    }

    pub fn new(scope: Scope) -> Self {
        Self {
            view: View::Board,
            me: None,
            layout: None,
            issues: HashMap::new(),
            scope,
            sprints: Vec::new(),
            team: None,
            team_only: true,
            backlog_name: None,
            claude_models: crate::config::ClaudeConfig::default().models,
            backlog: None,
            lane_prefs: LanePrefs::default(),
            board: BoardView::default(),
            preview: false,
            filter: ListFilter::Off,
            detail: None,
            outside: HashMap::new(),
            sync: SyncStatus::default(),
            gitlab: GitlabState::default(),
            repos: Vec::new(),
            repo_projects: HashMap::new(),
            sessions: Sessions::default(),
            tmux_live: HashSet::new(),
            starting: HashSet::new(),
            modal: None,
            notice: None,
            transitions: HashMap::new(),
            comments: HashMap::new(),
            ticket_images: HashMap::new(),
            chats: HashMap::new(),
            pending_moves: HashMap::new(),
            pending_assigns: HashMap::new(),
            pending_sprints: HashMap::new(),
            queued_step: None,
            armed: Armed::default(),
            settings: Loadable::Loading,
            ticket_folds: TicketFolds::default(),
            keymap: Default::default(),
            dashboard: DashboardView::default(),
            claude_view: ClaudeView::default(),
            other_sessions: Vec::new(),
            local_sessions: LocalIndex::default(),
            claude: HashMap::new(),
            session_models: HashMap::new(),
            ignored_tickets: BTreeMap::new(),
            palette_recents: Vec::new(),
            slack: Slack::Off,
            slack_view: SlackView::default(),
            outlook: Outlook::Off,
            outlook_view: OutlookView::default(),
            sentry: Sentry::Off,
            sentry_view: SentryView::default(),
            mail: Mail::Off,
            summary: Summary::Off,
            mail_view: MailView::default(),
            notifications: NotificationsView::default(),
            create_types: None,
            spinner: 0,
            dirty: true,
            quit: false,
            restart: false,
            quit_to_tray: false,
            history: super::history::History::default(),
        }
    }

    /// Moves the board cursor to `key`. False when the ticket is not on the
    /// board as currently filtered.
    pub fn select(&mut self, key: &IssueKey) -> bool {
        for (index, column) in self.board.columns.iter_mut().enumerate() {
            if let Some(row) = column.keys.iter().position(|k| k == key) {
                column.row = row;
                self.board.col = index;
                self.board.cursor = BoardCursor::Card;
                return true;
            }
        }
        false
    }

    pub fn focus(&self) -> Focus {
        if matches!(self.list_filter(), Some(ListFilter::Typing(_))) {
            return Focus::Filter(self.view);
        }
        match (self.view, &self.detail) {
            (View::Dashboard, _) if self.dashboard_panel_open() => Focus::Mr(self.gitlab.pane),
            (View::Dashboard, _) => Focus::Dashboard,
            (View::Settings, _) => Focus::Settings(match &self.settings {
                Loadable::Ready(settings) => settings.pane.focus(),
                _ => SettingsFocus::List,
            }),
            (View::MergeRequests, _) => Focus::Mr(self.gitlab.pane),
            (View::Notifications, _) => Focus::Notifications,
            (View::Claude, _) => Focus::Claude(match self.claude_view.pane {
                ClaudePane::List => ClaudeFocus::List,
                ClaudePane::Opening {
                    side: Side::Sidebar,
                    ..
                }
                | ClaudePane::Shown {
                    side: Side::Sidebar,
                    ..
                } => ClaudeFocus::Sidebar,
                ClaudePane::Opening { .. } | ClaudePane::Shown { .. } => ClaudeFocus::Session,
            }),
            (View::Slack, _) => Focus::Slack(match &self.slack_view.pane {
                SlackPane::List => SlackFocus::List,
                SlackPane::Image { .. } => SlackFocus::Image,
                pane if pane.reading().is_some_and(|r| r.keys == KeysIn::Box) => {
                    SlackFocus::Writing
                }
                SlackPane::Conversation { .. } => SlackFocus::Conversation,
                SlackPane::Thread { .. } => SlackFocus::Thread,
            }),
            (View::Outlook, _) => Focus::Outlook(match self.outlook_view.pane {
                OutlookPane::List if self.outlook_view.layout == OutlookLayout::Grid => {
                    OutlookFocus::Grid
                }
                OutlookPane::List => OutlookFocus::List,
                OutlookPane::Event { .. } => OutlookFocus::Event,
            }),
            (View::Mail, _) => Focus::Mail(match self.mail_view.pane {
                MailPane::List => MailFocus::List,
                MailPane::Thread { .. } => MailFocus::Thread,
            }),
            (View::Sentry, _) => Focus::Sentry(match self.sentry_view.pane {
                SentryPane::List => SentryFocus::List,
                SentryPane::Detail { .. } => SentryFocus::Detail,
            }),
            (View::Board, Some(detail)) => Focus::Ticket(detail.pane),
            (View::Board, None) => Focus::Board,
        }
    }

    /// The ticket what has the keys is about, for `Y`: the one selected,
    /// the selected merge request's, or the selected Claude session's.
    pub fn ticket_in_view(&self) -> Option<IssueKey> {
        self.ticket_for(self.focus())
    }

    fn ticket_for(&self, focus: Focus) -> Option<IssueKey> {
        let of_key = |key: &IssueKey| {
            if key.0.contains('!') {
                self.ticket_of(&MrId(key.0.clone())).cloned()
            } else {
                Some(key.clone()).filter(|key| !key.is_chat())
            }
        };
        match focus {
            Focus::Filter(view) => self.ticket_for(view.list_focus()),
            Focus::Mr(_) => self.ticket_of(&self.gitlab.selected()?.id).cloned(),
            Focus::Dashboard => match super::dashboard::selected(self)?.subject {
                super::dashboard::Subject::Mr(id) => self.ticket_of(&id).cloned(),
                super::dashboard::Subject::Ticket(key) => Some(key),
            },
            Focus::Board | Focus::Ticket(_) => self.selected_key().cloned(),
            Focus::Slack(_) => super::slack_view::ticket_in_view(self),
            Focus::Sentry(_) => {
                let issue = super::sentry_view::selected(self)?;
                Some(self.sentry_tickets(issue).first()?.key.clone())
            }
            Focus::Mail(_) => None,
            Focus::Notifications => super::notifications_view::ticket_in_view(self),
            Focus::Claude(ClaudeFocus::List | ClaudeFocus::Sidebar) => {
                use super::claude_view::{Row, cursor, rows};
                let rows = rows(self, jiff::Timestamp::now());
                match rows.get(cursor(self, &rows)?)? {
                    Row::Session { session, .. } => of_key(&session.key),
                    Row::Other(other) => other.ticket.clone(),
                    Row::NewChat
                    | Row::OthersTitle { .. }
                    | Row::FinishedTitle { .. }
                    | Row::Found { .. }
                    | Row::Indexing => None,
                }
            }
            Focus::Claude(ClaudeFocus::Session) | Focus::Settings(_) | Focus::Outlook(_) => None,
        }
    }

    /// A ticket's address in Jira: its own, or one made from another
    /// ticket's for one Kanso has not loaded (an MR's ticket off the board).
    pub fn ticket_url(&self, key: &IssueKey) -> Option<String> {
        if let Some(issue) = self.issue(key) {
            return Some(issue.url.clone());
        }
        let host = self
            .issues
            .values()
            .find_map(|issue| issue.url.split_once("/browse/"))?
            .0;
        Some(format!("{host}/browse/{key}"))
    }

    /// The merge request what has the keys is about, for `O` and `y`: the
    /// one selected, the one a selected thread or failed job belongs to,
    /// or the first of the selected ticket's or Claude session's ticket.
    pub fn mr_in_view(&self) -> Option<&MergeRequest> {
        self.mr_for(self.focus())
    }

    fn mr_for(&self, focus: Focus) -> Option<&MergeRequest> {
        let first_of = |key: &IssueKey| self.linked_mrs(key).into_iter().next();
        let of_key = |key: &IssueKey| {
            if key.0.contains('!') {
                self.gitlab.get(&MrId(key.0.clone()))
            } else {
                first_of(key)
            }
        };
        match focus {
            Focus::Filter(view) => self.mr_for(view.list_focus()),
            Focus::Mr(_) => self.gitlab.selected(),
            Focus::Dashboard => match super::dashboard::selected(self)?.subject {
                super::dashboard::Subject::Mr(id) => self.gitlab.get(&id),
                super::dashboard::Subject::Ticket(key) => first_of(&key),
            },
            Focus::Board => first_of(self.selected_key()?),
            Focus::Slack(_) => super::slack_view::mr_in_view(self),
            Focus::Sentry(_) => {
                let issue = super::sentry_view::selected(self)?;
                self.sentry_mrs(issue).into_iter().next()
            }
            Focus::Mail(_) => None,
            Focus::Notifications => super::notifications_view::mr_in_view(self),
            Focus::Ticket(pane) => {
                let key = self.selected_key()?;
                let index = match pane {
                    TicketPane::Picking { cursor } => match self.ticket_rows(key).get(cursor) {
                        Some(TicketRow::Item(index)) => Some(*index),
                        _ => None,
                    },
                    TicketPane::Item(view) => Some(view.index()),
                    TicketPane::Ticket | TicketPane::Chat => None,
                };
                match index.and_then(|index| self.ticket_items(key).get(index).copied()) {
                    Some(ReviewItem::Thread(mr, _) | ReviewItem::Job(mr, _)) => Some(mr),
                    None => first_of(key),
                }
            }
            Focus::Claude(ClaudeFocus::List | ClaudeFocus::Sidebar) => {
                use super::claude_view::{Row, cursor, rows};
                let rows = rows(self, jiff::Timestamp::now());
                match rows.get(cursor(self, &rows)?)? {
                    Row::Session { session, .. } => of_key(&session.key),
                    Row::Other(other) => first_of(other.ticket.as_ref()?),
                    Row::NewChat
                    | Row::OthersTitle { .. }
                    | Row::FinishedTitle { .. }
                    | Row::Found { .. }
                    | Row::Indexing => None,
                }
            }
            Focus::Claude(ClaudeFocus::Session) | Focus::Settings(_) | Focus::Outlook(_) => None,
        }
    }

    /// The `/` filter of the list the view shows, while that list has the
    /// keys: nothing is open beside or over it.
    pub fn list_filter(&self) -> Option<&ListFilter> {
        match self.view {
            View::Board => self.detail.is_none().then_some(&self.filter),
            View::Dashboard => (!self.dashboard_panel_open()).then_some(&self.dashboard.filter),
            View::MergeRequests => {
                (self.gitlab.pane == MrPane::List).then_some(&self.gitlab.filter)
            }
            // Also the list beside an open session, while it has the keys.
            View::Claude => matches!(
                self.claude_view.pane,
                ClaudePane::List
                    | ClaudePane::Opening {
                        side: Side::Sidebar,
                        ..
                    }
                    | ClaudePane::Shown {
                        side: Side::Sidebar,
                        ..
                    }
            )
            .then_some(&self.claude_view.filter),
            View::Slack => {
                (self.slack_view.pane == SlackPane::List).then_some(&self.slack_view.filter)
            }
            View::Outlook => Some(&self.outlook_view.filter),
            View::Sentry => {
                (self.sentry_view.pane == SentryPane::List).then_some(&self.sentry_view.filter)
            }
            View::Mail => (self.mail_view.pane == MailPane::List).then_some(&self.mail_view.filter),
            View::Notifications => Some(&self.notifications.filter),
            View::Settings => match &self.settings {
                Loadable::Ready(settings) if settings.pane == SettingsPane::List => {
                    Some(&settings.filter)
                }
                _ => None,
            },
        }
    }

    pub fn list_filter_mut(&mut self) -> Option<&mut ListFilter> {
        self.list_filter()?;
        Some(match self.view {
            View::Board => &mut self.filter,
            View::Dashboard => &mut self.dashboard.filter,
            View::MergeRequests => &mut self.gitlab.filter,
            View::Claude => &mut self.claude_view.filter,
            View::Slack => &mut self.slack_view.filter,
            View::Outlook => &mut self.outlook_view.filter,
            View::Sentry => &mut self.sentry_view.filter,
            View::Mail => &mut self.mail_view.filter,
            View::Notifications => &mut self.notifications.filter,
            View::Settings => match &mut self.settings {
                Loadable::Ready(settings) => &mut settings.filter,
                _ => return None,
            },
        })
    }

    /// Tickets that mention a Sentry issue: in their summary, description
    /// or loaded comments.
    pub fn sentry_tickets(&self, issue: &crate::domain::sentry::SentryIssue) -> Vec<&Issue> {
        let mut found: Vec<&Issue> = self
            .issues
            .values()
            .filter(|ticket| self.ticket_names(ticket, issue))
            .collect();
        found.sort_by_key(|ticket| std::cmp::Reverse(ticket.updated));
        found
    }

    /// Merge requests that name a Sentry issue in their title, branch or
    /// description, open ones first; and the merge requests of the tickets
    /// that do.
    pub fn sentry_mrs(&self, issue: &crate::domain::sentry::SentryIssue) -> Vec<&MergeRequest> {
        let mut found: Vec<&MergeRequest> = self
            .gitlab
            .mrs
            .values()
            .filter(|mr| mr_names(mr, issue))
            .collect();
        for ticket in self.sentry_tickets(issue) {
            for mr in self.linked_mrs(&ticket.key) {
                if !found.iter().any(|m| m.id == mr.id) {
                    found.push(mr);
                }
            }
        }
        found.sort_by_key(|mr| {
            (
                mr.state != MrState::Opened,
                std::cmp::Reverse(mr.updated_at),
            )
        });
        found
    }

    fn ticket_names(&self, ticket: &Issue, issue: &crate::domain::sentry::SentryIssue) -> bool {
        issue.mentioned_in(&ticket.summary)
            || issue.mentioned_in(&ticket.description_md)
            || matches!(
                self.comments.get(&ticket.key),
                Some((_, Loadable::Ready(comments)))
                    if comments.latest.iter().any(|c| issue.mentioned_in(&c.body_md))
            )
    }

    /// The Sentry issues a ticket is linked to: named in it, or in one of
    /// its merge requests.
    pub fn sentry_of_ticket(&self, key: &IssueKey) -> Vec<&crate::domain::sentry::SentryIssue> {
        let Some(on) = self.sentry.on() else {
            return vec![];
        };
        let ticket = self.issue(key);
        let mrs = self.linked_mrs(key);
        on.issues()
            .iter()
            .filter(|issue| {
                ticket.is_some_and(|t| self.ticket_names(t, issue))
                    || mrs.iter().any(|mr| mr_names(mr, issue))
            })
            .collect()
    }

    /// The Sentry issues a merge request is linked to: named in it, or in
    /// its ticket.
    pub fn sentry_of_mr(&self, mr: &MergeRequest) -> Vec<&crate::domain::sentry::SentryIssue> {
        let Some(on) = self.sentry.on() else {
            return vec![];
        };
        let ticket = self.ticket_of(&mr.id).and_then(|key| self.issue(key));
        on.issues()
            .iter()
            .filter(|issue| {
                mr_names(mr, issue) || ticket.is_some_and(|t| self.ticket_names(t, issue))
            })
            .collect()
    }

    /// See `DashboardView::panel`.
    pub fn dashboard_panel_open(&self) -> bool {
        self.dashboard.panel.as_ref().is_some_and(|id| {
            self.gitlab.pane != MrPane::List
                && self.gitlab.selected().is_some_and(|mr| mr.id == *id)
        })
    }

    pub fn mode(&self) -> Mode {
        if self.detail.is_some() {
            Mode::Detail
        } else {
            Mode::Board
        }
    }

    /// Opens the ticket detail at its top: on `opened`, a ticket the board
    /// does not show, or on the board's cursor.
    pub fn open_detail(&mut self, opened: Option<IssueKey>) {
        self.detail = Some(TicketDetail {
            opened,
            ..TicketDetail::default()
        });
    }

    /// The ticket the detail shows that is not on the board, if any.
    pub fn opened(&self) -> Option<&IssueKey> {
        self.detail.as_ref()?.opened.as_ref()
    }

    /// The ticket being worked with: the opened one, else the board's cursor.
    pub fn selected_key(&self) -> Option<&IssueKey> {
        self.opened().or_else(|| self.board.selected_key())
    }

    pub fn selected_issue(&self) -> Option<&Issue> {
        self.selected_key().and_then(|key| self.issue(key))
    }

    /// A ticket on the board or one fetched from outside it.
    pub fn issue(&self, key: &IssueKey) -> Option<&Issue> {
        self.issues
            .get(key)
            .or_else(|| match self.outside.get(key) {
                Some(Loadable::Ready(issue)) => Some(issue),
                _ => None,
            })
    }

    /// Back from the ticket detail to the board.
    pub fn close_detail(&mut self) {
        self.detail = None;
    }

    /// Ids of the team's active sprints while the team filter is on. `None`
    /// means "do not filter", which includes the case where no active sprint
    /// matches the team: an empty board would hide that something is off.
    pub fn team_sprint_ids(&self) -> Option<HashSet<u64>> {
        let team = self.team.as_deref().filter(|_| self.team_only)?;
        let ids: HashSet<u64> = self
            .sprints
            .iter()
            .filter(|s| s.belongs_to(team))
            .map(|s| s.id)
            .collect();
        (!ids.is_empty()).then_some(ids)
    }

    /// The active sprint a backlog ticket is taken into: the team's, or the
    /// board's without a team; the newest one when there are several.
    pub fn current_sprint(&self) -> Option<&Sprint> {
        let team: Vec<&Sprint> = match self.team.as_deref() {
            Some(team) => self.sprints.iter().filter(|s| s.belongs_to(team)).collect(),
            None => vec![],
        };
        let candidates = if team.is_empty() {
            self.sprints.iter().collect()
        } else {
            team
        };
        candidates.into_iter().max_by_key(|s| s.id)
    }

    /// Everything set aside with `i`, the most recent first.
    pub fn ignored(&self) -> Vec<&Ignored> {
        let mut all: Vec<&Ignored> = self
            .ignored_tickets
            .values()
            .chain(self.gitlab.ignored.values())
            .collect();
        all.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.label.cmp(&b.label)));
        all
    }

    pub fn ignored_matching(&self, query: &str) -> Vec<&Ignored> {
        self.ignored()
            .into_iter()
            .filter(|ignored| ignored.matches(query))
            .collect()
    }

    pub fn is_ignored(&self, target: &Target) -> bool {
        match target {
            Target::Ticket(key) => self.ignored_tickets.contains_key(key),
            Target::Mr(id) => self.gitlab.ignored.contains_key(id),
        }
    }

    /// Takes it off the board and the merge request lists, keeping their
    /// cursors on the same item where it is still there.
    pub fn set_ignored(&mut self, ignored: Ignored) {
        self.change_ignored(&ignored.target.clone(), Some(ignored));
    }

    pub fn unignore(&mut self, target: &Target) -> Option<Ignored> {
        self.change_ignored(target, None)
    }

    fn change_ignored(&mut self, target: &Target, ignored: Option<Ignored>) -> Option<Ignored> {
        match target {
            Target::Ticket(key) => {
                let before = match ignored {
                    Some(ignored) => self.ignored_tickets.insert(key.clone(), ignored),
                    None => self.ignored_tickets.remove(key),
                };
                self.rebuild_board();
                before
            }
            Target::Mr(id) => {
                let selection = self.gitlab.selection();
                let before = match ignored {
                    Some(ignored) => self.gitlab.ignored.insert(id.clone(), ignored),
                    None => self.gitlab.ignored.remove(id),
                };
                self.gitlab.reselect(selection);
                before
            }
        }
    }

    pub fn in_backlog(&self, key: &IssueKey) -> bool {
        let backlog = self.backlog.as_ref().map(|s| s.id);
        backlog.is_some()
            && self
                .issues
                .get(key)
                .and_then(|issue| issue.sprint.as_ref())
                .map(|s| s.id)
                == backlog
    }

    /// What the status bar says about sprints, and whether it is a warning.
    pub fn sprint_label(&self) -> Option<(String, bool)> {
        if self.sprints.is_empty() {
            return None;
        }
        let all = || {
            if self.sprints.len() == 1 {
                self.sprints[0].name.clone()
            } else {
                "all sprints".to_owned()
            }
        };
        match self.team.as_deref() {
            Some(team) if self.team_only => {
                let names: Vec<&str> = self
                    .sprints
                    .iter()
                    .filter(|s| s.belongs_to(team))
                    .map(|s| s.name.as_str())
                    .collect();
                if names.is_empty() {
                    Some((format!("no active {team} sprint, showing {}", all()), true))
                } else {
                    Some((names.join(", "), false))
                }
            }
            _ => Some((all(), false)),
        }
    }

    pub fn apply_gitlab(&mut self, snapshot: GitlabSnapshot) {
        let before = self.gitlab.selection();
        let gitlab = &mut self.gitlab;
        gitlab.me = Some(snapshot.me);
        gitlab.me_id = snapshot.me_id;
        gitlab.warnings = snapshot.warnings;
        gitlab.mrs = snapshot
            .mrs
            .into_iter()
            .map(|mr| (mr.id.clone(), mr))
            .collect();
        // Merged ones come from their own query, not this sync, so their
        // details stay as long as they are listed unchanged.
        let (mrs, merged) = (&gitlab.mrs, &gitlab.merged);
        gitlab.details.retain(|id, (updated, _)| {
            mrs.get(id)
                .or_else(|| merged.iter().find(|mr| mr.id == *id))
                .is_some_and(|mr| mr.updated_at == *updated)
        });
        self.link_mrs();
        self.gitlab.reselect(before);
    }

    /// Links from branch and title mentions, plus the ones Jira's
    /// development panel reports.
    pub fn relink(&mut self) {
        let before = self.gitlab.selection();
        self.link_mrs();
        self.gitlab.reselect(before);
    }

    /// Partial merge requests come and go with the links, and a pinned one
    /// can be partial, so callers keep the selection around this.
    fn link_mrs(&mut self) {
        let outside = self
            .outside
            .iter()
            .filter(|(_, issue)| matches!(issue, Loadable::Ready(_)))
            .map(|(key, _)| key);
        let known: HashSet<IssueKey> = self.issues.keys().chain(outside).cloned().collect();
        let gitlab = &mut self.gitlab;
        let mut links = link(gitlab.mrs.values(), &known);
        gitlab.partial.clear();
        for (key, refs) in &gitlab.jira_links {
            if !known.contains(key) {
                continue;
            }
            let ids = links.entry(key.clone()).or_default();
            for reference in refs {
                if !gitlab.mrs.contains_key(&reference.id)
                    && let Some(partial) = reference.to_partial()
                {
                    gitlab.partial.insert(reference.id.clone(), partial);
                }
                if !ids.contains(&reference.id) {
                    ids.push(reference.id.clone());
                }
            }
        }
        for ids in links.values_mut() {
            ids.sort_by_key(|id| {
                let mr = gitlab.mrs.get(id).or_else(|| gitlab.partial.get(id));
                (
                    mr.is_none_or(|mr| mr.state != MrState::Opened),
                    std::cmp::Reverse(mr.map(|mr| mr.updated_at)),
                )
            });
        }
        gitlab.links = links;
        self.gitlab.team = self.team_mrs();
    }

    /// See `GitlabState::team`. Teammates are the other assignees of the
    /// team's sprints (of the board, without a team), whatever `S` shows.
    fn team_mrs(&self) -> HashSet<MrId> {
        let me = self.me.as_ref().map(|me| me.account_id.as_str());
        let sprints: Option<HashSet<u64>> = self.team.as_deref().and_then(|team| {
            let ids: HashSet<u64> = self
                .sprints
                .iter()
                .filter(|s| s.belongs_to(team))
                .map(|s| s.id)
                .collect();
            (!ids.is_empty()).then_some(ids)
        });
        let theirs: Vec<(&IssueKey, &Person)> = self
            .issues
            .values()
            .filter(|issue| {
                sprints
                    .as_ref()
                    .is_none_or(|ids| issue.sprint.as_ref().is_some_and(|s| ids.contains(&s.id)))
            })
            .filter_map(|issue| Some((&issue.key, issue.assignee.as_ref()?)))
            .filter(|(_, person)| Some(person.account_id.as_str()) != me)
            .collect();
        let names: HashSet<String> = theirs
            .iter()
            .map(|(_, person)| person.display_name.trim().to_lowercase())
            .collect();
        let mut team: HashSet<MrId> = theirs
            .iter()
            .filter_map(|(key, _)| self.gitlab.links.get(*key))
            .flatten()
            .cloned()
            .collect();
        team.extend(
            self.gitlab
                .mrs
                .values()
                .filter(|mr| names.contains(&mr.author.name.trim().to_lowercase()))
                .map(|mr| mr.id.clone()),
        );
        team
    }

    /// The review threads and failed jobs of a ticket's merge requests, in
    /// the order the ticket detail lists them. Only loaded ones count.
    pub fn ticket_items(&self, key: &IssueKey) -> Vec<ReviewItem<'_>> {
        self.linked_mrs(key)
            .into_iter()
            .flat_map(|mr| self.gitlab.items(mr))
            .collect()
    }

    /// See `TicketFolds::rows`.
    pub fn ticket_rows(&self, key: &IssueKey) -> Vec<TicketRow> {
        self.ticket_folds.rows(
            !self.linked_mrs(key).is_empty(),
            self.ticket_items(key).len(),
            self.comments.contains_key(key),
        )
    }

    pub fn linked_mrs(&self, key: &IssueKey) -> Vec<&MergeRequest> {
        self.gitlab
            .links
            .get(key)
            .into_iter()
            .flatten()
            .filter_map(|id| self.gitlab.get(id))
            .collect()
    }

    /// The ticket a merge request belongs to, if it is on the board.
    pub fn ticket_of(&self, mr: &MrId) -> Option<&IssueKey> {
        self.gitlab
            .links
            .iter()
            .filter(|(_, ids)| ids.contains(mr))
            .map(|(key, _)| key)
            .min()
    }

    pub fn move_targets(&self, key: &IssueKey) -> Loadable<Vec<MoveTarget>> {
        let Some(issue) = self.issues.get(key) else {
            return Loadable::Failed("ticket is no longer on the board".into());
        };
        match self.transitions.get(key).map(|(_, t)| t) {
            None | Some(Loadable::Loading) => Loadable::Loading,
            Some(Loadable::Failed(error)) => Loadable::Failed(error.clone()),
            Some(Loadable::Ready(transitions)) => {
                Loadable::Ready(crate::app::menu::targets(self, transitions, &issue.status))
            }
        }
    }

    /// Running Claude sessions Kanso started, split into those working and
    /// those waiting for me (a turn that ended). Drives the Claude tab's
    /// count and its spinner. Sessions Kanso did not start are left out:
    /// their activity is not read.
    pub fn claude_counts(&self) -> (usize, usize) {
        use crate::claude::transcript::Activity;
        let mut working = 0;
        let mut waiting = 0;
        for session in self.sessions.iter() {
            if session.finished_at.is_some() || !self.session_running(session) {
                continue;
            }
            match self.claude.get(&session.session_id) {
                Some(Activity::Waiting { .. }) => waiting += 1,
                // Working, or no transcript read yet (freshly started).
                _ => working += 1,
            }
        }
        (working, waiting)
    }

    pub fn animating(&self) -> bool {
        self.claude_counts().0 > 0
            || matches!(&self.modal, Some(Modal::Send(send)) if matches!(send.stage, SendStage::Sending { .. }))
            || matches!(&self.modal, Some(Modal::Send(_)))
                && matches!(
                    self.slack.on().map(|on| &on.directory),
                    Some(Loadable::Loading)
                )
            || self.gitlab.sync.in_flight
            || self
                .outlook
                .on()
                .is_some_and(|on| on.updating() || !on.fetching.is_empty())
            || matches!(
                &self.modal,
                Some(Modal::Colleague(picker))
                    if matches!(&picker.found, Some(f) if f.people == Loadable::Loading)
            )
            || self
                .summary
                .on()
                .is_some_and(|on| matches!(on.run, SummaryRun::Generating { .. }))
            || self
                .sentry
                .on()
                .is_some_and(|on| on.fetching || on.detail_fetching.is_some())
            || self.gitlab.merged_loading
            || self.sync.in_flight
            || self
                .gitlab
                .images
                .values()
                .any(|image| matches!(image, Loadable::Loading))
            || self
                .opened()
                .is_some_and(|key| matches!(self.outside.get(key), Some(Loadable::Loading)))
            || self.chats.values().any(|chat| {
                matches!(
                    chat.status,
                    ChatStatus::Preparing | ChatStatus::Replying { .. }
                )
            })
            || matches!(&self.modal, Some(Modal::Launch(p)) if p.error.is_none())
            || matches!(&self.settings, Loadable::Ready(settings) if
                matches!(settings.test, Some(Loadable::Loading))
                || matches!(settings.pane, SettingsPane::Boards { boards: Loadable::Loading, .. }))
    }

    /// Its tmux session (or, for older ones, window) still exists.
    pub fn session_running(&self, session: &ClaudeSession) -> bool {
        session
            .tmux_target
            .as_ref()
            .is_some_and(|t| self.tmux_live.contains(t))
    }

    pub fn item_running(&self, key: &IssueKey) -> bool {
        self.sessions
            .for_item(key)
            .into_iter()
            .any(|s| self.session_running(s))
    }

    pub fn visible_issue_count(&self) -> usize {
        self.board.columns.iter().map(|c| c.keys.len()).sum()
    }

    pub fn apply_snapshot(&mut self, snapshot: JiraSnapshot) {
        self.me = Some(snapshot.me);
        self.layout = Some(snapshot.layout);
        self.sprints = snapshot.sprints;
        self.backlog = snapshot.backlog;
        self.gitlab.jira_links = snapshot.mr_links;
        self.issues = snapshot
            .issues
            .into_iter()
            .map(|issue| (issue.key.clone(), issue))
            .collect();
        // After the issues are replaced: a fresh move made here outranks the
        // status Jira's (lagging) search just reported.
        crate::app::menu::keep_pending_moves(self);
        self.relink();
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
        let team_sprints = self.team_sprint_ids();
        let in_team_sprint = |issue: &Issue| {
            team_sprints
                .as_ref()
                .is_none_or(|ids| issue.sprint.as_ref().is_some_and(|s| ids.contains(&s.id)))
        };
        let backlog_id = self.backlog.as_ref().map(|s| s.id);
        let in_backlog = |issue: &Issue| {
            backlog_id.is_some() && issue.sprint.as_ref().map(|s| s.id) == backlog_id
        };
        let visible =
            |issue: &Issue| !in_backlog(issue) && scope.matches(issue, me) && in_team_sprint(issue);
        // Applies to every lane; `None` without a query.
        let matching: Option<HashSet<&IssueKey>> =
            TextFilter::new(self.filter.query()).map(|mut filter| {
                self.issues
                    .values()
                    .filter(|issue| filter.matches(issue))
                    .map(|issue| &issue.key)
                    .collect()
            });
        let group = |keep: &dyn Fn(&Issue) -> bool| {
            layout.group(self.issues.values().filter(|i| {
                keep(i)
                    && !self.ignored_tickets.contains_key(&i.key)
                    && matching.as_ref().is_none_or(|keys| keys.contains(&i.key))
            }))
        };
        let lane = |kind, id: &str, title: &str, collapsed| Lane {
            kind,
            id: id.to_owned(),
            title: title.to_owned(),
            collapsed,
            total: 0,
            warning: None,
        };
        let unassigned = || {
            lane(
                LaneKind::Unassigned,
                "unassigned",
                "Unassigned",
                self.lane_prefs.unassigned_collapsed,
            )
        };

        let mut lanes: Vec<(Lane, Vec<Vec<IssueKey>>)> = Vec::new();
        if scope == Scope::MineAndUnassigned {
            lanes.push((
                lane(LaneKind::Main, "main", "Mine", false),
                group(&|i| visible(i) && is_mine(i, me)),
            ));
            lanes.push((unassigned(), group(&|i| visible(i) && i.assignee.is_none())));
        } else if scope == Scope::All && self.lane_prefs.by_person {
            for person in self.people(&visible) {
                let id = person.account_id.clone();
                let collapsed = self.lane_prefs.collapsed_people.contains(&id);
                lanes.push((
                    lane(
                        LaneKind::Person,
                        &format!("person:{id}"),
                        &person.display_name,
                        collapsed,
                    ),
                    group(&|i| {
                        visible(i) && i.assignee.as_ref().is_some_and(|a| a.account_id == id)
                    }),
                ));
            }
            lanes.push((unassigned(), group(&|i| visible(i) && i.assignee.is_none())));
        } else {
            lanes.push((
                lane(LaneKind::Main, "main", scope.label(), false),
                group(&visible),
            ));
        }
        // Not on boards without sprints, where a backlog sprint cannot exist.
        if let Some(name) = &self.backlog_name
            && (self.backlog.is_some() || !self.sprints.is_empty())
        {
            let title = self
                .backlog
                .as_ref()
                .map_or(name.as_str(), |s| s.name.as_str());
            let mut backlog = lane(
                LaneKind::Backlog,
                "backlog",
                title,
                self.lane_prefs.backlog_collapsed,
            );
            if self.backlog.is_none() {
                backlog.warning = Some("no inactive sprint with this name".into());
            }
            lanes.push((backlog, group(&in_backlog)));
        }
        for (lane, grouped) in &mut lanes {
            lane.total = grouped.iter().map(Vec::len).sum();
        }

        let grouped: Vec<(Vec<IssueKey>, Vec<usize>)> = (0..layout.columns.len())
            .map(|column| {
                let mut keys = Vec::new();
                let mut starts = Vec::new();
                for (lane, grouped) in &lanes {
                    starts.push(keys.len());
                    if !lane.collapsed {
                        keys.extend(grouped[column].iter().cloned());
                    }
                }
                (keys, starts)
            })
            .collect();
        let lanes: Vec<Lane> = lanes.into_iter().map(|(lane, _)| lane).collect();

        let columns: Vec<ColumnView> = layout
            .columns
            .iter()
            .zip(grouped)
            .map(|(def, (keys, starts))| {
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
                    starts,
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

        // On a title, the cursor stays there while that lane is still shown.
        let cursor = match std::mem::take(&mut self.board.cursor) {
            BoardCursor::Lane(id) if lanes.iter().any(|l| l.id == id && l.titled()) => {
                BoardCursor::Lane(id)
            }
            _ => BoardCursor::Card,
        };
        self.board = BoardView {
            columns,
            col,
            lanes,
            cursor,
        };
    }

    /// The assignees of the tickets `visible` keeps: me first, then the
    /// others by name.
    fn people(&self, visible: &dyn Fn(&Issue) -> bool) -> Vec<Person> {
        let mut people: Vec<Person> = Vec::new();
        for issue in self.issues.values().filter(|issue| visible(issue)) {
            if let Some(person) = &issue.assignee
                && !people.iter().any(|p| p.account_id == person.account_id)
            {
                people.push(person.clone());
            }
        }
        let me = self.me.as_ref().map(|me| me.account_id.as_str());
        people.sort_by_key(|p| {
            (
                Some(p.account_id.as_str()) != me,
                p.display_name.to_lowercase(),
            )
        });
        people
    }

    /// Folds or unfolds a titled lane, remembering it across restarts.
    pub fn toggle_lane(&mut self, id: &str) -> Vec<super::cmd::Cmd> {
        let Some(lane) = self.board.lanes.iter().find(|lane| lane.id == id) else {
            tracing::debug!(lane = id, "fold asked for a lane no longer shown");
            return vec![];
        };
        let prefs = &mut self.lane_prefs;
        match lane.kind {
            LaneKind::Main => return vec![],
            LaneKind::Unassigned => prefs.unassigned_collapsed = !prefs.unassigned_collapsed,
            LaneKind::Backlog => prefs.backlog_collapsed = !prefs.backlog_collapsed,
            LaneKind::Person => {
                let account = id.trim_start_matches("person:").to_owned();
                match prefs.collapsed_people.iter().position(|a| *a == account) {
                    Some(index) => {
                        prefs.collapsed_people.remove(index);
                    }
                    None => prefs.collapsed_people.push(account),
                }
            }
        }
        self.rebuild_board();
        vec![super::cmd::Cmd::SaveLanePrefs(self.lane_prefs.clone())]
    }
}

fn mr_names(mr: &MergeRequest, issue: &crate::domain::sentry::SentryIssue) -> bool {
    issue.mentioned_in(&mr.title)
        || issue.mentioned_in(&mr.source_branch)
        || issue.named_by(&mr.sentry_refs)
}
