//! Ctrl+K: the command palette. One search over everything Kanso knows
//! (tickets, merge requests, reviews, Claude sessions, review threads,
//! failed jobs, settings, ignored items and commands) and what can be done
//! with each. `results` and `actions` are pure; `run` does an action
//! through the same functions the views' own keys use.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

use super::cmd::Cmd;
use super::keymap::{Action, Chord};
use super::state::{
    DetailState, ListFilter, MenuAction, Modal, MrPane, Notice, SettingsRow, State, TextField, View,
};
use super::{chat, claude_task, claude_view, ignore, launch, menu, settings, thread, update};
use crate::claude::Intent;
use crate::claude::task::Task;
use crate::config::settings::FIELDS;
use crate::domain::ignored::Target as Ignorable;
use crate::domain::mr::MrRole;
use crate::domain::outlook::Rsvp;
use crate::domain::{IssueKey, MergeRequest, MrId, MrState};

/// Results listed at most.
const SHOWN: usize = 50;
/// Recently used results remembered.
pub const RECENTS: usize = 20;

/// What a result is about. Kept in the recents, so it names things by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    Command {
        command: Command,
    },
    Ticket {
        key: IssueKey,
    },
    Mr {
        id: MrId,
    },
    Session {
        id: String,
    },
    /// A Claude session Kanso did not start, by process id.
    Other {
        pid: u32,
    },
    /// A review thread or failed job: `index` counts the merge request's
    /// threads, then its failed jobs.
    Thread {
        mr: MrId,
        index: usize,
    },
    Job {
        mr: MrId,
        index: usize,
    },
    /// A row of the settings screen, by `SettingsRow::id`.
    Setting {
        row: usize,
    },
    Repo {
        name: String,
    },
    Ignored {
        target: Ignorable,
    },
    /// A new ticket of this issue type, in the board's project.
    Create {
        type_id: String,
        name: String,
    },
    /// A Slack channel or direct message, by conversation id.
    Slack {
        id: String,
    },
    Sentry {
        short_id: String,
    },
    /// A mail conversation, by its id.
    Mail {
        id: String,
    },
    /// A calendar event, by its id.
    Meeting {
        id: String,
    },
    /// A focus item of the daily summary, by its title: its place would be
    /// another item's once the summary is written again.
    SummaryItem {
        title: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Dashboard,
    Board,
    MergeRequests,
    Claude,
    Slack,
    Outlook,
    JoinMeeting,
    Colleague,
    Summary,
    Sentry,
    Mail,
    Settings,
    MarkNotificationsRead,
    Refresh,
    Scope,
    Team,
    ByPerson,
    Preview,
    FoldUnassigned,
    FoldBacklog,
    GroupByProject,
    Help,
    Back,
    Forward,
    Suspend,
    Restart,
    Quit,
}

impl Command {
    pub const ALL: [Self; 27] = [
        Self::Dashboard,
        Self::Board,
        Self::MergeRequests,
        Self::Claude,
        Self::Slack,
        Self::Outlook,
        Self::JoinMeeting,
        Self::Colleague,
        Self::Summary,
        Self::Sentry,
        Self::Mail,
        Self::Settings,
        Self::MarkNotificationsRead,
        Self::Refresh,
        Self::Scope,
        Self::Team,
        Self::ByPerson,
        Self::Preview,
        Self::FoldUnassigned,
        Self::FoldBacklog,
        Self::GroupByProject,
        Self::Help,
        Self::Back,
        Self::Forward,
        Self::Suspend,
        Self::Restart,
        Self::Quit,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Go to the Dashboard",
            Self::Board => "Go to the Board",
            Self::MergeRequests => "Go to Merge requests",
            Self::Claude => "Go to Claude sessions",
            Self::Slack => "Go to Slack",
            Self::Settings => "Go to Settings",
            Self::Outlook => "Go to the Calendar",
            Self::Sentry => "Go to Sentry",
            Self::Mail => "Go to Mail",
            Self::JoinMeeting => "Join the meeting under way or next",
            Self::Colleague => "Look at a colleague's calendar",
            Self::Summary => "Write today's summary again",
            Self::MarkNotificationsRead => "Mark all notifications as read",
            Self::Refresh => "Refresh from Jira and GitLab",
            Self::Scope => "Board: mine + unassigned, mine or all",
            Self::Team => "Board: the team's sprint or all sprints",
            Self::ByPerson => "Board: a lane per person",
            Self::Preview => "Board: preview pane",
            Self::FoldUnassigned => "Board: fold the Unassigned lane",
            Self::FoldBacklog => "Board: fold the Backlog lane",
            Self::GroupByProject => "Merge requests: group by project",
            Self::Help => "Show the keys of this screen",
            Self::Back => "Go back to where you were",
            Self::Forward => "Go forward again",
            Self::Suspend => "Suspend Kanso",
            Self::Restart => "Restart Kanso",
            Self::Quit => "Quit Kanso",
        }
    }

    /// The view it goes to.
    pub fn view(self) -> Option<View> {
        Some(match self {
            Self::Dashboard => View::Dashboard,
            Self::Board => View::Board,
            Self::MergeRequests => View::MergeRequests,
            Self::Claude => View::Claude,
            Self::Slack => View::Slack,
            Self::Outlook => View::Outlook,
            Self::Sentry => View::Sentry,
            Self::Mail => View::Mail,
            Self::Settings => View::Settings,
            _ => return None,
        })
    }

    /// The key that does the same outside the palette; a view's is its
    /// place among the tabs (`State::view_number`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Dashboard
            | Self::Board
            | Self::MergeRequests
            | Self::Claude
            | Self::Slack
            | Self::Outlook
            | Self::Sentry
            | Self::Mail
            | Self::Settings => "",
            Self::JoinMeeting => "J",
            Self::Colleague => "p",
            Self::Summary => "S",
            Self::MarkNotificationsRead => "",
            Self::Refresh => "r",
            Self::Scope => "m",
            Self::Team => "S",
            Self::ByPerson => "P",
            Self::Preview => "p",
            Self::FoldUnassigned => "u",
            Self::FoldBacklog => "b",
            Self::GroupByProject => "p",
            Self::Help => "?",
            Self::Back => "alt-left",
            Self::Forward => "alt-right",
            Self::Suspend => "ctrl-z",
            Self::Restart => "",
            // `q` hides Kanso to the tray when it has one.
            Self::Quit => "",
        }
    }
}

/// The groups results are listed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// What the screen behind the palette has selected, so its actions
    /// are a key away.
    InView,
    Recent,
    Command,
    Ticket,
    MergeRequest,
    Review,
    Session,
    Thread,
    Job,
    Slack,
    Sentry,
    Mail,
    Meeting,
    Summary,
    Setting,
    Ignored,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::InView => "In view",
            Self::Recent => "Recent",
            Self::Command => "Commands",
            Self::Ticket => "Tickets",
            Self::MergeRequest => "Merge requests",
            Self::Review => "Reviews",
            Self::Session => "Claude sessions",
            Self::Thread => "Review threads",
            Self::Job => "Failed jobs",
            Self::Slack => "Slack",
            Self::Sentry => "Sentry issues",
            Self::Mail => "Mail",
            Self::Meeting => "Meetings",
            Self::Summary => "Today's summary",
            Self::Setting => "Settings",
            Self::Ignored => "Ignored",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub target: Target,
    /// `SHOP-142`, `api!482`, a command's name, ...
    pub title: String,
    pub text: String,
    /// Status, author, pipeline: shown dimmed.
    pub detail: String,
}

/// The palette, while it is open.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Palette {
    pub query: TextField,
    pub cursor: usize,
    pub stage: Stage,
    /// What all of Jira and GitLab have for the query; `None` while the
    /// query is too short or only searches what Kanso has.
    pub found: Option<Found>,
    pub purpose: Purpose,
}

/// What the palette was opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Purpose {
    /// Ctrl+K: everything, and what can be done with it.
    #[default]
    Everything,
    /// Shift+Enter in the Claude view: the ticket or merge request a new
    /// chat is about. Only what Kanso has, which Claude gets the context of.
    LinkChat,
}

impl Purpose {
    fn allows(self, kind: Kind) -> bool {
        match self {
            Self::Everything => true,
            Self::LinkChat => matches!(kind, Kind::Ticket | Kind::MergeRequest | Kind::Review),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Found {
    /// The query without its prefix, as it was sent.
    pub query: String,
    pub searching: bool,
    pub tickets: Vec<Entry>,
    /// Kept whole, so opening one can show it.
    pub mrs: Vec<MergeRequest>,
    pub error: Option<String>,
}

/// Characters typed before Jira and GitLab are asked.
const REMOTE_FROM: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Results,
    /// What can be done with one result (`Tab`).
    Actions { entry: Box<Entry>, cursor: usize },
    /// A new Jira ticket being written.
    Create(Box<super::create::CreateForm>),
}

/// What can be done with a result. The first of `actions` is what `⏎`
/// does on the result itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    Run,
    Open,
    OpenLog,
    Browser,
    Claude,
    EditPrompt,
    /// Start Claude without leaving for the Claude view.
    ClaudeStay,
    EditPromptStay,
    Sessions,
    Chat,
    Worktree,
    MoveTo,
    AssignMe,
    UnassignMe,
    TakeIntoSprint,
    CopyLink,
    /// The link of its merge request (a ticket's first), as rich text.
    CopyMrLink,
    /// Assign its merge request (an MR's own, a ticket's first) to me.
    AssignMrToMe,
    /// Add me as a reviewer of its merge request.
    ReviewMr,
    /// Approve its merge request or request changes on it.
    Verdict,
    /// The address of the ticket it belongs to.
    CopyTicketLink,
    /// Write a comment on it (a ticket) or on its ticket.
    Comment,
    CopyParentLink,
    OpenMr,
    GoToTicket,
    Reply,
    Resolve,
    Finish,
    Ignore,
    Unignore,
    /// Send it (a ticket, else its merge request) to Slack.
    Share,
    /// The same, with the message opened for editing first.
    ShareEdit,
    /// A message in the Slack conversation.
    Write,
    /// Resolve, archive or reopen a Sentry issue.
    SentryStatus,
    /// The Sentry issue its ticket or merge request is linked to.
    GoToSentry,
    Archive,
    ToggleRead,
    ToggleFlag,
    /// Answer a meeting, for its whole series with `true`.
    Answer(Rsvp, bool),
    /// The answer menu, where a note to the organizer can go along.
    AnswerMenu,
    /// Join the online meeting.
    Join,
}

/// Narrows the search to some kinds: `>` commands, `#` tickets, `!` merge
/// requests (reviews and failed jobs too), `@` Claude sessions, `?` threads.
fn prefix(query: &str) -> (Option<&'static [Kind]>, &str) {
    let query = query.trim_start();
    let kinds: &'static [Kind] = match query.chars().next() {
        Some('>') => &[Kind::Command],
        Some('#') => &[Kind::Ticket],
        Some('!') => &[Kind::MergeRequest, Kind::Review, Kind::Job],
        Some('@') => &[Kind::Session],
        Some('?') => &[Kind::Thread],
        _ => return (None, query.trim()),
    };
    (Some(kinds), query[1..].trim())
}

/// The results for `query`, in the order they are listed: grouped by
/// kind, the group with the best match first, the best first within each.
/// An empty query lists what was used recently, then the commands.
pub fn results(state: &State, query: &str) -> Vec<Entry> {
    let (kinds, text) = prefix(query);
    let purpose = match &state.modal {
        Some(Modal::Palette(palette)) => palette.purpose,
        _ => Purpose::Everything,
    };
    let all = candidates(state);
    let wanted = |entry: &Entry| {
        purpose.allows(entry.kind) && kinds.is_none_or(|kinds| kinds.contains(&entry.kind))
    };
    if text.is_empty() {
        if kinds.is_some() || purpose != Purpose::Everything {
            return all.into_iter().filter(wanted).take(SHOWN).collect();
        }
        let here = in_view(state);
        let tagged = |targets: &[Target], kind: Kind| -> Vec<Entry> {
            targets
                .iter()
                .filter_map(|target| all.iter().find(|e| e.target == *target))
                .map(|entry| Entry {
                    kind,
                    ..entry.clone()
                })
                .collect()
        };
        let mut list = tagged(&here, Kind::InView);
        let recent: Vec<Target> = state
            .palette_recents
            .iter()
            .filter(|target| !here.contains(target))
            .cloned()
            .collect();
        list.extend(tagged(&recent, Kind::Recent));
        list.extend(all.into_iter().filter(|e| e.kind == Kind::Command));
        return list;
    }

    // Words must appear as typed, in any order: fuzzy letters spread over
    // long summaries match far too much for a search over everything.
    let pattern = Pattern::new(
        text,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Substring,
    );
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();
    let lowered = text.to_lowercase();
    let mut scored: Vec<(u32, Entry)> = all
        .into_iter()
        .filter(wanted)
        .filter_map(|entry| {
            let haystack = format!("{} {} {}", entry.title, entry.text, entry.detail);
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            // A key or reference typed in full goes first.
            let title = entry.title.to_lowercase();
            let exact =
                if title == lowered || title.ends_with(&lowered) && lowered.contains(['-', '!']) {
                    10_000
                } else if title.starts_with(&lowered) {
                    1_000
                } else {
                    0
                };
            Some((score + exact, entry))
        })
        .collect();
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.truncate(SHOWN);
    // `bug Fix the export`: a new ticket of that type comes first, with
    // the rest as its summary; word by word the summary would not match.
    if purpose.allows(Kind::Command)
        && kinds.is_none_or(|kinds| kinds.contains(&Kind::Command))
        && let Some((kind, summary)) = super::create::typed(state, text)
        && let Some((project, _)) = super::create::creatable(state)
            .into_iter()
            .find(|(_, t)| t.id == kind.id)
    {
        let mut entry = create_entry(project, kind);
        entry.text = summary;
        scored.retain(|(_, e)| e.target != entry.target);
        scored.insert(0, (u32::MAX, entry));
    }
    // What Jira and GitLab found that Kanso does not have, after what it
    // has; they matched it in more than Kanso sees, such as descriptions.
    for entry in remote(state, kinds, text) {
        if !scored.iter().any(|(_, e)| e.target == entry.target) {
            scored.push((0, entry));
        }
    }

    // Groups in the order of their best result, each keeping its order.
    let mut order: Vec<Kind> = Vec::new();
    for (_, entry) in &scored {
        if !order.contains(&entry.kind) {
            order.push(entry.kind);
        }
    }
    let mut list: Vec<Entry> = scored.into_iter().map(|(_, entry)| entry).collect();
    list.sort_by_key(|entry| order.iter().position(|k| *k == entry.kind));
    list
}

fn short(project: &str) -> &str {
    project.rsplit('/').next().unwrap_or(project)
}

fn mr_title(mr: &MergeRequest) -> String {
    format!("{}{}", short(&mr.project), mr.reference())
}

fn mr_detail(mr: &MergeRequest) -> String {
    let mut parts = Vec::new();
    match mr.state {
        MrState::Merged => parts.push("merged".to_owned()),
        MrState::Closed => parts.push("closed".to_owned()),
        MrState::Opened => {
            if mr.draft {
                parts.push("draft".to_owned());
            }
            if let Some(pipeline) = mr.pipeline {
                parts.push(format!("pipeline {}", pipeline.label()));
            }
        }
    }
    if !mr.authored_by_me && !mr.author.name.is_empty() {
        parts.push(format!("by {}", mr.author.name));
    }
    parts.join(", ")
}

/// Whether Jira and GitLab are searched for a query with these kinds.
fn searches_remote(kinds: Option<&[Kind]>) -> bool {
    kinds.is_none_or(|kinds| kinds.contains(&Kind::Ticket) || kinds.contains(&Kind::MergeRequest))
}

fn remote(state: &State, kinds: Option<&[Kind]>, text: &str) -> Vec<Entry> {
    let Some(Modal::Palette(palette)) = &state.modal else {
        return vec![];
    };
    let Some(found) = palette.found.as_ref().filter(|f| f.query == text) else {
        return vec![];
    };
    let wanted = |kind: Kind| kinds.is_none_or(|kinds| kinds.contains(&kind));
    let mut entries: Vec<Entry> = found
        .tickets
        .iter()
        .filter(|_| wanted(Kind::Ticket))
        .cloned()
        .collect();
    entries.extend(
        found
            .mrs
            .iter()
            .filter(|mr| state.gitlab.get(&mr.id).is_none())
            .map(|mr| {
                let mut entry = mr_entry(state, mr);
                entry.detail = join(&entry.detail, "in GitLab");
                entry
            })
            .filter(|entry| wanted(entry.kind)),
    );
    entries
}

fn join(detail: &str, more: &str) -> String {
    if detail.is_empty() {
        more.to_owned()
    } else {
        format!("{detail}, {more}")
    }
}

/// After the query changed: Jira and GitLab are asked, after a pause in
/// typing, when it is long enough and not only about what Kanso has.
fn requery(state: &mut State) -> Vec<Cmd> {
    let projects = state.gitlab.projects();
    let Some(palette) = palette(state) else {
        return vec![];
    };
    let query = palette.query.0.value().to_owned();
    let (kinds, text) = prefix(&query);
    let local_only = palette.purpose == Purpose::LinkChat;
    if local_only || text.chars().count() < REMOTE_FROM || !searches_remote(kinds) {
        palette.found = None;
        return vec![];
    }
    if palette.found.as_ref().is_some_and(|f| f.query == text) {
        return vec![];
    }
    palette.found = Some(Found {
        query: text.to_owned(),
        searching: true,
        ..Found::default()
    });
    vec![Cmd::PaletteSearch {
        query: text.to_owned(),
        projects,
    }]
}

/// Jira and GitLab answered. Only what Kanso does not have is kept; an
/// answer for an earlier query is dropped.
pub fn found(
    state: &mut State,
    query: &str,
    tickets: Result<Vec<crate::domain::Issue>, String>,
    mrs: Result<Vec<MergeRequest>, String>,
) {
    let known: Vec<IssueKey> = match &tickets {
        Ok(list) => list
            .iter()
            .filter(|issue| state.issue(&issue.key).is_some())
            .map(|issue| issue.key.clone())
            .collect(),
        Err(_) => vec![],
    };
    let Some(palette) = palette(state) else {
        tracing::debug!(query, "palette search answered after it closed");
        return;
    };
    let Some(found) = palette.found.as_mut().filter(|f| f.query == query) else {
        tracing::debug!(query, "palette search answered for an earlier query");
        return;
    };
    found.searching = false;
    let mut errors = Vec::new();
    match tickets {
        Ok(list) => {
            found.tickets = list
                .iter()
                .filter(|issue| !known.contains(&issue.key))
                .map(|issue| {
                    let mut entry = ticket_entry(issue);
                    entry.detail = join(&entry.detail, "in Jira");
                    entry
                })
                .collect();
        }
        Err(error) => errors.push(format!("Jira: {error}")),
    }
    match mrs {
        Ok(list) => found.mrs = list,
        Err(error) => errors.push(format!("GitLab: {error}")),
    }
    found.error = (!errors.is_empty()).then(|| errors.join("; "));
}

fn create_entry(project: &str, kind: &crate::domain::issue::IssueType) -> Entry {
    Entry {
        kind: Kind::Command,
        target: Target::Create {
            type_id: kind.id.clone(),
            name: kind.name.clone(),
        },
        title: format!("Create {}", kind.name.to_lowercase()),
        text: String::new(),
        detail: format!("new ticket in {project}"),
    }
}

fn ticket_entry(issue: &crate::domain::Issue) -> Entry {
    let assignee = issue
        .assignee
        .as_ref()
        .map_or_else(|| "unassigned".to_owned(), |p| p.display_name.clone());
    Entry {
        kind: Kind::Ticket,
        target: Target::Ticket {
            key: issue.key.clone(),
        },
        title: issue.key.0.clone(),
        text: issue.summary.clone(),
        detail: format!("{}, {}, {assignee}", issue.issue_type, issue.status.name),
    }
}

fn mr_entry(state: &State, mr: &MergeRequest) -> Entry {
    let review = !mr.authored_by_me
        && mr.state == MrState::Opened
        && (mr.review_requested || state.gitlab.team.contains(&mr.id));
    Entry {
        kind: if review {
            Kind::Review
        } else {
            Kind::MergeRequest
        },
        target: Target::Mr { id: mr.id.clone() },
        title: mr_title(mr),
        text: mr.title.clone(),
        detail: mr_detail(mr),
    }
}

fn first_line(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    line.trim().chars().take(100).collect()
}

/// Everything the palette can find, before the query narrows it.
fn candidates(state: &State) -> Vec<Entry> {
    let mut all: Vec<Entry> = super::create::creatable(state)
        .into_iter()
        .map(|(project, kind)| create_entry(project, kind))
        .collect();
    all.extend(Command::ALL.into_iter().filter_map(|command| {
        // A view that is turned off, and what only it does, is not offered;
        // its Alt+number is where it sits among the views shown.
        let detail = match command.view() {
            Some(view) => format!("alt+{}", state.view_number(view)?),
            None => command.key().to_owned(),
        };
        if matches!(command, Command::JoinMeeting | Command::Colleague)
            && !state.shows(View::Outlook)
            || command == Command::Summary && state.summary.on().is_none()
        {
            return None;
        }
        Some(Entry {
            kind: Kind::Command,
            target: Target::Command { command },
            title: command.title().to_owned(),
            text: String::new(),
            detail,
        })
    }));

    let mut issues: Vec<_> = state
        .issues
        .values()
        .chain(state.outside.values().filter_map(|issue| match issue {
            super::state::Loadable::Ready(issue) => Some(issue),
            _ => None,
        }))
        .filter(|issue| !state.ignored_tickets.contains_key(&issue.key))
        .collect();
    issues.sort_by_key(|issue| std::cmp::Reverse(issue.updated));
    all.extend(issues.into_iter().map(ticket_entry));

    let gitlab = &state.gitlab;
    let mut mrs: Vec<&MergeRequest> = gitlab
        .mrs
        .values()
        .chain(
            gitlab
                .merged
                .iter()
                .filter(|m| !gitlab.mrs.contains_key(&m.id)),
        )
        .filter(|mr| !gitlab.ignored.contains_key(&mr.id))
        .collect();
    mrs.sort_by_key(|mr| std::cmp::Reverse(mr.updated_at));
    all.extend(mrs.iter().map(|mr| mr_entry(state, mr)));

    let mut sessions: Vec<_> = state.sessions.iter().collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s.last_used_at));
    for session in sessions {
        let status = if session.finished_at.is_some() {
            "finished"
        } else if state.session_running(session) {
            "running"
        } else {
            "ended"
        };
        let title = session.name().to_owned();
        // A renamed chat, or one about a merge request, is still found by
        // its ticket's key.
        let mut about: Vec<String> = Vec::new();
        if !session.key.is_chat() && !title.contains(&session.key.0) {
            about.push(session.key.0.clone());
        }
        if session.key.0.contains('!') {
            about.extend(
                claude_view::linked_keys(state, &session.key)
                    .into_iter()
                    .filter(|ticket| !title.contains(ticket.as_str())),
            );
        }
        about.push(format!("{}, {status}", session.doing()));
        all.push(Entry {
            kind: Kind::Session,
            target: Target::Session {
                id: session.session_id.clone(),
            },
            title,
            text: claude_view::item_title(state, &session.key).unwrap_or_default(),
            detail: about.join(" · "),
        });
    }
    all.extend(slack_entries(state));
    all.extend(sentry_entries(state));
    all.extend(mail_entries(state));
    all.extend(summary_entries(state));
    all.extend(meeting_entries(state));
    for other in &state.other_sessions {
        all.push(Entry {
            kind: Kind::Session,
            target: Target::Other { pid: other.pid },
            title: other
                .ticket
                .as_ref()
                .map_or_else(|| "claude".to_owned(), |k| k.0.clone()),
            text: other.cwd.display().to_string(),
            detail: "not started by Kanso".to_owned(),
        });
    }

    // Threads and failed jobs of the merge requests whose details are loaded.
    for mr in &mrs {
        let Some(DetailState::Ready(detail)) = gitlab.detail(&mr.id) else {
            continue;
        };
        if mr.state != MrState::Opened {
            continue;
        }
        for (index, t) in detail.threads.iter().enumerate() {
            all.push(Entry {
                kind: Kind::Thread,
                target: Target::Thread {
                    mr: mr.id.clone(),
                    index,
                },
                title: mr_title(mr),
                text: first_line(&t.body),
                detail: match &t.location {
                    Some(location) => format!("{}, {location}", t.author),
                    None => t.author.clone(),
                },
            });
        }
        for (offset, job) in detail.failed_jobs.iter().enumerate() {
            all.push(Entry {
                kind: Kind::Job,
                target: Target::Job {
                    mr: mr.id.clone(),
                    index: detail.threads.len() + offset,
                },
                title: mr_title(mr),
                text: format!("{} failed", job.name),
                detail: format!("stage {}, pipeline failed", job.stage),
            });
        }
    }

    for row in SettingsRow::all(state.repos.len()) {
        let (target, title, text, detail) = match row {
            SettingsRow::Field(index) => {
                let field = &FIELDS[index];
                (
                    None,
                    field.label.to_owned(),
                    field.help.to_owned(),
                    field.section.to_owned(),
                )
            }
            SettingsRow::Repo(index) => {
                let repo = &state.repos[index];
                (
                    Some(Target::Repo {
                        name: repo.name.clone(),
                    }),
                    repo.name.clone(),
                    std::iter::once(repo.path.as_str())
                        .chain(repo.aliases.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" "),
                    "Repositories".to_owned(),
                )
            }
            SettingsRow::AddRepo => (
                None,
                "Add a repository".to_owned(),
                "A git checkout for Claude to work in".to_owned(),
                "Repositories".to_owned(),
            ),
            SettingsRow::Prompt(kind) => (
                None,
                format!("{} prompt", kind.title()),
                kind.used_for().to_owned(),
                format!("prompts/{}", kind.file_name()),
            ),
            SettingsRow::TestNotification => (
                None,
                "Test notification".to_owned(),
                "Show a notification and play its sound".to_owned(),
                "Notifications".to_owned(),
            ),
            SettingsRow::Ignored => (
                None,
                "Ignored items".to_owned(),
                "What i set aside, to search and bring back".to_owned(),
                "Settings".to_owned(),
            ),
        };
        let Some(target) = target.or_else(|| row.id().map(|row| Target::Setting { row })) else {
            continue;
        };
        all.push(Entry {
            kind: Kind::Setting,
            target,
            title,
            text,
            detail,
        });
    }

    for ignored in state.ignored() {
        all.push(Entry {
            kind: Kind::Ignored,
            target: Target::Ignored {
                target: ignored.target.clone(),
            },
            title: ignored.label.clone(),
            text: ignored.title.clone(),
            detail: format!("ignored {}", ignored.target.kind()),
        });
    }
    all
}

/// What can be done with `target`, the default first, with the key that
/// does the same in the views.
pub fn actions(state: &State, target: &Target) -> Vec<(Do, &'static str, &'static str)> {
    let mut list = own_actions(state, target);
    for (after, what, label, key) in [
        (
            Do::Claude,
            Do::ClaudeStay,
            "Start Claude and stay here",
            "alt-c",
        ),
        (
            Do::EditPrompt,
            Do::EditPromptStay,
            "Start Claude with the prompt to edit and stay here",
            "alt-C",
        ),
    ] {
        if let Some(at) = list.iter().position(|(what, ..)| *what == after) {
            list.insert(at + 1, (what, label, key));
        }
    }
    // Ignore stays last, after what the related ticket and MR offer.
    let ignore = list
        .last()
        .filter(|(what, ..)| *what == Do::Ignore)
        .copied();
    if ignore.is_some() {
        list.pop();
    }
    let is_ticket = matches!(target, Target::Ticket { .. });
    let is_mr = matches!(target, Target::Mr { .. });
    // `y` copies its own link.
    let own_link = is_ticket || matches!(target, Target::Sentry { .. });
    if is_ticket
        && let Target::Ticket { key } = target
        && state.issue(key).is_some_and(|issue| issue.parent.is_some())
    {
        list.push((Do::CopyParentLink, "Copy its parent's link", "Y"));
    }
    if !is_ticket && let Some(key) = ticket_of(state, target) {
        list.push((Do::GoToTicket, "Its ticket", "\\"));
        list.push((Do::Comment, "Comment on its ticket", "M"));
        if state.ticket_url(&key).is_some() {
            list.push((Do::CopyTicketLink, "Copy its ticket's link", ""));
        }
    }
    if !is_mr && mr_of(state, target).is_some() {
        list.push((Do::OpenMr, "Its merge request", "O"));
        // On a ticket `y` copies the ticket's own link.
        let key = if own_link { "m" } else { "y" };
        list.push((Do::CopyMrLink, "Copy its merge request's link", key));
        list.push((Do::AssignMrToMe, "Assign its merge request to me", "A"));
        list.push((Do::ReviewMr, "Review its merge request", "R"));
    }
    let reviewable = mr_of(state, target)
        .and_then(|id| state.gitlab.get(&id))
        .is_some_and(|mr| super::review::reviewable(mr).is_ok());
    if !is_mr && reviewable {
        list.push((
            Do::Verdict,
            "Approve or request changes on its merge request",
            "v",
        ));
    }
    if is_mr {
        list.push((Do::AssignMrToMe, "Assign to me", "A"));
        list.push((Do::ReviewMr, "Review (add me as a reviewer)", "R"));
        if reviewable {
            list.push((Do::Verdict, "Approve or request changes", "v"));
        }
    }
    if !matches!(target, Target::Sentry { .. }) && sentry_of(state, target).is_some() {
        list.push((Do::GoToSentry, "Its Sentry issue", "E"));
    }
    if state.slack.on().is_some() && share_item(state, target).is_some() {
        list.push((Do::Share, "Send to Slack…", "f"));
        list.push((Do::ShareEdit, "Send to Slack, edited…", "F"));
    }
    list.extend(ignore);
    list
}

/// What `Do::Share` sends for `target`: a ticket itself, a merge request
/// (or a thread's or job's) itself, a session's subject.
fn share_item(
    state: &State,
    target: &Target,
) -> Option<(
    crate::domain::slack::Item,
    Vec<crate::domain::slack::ItemPerson>,
)> {
    use super::share;
    match target {
        Target::Ticket { key } => share::of_ticket(state, key),
        Target::Mr { id } | Target::Thread { mr: id, .. } | Target::Job { mr: id, .. } => {
            share::of_mr_id(state, id)
        }
        Target::Sentry { short_id } => state
            .sentry
            .issue(short_id)
            .map(|issue| share::of_sentry(state, issue)),
        _ => ticket_of(state, target)
            .and_then(|key| share::of_ticket(state, &key))
            .or_else(|| mr_of(state, target).and_then(|id| share::of_mr_id(state, &id))),
    }
}

/// The daily summary's focus items, most important first.
fn summary_entries(state: &State) -> Vec<Entry> {
    let Some(summary) = state.summary.on().and_then(|on| on.shown.as_ref()) else {
        return Vec::new();
    };
    summary
        .focus
        .iter()
        .map(|item| Entry {
            kind: Kind::Summary,
            target: Target::SummaryItem {
                title: item.title.clone(),
            },
            title: item.title.clone(),
            text: item.why.clone(),
            detail: item.refs.join(", "),
        })
        .collect()
}

/// The inbox's conversations, newest first, found by sender and subject.
fn mail_entries(state: &State) -> Vec<Entry> {
    super::mail_view::rows_unfiltered(state)
        .iter()
        .map(|c| {
            let m = c.latest();
            let unread = match c.unread() {
                0 => String::new(),
                n => format!(", {n} unread"),
            };
            Entry {
                kind: Kind::Mail,
                target: Target::Mail {
                    id: c.id.to_owned(),
                },
                title: m.from.label().to_owned(),
                text: m.subject.clone(),
                detail: format!("{}{unread}", m.from.email),
            }
        })
        .collect()
}

/// The meetings of every week the Calendar keeps, soonest first.
fn meeting_entries(state: &State) -> Vec<Entry> {
    let Some(on) = state.outlook.on() else {
        return vec![];
    };
    let mut events: Vec<&crate::domain::outlook::CalendarEvent> = on
        .weeks
        .values()
        .filter_map(|week| match week {
            super::state::Loadable::Ready(week) => Some(week.events.iter()),
            _ => None,
        })
        .flatten()
        .collect();
    events.sort_by_key(|e| e.start.timestamp());
    events.dedup_by(|a, b| a.id == b.id);
    events
        .into_iter()
        .map(|e| {
            let mut detail = vec![e.time_range()];
            detail.extend(e.location.clone().filter(|l| !l.is_empty()));
            detail.extend(e.meeting.organizer.as_ref().map(|o| o.label().to_owned()));
            Entry {
                kind: Kind::Meeting,
                target: Target::Meeting { id: e.id.clone() },
                title: e.start.strftime("%a %-d %b").to_string(),
                text: e.subject.clone(),
                detail: detail.join(" · "),
            }
        })
        .collect()
}

fn sentry_entries(state: &State) -> Vec<Entry> {
    let Some(on) = state.sentry.on() else {
        return vec![];
    };
    on.issues()
        .iter()
        .map(|issue| Entry {
            kind: Kind::Sentry,
            target: Target::Sentry {
                short_id: issue.short_id.clone(),
            },
            title: issue.short_id.clone(),
            text: issue.title.clone(),
            detail: format!("{}, {}, {} events", issue.project, issue.level, issue.count),
        })
        .collect()
}

/// Channels and people to message, the latest activity first. Group
/// messages are left out: a search for a person would list every group
/// they are in.
fn slack_entries(state: &State) -> Vec<Entry> {
    use crate::domain::slack::ConversationKind;
    let Some(on) = state.slack.on() else {
        return vec![];
    };
    let Some(directory) = on.directory() else {
        return vec![];
    };
    let latest = |id: &str| on.activity.get(id).and_then(|a| a.latest.clone());
    let mut conversations: Vec<_> = directory
        .conversations
        .iter()
        .filter(|c| !matches!(c.kind, ConversationKind::Group))
        .collect();
    // `ts` strings of one length compare as their times.
    conversations.sort_by_key(|c| std::cmp::Reverse(latest(&c.id).map(|ts| (ts.len(), ts))));
    conversations
        .into_iter()
        .map(|conversation| {
            let (text, detail) = match conversation.kind {
                ConversationKind::Direct { .. } => {
                    (directory.reference(conversation), "Slack direct message")
                }
                _ => (String::new(), "Slack channel"),
            };
            Entry {
                kind: Kind::Slack,
                target: Target::Slack {
                    id: conversation.id.clone(),
                },
                title: directory.label(conversation),
                text,
                detail: detail.to_owned(),
            }
        })
        .collect()
}

pub(super) fn meeting_actions(state: &State, id: &str) -> Vec<(Do, &'static str, &'static str)> {
    let mut list = vec![(Do::Open, "Open in the Calendar", "⏎")];
    let Some(event) = super::outlook_view::find(state, id) else {
        return list;
    };
    if let Ok(mine) = super::colleague::invitation(state, id) {
        for (rsvp, series) in super::outlook_view::rsvp_choices(mine) {
            // What it is answered already is no choice, for this one.
            if !series && rsvp.response() == mine.meeting.response {
                continue;
            }
            let (label, key) = match (rsvp, series) {
                (Rsvp::Accept, false) => ("Accept", "a"),
                (Rsvp::Tentative, false) => ("Answer tentative", "t"),
                (Rsvp::Decline, false) => ("Decline", "d"),
                (Rsvp::Accept, true) => ("Accept the whole series", "A"),
                (Rsvp::Tentative, true) => ("Answer tentative to the whole series", "T"),
                (Rsvp::Decline, true) => ("Decline the whole series", "D"),
            };
            list.push((Do::Answer(rsvp, series), label, key));
        }
        list.push((Do::AnswerMenu, "Answer, with a note…", "x"));
    }
    if event.online_join_url.is_some() {
        list.push((Do::Join, "Join the online meeting", "J"));
    }
    if super::colleague::web_url(state, event).is_some() {
        list.push((Do::Browser, "Open in Outlook", "o"));
        list.push((Do::CopyLink, "Copy link", "y"));
    }
    list
}

fn own_actions(state: &State, target: &Target) -> Vec<(Do, &'static str, &'static str)> {
    match target {
        Target::Slack { .. } => vec![
            (Do::Open, "Open in the Slack view", "⏎"),
            (Do::Write, "Write a message", "m"),
            (Do::Browser, "Open in the Slack app", "o"),
        ],
        Target::Command { .. } => vec![(Do::Run, "Run", "⏎")],
        Target::Meeting { id } => meeting_actions(state, id),
        Target::SummaryItem { .. } => vec![
            (Do::Claude, "Start Claude on the whole item", "c"),
            (Do::EditPrompt, "Start Claude with the prompt to edit", "C"),
        ],
        Target::Mail { .. } => vec![
            (Do::Open, "Open in the Mail view", "⏎"),
            (Do::Claude, "Start Claude", "c"),
            (Do::EditPrompt, "Start Claude with the prompt to edit", "C"),
            (Do::Archive, "Archive", "x"),
            (Do::ToggleRead, "Mark read or unread", "u"),
            (Do::ToggleFlag, "Flag or take the flag off", "!"),
        ],
        Target::Sentry { .. } => vec![
            (Do::Open, "Open in the Sentry view", "⏎"),
            (Do::Claude, "Start Claude", "c"),
            (Do::EditPrompt, "Start Claude with the prompt to edit", "C"),
            (Do::Browser, "Open in Sentry", "o"),
            (Do::CopyLink, "Copy link", "y"),
            (Do::SentryStatus, "Resolve or archive…", "x"),
        ],
        Target::Ticket { key } => {
            let on_board = on_board(state, key);
            let mut list = vec![(Do::Open, "Open details", "⏎")];
            if on_board {
                list.push((Do::MoveTo, "Move to…", "t"));
                let mine = state
                    .issue(key)
                    .and_then(|i| i.assignee.as_ref())
                    .zip(state.me.as_ref())
                    .is_some_and(|(a, me)| a.account_id == me.account_id);
                if state.me.is_some() {
                    list.push(if mine {
                        (Do::UnassignMe, "Unassign me", "")
                    } else {
                        (Do::AssignMe, "Assign to me", "")
                    });
                }
                if state.in_backlog(key) && state.current_sprint().is_some() {
                    list.push((Do::TakeIntoSprint, "Take into the sprint", ""));
                }
            }
            list.extend([
                (Do::Claude, "Start Claude", "c"),
                (Do::EditPrompt, "Start Claude with the prompt to edit", "C"),
                (Do::Sessions, "Claude sessions", "s"),
                (Do::Chat, "Chat with Claude", "a"),
                (Do::Worktree, "Worktree", "w"),
            ]);
            list.extend([
                (Do::Comment, "Comment", "M"),
                (Do::Browser, "Open in Jira", "o"),
                (Do::CopyLink, "Copy link", "y"),
                (Do::Ignore, "Ignore", "i"),
            ]);
            list
        }
        Target::Mr { .. } => vec![
            (Do::Open, "Open in Merge requests", "⏎"),
            (Do::Browser, "Open in GitLab", "o"),
            (Do::Claude, "Start Claude", "c"),
            (Do::EditPrompt, "Start Claude with the prompt to edit", "C"),
            (Do::Chat, "Chat with Claude", "a"),
            (Do::Sessions, "Claude sessions", "s"),
            (Do::CopyLink, "Copy link", "y"),
            (Do::Ignore, "Ignore", "i"),
        ],
        Target::Thread { .. } => vec![
            (Do::Open, "Open the thread", "⏎"),
            (Do::Reply, "Reply", "r"),
            (Do::Resolve, "Resolve", "x"),
            (Do::Claude, "Start Claude on it", "c"),
            (Do::Browser, "Open in GitLab", "o"),
        ],
        Target::Job { .. } => vec![
            (Do::OpenLog, "Open its log", "⏎"),
            (Do::Claude, "Start Claude to fix it", "c"),
            (Do::Browser, "Open in GitLab", "o"),
        ],
        Target::Session { .. } => vec![
            (Do::Open, "Open in the Claude view", "⏎"),
            (Do::Finish, "Finish (stops it when it runs)", "x"),
        ],
        Target::Other { pid } => {
            let background = state
                .other_sessions
                .iter()
                .any(|other| other.pid == *pid && other.attach_name().is_some());
            vec![if background {
                (Do::Open, "Open in the Claude view", "⏎")
            } else {
                (Do::Open, "Where it runs", "⏎")
            }]
        }
        Target::Setting { .. } | Target::Repo { .. } => {
            vec![(Do::Open, "Open in Settings", "⏎")]
        }
        Target::Ignored { .. } => vec![(Do::Unignore, "Bring back", "⏎")],
        Target::Create { .. } => vec![(Do::Run, "Write the ticket", "⏎")],
    }
}

pub fn open(state: &mut State) -> Vec<Cmd> {
    state.modal = Some(Modal::Palette(Box::default()));
    super::create::want_types(state)
}

/// Shift+Enter in the Claude view: pick what a new chat is about.
pub fn open_link(state: &mut State) -> Vec<Cmd> {
    state.modal = Some(Modal::Palette(Box::new(Palette {
        purpose: Purpose::LinkChat,
        ..Palette::default()
    })));
    vec![]
}

/// A new chat about the ticket or merge request picked.
fn link_chat(state: &mut State, target: &Target) -> Vec<Cmd> {
    let task = match target {
        Target::Ticket { key } => claude_task::ticket(state, key),
        Target::Mr { id } => state
            .gitlab
            .get(id)
            .map(|mr| claude_task::merge_request(state, mr, None))
            .ok_or_else(|| format!("{id} is no longer listed")),
        _ => Err("A chat links to a ticket or merge request".to_owned()),
    };
    state.modal = None;
    match task {
        Ok(task) => {
            let task = claude_task::linked_chat(task);
            tracing::debug!(key = %task.key, "new chat linked");
            launch::begin(state, task, Intent::Claude { resume: false })
        }
        Err(message) => {
            state.notice = Some(Notice::info(message));
            vec![]
        }
    }
}

fn palette(state: &mut State) -> Option<&mut Palette> {
    match &mut state.modal {
        Some(Modal::Palette(palette)) => Some(palette),
        _ => None,
    }
}

pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Palette(current)) = &state.modal else {
        return vec![];
    };
    if super::create::creating(current) {
        return super::create::key(state, key);
    }
    let (query, cursor, stage) = (
        current.query.0.value().to_owned(),
        current.cursor,
        current.stage.clone(),
    );
    let at_end = current.query.0.cursor() == current.query.0.value().chars().count();
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl && key.code == KeyCode::Char('c') {
        state.modal = None;
        return vec![];
    }
    let up = key.code == KeyCode::Up || (ctrl && key.code == KeyCode::Char('p'));
    let down = key.code == KeyCode::Down || (ctrl && key.code == KeyCode::Char('n'));
    match stage {
        Stage::Results => {
            let list = results(state, &query);
            let selected = list.get(cursor).cloned();
            let last = list.len().saturating_sub(1);
            let linking = current.purpose == Purpose::LinkChat;
            if key.code == KeyCode::Enter {
                if let Some(entry) = selected {
                    if linking {
                        return link_chat(state, &entry.target);
                    }
                    let first = actions(state, &entry.target)[0].0;
                    return run(state, &entry.target, first);
                }
                return vec![];
            }
            let Some(palette) = palette(state) else {
                return vec![];
            };
            let to_actions =
                !linking && (key.code == KeyCode::Tab || (key.code == KeyCode::Right && at_end));
            if key.code == KeyCode::Esc {
                state.modal = None;
            } else if up {
                palette.cursor = cursor.saturating_sub(1);
            } else if down {
                palette.cursor = (cursor + 1).min(last);
            } else if to_actions {
                if let Some(entry) = selected {
                    palette.stage = Stage::Actions {
                        entry: Box::new(entry),
                        cursor: 0,
                    };
                }
            } else if let Some(request) = crate::ui::input::request(key) {
                palette.query.0.handle(request);
                palette.cursor = 0;
                return requery(state);
            }
        }
        // The form takes its keys above.
        Stage::Create(_) => {}
        Stage::Actions { entry, cursor: at } => {
            let list = actions(state, &entry.target);
            let last = list.len().saturating_sub(1);
            let picked = match key.code {
                KeyCode::Enter => list.get(at).map(|(what, ..)| *what),
                // The views' own key for an action picks it here too.
                KeyCode::Char(_) if !ctrl => {
                    let typed = Chord::of(key).label(true);
                    list.iter()
                        .find(|(_, _, key)| *key == typed)
                        .map(|(what, ..)| *what)
                }
                _ => None,
            };
            if let Some(what) = picked {
                return run(state, &entry.target, what);
            }
            let Some(palette) = palette(state) else {
                return vec![];
            };
            let to = if up {
                at.saturating_sub(1)
            } else if down {
                (at + 1).min(last)
            } else {
                at
            };
            match key.code {
                KeyCode::Esc | KeyCode::Left | KeyCode::BackTab => palette.stage = Stage::Results,
                _ => {
                    if let Stage::Actions { cursor, .. } = &mut palette.stage {
                        *cursor = to;
                    }
                }
            }
        }
    }
    vec![]
}

pub fn paste(state: &mut State, text: &str) -> Vec<Cmd> {
    match palette(state) {
        Some(palette) if palette.stage == Stage::Results => {
            crate::ui::input::paste(&mut palette.query.0, text);
            palette.cursor = 0;
            requery(state)
        }
        Some(palette) if super::create::creating(palette) => {
            super::create::paste(state, text);
            vec![]
        }
        _ => vec![],
    }
}

/// Whether the board shows the ticket as it is filtered now.
fn on_board(state: &State, key: &IssueKey) -> bool {
    state
        .board
        .columns
        .iter()
        .any(|column| column.keys.contains(key))
}

/// The ticket selected on the board, its detail closed, for the actions
/// that work on the board's selection. False when the board does not show
/// it, also without its `/` filter.
fn select(state: &mut State, key: &IssueKey) -> bool {
    state.view = View::Board;
    state.close_detail();
    if state.filter != ListFilter::Off && !on_board(state, key) {
        state.filter = ListFilter::Off;
        state.rebuild_board();
    }
    state.select(key)
}

fn remember(state: &mut State, target: &Target) -> Cmd {
    state.palette_recents.retain(|t| t != target);
    state.palette_recents.insert(0, target.clone());
    state.palette_recents.truncate(RECENTS);
    Cmd::SaveRecents(state.palette_recents.clone())
}

/// The form for a new ticket, in the palette, its summary taken from a
/// query such as `bug Fix the export`.
fn write_ticket(state: &mut State, target: &Target, type_id: &str) -> Vec<Cmd> {
    let query = match &state.modal {
        Some(Modal::Palette(palette)) => palette.query.0.value().to_owned(),
        _ => String::new(),
    };
    let (_, text) = prefix(&query);
    let summary = super::create::typed(state, text)
        .filter(|(kind, _)| kind.id == type_id)
        .map(|(_, summary)| summary)
        .unwrap_or_default();
    let Some((project, kind)) = super::create::creatable(state)
        .into_iter()
        .find(|(_, t)| t.id == type_id)
    else {
        state.modal = None;
        state.notice = Some(Notice::info("That issue type is not known any more"));
        return vec![];
    };
    let form = super::create::form(state, project, kind, &summary);
    let cmd = remember(state, target);
    if let Some(palette) = palette(state) {
        palette.stage = Stage::Create(Box::new(form));
    }
    vec![cmd]
}

/// What the screen behind the palette has selected, the most specific
/// first: a thread or failed job, the merge request, the ticket, a Claude
/// session; with what they belong to.
fn in_view(state: &State) -> Vec<Target> {
    use super::state::{ClaudeFocus, Focus, ItemView, PanelRow, ReviewItem, TicketPane, TicketRow};

    let mut targets: Vec<Target> = Vec::new();
    let item_target = |mr: &MergeRequest, item: Option<ReviewItem>| {
        let index = item.and_then(|item| {
            state
                .gitlab
                .items(mr)
                .iter()
                .position(|candidate| match (candidate, &item) {
                    (ReviewItem::Thread(_, a), ReviewItem::Thread(_, b)) => std::ptr::eq(*a, *b),
                    (ReviewItem::Job(_, a), ReviewItem::Job(_, b)) => std::ptr::eq(*a, *b),
                    _ => false,
                })
        })?;
        Some(match state.gitlab.items(mr).get(index)? {
            ReviewItem::Thread(..) => Target::Thread {
                mr: mr.id.clone(),
                index,
            },
            ReviewItem::Job(..) => Target::Job {
                mr: mr.id.clone(),
                index,
            },
        })
    };
    let mut focus = state.focus();
    if let Focus::Filter(view) = focus {
        focus = view.list_focus();
    }
    match focus {
        Focus::Mr(pane) => {
            if let Some(mr) = state.gitlab.selected() {
                let items = state.gitlab.items(mr);
                let item = match pane {
                    MrPane::Panel { cursor, .. } => match state.gitlab.panel_rows().get(cursor) {
                        Some(PanelRow::Item(index)) => items.get(*index).copied(),
                        _ => None,
                    },
                    MrPane::Item(ItemView::Thread { index, .. } | ItemView::Job { index, .. }) => {
                        items.get(index).copied()
                    }
                    _ => None,
                };
                targets.extend(item_target(mr, item));
            }
        }
        Focus::Ticket(pane) => {
            if let Some(key) = state.selected_key() {
                let items = state.ticket_items(key);
                let index = match pane {
                    TicketPane::Picking { cursor } => match state.ticket_rows(key).get(cursor) {
                        Some(TicketRow::Item(index)) => Some(*index),
                        _ => None,
                    },
                    TicketPane::Item(view) => Some(view.index()),
                    TicketPane::Ticket | TicketPane::Chat => None,
                };
                if let Some(item @ (ReviewItem::Thread(mr, _) | ReviewItem::Job(mr, _))) =
                    index.and_then(|index| items.get(index).copied())
                {
                    targets.extend(item_target(mr, Some(item)));
                }
            }
        }
        Focus::Claude(ClaudeFocus::List | ClaudeFocus::Sidebar) => {
            let rows = claude_view::rows(state, jiff::Timestamp::now());
            match claude_view::cursor(state, &rows).and_then(|row| rows.get(row)) {
                Some(claude_view::Row::Session { session, .. }) => {
                    targets.push(Target::Session {
                        id: session.session_id.clone(),
                    });
                }
                Some(claude_view::Row::Other(other)) => {
                    targets.push(Target::Other { pid: other.pid });
                }
                _ => {}
            }
        }
        Focus::Claude(ClaudeFocus::Session) => {
            if let Some(id) = state.claude_view.pane.session_id() {
                targets.push(Target::Session { id: id.to_owned() });
            }
        }
        Focus::Settings(_) => {
            if let super::state::Loadable::Ready(settings) = &state.settings {
                match settings.cursor {
                    SettingsRow::Repo(index) => {
                        if let Some(repo) = state.repos.get(index) {
                            targets.push(Target::Repo {
                                name: repo.name.clone(),
                            });
                        }
                    }
                    row => targets.extend(row.id().map(|row| Target::Setting { row })),
                }
            }
        }
        Focus::Slack(_) => {
            let id = match state.slack_view.pane.open() {
                Some((id, _)) => Some(id),
                None => state.slack_view.conversation(),
            };
            targets.extend(id.map(|id| Target::Slack { id: id.to_owned() }));
        }
        Focus::Mail(_) => {
            targets.extend(super::mail_view::selected(state).map(|c| Target::Mail {
                id: c.id.to_owned(),
            }));
        }
        Focus::Sentry(_) => {
            targets.extend(
                super::sentry_view::selected(state).map(|issue| Target::Sentry {
                    short_id: issue.short_id.clone(),
                }),
            );
        }
        Focus::Outlook(_) => {
            targets.extend(
                super::outlook_view::selected(state).map(|e| Target::Meeting { id: e.id.clone() }),
            );
        }
        Focus::Notifications => {
            use crate::domain::notify::Opens;
            match super::notifications_view::selected(state).map(|sent| &sent.opens) {
                Some(Opens::Meeting(id)) => targets.push(Target::Meeting { id: id.clone() }),
                Some(Opens::Claude { session, .. }) if state.sessions.get(session).is_some() => {
                    targets.push(Target::Session {
                        id: session.clone(),
                    });
                }
                _ => {}
            }
        }
        Focus::Dashboard => {
            targets.extend(
                super::summary::whole(state).map(|item| Target::SummaryItem {
                    title: item.title.clone(),
                }),
            );
        }
        Focus::Board | Focus::Filter(_) => {}
    }
    // The merge request and the ticket of what is selected, in every view.
    let mr = state.mr_in_view().map(|mr| mr.id.clone());
    let mut ticket = match focus {
        Focus::Board | Focus::Ticket(_) => state.selected_key().cloned(),
        Focus::Slack(_) => super::slack_view::ticket_in_view(state),
        Focus::Sentry(_) | Focus::Notifications => state.ticket_in_view(),
        Focus::Dashboard => match super::dashboard::selected(state).map(|e| e.subject) {
            Some(super::dashboard::Subject::Ticket(key)) => Some(key),
            _ => None,
        },
        _ => None,
    };
    if ticket.is_none() {
        ticket = targets.iter().find_map(|target| match target {
            Target::Session { id } => state.sessions.get(id).map(|s| s.key.clone()),
            Target::Other { pid } => state
                .other_sessions
                .iter()
                .find(|o| o.pid == *pid)
                .and_then(|o| o.ticket.clone()),
            _ => None,
        });
        if ticket.as_ref().is_some_and(|key| key.0.contains('!')) {
            ticket = ticket.and_then(|key| state.ticket_of(&MrId(key.0)).cloned());
        }
    }
    if ticket.is_none() {
        ticket = mr.as_ref().and_then(|id| state.ticket_of(id).cloned());
    }
    let ticket_first = matches!(focus, Focus::Board | Focus::Ticket(TicketPane::Ticket))
        || matches!(
            super::dashboard::selected(state).map(|e| e.subject),
            Some(super::dashboard::Subject::Ticket(_))
        ) && focus == Focus::Dashboard;
    let mr_target = mr.map(|id| Target::Mr { id });
    let ticket_target = ticket.map(|key| Target::Ticket { key });
    let (first, second) = if ticket_first {
        (ticket_target, mr_target)
    } else {
        (mr_target, ticket_target)
    };
    for target in [first, second].into_iter().flatten() {
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets
}

/// The ticket an entry is, or belongs to: a merge request's, a thread's or
/// job's merge request's, a session's (also through its merge request).
fn ticket_of(state: &State, target: &Target) -> Option<IssueKey> {
    let of_key = |key: &IssueKey| {
        if key.0.contains('!') {
            state.ticket_of(&MrId(key.0.clone())).cloned()
        } else {
            Some(key.clone()).filter(|key| !key.is_chat())
        }
    };
    match target {
        Target::Ticket { key }
        | Target::Ignored {
            target: Ignorable::Ticket(key),
        } => Some(key.clone()),
        Target::Mr { id }
        | Target::Thread { mr: id, .. }
        | Target::Job { mr: id, .. }
        | Target::Ignored {
            target: Ignorable::Mr(id),
        } => state.ticket_of(id).cloned(),
        Target::Session { id } => of_key(&state.sessions.get(id)?.key),
        Target::Other { pid } => state
            .other_sessions
            .iter()
            .find(|o| o.pid == *pid)?
            .ticket
            .clone(),
        Target::Sentry { short_id } => {
            let issue = state.sentry.issue(short_id)?;
            Some(state.sentry_tickets(issue).first()?.key.clone())
        }
        Target::Command { .. }
        | Target::Setting { .. }
        | Target::Repo { .. }
        | Target::Create { .. }
        | Target::Mail { .. }
        | Target::SummaryItem { .. }
        | Target::Meeting { .. }
        | Target::Slack { .. } => None,
    }
}

/// The first Sentry issue linked to an entry's ticket or merge request.
fn sentry_of(state: &State, target: &Target) -> Option<String> {
    let found = match target {
        Target::Ticket { key } => state.sentry_of_ticket(key),
        _ => {
            let from_ticket = ticket_of(state, target)
                .map(|key| state.sentry_of_ticket(&key))
                .unwrap_or_default();
            if from_ticket.is_empty() {
                mr_of(state, target)
                    .and_then(|id| state.gitlab.get(&id))
                    .map(|mr| state.sentry_of_mr(mr))
                    .unwrap_or_default()
            } else {
                from_ticket
            }
        }
    };
    found.first().map(|issue| issue.short_id.clone())
}

/// The merge request an entry is about, or belongs to: a ticket's first,
/// a session's (or its ticket's first), a thread's or failed job's.
fn mr_of(state: &State, target: &Target) -> Option<MrId> {
    let of_key = |key: &IssueKey| {
        if key.0.contains('!') {
            Some(MrId(key.0.clone()))
        } else {
            state.linked_mrs(key).first().map(|mr| mr.id.clone())
        }
    };
    match target {
        Target::Mr { id } | Target::Thread { mr: id, .. } | Target::Job { mr: id, .. } => {
            Some(id.clone())
        }
        Target::Ticket { key } => of_key(key),
        Target::Session { id } => of_key(&state.sessions.get(id)?.key),
        Target::Other { pid } => {
            let other = state.other_sessions.iter().find(|o| o.pid == *pid)?;
            of_key(other.ticket.as_ref()?)
        }
        Target::Ignored {
            target: Ignorable::Mr(id),
        } => Some(id.clone()),
        Target::Ignored {
            target: Ignorable::Ticket(key),
        } => of_key(key),
        Target::Sentry { short_id } => {
            let issue = state.sentry.issue(short_id)?;
            Some(state.sentry_mrs(issue).first()?.id.clone())
        }
        Target::Command { .. }
        | Target::Setting { .. }
        | Target::Repo { .. }
        | Target::Create { .. }
        | Target::Mail { .. }
        | Target::SummaryItem { .. }
        | Target::Meeting { .. }
        | Target::Slack { .. } => None,
    }
}

/// Does `what` to `target`, closing the palette and remembering the target.
pub fn run(state: &mut State, target: &Target, what: Do) -> Vec<Cmd> {
    // One found in all of GitLab is kept, so it can be shown.
    if let Target::Mr { id } = target
        && state.gitlab.get(id).is_none()
        && let Some(Modal::Palette(palette)) = &state.modal
        && let Some(mr) = palette
            .found
            .as_ref()
            .and_then(|f| f.mrs.iter().find(|mr| mr.id == *id))
    {
        let mr = mr.clone();
        state.gitlab.searched.insert(mr.id.clone(), mr);
    }
    if let Target::Create { type_id, .. } = target {
        return write_ticket(state, target, type_id);
    }
    state.modal = None;
    let mut cmds = vec![remember(state, target)];
    if matches!(
        what,
        Do::GoToTicket | Do::CopyTicketLink | Do::CopyParentLink | Do::Comment
    ) {
        let Some(key) = ticket_of(state, target) else {
            state.notice = Some(Notice::info("No ticket is linked to this"));
            return cmds;
        };
        cmds.extend(match what {
            Do::GoToTicket => update::open_ticket(state, &key),
            Do::Comment => {
                super::comment::open_for(state, key);
                vec![]
            }
            Do::CopyParentLink => state
                .issue(&key)
                .and_then(|issue| issue.parent.as_ref())
                .map(|parent| Cmd::Copy {
                    text: parent.url.clone(),
                    what: format!("the link to {}", parent.key),
                })
                .into_iter()
                .collect(),
            _ => state
                .ticket_url(&key)
                .map(|text| Cmd::Copy {
                    text,
                    what: format!("the link to {key}"),
                })
                .into_iter()
                .collect(),
        });
        return cmds;
    }
    if matches!(what, Do::ClaudeStay | Do::EditPromptStay) {
        let task = claude_on(state, target);
        cmds.extend(launch::begin_staying(
            state,
            task,
            what == Do::EditPromptStay,
        ));
        return cmds;
    }
    if what == Do::GoToSentry {
        match sentry_of(state, target) {
            Some(short_id) => {
                cmds.extend(super::sentry_view::from_palette(state, &short_id, Do::Open))
            }
            None => state.notice = Some(Notice::info("No Sentry issue is linked to this")),
        }
        return cmds;
    }
    if matches!(what, Do::Share | Do::ShareEdit) {
        match share_item(state, target) {
            Some((item, people)) => cmds.extend(super::share::open_for(
                state,
                item,
                people,
                what == Do::ShareEdit,
            )),
            None => state.notice = Some(Notice::info("Nothing here to send")),
        }
        return cmds;
    }
    if matches!(
        what,
        Do::OpenMr | Do::CopyMrLink | Do::AssignMrToMe | Do::ReviewMr | Do::Verdict
    ) {
        let Some(id) = mr_of(state, target) else {
            state.notice = Some(Notice::info("No merge request is linked to this"));
            return cmds;
        };
        cmds.extend(match (what, state.gitlab.get(&id)) {
            (Do::AssignMrToMe, _) => update::add_me_to_mr(state, &id, MrRole::Assignee),
            (Do::ReviewMr, _) => update::add_me_to_mr(state, &id, MrRole::Reviewer),
            (Do::Verdict, _) => super::review::open_for(state, id),
            (Do::CopyMrLink, Some(mr)) => vec![update::copy_mr_link(mr)],
            _ => {
                let ticket = state
                    .ticket_of(&id)
                    .cloned()
                    .unwrap_or_else(|| IssueKey(id.0.clone()));
                update::show_mr(state, &ticket, id)
            }
        });
        return cmds;
    }
    cmds.extend(match target {
        Target::Command { command } => command_run(state, *command),
        Target::Ticket { key } => ticket(state, key, what),
        Target::Mr { id } => merge_request(state, id, what),
        Target::Thread { mr, index } | Target::Job { mr, index } => {
            mr_item(state, mr, *index, what)
        }
        Target::Session { id } => session(state, id, what),
        Target::Other { pid } => {
            match state.other_sessions.iter().find(|o| o.pid == *pid).cloned() {
                Some(other) => {
                    state.view = View::Claude;
                    claude_view::open_other(state, &other)
                }
                None => vec![],
            }
        }
        Target::Setting { row } => {
            state.view = View::Settings;
            let cmds = settings::shown(state);
            if let super::state::Loadable::Ready(view) = &mut state.settings
                && let Some(row) = SettingsRow::from_id(*row)
            {
                view.cursor = row;
            }
            cmds
        }
        Target::Repo { name } => {
            state.view = View::Settings;
            let cmds = settings::shown(state);
            let at = state.repos.iter().position(|r| r.name == *name);
            if let super::state::Loadable::Ready(view) = &mut state.settings
                && let Some(at) = at
            {
                view.cursor = SettingsRow::Repo(at);
            }
            cmds
        }
        Target::Ignored { target } => ignore::unignore(state, target.clone()),
        Target::Slack { id } => super::slack_view::from_palette(state, id, what),
        Target::Sentry { short_id } => super::sentry_view::from_palette(state, short_id, what),
        Target::Mail { id } => super::mail_view::from_palette(state, id, what),
        Target::SummaryItem { title } => super::summary::from_palette(state, title, what),
        Target::Meeting { id } => super::outlook_view::from_palette(state, id, what),
        // Opens its form above, without closing the palette.
        Target::Create { .. } => vec![],
    });
    cmds
}

fn go(state: &mut State, view: View) -> Vec<Cmd> {
    match state.view_number(view) {
        Some(number) => update::act(state, Action::SwitchView(number)),
        None => {
            tracing::debug!(?view, "palette asked for a view that is turned off");
            vec![]
        }
    }
}

fn command_run(state: &mut State, command: Command) -> Vec<Cmd> {
    let board = |state: &mut State, action: Action| {
        state.view = View::Board;
        state.close_detail();
        update::act(state, action)
    };
    match command {
        Command::Dashboard => go(state, View::Dashboard),
        Command::Board => go(state, View::Board),
        Command::MergeRequests => go(state, View::MergeRequests),
        Command::Claude => go(state, View::Claude),
        Command::Slack => go(state, View::Slack),
        Command::Outlook => go(state, View::Outlook),
        Command::Sentry => go(state, View::Sentry),
        Command::Mail => go(state, View::Mail),
        Command::Settings => go(state, View::Settings),
        Command::JoinMeeting => super::outlook_view::join_upcoming(state),
        Command::Colleague => {
            let mut cmds = go(state, View::Outlook);
            cmds.extend(super::colleague::open(state));
            cmds
        }
        Command::Summary => {
            state.view = View::Dashboard;
            let mut cmds = update::shown(state);
            cmds.extend(super::summary::regenerate(state));
            cmds
        }
        Command::MarkNotificationsRead => super::notifications_view::read_all(state),
        Command::Refresh => vec![Cmd::Refresh],
        Command::Scope => board(state, Action::ToggleScope),
        Command::Team => board(state, Action::ToggleTeam),
        Command::ByPerson => board(state, Action::ByPerson),
        Command::Preview => board(state, Action::TogglePreview),
        Command::FoldUnassigned => board(state, Action::ToggleUnassigned),
        Command::FoldBacklog => board(state, Action::ToggleBacklog),
        Command::GroupByProject => update::group_by_project(state),
        Command::Help => {
            state.modal = Some(Modal::Help);
            vec![]
        }
        Command::Back => update::act(state, Action::GoBack),
        Command::Forward => update::act(state, Action::GoForward),
        Command::Suspend => vec![Cmd::Suspend],
        Command::Restart => {
            // Unsaved settings stop it as they stop quitting.
            if !super::settings::stop_quit(state) {
                state.quit = true;
                state.restart = true;
            }
            vec![]
        }
        // Quits even where q hides Kanso to the tray.
        Command::Quit => {
            let cmds = update::act(state, Action::Quit);
            if state.quit {
                state.quit_to_tray = false;
            }
            cmds
        }
    }
}

/// What Claude would do for `target`, without showing it first.
fn claude_on(state: &State, target: &Target) -> Result<Task, String> {
    let mr = |id: &MrId| {
        state
            .gitlab
            .get(id)
            .ok_or_else(|| format!("{id} is no longer listed"))
    };
    match target {
        Target::Ticket { key } => claude_task::ticket(state, key),
        Target::Mr { id } => Ok(claude_task::merge_request(state, mr(id)?, None)),
        Target::Thread { mr: id, index } | Target::Job { mr: id, index } => {
            let mr = mr(id)?;
            let item = state.gitlab.items(mr).get(*index).copied();
            Ok(claude_task::merge_request(state, mr, item))
        }
        Target::SummaryItem { title } => super::summary::titled(state, title)
            .map(|item| super::summary::task(state, item))
            .ok_or_else(|| "The summary no longer has that item".to_owned()),
        Target::Mail { id } => super::mail_view::task_of(state, id),
        Target::Sentry { short_id } => super::sentry_view::task_of(state, short_id),
        _ => Err("Claude works on tickets and merge requests".to_owned()),
    }
}

fn ticket(state: &mut State, key: &IssueKey, what: Do) -> Vec<Cmd> {
    let url = state.issue(key).map(|issue| issue.url.clone());
    match what {
        Do::Claude | Do::EditPrompt | Do::Worktree => {
            let task = match claude_task::ticket(state, key) {
                Ok(task) => task,
                Err(message) => {
                    state.notice = Some(Notice::info(message));
                    return vec![];
                }
            };
            match what {
                Do::EditPrompt => vec![Cmd::LoadPrompt(Box::new(task))],
                Do::Worktree => launch::choose_repo(state, task, Intent::WorktreeOnly),
                _ => launch::begin(state, task, Intent::Claude { resume: false }),
            }
        }
        Do::Sessions => claude_view::show_item(state, key.clone()),
        Do::Chat => {
            let mut cmds = update::open_ticket(state, key);
            cmds.extend(chat::open(state));
            cmds
        }
        Do::MoveTo | Do::AssignMe | Do::UnassignMe | Do::TakeIntoSprint => {
            if !select(state, key) {
                state.notice = Some(Notice::info(format!("{key} is not on the board")));
                return vec![];
            }
            let action = match what {
                Do::MoveTo => return menu::open(state, true),
                Do::AssignMe => MenuAction::AssignToMe,
                Do::UnassignMe => MenuAction::UnassignMe,
                _ => MenuAction::TakeIntoSprint,
            };
            let mut cmds = menu::open(state, false);
            cmds.extend(menu::activate(state, action));
            cmds
        }
        Do::Browser => url.map(|url| vec![Cmd::OpenUrl(url)]).unwrap_or_default(),
        Do::CopyLink => url
            .map(|text| {
                vec![Cmd::Copy {
                    text,
                    what: format!("the link to {key}"),
                }]
            })
            .unwrap_or_default(),
        Do::Ignore => ignore::ignore(state, Ignorable::Ticket(key.clone())),
        _ => update::open_ticket(state, key),
    }
}

fn merge_request(state: &mut State, id: &MrId, what: Do) -> Vec<Cmd> {
    let Some(mr) = state.gitlab.get(id).cloned() else {
        state.notice = Some(Notice::info(format!("{id} is no longer listed")));
        return vec![];
    };
    let ticket = state.ticket_of(id).cloned();
    let pin = ticket.clone().unwrap_or_else(|| IssueKey(id.0.clone()));
    match what {
        Do::Browser => vec![Cmd::OpenUrl(mr.web_url.clone())],
        Do::CopyLink => vec![update::copy_mr_link(&mr)],
        Do::Claude => {
            let task = claude_task::merge_request(state, &mr, None);
            launch::begin(state, task, Intent::Claude { resume: false })
        }
        Do::EditPrompt => {
            let task = claude_task::merge_request(state, &mr, None);
            vec![Cmd::LoadPrompt(Box::new(task))]
        }
        Do::Chat => {
            let mut cmds = update::show_mr(state, &pin, id.clone());
            cmds.extend(chat::open(state));
            cmds
        }
        Do::Sessions => claude_view::show_item(state, IssueKey(id.0.clone())),
        Do::Ignore => ignore::ignore(state, Ignorable::Mr(id.clone())),
        _ => {
            let cmds = update::show_mr(state, &pin, id.clone());
            state.gitlab.pane = MrPane::Panel {
                cursor: 0,
                scroll: 0,
            };
            cmds
        }
    }
}

fn mr_item(state: &mut State, id: &MrId, index: usize, what: Do) -> Vec<Cmd> {
    let Some(mr) = state.gitlab.get(id).cloned() else {
        state.notice = Some(Notice::info(format!("{id} is no longer listed")));
        return vec![];
    };
    match what {
        Do::Browser => {
            let job_url = match state.gitlab.items(&mr).get(index) {
                Some(super::state::ReviewItem::Job(_, job)) => job.web_url.clone(),
                _ => None,
            };
            vec![Cmd::OpenUrl(job_url.unwrap_or(mr.web_url))]
        }
        Do::Claude => {
            let item = state.gitlab.items(&mr).get(index).copied();
            let task = claude_task::merge_request(state, &mr, item);
            launch::begin(state, task, Intent::Claude { resume: false })
        }
        Do::Reply | Do::Resolve => {
            let mut cmds = update::open_mr_item(state, id, index);
            let action = if what == Do::Reply {
                Action::Reply
            } else {
                Action::Resolve
            };
            cmds.extend(thread::act(state, action));
            cmds
        }
        _ => update::open_mr_item(state, id, index),
    }
}

fn session(state: &mut State, id: &str, what: Do) -> Vec<Cmd> {
    match what {
        Do::Finish => match state.sessions.get(id).cloned() {
            Some(session) => claude_view::finish(state, &session, Some(id)),
            None => vec![],
        },
        _ => claude_view::open(state, id),
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use jiff::Timestamp;

    use super::*;
    use crate::app::msg::{Msg, SyncEvent};
    use crate::app::state::{ClaudeFocus, ClaudePane, Focus, Mode, Side};
    use crate::app::update::update;
    use crate::domain::board::tests::{issue, layout};
    use crate::domain::link::tests::mr;
    use crate::domain::{GitlabUser, Me, Scope};
    use crate::gitlab::GitlabSnapshot;
    use crate::jira::JiraSnapshot;

    fn state() -> State {
        let mut state = State::new(Scope::All);
        let mut export = issue("KAN-1", "1", 0);
        export.summary = "Export invoices as CSV".into();
        let mut coupons = issue("KAN-2", "1", 1);
        coupons.summary = "Coupon codes are case sensitive".into();
        update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(JiraSnapshot {
                    me: Me {
                        account_id: "me".into(),
                        display_name: "Me".into(),
                    },
                    layout: layout(),
                    issues: vec![export, coupons, issue("KAN-12", "2", 2)],
                    sprints: vec![],
                    backlog: None,
                    mr_links: Default::default(),
                }),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        state.apply_gitlab(GitlabSnapshot {
            me: GitlabUser {
                username: "me".into(),
                name: "Me".into(),
            },
            me_id: Some(1),
            mrs: vec![mr(4, "KAN-1-export", "Export as CSV")],
            warnings: vec![],
        });
        state
    }

    fn titles(entries: &[Entry]) -> Vec<String> {
        entries.iter().map(|e| e.title.clone()).collect()
    }

    fn press(state: &mut State, code: KeyCode) -> Vec<Cmd> {
        update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    fn ctrl(state: &mut State, c: char) -> Vec<Cmd> {
        update(
            state,
            Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)),
        )
    }

    fn type_text(state: &mut State, text: &str) {
        for c in text.chars() {
            press(state, KeyCode::Char(c));
        }
    }

    #[test]
    fn words_match_as_typed_and_a_full_key_comes_first() {
        let state = state();
        assert_eq!(
            titles(&results(&state, "csv")),
            ["KAN-1", "api!4"],
            "not the coupon ticket, whose letters only happen to spell it"
        );
        assert_eq!(titles(&results(&state, "kan-12"))[0], "KAN-12");
        assert_eq!(titles(&results(&state, "csv export")), ["KAN-1", "api!4"]);
    }

    #[test]
    fn a_prefix_narrows_to_one_kind() {
        let state = state();
        assert_eq!(titles(&results(&state, "!csv")), ["api!4"]);
        assert_eq!(titles(&results(&state, "#csv")), ["KAN-1"]);
        let commands = results(&state, ">board");
        assert!(!commands.is_empty());
        assert!(commands.iter().all(|e| e.kind == Kind::Command));
        assert!(results(&state, "#").iter().all(|e| e.kind == Kind::Ticket));
    }

    #[test]
    fn an_empty_query_lists_what_is_in_view_the_recent_then_the_commands() {
        let mut state = state();
        state.palette_recents = vec![Target::Ticket {
            key: "KAN-2".into(),
        }];
        let selected = state.selected_key().cloned().expect("a card is selected");
        let list = results(&state, "");
        let in_view: Vec<&Entry> = list.iter().take_while(|e| e.kind == Kind::InView).collect();
        assert_eq!(in_view[0].title, selected.0, "the selected ticket");
        let rest = &list[in_view.len()..];
        if selected.0 != "KAN-2" {
            assert_eq!(rest[0].kind, Kind::Recent);
            assert_eq!(rest[0].title, "KAN-2");
        }
        assert!(
            rest.iter()
                .skip_while(|e| e.kind == Kind::Recent)
                .all(|e| e.kind == Kind::Command)
        );
    }

    #[test]
    fn a_verdict_is_offered_on_someone_elses_open_merge_request() {
        let mut state = state();
        let mr = MrId::new("group/api", 4);
        let target = Target::Mr { id: mr.clone() };
        let has =
            |state: &State, what: Do| actions(state, &target).iter().any(|(w, ..)| *w == what);
        assert!(!has(&state, Do::Verdict), "not on my own");

        if let Some(theirs) = state.gitlab.mrs.get_mut(&mr) {
            theirs.authored_by_me = false;
        }
        assert!(has(&state, Do::Verdict));
        run(&mut state, &target, Do::Verdict);
        assert!(matches!(&state.modal, Some(Modal::Verdict { mr: id, .. }) if *id == mr));
    }

    #[test]
    fn every_entry_offers_the_links_of_its_ticket_and_merge_request() {
        let mut state = state();
        let mr = MrId::new("group/api", 4);
        state
            .sessions
            .insert(crate::domain::session::tests::session(
                "group/api!4",
                "review",
                None,
                0,
            ));
        let has = |state: &State, target: &Target, what: Do| {
            actions(state, target).iter().any(|(w, ..)| *w == what)
        };
        for target in [
            Target::Mr { id: mr.clone() },
            Target::Thread {
                mr: mr.clone(),
                index: 0,
            },
            Target::Job {
                mr: mr.clone(),
                index: 0,
            },
            Target::Session {
                id: "review".into(),
            },
        ] {
            assert!(has(&state, &target, Do::GoToTicket), "{target:?}");
            assert!(has(&state, &target, Do::CopyTicketLink), "{target:?}");
            assert!(has(&state, &target, Do::AssignMrToMe), "{target:?}");
            assert!(has(&state, &target, Do::ReviewMr), "{target:?}");
            if !matches!(target, Target::Mr { .. }) {
                assert!(has(&state, &target, Do::CopyMrLink), "{target:?}");
                assert!(has(&state, &target, Do::OpenMr), "{target:?}");
            }
        }
        let ticket = Target::Ticket {
            key: "KAN-1".into(),
        };
        assert!(has(&state, &ticket, Do::CopyLink));
        assert!(has(&state, &ticket, Do::CopyMrLink));
        assert!(
            !has(&state, &ticket, Do::CopyTicketLink),
            "its own is Copy link"
        );
        assert_eq!(
            actions(&state, &ticket).last().map(|(w, ..)| *w),
            Some(Do::Ignore),
            "ignore stays last"
        );

        let cmds = run(
            &mut state,
            &Target::Session {
                id: "review".into(),
            },
            Do::CopyTicketLink,
        );
        assert!(cmds.iter().any(|cmd| matches!(
            cmd,
            Cmd::Copy { text, .. } if text == "https://example.atlassian.net/browse/KAN-1"
        )));
    }

    #[test]
    fn no_two_actions_share_a_key() {
        let state = state();
        for target in [
            Target::Ticket {
                key: "KAN-1".into(),
            },
            Target::Mr {
                id: MrId::new("group/api", 4),
            },
            Target::Thread {
                mr: MrId::new("group/api", 4),
                index: 0,
            },
            Target::Job {
                mr: MrId::new("group/api", 4),
                index: 0,
            },
            Target::Session { id: "s".into() },
        ] {
            let keys: Vec<&str> = actions(&state, &target)
                .into_iter()
                .map(|(_, _, key)| key)
                .filter(|key| !key.is_empty())
                .collect();
            let mut unique = keys.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(keys.len(), unique.len(), "{target:?}: {keys:?}");
        }
    }

    #[test]
    fn a_whole_summary_item_in_view_starts_claude_from_the_palette() {
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.view = View::Dashboard;
        super::super::summary::focus(&mut state);
        let first = results(&state, "").remove(0);
        assert_eq!(first.kind, Kind::InView);
        assert_eq!(first.title, "Review the invoice export");
        let cmds = run(&mut state, &first.target, Do::EditPrompt);
        assert!(cmds.iter().any(|cmd| matches!(
            cmd,
            Cmd::LoadPrompt(task)
                if task.kind == crate::claude::prompt::PromptKind::SummaryItem
        )));
    }

    #[test]
    fn claude_starts_from_the_palette_without_leaving_the_view() {
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.view = View::Board;
        let mut tried = 0;
        for entry in ["#", "!", "?", ""]
            .iter()
            .flat_map(|query| results(&state, query))
            .collect::<Vec<_>>()
        {
            let offered = actions(&state, &entry.target);
            let has = |what: Do| offered.iter().any(|(w, ..)| *w == what);
            assert_eq!(has(Do::Claude), has(Do::ClaudeStay), "{:?}", entry.target);
            if !has(Do::ClaudeStay) {
                continue;
            }
            tried += 1;
            assert!(
                claude_on(&state, &entry.target).is_ok(),
                "{:?}",
                entry.target
            );
            state.modal = Some(Modal::Palette(Box::new(Palette {
                stage: Stage::Actions {
                    entry: Box::new(entry.clone()),
                    cursor: 0,
                },
                ..Palette::default()
            })));
            key(
                &mut state,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT),
            );
            assert!(!matches!(state.modal, Some(Modal::Palette(_))));
            assert_eq!(state.view, View::Board, "{:?}", entry.target);
        }
        assert!(tried > 0);
    }

    #[test]
    fn a_meeting_in_view_tabs_into_answering_joining_and_opening_it() {
        use crate::domain::outlook::{Response, Rsvp};

        let mut state = state();
        state.outlook = crate::demo::outlook_for_tests(jiff::Timestamp::now());
        state.view = View::Outlook;
        state.outlook_view.selected = Some("e5".into());
        ctrl(&mut state, 'k');
        let Some(Modal::Palette(palette)) = &state.modal else {
            panic!("no palette");
        };
        let first = &results(&state, palette.query.0.value())[0];
        assert_eq!(first.kind, Kind::InView);
        assert_eq!(first.target, Target::Meeting { id: "e5".into() });
        assert_eq!(first.text, "Design review: search filters");

        let keys = |state: &State, id: &str| -> Vec<&'static str> {
            actions(state, &Target::Meeting { id: id.into() })
                .into_iter()
                .map(|(_, _, key)| key)
                .collect()
        };
        assert!(keys(&state, "e5").starts_with(&["⏎", "a", "t", "d", "x"]));
        // Your own meeting has nothing to answer.
        assert!(!keys(&state, "e1").contains(&"a"));
        for id in ["e1", "e5"] {
            let mut unique = keys(&state, id);
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), keys(&state, id).len(), "{id}");
        }

        // Tab, then `d`: declined at once, from the palette.
        press(&mut state, KeyCode::Tab);
        let cmds = press(&mut state, KeyCode::Char('d'));
        assert!(
            cmds.iter().any(|cmd| matches!(
                cmd,
                Cmd::OutlookRespond { id, rsvp: Rsvp::Decline, series: false, .. } if id == "e5"
            )),
            "{cmds:?}"
        );
        assert_eq!(state.modal, None);
        let response = super::super::outlook_view::find(&state, "e5").map(|e| e.meeting.response);
        assert_eq!(response, Some(Response::Declined));
        // Declined is no longer offered.
        assert!(!keys(&state, "e5").contains(&"d"));

        // Found by its subject from anywhere, and opened in the Calendar.
        state.view = View::Board;
        ctrl(&mut state, 'k');
        type_text(&mut state, "design review");
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.view, View::Outlook);
        assert_eq!(state.outlook_view.selected.as_deref(), Some("e5"));
        assert!(matches!(
            state.outlook_view.pane,
            crate::app::state::OutlookPane::Event { .. }
        ));
    }

    #[test]
    fn ctrl_k_searches_and_enter_opens_what_is_found() {
        let mut state = state();
        state.view = View::Board;
        ctrl(&mut state, 'k');
        assert!(matches!(state.modal, Some(Modal::Palette(_))));
        type_text(&mut state, "kan-12");
        let cmds = press(&mut state, KeyCode::Enter);
        assert!(matches!(cmds.first(), Some(Cmd::SaveRecents(r)) if r.len() == 1));
        assert_eq!(state.modal, None);
        assert_eq!(state.mode(), Mode::Detail);
        assert_eq!(state.selected_key().map(|k| k.0.as_str()), Some("KAN-12"));
        assert_eq!(
            state.palette_recents,
            [Target::Ticket {
                key: "KAN-12".into()
            }]
        );
    }

    #[test]
    fn tab_lists_the_actions_and_their_keys_pick_them() {
        let mut state = state();
        ctrl(&mut state, 'k');
        type_text(&mut state, "kan-1 ");
        press(&mut state, KeyCode::Tab);
        assert!(matches!(
            &state.modal,
            Some(Modal::Palette(p)) if matches!(p.stage, Stage::Actions { .. })
        ));
        press(&mut state, KeyCode::Esc);
        assert!(matches!(
            &state.modal,
            Some(Modal::Palette(p)) if p.stage == Stage::Results
        ));
        press(&mut state, KeyCode::Tab);
        let cmds = press(&mut state, KeyCode::Char('i'));
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Ignore(_))), "{cmds:?}");
        assert!(!state.select(&"KAN-1".into()), "ignored, off the board");
    }

    #[test]
    fn jira_and_gitlab_are_searched_for_what_kanso_does_not_have() {
        let mut state = state();
        ctrl(&mut state, 'k');
        assert!(
            update(
                &mut state,
                Msg::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE))
            )
            .is_empty(),
            "one letter is not searched for"
        );
        let cmds = press(&mut state, KeyCode::Char('s'));
        assert!(matches!(cmds.as_slice(), [Cmd::PaletteSearch { query: q, .. }] if q == "cs"));
        let cmds = press(&mut state, KeyCode::Char('v'));
        assert!(matches!(cmds.as_slice(), [Cmd::PaletteSearch { query: q, .. }] if q == "csv"));

        let mut far = issue("OPS-7", "1", 0);
        far.summary = "Billing exports".into();
        let mut theirs = mr(9, "ops-csv", "CSV for ops");
        theirs.id = MrId::new("group/ops", 9);
        theirs.project = "group/ops".into();
        theirs.partial = true;
        let answer = |query: &str| Msg::PaletteFound {
            query: query.into(),
            tickets: Ok(vec![far.clone(), issue("KAN-1", "1", 0)]),
            mrs: Ok(vec![theirs.clone()]),
        };
        update(&mut state, answer("cs"));
        assert!(
            !titles(&results(&state, "csv")).contains(&"OPS-7".to_owned()),
            "an answer for an earlier query is dropped"
        );
        update(&mut state, answer("csv"));
        let list = results(&state, "csv");
        assert_eq!(
            titles(&list),
            ["KAN-1", "OPS-7", "api!4", "ops!9"],
            "found ones after Kanso's own, KAN-1 once"
        );
        assert!(list[1].detail.ends_with("in Jira"));

        let at = list.iter().position(|e| e.title == "ops!9").unwrap();
        for _ in 0..at {
            press(&mut state, KeyCode::Down);
        }
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.view, View::MergeRequests);
        assert_eq!(
            state.gitlab.selected().map(|mr| mr.iid),
            Some(9),
            "a found merge request opens like a listed one"
        );
    }

    #[test]
    fn ctrl_k_opens_the_palette_over_claude_and_esc_gives_claude_the_keys_back() {
        let mut state = state();
        state.view = View::Claude;
        state.claude_view.pane = ClaudePane::Shown {
            session_id: "s".into(),
            screen: crate::term::embed::Screen::new((80, 24)),
            side: Side::Session,
        };
        let cmds = ctrl(&mut state, 'k');
        assert!(
            !cmds.iter().any(|c| matches!(c, Cmd::TermInput(_))),
            "not sent to Claude"
        );
        assert!(matches!(state.modal, Some(Modal::Palette(_))));
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.modal, None);
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Session));
        let cmds = press(&mut state, KeyCode::Char('a'));
        assert!(matches!(cmds.as_slice(), [Cmd::TermInput(_)]));
    }
}
