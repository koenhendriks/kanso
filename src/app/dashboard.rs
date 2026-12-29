//! The Dashboard (Alt+1): what needs me now, worked out from the state
//! Kanso already has. `items` is pure; the rest moves the cursor, opens
//! what is selected and notifies about items that are new.

use std::collections::HashSet;

use jiff::Timestamp;

use super::cmd::Cmd;
use super::keymap::Action;

use super::state::{DetailState, State};

use crate::claude::transcript::Activity;
use crate::domain::filter::is_mine;
use crate::domain::ignored::Target;
use crate::domain::notify::{EventKind, Notification, Opens};
use crate::domain::{
    IssueKey, MergeRequest, MrId, MrState, MyReview, PipelineStatus, StatusCategory,
};

/// Rows `PageUp` / `PageDown` and `Ctrl-d` / `Ctrl-u` move.
const PAGE: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Section {
    Claude,
    Working,
    MyMrs,
    Reviews,
    Tickets,
    /// A reference picked in the daily summary, not a list section.
    Today,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Claude => "Claude is done",
            Self::Working => "Claude is working",
            Self::MyMrs => "Your merge requests",
            Self::Reviews => "Reviews",
            Self::Tickets => "Your tickets",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// A Claude session in tmux finished its turn and waits for me.
    ClaudeDone {
        since: Option<Timestamp>,
        session: String,
    },
    /// A Claude session is running on my ticket right now.
    ClaudeWorking {
        session: String,
    },
    /// Unresolved threads on my merge request whose last comment is not mine.
    AwaitingReply {
        threads: usize,
    },
    /// Unresolved threads on my merge request, before its details loaded.
    OpenThreads {
        threads: u32,
    },
    PipelineFailed,
    Conflicts,
    /// Approved, green and without open threads.
    ReadyToMerge,
    /// A draft with a green pipeline and no open threads.
    DraftReady,
    /// Someone asked me to review it and I have not approved it yet.
    ReviewAsked,
    /// I requested changes and someone has commented since.
    ChangesAnswered,
    /// A teammate's, out of draft and short of approvals.
    TeamReview,
    /// A ticket of mine in progress without a merge request.
    NoMergeRequest,
}

impl Reason {
    fn name(&self) -> &'static str {
        match self {
            Self::ClaudeDone { .. } => "claude_done",
            Self::ClaudeWorking { .. } => "claude_working",
            Self::AwaitingReply { .. } => "awaiting_reply",
            Self::OpenThreads { .. } => "open_threads",
            Self::PipelineFailed => "pipeline_failed",
            Self::Conflicts => "conflicts",
            Self::ReadyToMerge => "ready_to_merge",
            Self::DraftReady => "draft_ready",
            Self::ReviewAsked => "review_asked",
            Self::ChangesAnswered => "changes_answered",
            Self::TeamReview => "team_review",
            Self::NoMergeRequest => "no_merge_request",
        }
    }

    pub fn section(&self) -> Section {
        match self {
            Self::ClaudeDone { .. } => Section::Claude,
            Self::ClaudeWorking { .. } => Section::Working,
            Self::AwaitingReply { .. }
            | Self::OpenThreads { .. }
            | Self::PipelineFailed
            | Self::Conflicts
            | Self::ReadyToMerge
            | Self::DraftReady => Section::MyMrs,
            Self::ReviewAsked | Self::ChangesAnswered | Self::TeamReview => Section::Reviews,
            Self::NoMergeRequest => Section::Tickets,
        }
    }

    /// What the row says about it.
    pub fn text(&self) -> String {
        match self {
            Self::ClaudeDone { .. } => "finished, waiting for you".to_owned(),
            Self::ClaudeWorking { .. } => "in progress".to_owned(),
            Self::AwaitingReply { threads: 1 } => "a thread waits for your reply".to_owned(),
            Self::AwaitingReply { threads } => format!("{threads} threads wait for your reply"),
            Self::OpenThreads { threads: 1 } => "1 open thread".to_owned(),
            Self::OpenThreads { threads } => format!("{threads} open threads"),
            Self::PipelineFailed => "pipeline failed".to_owned(),
            Self::Conflicts => "has conflicts".to_owned(),
            Self::ReadyToMerge => "approved, ready to merge".to_owned(),
            Self::DraftReady => "draft with a green pipeline: ready?".to_owned(),
            Self::ReviewAsked => "waiting for your review".to_owned(),
            Self::ChangesAnswered => "answered your requested changes".to_owned(),
            Self::TeamReview => "a teammate's, needs approval".to_owned(),
            Self::NoMergeRequest => "in progress, no merge request yet".to_owned(),
        }
    }

    /// The notification kind for it appearing; `None` where another
    /// notification already covers it (failed pipelines, review requests,
    /// new threads) or there is nothing new to say.
    fn event(&self) -> Option<EventKind> {
        match self {
            Self::ClaudeDone { .. } => Some(EventKind::ClaudeDone),
            Self::AwaitingReply { .. } => Some(EventKind::AwaitingReply),
            Self::Conflicts => Some(EventKind::Conflicts),
            Self::ReadyToMerge => Some(EventKind::ReadyToMerge),
            Self::DraftReady => Some(EventKind::DraftReady),
            Self::TeamReview => Some(EventKind::TeamReview),
            Self::NoMergeRequest => Some(EventKind::NoMergeRequest),
            // A session working is a status, not something new that needs me.
            Self::ClaudeWorking { .. }
            | Self::OpenThreads { .. }
            | Self::PipelineFailed
            | Self::ReviewAsked
            | Self::ChangesAnswered => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    Ticket(IssueKey),
    Mr(MrId),
}

impl Subject {
    pub fn target(&self) -> Target {
        match self {
            Self::Ticket(key) => Target::Ticket(key.clone()),
            Self::Mr(id) => Target::Mr(id.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub reason: Reason,
    pub subject: Subject,
    /// When it last changed, for ordering newest first.
    pub at: Option<Timestamp>,
}

impl Item {
    /// The same for as long as the item stays on the dashboard.
    pub fn id(&self) -> String {
        let subject = match &self.subject {
            Subject::Ticket(key) => key.0.clone(),
            Subject::Mr(id) => id.0.clone(),
        };
        match &self.reason {
            // An item can have several sessions, and all chats share a key.
            Reason::ClaudeDone { session, .. } => {
                format!("{}:{subject}:{session}", self.reason.name())
            }
            reason => format!("{}:{subject}", reason.name()),
        }
    }
}

/// Everything that needs me, section after section.
pub fn items(state: &State) -> Vec<Item> {
    let mut items = Vec::new();
    items.extend(claude_done(state));
    let working = claude_working(state);
    // A ticket Claude is on shows under "Claude is working", not also as a
    // plain in-progress ticket.
    let busy: HashSet<IssueKey> = working
        .iter()
        .filter_map(|item| match &item.subject {
            Subject::Ticket(key) => Some(key.clone()),
            Subject::Mr(_) => None,
        })
        .collect();
    items.extend(working);
    items.extend(my_merge_requests(state));
    items.extend(reviews(state));
    items.extend(tickets(state, &busy));
    items.retain(|item| !state.is_ignored(&item.subject.target()));
    items
}

/// Tickets of mine a Claude session is running on right now (started with
/// `c` on the ticket, so keyed by it), their turn not ended. "Claude is
/// done" has the ones that finished and wait for me.
fn claude_working(state: &State) -> Vec<Item> {
    state
        .sessions
        .iter()
        .filter(|session| session.finished_at.is_none() && state.session_running(session))
        // Ticket work, not a merge request review or a fix.
        .filter(|session| !session.key.0.contains('!'))
        // Waiting means the turn ended; that is "Claude is done".
        .filter(|session| {
            !matches!(
                state.claude.get(&session.session_id),
                Some(Activity::Waiting { .. })
            )
        })
        // Only tickets I actually have, and that are mine.
        .filter(|session| {
            state
                .me
                .as_ref()
                .zip(state.issues.get(&session.key))
                .is_some_and(|(me, issue)| is_mine(issue, Some(me)))
        })
        .map(|session| Item {
            reason: Reason::ClaudeWorking {
                session: session.session_id.clone(),
            },
            subject: Subject::Ticket(session.key.clone()),
            at: Some(session.last_used_at),
        })
        .collect()
}

fn claude_done(state: &State) -> Vec<Item> {
    let mut done: Vec<Item> = state
        .sessions
        .iter()
        .filter(|session| session.finished_at.is_none() && state.session_running(session))
        .filter_map(|session| match state.claude.get(&session.session_id) {
            Some(Activity::Waiting { since }) => Some(Item {
                reason: Reason::ClaudeDone {
                    since: *since,
                    session: session.session_id.clone(),
                },
                subject: Subject::Ticket(session.key.clone()),
                at: *since,
            }),
            _ => None,
        })
        .collect();
    // The sessions come from a map, in any order.
    done.sort_by_key(|item| (std::cmp::Reverse(item.at), item.id()));
    done
}

fn my_merge_requests(state: &State) -> Vec<Item> {
    let [authored, ..] = state.gitlab.my_lists();
    let my_name = state.gitlab.me.as_ref().map(|me| me.name.as_str());
    let mut items = Vec::new();
    for mr in authored.into_iter().filter(|mr| !mr.partial) {
        let item = |reason| Item {
            reason,
            subject: Subject::Mr(mr.id.clone()),
            at: Some(mr.updated_at),
        };
        if mr.unresolved_threads > 0 {
            match state.gitlab.detail(&mr.id) {
                Some(DetailState::Ready(detail)) => {
                    // A thread I answered last waits on the reviewer, not on me.
                    let waiting = detail
                        .threads
                        .iter()
                        .filter(|thread| Some(thread.last_author()) != my_name)
                        .count();
                    if waiting > 0 {
                        items.push(item(Reason::AwaitingReply { threads: waiting }));
                    }
                }
                _ => items.push(item(Reason::OpenThreads {
                    threads: mr.unresolved_threads,
                })),
            }
        }
        // Drafts are work in progress: their red pipelines and conflicts
        // are expected, and only a green one is worth a look.
        let passed = mr.pipeline.is_none_or(|p| p == PipelineStatus::Success);
        if mr.draft {
            if mr.pipeline == Some(PipelineStatus::Success) && mr.unresolved_threads == 0 {
                items.push(item(Reason::DraftReady));
            }
            continue;
        }
        if mr.pipeline == Some(PipelineStatus::Failed) {
            items.push(item(Reason::PipelineFailed));
        }
        if mr.conflicts {
            items.push(item(Reason::Conflicts));
        }
        if mr.approved && passed && mr.unresolved_threads == 0 && !mr.conflicts {
            items.push(item(Reason::ReadyToMerge));
        }
    }
    let order = |reason: &Reason| match reason {
        Reason::PipelineFailed => 0,
        Reason::AwaitingReply { .. } => 1,
        Reason::OpenThreads { .. } => 2,
        Reason::Conflicts => 3,
        Reason::ReadyToMerge => 4,
        _ => 5,
    };
    items.sort_by_key(|item| (order(&item.reason), std::cmp::Reverse(item.at)));
    items
}

fn reviews(state: &State) -> Vec<Item> {
    let gitlab = &state.gitlab;
    let [authored, waiting, approved, for_update] = gitlab.my_lists();
    let me = gitlab.me.as_ref().map(|me| me.username.as_str());
    let approved_by_me =
        |mr: &MergeRequest| me.is_some_and(|me| mr.approved_by.iter().any(|u| u == me));
    let listed: Vec<&MergeRequest> = authored
        .iter()
        .chain(&waiting)
        .chain(&approved)
        .chain(&for_update)
        .copied()
        .collect();
    let item = |reason, mr: &MergeRequest| Item {
        reason,
        subject: Subject::Mr(mr.id.clone()),
        at: Some(mr.updated_at),
    };
    let mut items: Vec<Item> = waiting
        .iter()
        .filter(|mr| !mr.partial)
        .map(|mr| match mr.my_review {
            MyReview::ChangesAnswered => item(Reason::ChangesAnswered, mr),
            MyReview::Open | MyReview::ChangesRequested => item(Reason::ReviewAsked, mr),
        })
        .collect();
    items.extend(
        gitlab
            .team_needing_approval(&listed)
            .into_iter()
            .filter(|mr| !approved_by_me(mr))
            .map(|mr| item(Reason::TeamReview, mr)),
    );
    items
}

fn tickets(state: &State, busy: &HashSet<IssueKey>) -> Vec<Item> {
    // Without knowing who I am every assigned ticket would count as mine.
    let Some(me) = state.me.as_ref() else {
        return vec![];
    };
    let mut keys: Vec<&IssueKey> = state
        .issues
        .values()
        .filter(|issue| issue.status.category == StatusCategory::InProgress)
        .filter(|issue| is_mine(issue, Some(me)))
        .filter(|issue| !busy.contains(&issue.key))
        .filter(|issue| {
            state
                .linked_mrs(&issue.key)
                .iter()
                .all(|mr| mr.state == MrState::Closed)
        })
        .map(|issue| &issue.key)
        .collect();
    keys.sort();
    keys.into_iter()
        .map(|key| Item {
            reason: Reason::NoMergeRequest,
            subject: Subject::Ticket(key.clone()),
            at: state.issues.get(key).map(|issue| issue.updated),
        })
        .collect()
}

/// One ticket or merge request on the dashboard, with every reason it is
/// there for in its section: what the cursor moves over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub section: Section,
    pub subject: Subject,
    /// In the order the section lists them, the most pressing first.
    pub reasons: Vec<Reason>,
}

impl Entry {
    /// The same for as long as the entry stays on the dashboard, whatever
    /// its reasons become.
    pub fn id(&self) -> String {
        let subject = match &self.subject {
            Subject::Ticket(key) => key.0.as_str(),
            Subject::Mr(id) => id.0.as_str(),
        };
        match self.done_session() {
            Some(session) => format!("{:?}:{subject}:{session}", self.section),
            None => format!("{:?}:{subject}", self.section),
        }
    }

    /// The finished Claude session it is about: each has an entry of its own.
    pub fn done_session(&self) -> Option<&str> {
        self.reasons.iter().find_map(|reason| match reason {
            Reason::ClaudeDone { session, .. } => Some(session.as_str()),
            _ => None,
        })
    }
}

/// `items` with the reasons of one subject in a section put together,
/// where its first reason puts it. Finished Claude sessions stay apart.
pub fn entries(state: &State) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for item in items(state) {
        let section = item.reason.section();
        match entries.iter_mut().find(|e| {
            section != Section::Claude && e.section == section && e.subject == item.subject
        }) {
            Some(entry) => entry.reasons.push(item.reason),
            None => entries.push(Entry {
                section,
                subject: item.subject,
                reasons: vec![item.reason],
            }),
        }
    }
    // Grouped (`p`): each section's merge requests by project, keeping
    // their order within one. The project with the most pressing one comes
    // first, as the list already has it. Tickets have no project and stay.
    if state.gitlab.by_project {
        let mut order: Vec<(Section, Option<String>)> = Vec::new();
        for entry in &entries {
            let key = (entry.section, project(state, entry));
            if !order.contains(&key) {
                order.push(key);
            }
        }
        entries.sort_by_key(|entry| {
            let key = (entry.section, project(state, entry));
            order.iter().position(|k| *k == key)
        });
    }
    if let Some(mut filter) = state.dashboard.filter.matcher() {
        entries.retain(|entry| filter.matches_text(&searchable(state, entry)));
    }
    entries
}

/// What the `/` filter looks through: what the row shows.
fn searchable(state: &State, entry: &Entry) -> String {
    let mut text = match &entry.subject {
        Subject::Ticket(key) => {
            let summary = state.issue(key).map(|i| i.summary.as_str()).unwrap_or("");
            format!("{key} {summary}")
        }
        Subject::Mr(id) => match state.gitlab.get(id) {
            Some(mr) => format!(
                "{} {} {} {}",
                mr.reference(),
                mr.title,
                mr.project,
                mr.author.name
            ),
            None => id.0.clone(),
        },
    };
    if let Some(session) = entry.done_session().and_then(|id| state.sessions.get(id)) {
        text.push(' ');
        text.push_str(session.name());
        text.push(' ');
        text.push_str(&super::claude_view::item_title(state, &session.key).unwrap_or_default());
    }
    for reason in &entry.reasons {
        text.push(' ');
        text.push_str(&reason.text());
    }
    text
}

/// The project of an entry's merge request.
pub fn project(state: &State, entry: &Entry) -> Option<String> {
    match &entry.subject {
        Subject::Mr(id) => state.gitlab.get(id).map(|mr| mr.project.clone()),
        Subject::Ticket(_) => None,
    }
}

/// The row of the selected entry: the one with the remembered id, or the
/// remembered row when that entry is gone.
pub fn cursor(state: &State, entries: &[Entry]) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    let view = &state.dashboard;
    view.selected
        .as_ref()
        .and_then(|id| entries.iter().position(|entry| entry.id() == *id))
        .or(Some(view.row.min(entries.len() - 1)))
}

/// The list's selected entry, or what the summary has selected when it
/// has the keys (`None` for an item about several things), so every action on the Dashboard acts on that.
pub fn selected(state: &State) -> Option<Entry> {
    match super::summary::picked(state) {
        Some(super::summary::Pick::Item(subject)) => {
            return Some(Entry {
                section: Section::Today,
                subject,
                reasons: Vec::new(),
            });
        }
        // A mail is not an entry: `summary::key` opens it.
        Some(super::summary::Pick::Mail(_)) => return None,
        None if super::summary::cursor(state).is_some() => return None,
        None => {}
    }
    let entries = entries(state);
    cursor(state, &entries).map(|row| entries[row].clone())
}

/// Shown: the details that tell which threads wait for me are fetched.
pub fn shown(state: &mut State) -> Vec<Cmd> {
    fetch_details(state)
}

/// Details of my open merge requests with unresolved threads, for telling
/// the threads that wait for me from the ones that wait on the reviewer.
pub fn fetch_details(state: &mut State) -> Vec<Cmd> {
    let [authored, ..] = state.gitlab.my_lists();
    let wanted: Vec<MergeRequest> = authored
        .into_iter()
        .filter(|mr| !mr.partial && mr.unresolved_threads > 0)
        .filter(|mr| !state.gitlab.details.contains_key(&mr.id))
        .cloned()
        .collect();
    wanted
        .into_iter()
        .map(|mr| {
            state
                .gitlab
                .details
                .insert(mr.id.clone(), (mr.updated_at, DetailState::Loading));
            Cmd::FetchMrDetail(Box::new(mr))
        })
        .collect()
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    match action {
        Action::GroupByProject => return super::update::group_by_project(state),
        Action::RegenerateSummary => return super::summary::regenerate(state),
        Action::FoldSummary => return super::summary::fold(state),
        Action::FocusSummary => return super::summary::focus(state),
        Action::Quit => {
            state.quit = true;
            return vec![];
        }
        Action::Refresh => return vec![Cmd::Refresh],
        _ => {}
    }
    if let Some(cmds) = super::summary::key(state, action) {
        return cmds;
    }
    if let Some(entry) = selected(state) {
        let subject = &entry.subject;
        match action {
            Action::Open => return open(state, &entry),
            Action::Ignore => return super::ignore::ignore(state, subject.target()),
            Action::Sessions => {
                let key = match subject {
                    Subject::Ticket(key) => key.clone(),
                    Subject::Mr(id) => IssueKey(id.0.clone()),
                };
                return super::claude_view::show_item(state, key);
            }
            Action::OpenInBrowser => {
                let url = match subject {
                    Subject::Mr(id) => state.gitlab.get(id).map(|mr| mr.web_url.clone()),
                    Subject::Ticket(key) => state.issue(key).map(|issue| issue.url.clone()),
                };
                return url.map(|url| vec![Cmd::OpenUrl(url)]).unwrap_or_default();
            }
            Action::CopyLink => {
                return match subject {
                    Subject::Mr(id) => state.gitlab.get(id).map(super::update::copy_mr_link),
                    Subject::Ticket(key) => state.issue(key).map(|issue| Cmd::Copy {
                        text: issue.url.clone(),
                        what: format!("the link to {key}"),
                    }),
                }
                .into_iter()
                .collect();
            }
            _ => {}
        }
    }
    let items = entries(state);
    let Some(row) = cursor(state, &items) else {
        return vec![];
    };
    let last = items.len() - 1;
    let go = |state: &mut State, row: usize| {
        state.dashboard.row = row;
        state.dashboard.selected = Some(items[row].id());
    };
    match action {
        Action::Up => go(state, row.saturating_sub(1)),
        Action::Down => go(state, (row + 1).min(last)),
        Action::HalfPageUp => go(state, row.saturating_sub(PAGE)),
        Action::HalfPageDown => go(state, (row + PAGE).min(last)),
        Action::Top => go(state, 0),
        Action::Bottom => go(state, last),
        _ => {}
    }
    vec![]
}

/// `⏎`: a merge request in its panel beside the list, a ticket in its
/// detail on the board, and a finished Claude session in the Claude view.
fn open(state: &mut State, entry: &Entry) -> Vec<Cmd> {
    if let Some(session) = entry.done_session() {
        return super::claude_view::open(state, session);
    }
    match (entry.section, &entry.subject) {
        (_, Subject::Mr(id)) => super::update::open_mr_beside(state, id),
        (_, Subject::Ticket(key)) => super::update::open_ticket(state, key),
    }
}

/// Desktop notifications for items that were not on the dashboard before.
/// Nothing is said until both syncs are live, so starting Kanso does not
/// replay what already needed me; then everything there counts as seen.
pub fn notify(state: &mut State) -> Vec<Cmd> {
    let ready = state.armed.jira && (state.armed.gitlab || !state.gitlab.enabled);
    if !ready {
        return vec![];
    }
    let items = items(state);
    let ids: HashSet<String> = items.iter().map(Item::id).collect();
    let Some(seen) = state.dashboard.seen.replace(ids) else {
        tracing::debug!(items = items.len(), "dashboard notifications armed");
        return vec![];
    };
    let new: Vec<Notification> = items
        .iter()
        .filter(|item| !seen.contains(&item.id()))
        .filter_map(|item| notification(state, item))
        .collect();
    if new.is_empty() {
        vec![]
    } else {
        vec![Cmd::Notify(new)]
    }
}

fn notification(state: &State, item: &Item) -> Option<Notification> {
    let kind = item.reason.event()?;
    let session = match &item.reason {
        Reason::ClaudeDone { session, .. } => state.sessions.get(session),
        _ => None,
    };
    let (name, about) = match (&item.subject, session) {
        (_, Some(session)) => {
            let name = session.name().to_owned();
            let about = super::claude_view::item_title(state, &session.key)
                .filter(|title| !name.contains(title.trim()))
                .unwrap_or_default();
            (name, about)
        }
        (Subject::Ticket(key), None) => (
            key.0.clone(),
            state
                .issue(key)
                .map(|i| i.summary.clone())
                .unwrap_or_default(),
        ),
        (Subject::Mr(id), None) => {
            let mr = state.gitlab.get(id)?;
            let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
            (
                format!("{project}{}", mr.reference()),
                format!("{} by {}", mr.title, mr.author.name),
            )
        }
    };
    let title = match &item.reason {
        Reason::ClaudeDone { .. } => format!("Claude is done: {name}"),
        Reason::AwaitingReply { .. } => format!("Threads wait for your reply: {name}"),
        Reason::Conflicts => format!("Conflicts: {name}"),
        Reason::ReadyToMerge => format!("Ready to merge: {name}"),
        Reason::DraftReady => format!("Draft is green: {name}"),
        Reason::TeamReview => format!("Team review: {name}"),
        Reason::NoMergeRequest => format!("No merge request yet: {name}"),
        _ => return None,
    };
    // Shown once per occurrence: a Claude turn that ended, a change to the
    // merge request.
    let version = item.at.map(|at| at.to_string()).unwrap_or_default();
    let subject = match &item.subject {
        Subject::Ticket(key) => key.0.clone(),
        Subject::Mr(id) => id.0.clone(),
    };
    let opens = match (&item.reason, &item.subject) {
        (Reason::ClaudeDone { session, .. }, Subject::Ticket(key)) => Opens::Claude {
            session: session.clone(),
            ticket: key.clone(),
        },
        (_, Subject::Ticket(key)) => Opens::Ticket(key.clone()),
        (_, Subject::Mr(id)) => Opens::Mr(id.clone()),
    };
    Some(Notification {
        id: format!("dashboard:{}:{version}", item.id()),
        subject,
        kind,
        title,
        body: about,
        urgent: false,
        opens,
    })
}

/// Loads the claude states for the dashboard; `first` marks the sessions
/// that were done already when Kanso started as seen, so only turns that
/// end while it runs notify.
pub fn claude_checked(state: &mut State, activity: std::collections::HashMap<String, Activity>) {
    let first = !state.dashboard.claude_checked;
    state.claude = activity;
    state.dashboard.claude_checked = true;
    if first {
        let done: Vec<String> = claude_done(state).iter().map(Item::id).collect();
        if let Some(seen) = &mut state.dashboard.seen {
            seen.extend(done);
        }
    }
}
