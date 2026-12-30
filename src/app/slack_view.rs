//! The Slack view (S2 in `docs/SLACK.md`): conversations on the left, the
//! open one (or a thread in it) beside them, read and answered in Kanso.

use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::keymap::Action;
use super::msg::SlackEvent;
use super::state::{
    DeleteMessage, Focus, GroupPicker, KeysIn, Loadable, MessageMenu, Modal, Notice, Reading,
    SlackFocus, SlackKey, SlackOn, SlackPane, SlackSection, Spot, State, TextField, View, Writing,
};
use super::textarea::TextArea;
use crate::claude::prompt::PromptKind;
use crate::claude::task::{Subject, Task};
use crate::domain::filter::TextFilter;
use crate::domain::slack::{
    Author, ConversationKind, Directory, Message, Reference, app_link, editable, permalink, plain,
    references, sendable, ts_after, ts_before,
};
use crate::domain::{IssueKey, MergeRequest};

/// Polls (every 5 seconds) between asking where every conversation stands.
const COUNTS_EVERY: u32 = 6;
/// Images fetched for the newest messages only; older ones wait to be
/// scrolled to.
const IMAGES_OF_LATEST: usize = 20;
/// Messages of a conversation `c` hands Claude.
const CLAUDE_MESSAGES: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListRow {
    Section(SectionRow),
    Conversation(Row),
}

impl ListRow {
    pub fn key(&self) -> SlackKey {
        match self {
            Self::Section(row) => SlackKey::Section(row.section.clone()),
            Self::Conversation(row) => SlackKey::Conversation(row.id.clone()),
        }
    }
}

/// A section's title row, with what is in it whether folded or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionRow {
    pub section: SlackSection,
    pub title: String,
    pub folded: bool,
    pub count: usize,
    pub unread: bool,
    pub mentions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub unread: bool,
    /// Direct messages and mentions not read yet.
    pub mentions: u32,
}

/// What has news on top, then the few read conversations with the latest
/// activity, the user's groups, direct messages, group messages and
/// channels, each with the
/// latest activity first (what Slack gave no activity for after, by name)
/// and its conversations left out when folded. While filtering, folds are
/// ignored and sections without a match left out.
pub fn rows(state: &State) -> Vec<ListRow> {
    list(state, false)
}

/// A row with its latest activity, to sort by.
type Ranked = (Option<String>, Row);

/// How many read conversations the Recent section holds.
const RECENT: usize = 5;

fn list(state: &State, unfold: bool) -> Vec<ListRow> {
    let Some(on) = state.slack.on() else {
        return vec![];
    };
    let Some(directory) = on.directory() else {
        return vec![];
    };
    let mut filter = TextFilter::words(state.slack_view.filter.query());
    let filtering = filter.is_some();
    // A conversation named in two groups shows in the first.
    let mut grouped: HashMap<&str, usize> = HashMap::new();
    for (index, group) in (2..).zip(&on.groups) {
        for reference in &group.conversations {
            if let Some(conversation) = directory.find(reference) {
                grouped.entry(conversation.id.as_str()).or_insert(index);
            }
        }
    }
    let mut sections: Vec<(SlackSection, String, Vec<Ranked>)> = vec![
        (SlackSection::Unread, "Unread".to_owned(), vec![]),
        (SlackSection::Recent, "Recent".to_owned(), vec![]),
    ];
    sections.extend(
        on.groups
            .iter()
            .map(|g| (SlackSection::Group(g.name.clone()), g.name.clone(), vec![])),
    );
    let direct = sections.len();
    sections.push((SlackSection::Direct, "Direct messages".to_owned(), vec![]));
    sections.push((SlackSection::Groups, "Group messages".to_owned(), vec![]));
    sections.push((SlackSection::Channels, "Channels".to_owned(), vec![]));
    let unread_in = |id: &str| {
        on.activity.get(id).is_some_and(|a| {
            a.unread
                && match (&a.latest, &a.last_read) {
                    (Some(latest), Some(read)) => ts_after(latest, read),
                    _ => true,
                }
        })
    };
    // Picked before filtering, so a search does not move a conversation
    // into Recent that is not there without one.
    let mut recent: Vec<(&str, &str)> = directory
        .conversations
        .iter()
        .filter(|c| !unread_in(&c.id))
        .filter_map(|c| {
            let latest = on.activity.get(&c.id)?.latest.as_deref()?;
            Some((c.id.as_str(), latest))
        })
        .collect();
    recent.sort_by(|(_, a), (_, b)| match (ts_after(a, b), ts_after(b, a)) {
        (true, _) => std::cmp::Ordering::Less,
        (_, true) => std::cmp::Ordering::Greater,
        _ => std::cmp::Ordering::Equal,
    });
    let recent: HashSet<&str> = recent.into_iter().take(RECENT).map(|(id, _)| id).collect();
    for conversation in &directory.conversations {
        let label = directory.label(conversation);
        if let Some(filter) = &mut filter
            && !filter.matches_text(&label)
        {
            continue;
        }
        let activity = on.activity.get(&conversation.id);
        let latest = activity.and_then(|a| a.latest.clone());
        let unread = unread_in(&conversation.id);
        let row = Row {
            id: conversation.id.clone(),
            label,
            unread,
            mentions: activity.map_or(0, |a| if unread { a.mentions } else { 0 }),
        };
        let section = match (grouped.get(conversation.id.as_str()), &conversation.kind) {
            _ if unread => 0,
            _ if recent.contains(conversation.id.as_str()) => 1,
            (Some(group), _) => *group,
            (None, ConversationKind::Direct { .. }) => direct,
            (None, ConversationKind::Group) => direct + 1,
            (None, ConversationKind::Channel { .. }) => direct + 2,
        };
        sections[section].2.push((latest, row));
    }
    let mut out = Vec::new();
    for (section, title, mut list) in sections {
        let own = matches!(section, SlackSection::Group(_));
        if list.is_empty() && (filtering || !own) {
            continue;
        }
        list.sort_by(|(a_latest, a), (b_latest, b)| {
            let newer = |x: &Option<String>, y: &Option<String>| match (x, y) {
                (Some(x), Some(y)) if ts_after(x, y) => std::cmp::Ordering::Less,
                (Some(x), Some(y)) if ts_after(y, x) => std::cmp::Ordering::Greater,
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            };
            newer(a_latest, b_latest)
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });
        let folded = !filtering && on.folded.contains(&section);
        out.push(ListRow::Section(SectionRow {
            folded,
            count: list.len(),
            unread: list.iter().any(|(_, row)| row.unread),
            mentions: list.iter().map(|(_, row)| row.mentions).sum(),
            section,
            title,
        }));
        if !folded || unfold {
            out.extend(list.into_iter().map(|(_, row)| ListRow::Conversation(row)));
        }
    }
    out
}

/// `#otter-dev` or the person's name, for titles and the log.
pub fn title(state: &State, id: &str) -> String {
    state
        .slack
        .on()
        .and_then(SlackOn::directory)
        .and_then(|d| {
            d.conversations
                .iter()
                .find(|c| c.id == id)
                .map(|c| d.label(c))
        })
        .unwrap_or_else(|| id.to_owned())
}

/// The name of a user or conversation id, for mentions in messages.
pub fn name_of(directory: Option<&Directory>) -> impl Fn(&str) -> Option<String> + '_ {
    move |id: &str| {
        let directory = directory?;
        if let Some(user) = directory.users.iter().find(|u| u.id == id) {
            return Some(user.label().to_owned());
        }
        directory
            .conversations
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
    }
}

pub fn author(directory: Option<&Directory>, author: &Author) -> String {
    match author {
        Author::User(id) => name_of(directory)(id).unwrap_or_else(|| id.clone()),
        Author::Bot(name) => name.clone(),
    }
}

/// The messages of the open conversation or thread.
pub fn messages(state: &State) -> Option<&Loadable<Vec<Message>>> {
    let on = state.slack.on()?;
    match state.slack_view.pane.base() {
        SlackPane::List | SlackPane::Image { .. } => None,
        SlackPane::Conversation { id, .. } => on.history.get(id),
        SlackPane::Thread { id, thread, .. } => on.threads.get(&(id.clone(), thread.clone())),
    }
}

/// Every image of the open conversation or thread, oldest first, with the
/// spot of each: what `j`/`k` step through full size.
pub fn images(state: &State) -> Vec<(Spot, &crate::domain::slack::File)> {
    let Some(Loadable::Ready(messages)) = messages(state) else {
        return vec![];
    };
    messages
        .iter()
        .flat_map(|m| {
            m.images().enumerate().map(|(index, file)| {
                (
                    Spot {
                        ts: m.ts.clone(),
                        image: Some(index),
                    },
                    file,
                )
            })
        })
        .collect()
}

/// The message the keys are on: the selected one, else the newest.
pub fn selected(state: &State) -> Option<&Message> {
    let Some(Loadable::Ready(messages)) = messages(state) else {
        return None;
    };
    let reading = state.slack_view.pane.reading()?;
    match &reading.selected {
        Some(spot) => messages
            .iter()
            .find(|m| m.ts == spot.ts)
            .or(messages.last()),
        None => messages.last(),
    }
}

/// Tickets and merge requests the message in view names, for `\`, `O`,
/// `y` and the others that act on what is in view.
pub fn references_in_view(state: &State) -> Vec<Reference> {
    if !matches!(
        state.focus(),
        Focus::Slack(SlackFocus::Conversation | SlackFocus::Thread | SlackFocus::Writing)
    ) {
        return vec![];
    }
    let Some(message) = selected(state) else {
        return vec![];
    };
    let mut found = references(&message.text);
    // Ticket-like words of projects the board does not have (`UTF-8`) are
    // left out; without a board, all count.
    let projects: HashSet<&str> = state
        .issues
        .keys()
        .filter_map(|key| key.0.split_once('-').map(|(project, _)| project))
        .collect();
    found.retain(|r| match r {
        Reference::Ticket(key) => {
            projects.is_empty()
                || key
                    .split_once('-')
                    .is_some_and(|(project, _)| projects.contains(project))
        }
        Reference::MergeRequest { .. } => true,
    });
    found
}

pub fn ticket_in_view(state: &State) -> Option<IssueKey> {
    references_in_view(state).into_iter().find_map(|r| match r {
        Reference::Ticket(key) => Some(IssueKey(key)),
        Reference::MergeRequest { .. } => None,
    })
}

pub fn mr_in_view(state: &State) -> Option<&MergeRequest> {
    references_in_view(state).into_iter().find_map(|r| match r {
        Reference::MergeRequest { project, iid } => state.gitlab.mrs.values().find(|mr| {
            mr.iid == iid && (mr.project == project || mr.project.ends_with(&format!("/{project}")))
        }),
        Reference::Ticket(_) => None,
    })
}

/// `o`: what [`link_in_view`] shows, straight in the Slack desktop app
/// rather than through the browser. None without the team's id.
fn app_link_in_view(state: &State) -> Option<String> {
    let directory = state.slack.on()?.directory()?;
    if directory.team_id.is_empty() {
        return None;
    }
    let team = &directory.team_id;
    match &state.slack_view.pane {
        SlackPane::List => Some(app_link(team, state.slack_view.conversation()?, None)),
        pane => {
            let (id, _) = pane.open()?;
            let message = selected(state)?;
            Some(app_link(
                team,
                id,
                Some((&message.ts, message.thread_ts.as_deref())),
            ))
        }
    }
}

/// The selected message in Slack, or the conversation from the list.
pub fn link_in_view(state: &State) -> Option<String> {
    let directory = state.slack.on()?.directory()?;
    match &state.slack_view.pane {
        SlackPane::List => {
            let id = state.slack_view.conversation()?;
            Some(format!(
                "{}/archives/{id}",
                directory.team_url.trim_end_matches('/')
            ))
        }
        pane => {
            let (id, _) = pane.open()?;
            let message = selected(state)?;
            Some(permalink(
                &directory.team_url,
                id,
                &message.ts,
                message.thread_ts.as_deref(),
            ))
        }
    }
}

/// The view was switched to: where everything stands, and the open
/// conversation's news.
pub fn shown(state: &mut State) -> Vec<Cmd> {
    let mut cmds = counts(state);
    cmds.extend(refresh_open(state));
    if state.slack_view.selected.is_none() {
        state.slack_view.selected = first(state);
    }
    cmds
}

/// The first conversation shown, else the first section.
fn first(state: &State) -> Option<SlackKey> {
    let rows = rows(state);
    rows.iter()
        .find(|row| matches!(row, ListRow::Conversation(_)))
        .or(rows.first())
        .map(ListRow::key)
}

fn counts(state: &mut State) -> Vec<Cmd> {
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    if !on.fetching.insert(SlackOn::COUNTS.to_owned()) {
        return vec![];
    }
    let known = on
        .directory()
        .map(|d| d.conversations.iter().map(|c| c.id.clone()).collect())
        .unwrap_or_default();
    vec![Cmd::SlackCounts { known }]
}

fn history_key(id: &str) -> String {
    format!("history {id}")
}

fn thread_key(id: &str, thread: &str) -> String {
    format!("thread {id} {thread}")
}

/// Asks for the open conversation's or thread's messages again, unless
/// that is under way.
fn refresh_open(state: &mut State) -> Vec<Cmd> {
    let Some((id, thread)) = state
        .slack_view
        .pane
        .open()
        .map(|(id, thread)| (id.to_owned(), thread.map(str::to_owned)))
    else {
        return vec![];
    };
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    match thread {
        None => {
            if !on.fetching.insert(history_key(&id)) {
                return vec![];
            }
            on.history.entry(id.clone()).or_insert(Loadable::Loading);
            vec![Cmd::SlackHistory(id)]
        }
        Some(thread) => {
            if !on.fetching.insert(thread_key(&id, &thread)) {
                return vec![];
            }
            on.threads
                .entry((id.clone(), thread.clone()))
                .or_insert(Loadable::Loading);
            vec![Cmd::SlackReplies {
                channel: id,
                thread,
            }]
        }
    }
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    if state.slack.on().is_none() {
        state.notice = Some(Notice::info(match &state.slack {
            super::state::Slack::Broken(error) => error.clone(),
            _ => "Slack is not set up: kanso slack login".to_owned(),
        }));
        return vec![];
    }
    match (&state.slack_view.pane, action) {
        (_, Action::Refresh) => {
            let mut cmds = counts(state);
            cmds.extend(refresh_open(state));
            cmds
        }
        (_, Action::OpenInBrowser) => match app_link_in_view(state).or_else(|| link_in_view(state))
        {
            Some(url) => vec![Cmd::OpenUrl(url)],
            None => vec![],
        },
        (SlackPane::List, Action::Down | Action::Up | Action::Top | Action::Bottom)
        | (SlackPane::List, Action::HalfPageDown | Action::HalfPageUp) => {
            move_in_list(state, action);
            vec![]
        }
        (SlackPane::List, Action::Open) => {
            let cmds = open_selected(state);
            reselect(state);
            cmds
        }
        (SlackPane::List, Action::Right) => match state.slack_view.conversation() {
            Some(id) => open_conversation(state, id.to_owned()),
            None => vec![],
        },
        (SlackPane::List, Action::Write | Action::Reply) => {
            let Some(id) = state.slack_view.conversation().map(str::to_owned) else {
                return vec![];
            };
            let cmds = open_conversation(state, id);
            start_writing(state);
            cmds
        }
        (SlackPane::List, Action::Group) => pick_group(state),
        (SlackPane::List, Action::Ungroup) => ungroup(state),
        (_, Action::MarkUnread) => mark_unread(state),
        (SlackPane::List, _) => vec![],
        (SlackPane::Image { .. }, _) => image_step(state, action),
        (_, Action::Open | Action::Right) if on_image(state) => open_image(state),
        (_, Action::Down | Action::Up | Action::Top | Action::Bottom)
        | (_, Action::HalfPageDown | Action::HalfPageUp) => {
            move_in_messages(state, action);
            fetch_images(state)
        }
        (_, Action::Open) => open_menu(state),
        (_, Action::Edit) => edit_message(state),
        (_, Action::Delete) => ask_delete(state),
        (SlackPane::Conversation { .. }, Action::Right) => open_thread(state, false),
        (SlackPane::Conversation { .. }, Action::Reply) => open_thread(state, true),
        (SlackPane::Thread { .. }, Action::Reply) => {
            start_writing(state);
            vec![]
        }
        (_, Action::Write) => {
            start_writing(state);
            vec![]
        }
        (_, Action::Back | Action::Left) => {
            back(state);
            vec![]
        }
        _ => vec![],
    }
}

fn move_in_list(state: &mut State, action: Action) {
    let ids: Vec<SlackKey> = rows(state).iter().map(ListRow::key).collect();
    let Some(last) = ids.len().checked_sub(1) else {
        return;
    };
    let at = state
        .slack_view
        .selected
        .as_ref()
        .and_then(|id| ids.iter().position(|i| i == id));
    let to = match (action, at) {
        (Action::Top, _) | (_, None) => 0,
        (Action::Bottom, _) => last,
        (Action::Down, Some(at)) => (at + 1).min(last),
        (Action::Up, Some(at)) => at.saturating_sub(1),
        (Action::HalfPageDown, Some(at)) => (at + 10).min(last),
        (Action::HalfPageUp, Some(at)) => at.saturating_sub(10),
        (_, Some(at)) => at,
    };
    state.slack_view.selected = Some(ids[to].clone());
}

/// Steps through the messages and, like the rows of a merge request's
/// description, the images in them.
fn move_in_messages(state: &mut State, action: Action) {
    let Some(Loadable::Ready(messages)) = messages(state).filter(|m| match m {
        Loadable::Ready(messages) => !messages.is_empty(),
        _ => false,
    }) else {
        // Nothing to move over yet: down still reaches the message box.
        if action == Action::Down
            && let Some(reading) = state.slack_view.pane.reading_mut()
        {
            reading.keys = KeysIn::Box;
        }
        return;
    };
    let spots: Vec<Spot> = messages
        .iter()
        .flat_map(|m| {
            std::iter::once(Spot::message(&m.ts)).chain((0..m.images().count()).map(|index| Spot {
                ts: m.ts.clone(),
                image: Some(index),
            }))
        })
        .collect();
    let Some(newest) = messages.last().map(|m| Spot::message(&m.ts)) else {
        return;
    };
    let last = spots.len() - 1;
    let Some(reading) = state.slack_view.pane.reading_mut() else {
        return;
    };
    let at = spots
        .iter()
        .position(|spot| *spot == *reading.selected.as_ref().unwrap_or(&newest))
        .unwrap_or(last);
    // Down from the newest message goes into the message box.
    if action == Action::Down && at == last {
        reading.keys = KeysIn::Box;
        return;
    }
    let to = match action {
        Action::Top => 0,
        Action::Bottom => last,
        Action::Down => (at + 1).min(last),
        Action::Up => at.saturating_sub(1),
        Action::HalfPageDown => (at + 5).min(last),
        Action::HalfPageUp => at.saturating_sub(5),
        _ => at,
    };
    // The newest message selected follows new messages as they come.
    reading.selected = (spots[to] != newest).then(|| spots[to].clone());
}

/// `⏎` on an image: it full size over the view.
fn open_image(state: &mut State) -> Vec<Cmd> {
    let Some(spot) = state
        .slack_view
        .pane
        .reading()
        .and_then(|r| r.selected.clone())
    else {
        return vec![];
    };
    let Some(index) = images(state).iter().position(|(s, _)| *s == spot) else {
        return vec![];
    };
    let back = std::mem::take(&mut state.slack_view.pane);
    state.slack_view.pane = SlackPane::Image {
        back: Box::new(back),
        index,
    };
    fetch_shown_image(state)
}

/// The full-size image: `j`/`k` step through the others, anything that
/// means back returns to it in the conversation.
fn image_step(state: &mut State, action: Action) -> Vec<Cmd> {
    let count = images(state).len();
    let SlackPane::Image { index, .. } = &mut state.slack_view.pane else {
        return vec![];
    };
    match action {
        Action::Down | Action::Right => *index = (*index + 1).min(count.saturating_sub(1)),
        Action::Up => *index = index.saturating_sub(1),
        Action::Left | Action::Back | Action::Open | Action::Quit => {
            back(state);
            return vec![];
        }
        _ => {}
    }
    fetch_shown_image(state)
}

/// Older messages' images are fetched only once looked at.
fn fetch_shown_image(state: &mut State) -> Vec<Cmd> {
    let SlackPane::Image { index, .. } = &state.slack_view.pane else {
        return vec![];
    };
    let Some(url) = images(state)
        .get(*index)
        .and_then(|(_, file)| file.url.clone())
    else {
        return vec![];
    };
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    if on.images.contains_key(&url) {
        return vec![];
    }
    on.images.insert(url.clone(), Loadable::Loading);
    vec![Cmd::FetchSlackImage(url)]
}

/// A conversation opens; a section's title folds or unfolds it.
pub fn open_selected(state: &mut State) -> Vec<Cmd> {
    match state.slack_view.selected.clone() {
        Some(SlackKey::Conversation(id)) => open_conversation(state, id),
        Some(SlackKey::Section(section)) => fold(state, section),
        None => vec![],
    }
}

/// `u`: unread from the selected message on, as Slack's "Mark unread"
/// does; on the list, from the conversation's latest message. A
/// conversation goes back to the list, where it shows under Unread, since
/// staying in it would read it again.
fn mark_unread(state: &mut State) -> Vec<Cmd> {
    let message = selected(state).map(|m| m.ts.clone());
    let Some(on) = state.slack.on() else {
        return vec![];
    };
    let (channel, thread, ts) = match state.slack_view.pane.base() {
        SlackPane::Image { .. } => return vec![],
        SlackPane::List => {
            let Some(id) = state.slack_view.conversation() else {
                state.notice = Some(Notice::info("Select a conversation to mark unread"));
                return vec![];
            };
            let latest = on
                .activity
                .get(id)
                .and_then(|a| a.latest.clone())
                .or_else(|| match on.history.get(id) {
                    Some(Loadable::Ready(messages)) => messages.last().map(|m| m.ts.clone()),
                    _ => None,
                });
            let Some(latest) = latest else {
                state.notice = Some(Notice::info("Nothing in it to mark unread yet"));
                return vec![];
            };
            (id.to_owned(), None, latest)
        }
        SlackPane::Conversation { id, .. } => {
            let Some(ts) = message else {
                return vec![];
            };
            (id.clone(), None, ts)
        }
        SlackPane::Thread { id, thread, .. } => {
            let Some(ts) = message else {
                return vec![];
            };
            (id.clone(), Some(thread.clone()), ts)
        }
    };
    let label = title(state, &channel);
    let read = ts_before(&ts);
    match &thread {
        Some(_) => {
            state.notice = Some(Notice::info(format!(
                "The thread in {label} is unread from there in Slack"
            )));
        }
        None => {
            if let Some(on) = state.slack.on_mut() {
                let activity = on.activity.entry(channel.clone()).or_default();
                activity.last_read = Some(read.clone());
                activity.unread = true;
                if activity.latest.as_ref().is_none_or(|l| ts_after(&ts, l)) {
                    activity.latest = Some(ts.clone());
                }
            }
            state.slack_view.pane = SlackPane::List;
            state.slack_view.selected = Some(SlackKey::Conversation(channel.clone()));
            reselect(state);
            state.notice = Some(Notice::info(format!("{label} is unread")));
        }
    }
    tracing::info!(%channel, thread = ?thread, "Slack marked unread");
    vec![Cmd::SlackMarkUnread {
        channel,
        thread,
        ts: read,
    }]
}

/// `a`: asks which group the selected conversation goes in.
fn pick_group(state: &mut State) -> Vec<Cmd> {
    let Some(id) = state.slack_view.conversation().map(str::to_owned) else {
        state.notice = Some(Notice::info("Select a conversation to put in a group"));
        return vec![];
    };
    state.modal = Some(Modal::SlackGroup(Box::new(GroupPicker {
        label: title(state, &id),
        conversation: id,
        input: TextField::default(),
        cursor: 0,
    })));
    vec![]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupChoice {
    Existing(String),
    New(String),
}

/// The groups whose name has what was typed, then a new group by that
/// name unless one has it already.
pub fn group_choices(state: &State, picker: &GroupPicker) -> Vec<GroupChoice> {
    let typed = picker.input.0.value().trim();
    let query = typed.to_lowercase();
    let groups = state.slack.on().map_or(&[][..], |on| &on.groups[..]);
    let mut choices: Vec<GroupChoice> = groups
        .iter()
        .filter(|g| g.name.to_lowercase().contains(&query))
        .map(|g| GroupChoice::Existing(g.name.clone()))
        .collect();
    if !typed.is_empty() && !groups.iter().any(|g| g.name.to_lowercase() == query) {
        choices.push(GroupChoice::New(typed.to_owned()));
    }
    choices
}

pub fn group_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::SlackGroup(picker)) = &state.modal else {
        return vec![];
    };
    let choices = group_choices(state, picker);
    let Some(Modal::SlackGroup(picker)) = &mut state.modal else {
        return vec![];
    };
    match key.code {
        KeyCode::Esc => {
            state.modal = None;
            vec![]
        }
        KeyCode::Down | KeyCode::Tab => {
            picker.cursor = (picker.cursor + 1).min(choices.len().saturating_sub(1));
            vec![]
        }
        KeyCode::Up | KeyCode::BackTab => {
            picker.cursor = picker.cursor.saturating_sub(1);
            vec![]
        }
        KeyCode::Enter => {
            let Some(choice) = choices.get(picker.cursor).or(choices.first()) else {
                return vec![];
            };
            let name = match choice {
                GroupChoice::Existing(name) | GroupChoice::New(name) => name.clone(),
            };
            let id = picker.conversation.clone();
            state.modal = None;
            put_in_group(state, &id, &name)
        }
        _ => {
            if let Some(request) = crate::ui::input::request(key) {
                picker.input.0.handle(request);
                picker.cursor = 0;
            }
            vec![]
        }
    }
}

pub fn group_paste(state: &mut State, text: &str) {
    if let Some(Modal::SlackGroup(picker)) = &mut state.modal {
        crate::ui::input::paste(&mut picker.input.0, text);
        picker.cursor = 0;
    }
}

/// Moves the conversation into the group `name`, made when there is none;
/// out of any other group, since it shows in one place.
fn put_in_group(state: &mut State, id: &str, name: &str) -> Vec<Cmd> {
    let label = title(state, id);
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    let Some(directory) = on.directory() else {
        return vec![];
    };
    let Some(conversation) = directory.conversations.iter().find(|c| c.id == id) else {
        tracing::debug!(%id, "the conversation to group is gone from the directory");
        return vec![];
    };
    let reference = directory.reference(conversation);
    let names: Vec<Vec<bool>> = on
        .groups
        .iter()
        .map(|g| {
            g.conversations
                .iter()
                .map(|r| directory.find(r).is_some_and(|c| c.id == id))
                .collect()
        })
        .collect();
    for (group, names) in on.groups.iter_mut().zip(names) {
        let mut names = names.into_iter();
        group
            .conversations
            .retain(|_| !names.next().unwrap_or(false));
    }
    match on.groups.iter_mut().find(|g| g.name == name) {
        Some(group) => group.conversations.push(reference),
        None => on.groups.push(crate::config::SlackGroup {
            name: name.to_owned(),
            conversations: vec![reference],
        }),
    }
    let section = SlackSection::Group(name.to_owned());
    let mut cmds = vec![Cmd::SaveSlackGroups(on.groups.clone())];
    if on.folded.remove(&section) {
        cmds.push(Cmd::SaveSlackFolds(on.folded.iter().cloned().collect()));
    }
    tracing::info!(conversation = %id, group = %name, "Slack conversation grouped");
    state.notice = Some(Notice::info(format!("{label} is in {name} now")));
    reselect(state);
    cmds
}

/// `x`: the selected conversation out of its group, or the selected group
/// gone, its conversations back under Direct messages and Channels.
fn ungroup(state: &mut State) -> Vec<Cmd> {
    let selected = state.slack_view.selected.clone();
    let label = match &selected {
        Some(SlackKey::Conversation(id)) => title(state, id),
        _ => String::new(),
    };
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    let notice = match selected {
        Some(SlackKey::Section(SlackSection::Group(name))) => {
            on.groups.retain(|g| g.name != name);
            on.folded.remove(&SlackSection::Group(name.clone()));
            tracing::info!(group = %name, "Slack group removed");
            format!("The group {name} is gone; its conversations are back in place")
        }
        Some(SlackKey::Conversation(id)) => {
            let Some(directory) = on.directory() else {
                return vec![];
            };
            let found = on.groups.iter().position(|g| {
                g.conversations
                    .iter()
                    .any(|r| directory.find(r).is_some_and(|c| c.id == id))
            });
            let Some(index) = found else {
                state.notice = Some(Notice::info(format!("{label} is in no group")));
                return vec![];
            };
            let keep: Vec<bool> = on.groups[index]
                .conversations
                .iter()
                .map(|r| directory.find(r).is_none_or(|c| c.id != id))
                .collect();
            let group = &mut on.groups[index];
            let mut keep = keep.into_iter();
            group.conversations.retain(|_| keep.next().unwrap_or(true));
            tracing::info!(conversation = %id, group = %group.name, "Slack conversation ungrouped");
            format!("{label} is out of {}", group.name)
        }
        Some(SlackKey::Section(_)) | None => {
            state.notice = Some(Notice::info("Only your own groups can be removed"));
            return vec![];
        }
    };
    let cmds = vec![
        Cmd::SaveSlackGroups(on.groups.clone()),
        Cmd::SaveSlackFolds(on.folded.iter().cloned().collect()),
    ];
    state.notice = Some(Notice::info(notice));
    reselect(state);
    cmds
}

fn fold(state: &mut State, section: SlackSection) -> Vec<Cmd> {
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    if !on.folded.remove(&section) {
        on.folded.insert(section);
    }
    vec![Cmd::SaveSlackFolds(on.folded.iter().cloned().collect())]
}

/// Mine, as only those can be changed or deleted.
fn mine(state: &State, message: &Message) -> bool {
    let me = state
        .slack
        .on()
        .and_then(|on| on.directory())
        .map(|d| d.me.as_str());
    matches!(&message.author, Author::User(id) if Some(id.as_str()) == me)
}

/// `e`: the selected message of mine in the message box, to change.
fn edit_message(state: &mut State) -> Vec<Cmd> {
    let Some(message) = selected(state) else {
        return vec![];
    };
    if !mine(state, message) {
        state.notice = Some(Notice::info("Only your own messages can be edited"));
        return vec![];
    }
    let text = match state.slack.on().and_then(|on| on.directory()) {
        Some(directory) => editable(&message.text, directory),
        None => message.text.clone(),
    };
    let ts = message.ts.clone();
    let Some(reading) = state.slack_view.pane.reading_mut() else {
        return vec![];
    };
    if reading.writing.edits.is_none() && !reading.writing.editor.text().trim().is_empty() {
        state.notice = Some(Notice::info(
            "Send or clear the message you are writing first",
        ));
        return vec![];
    }
    reading.selected = Some(Spot::message(&ts));
    reading.writing = Writing {
        editor: TextArea::new(&text),
        edits: Some(ts),
    };
    reading.keys = KeysIn::Box;
    vec![]
}

/// `d`: asks before the selected message of mine is deleted.
fn ask_delete(state: &mut State) -> Vec<Cmd> {
    let Some((channel, thread)) = state
        .slack_view
        .pane
        .open()
        .map(|(id, thread)| (id.to_owned(), thread.map(str::to_owned)))
    else {
        return vec![];
    };
    let Some(message) = selected(state) else {
        return vec![];
    };
    if !mine(state, message) {
        state.notice = Some(Notice::info("Only your own messages can be deleted"));
        return vec![];
    }
    let preview = plain(&message.text)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    state.modal = Some(Modal::SlackDelete(Box::new(DeleteMessage {
        channel,
        thread,
        ts: message.ts.clone(),
        preview,
    })));
    vec![]
}

/// Keys of the question before deleting: `⏎` or `d` deletes, anything
/// else keeps the message.
pub fn delete_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::SlackDelete(ask)) = state.modal.take() else {
        return vec![];
    };
    if !matches!(key.code, KeyCode::Enter | KeyCode::Char('d')) {
        return vec![];
    }
    let DeleteMessage {
        channel,
        thread,
        ts,
        ..
    } = *ask;
    vec![Cmd::SlackDelete {
        channel,
        thread,
        ts,
    }]
}

/// `⏎` on a message: everything that can be done with it, each with the
/// key that does the same.
fn open_menu(state: &mut State) -> Vec<Cmd> {
    let Some(message) = selected(state) else {
        return vec![];
    };
    let in_thread = matches!(state.slack_view.pane, SlackPane::Thread { .. });
    let mut items: Vec<(&str, Action)> = Vec::new();
    if in_thread {
        items.push(("Reply in the thread", Action::Reply));
    } else {
        if message.is_thread() {
            items.push(("Open the thread", Action::Right));
        }
        items.push(("Reply in the thread", Action::Reply));
        items.push(("Write in the conversation", Action::Write));
    }
    if mine(state, message) {
        items.push(("Edit", Action::Edit));
        items.push(("Delete", Action::Delete));
    }
    items.push(("Mark unread from here", Action::MarkUnread));
    items.push(("Start Claude", Action::Claude));
    items.push(("Start Claude with the prompt to edit", Action::ClaudeEdit));
    if ticket_in_view(state).is_some() {
        items.push(("Its ticket", Action::GoToTicket));
    }
    if mr_in_view(state).is_some() {
        items.push(("Its merge request", Action::OpenMr));
    }
    items.push(("Open in the Slack app", Action::OpenInBrowser));
    items.push(("Copy link", Action::CopyLink));
    let items = items
        .into_iter()
        .map(|(label, action)| (label.to_owned(), key_of(state, action), action))
        .collect();
    state.modal = Some(Modal::SlackMenu(Box::new(MessageMenu { items, cursor: 0 })));
    vec![]
}

/// The key that does `action` in the Slack view, moved or not.
fn key_of(state: &State, action: Action) -> String {
    let ascii = crate::ui::glyphs::ascii();
    if let Some(chord) = state.keymap.moved(action) {
        return chord.label(ascii);
    }
    let key = match action {
        Action::Right => "l",
        Action::Reply => "r",
        Action::Write => "m",
        Action::Edit => "e",
        Action::Delete => "d",
        Action::MarkUnread => "u",
        Action::Claude => "c",
        Action::ClaudeEdit => "C",
        Action::GoToTicket => "\\",
        Action::OpenMr => "O",
        Action::OpenInBrowser => "o",
        Action::CopyLink => "y",
        _ => "",
    };
    key.to_owned()
}

/// Keys of the message menu: `j`/`k` and `⏎` pick an item, its own key does
/// it at once, `Esc` closes the menu.
pub fn menu_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let pressed = state.keymap.action(View::Slack, state.mode(), key);
    let Some(Modal::SlackMenu(menu)) = &mut state.modal else {
        return vec![];
    };
    let count = menu.items.len();
    let picked = match pressed {
        Some(Action::Down) => {
            menu.cursor = (menu.cursor + 1) % count.max(1);
            None
        }
        Some(Action::Up) => {
            menu.cursor = (menu.cursor + count.saturating_sub(1)) % count.max(1);
            None
        }
        Some(Action::Open) => menu.items.get(menu.cursor).map(|(_, _, action)| *action),
        Some(Action::Back | Action::Quit) => {
            state.modal = None;
            return vec![];
        }
        Some(stay @ (Action::ClaudeStay | Action::ClaudeEditStay)) => Some(stay),
        Some(action) => menu
            .items
            .iter()
            .find(|(_, _, a)| *a == action)
            .map(|(_, _, a)| *a),
        None => None,
    };
    let Some(action) = picked else {
        return vec![];
    };
    state.modal = None;
    super::update::act(state, action)
}

/// A channel or person picked in the palette.
pub fn from_palette(state: &mut State, id: &str, what: super::palette::Do) -> Vec<Cmd> {
    use super::palette::Do;
    if what == Do::Browser {
        let team = state.slack.on().and_then(|on| on.directory());
        return match team {
            Some(directory) if !directory.team_id.is_empty() => {
                vec![Cmd::OpenUrl(app_link(&directory.team_id, id, None))]
            }
            Some(directory) => vec![Cmd::OpenUrl(format!("{}archives/{id}", directory.team_url))],
            None => vec![],
        };
    }
    // Opening what the filter hides clears it.
    state.slack_view.filter = super::state::ListFilter::Off;
    let mut cmds = open_conversation(state, id.to_owned());
    if what == Do::Write {
        start_writing(state);
    }
    cmds.extend(counts(state));
    cmds
}

pub fn open_conversation(state: &mut State, id: String) -> Vec<Cmd> {
    state.view = View::Slack;
    state.slack_view.selected = Some(SlackKey::Conversation(id.clone()));
    let new_from = state
        .slack
        .on()
        .and_then(|on| on.activity.get(&id))
        .and_then(|a| a.last_read.clone());
    state.slack_view.pane = SlackPane::Conversation {
        id,
        reading: Reading {
            new_from,
            ..Reading::default()
        },
    };
    let mut cmds = refresh_open(state);
    cmds.extend(mark_read(state));
    cmds.extend(fetch_images(state));
    cmds
}

fn open_thread(state: &mut State, write: bool) -> Vec<Cmd> {
    let SlackPane::Conversation { id, reading } = &state.slack_view.pane else {
        return vec![];
    };
    let Some(message) = selected(state) else {
        return vec![];
    };
    state.slack_view.pane = SlackPane::Thread {
        id: id.clone(),
        thread: message.thread().to_owned(),
        reading: Reading::default(),
        from: Reading {
            keys: KeysIn::Messages,
            ..reading.clone()
        },
    };
    if write {
        start_writing(state);
    }
    let mut cmds = refresh_open(state);
    cmds.extend(fetch_images(state));
    cmds
}

fn start_writing(state: &mut State) {
    if let Some(reading) = state.slack_view.pane.reading_mut() {
        reading.keys = KeysIn::Box;
    }
}

fn on_image(state: &State) -> bool {
    state
        .slack_view
        .pane
        .reading()
        .and_then(|r| r.selected.as_ref())
        .is_some_and(|spot| spot.image.is_some())
}

fn back(state: &mut State) {
    let image = match &state.slack_view.pane {
        SlackPane::Image { index, .. } => images(state).get(*index).map(|(spot, _)| spot.clone()),
        _ => None,
    };
    state.slack_view.pane = match std::mem::take(&mut state.slack_view.pane) {
        SlackPane::Image { mut back, .. } => {
            if let (Some(spot), Some(reading)) = (image, back.reading_mut()) {
                reading.selected = Some(spot);
            }
            *back
        }
        SlackPane::Thread { id, from, .. } => SlackPane::Conversation { id, reading: from },
        SlackPane::Conversation { .. } | SlackPane::List => SlackPane::List,
    };
}

/// Keys of the message box: `⏎` sends, Shift or Alt with it starts a new
/// line. `Esc`, or `↑` on its first line, goes back to the messages,
/// keeping what was written; an edit is dropped. `Ctrl-c` clears it.
pub fn write_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let newline = key
        .modifiers
        .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT);
    let send = match key.code {
        KeyCode::Enter if !newline => true,
        KeyCode::Char('s') if ctrl => true,
        _ => false,
    };
    if send {
        return post(state);
    }
    let Some(reading) = state.slack_view.pane.reading_mut() else {
        return vec![];
    };
    let writing = &mut reading.writing;
    match key.code {
        KeyCode::Esc => leave_box(reading),
        KeyCode::Up
            if writing.editor.cursor().0 == 0 && !key.modifiers.contains(KeyModifiers::SHIFT) =>
        {
            leave_box(reading)
        }
        KeyCode::Char('c') if ctrl => reading.writing = Writing::default(),
        KeyCode::Enter => {
            writing
                .editor
                .handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        _ => {
            writing.editor.handle(key);
        }
    }
    vec![]
}

fn leave_box(reading: &mut Reading) {
    reading.keys = KeysIn::Messages;
    if reading.writing.edits.is_some() {
        reading.writing = Writing::default();
    }
}

pub fn write_paste(state: &mut State, text: &str) {
    if let Some(reading) = state.slack_view.pane.reading_mut()
        && reading.keys == KeysIn::Box
    {
        reading.writing.editor.insert_str(text);
    }
}

fn post(state: &mut State) -> Vec<Cmd> {
    let Some((id, thread)) = state
        .slack_view
        .pane
        .open()
        .map(|(id, thread)| (id.to_owned(), thread.map(str::to_owned)))
    else {
        return vec![];
    };
    let Some(writing) = state.slack_view.pane.reading().map(|r| &r.writing) else {
        return vec![];
    };
    let text = writing.editor.text().trim().to_owned();
    let edit = writing.edits.clone();
    if text.is_empty() {
        if edit.is_some() {
            state.notice = Some(Notice::info(
                "An empty message is deleted with d, not saved",
            ));
        }
        return vec![];
    }
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    if on.posting.is_some() {
        return vec![];
    }
    let text = match on.directory() {
        Some(directory) => sendable(&text, directory),
        None => text,
    };
    on.posting = Some((id.clone(), thread.clone()));
    vec![Cmd::SlackPost {
        channel: id,
        thread,
        text,
        edit,
    }]
}

/// Marks the open conversation read up to its newest message, as Slack
/// does when it is looked at.
fn mark_read(state: &mut State) -> Vec<Cmd> {
    if state.view != View::Slack {
        return vec![];
    }
    let SlackPane::Conversation { id, .. } = &state.slack_view.pane else {
        return vec![];
    };
    let id = id.clone();
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    let Some(Loadable::Ready(messages)) = on.history.get(&id) else {
        return vec![];
    };
    let Some(newest) = messages.last().map(|m| m.ts.clone()) else {
        return vec![];
    };
    let activity = on.activity.entry(id.clone()).or_default();
    if activity
        .last_read
        .as_ref()
        .is_some_and(|read| !ts_after(&newest, read))
    {
        return vec![];
    }
    activity.last_read = Some(newest.clone());
    activity.unread = false;
    activity.mentions = 0;
    if activity
        .latest
        .as_ref()
        .is_none_or(|l| ts_after(&newest, l))
    {
        activity.latest = Some(newest.clone());
    }
    vec![Cmd::SlackMark {
        channel: id,
        ts: newest,
    }]
}

/// Images of the newest messages shown, fetched once each.
fn fetch_images(state: &mut State) -> Vec<Cmd> {
    let urls: Vec<String> = match messages(state) {
        Some(Loadable::Ready(messages)) => messages
            .iter()
            .rev()
            .take(IMAGES_OF_LATEST)
            .flat_map(|m| m.files.iter())
            .filter(|f| f.image)
            .filter_map(|f| f.url.clone())
            .collect(),
        _ => return vec![],
    };
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    let mut cmds = Vec::new();
    for url in urls {
        if !on.images.contains_key(&url) {
            on.images.insert(url.clone(), Loadable::Loading);
            cmds.push(Cmd::FetchSlackImage(url));
        }
    }
    cmds
}

pub fn event(state: &mut State, event: SlackEvent) -> Vec<Cmd> {
    match event {
        SlackEvent::Directory(_) | SlackEvent::Sent { .. } => super::share::event(state, event),
        SlackEvent::Tick => {
            let Some(on) = state.slack.on_mut() else {
                return vec![];
            };
            on.ticks = on.ticks.wrapping_add(1);
            let ticks = on.ticks;
            if state.view != View::Slack {
                return vec![];
            }
            let mut cmds = if ticks % COUNTS_EVERY == 0 {
                counts(state)
            } else {
                vec![]
            };
            cmds.extend(refresh_open(state));
            cmds
        }
        SlackEvent::Counts(result) => {
            let Some(on) = state.slack.on_mut() else {
                return vec![];
            };
            on.fetching.remove(SlackOn::COUNTS);
            match result {
                Ok((counts, found)) => {
                    on.counts_failing = false;
                    if let Loadable::Ready(directory) = &mut on.directory {
                        for conversation in found {
                            if !directory
                                .conversations
                                .iter()
                                .any(|c| c.id == conversation.id)
                            {
                                tracing::debug!(id = %conversation.id, "new Slack conversation");
                                directory.conversations.push(conversation);
                            }
                        }
                    }
                    for (id, mut activity) in counts {
                        // What Kanso marked read is newer than an answer
                        // that crossed it.
                        if let Some(mine) = on.activity.get(&id).and_then(|a| a.last_read.clone())
                            && activity
                                .last_read
                                .as_ref()
                                .is_none_or(|r| ts_after(&mine, r))
                        {
                            activity.last_read = Some(mine);
                        }
                        on.activity.insert(id, activity);
                    }
                }
                Err(error) if on.counts_failing => {
                    tracing::debug!(%error, "Slack counts not read");
                }
                Err(error) => {
                    tracing::warn!(%error, "Slack counts not read; the list shows no news");
                    on.counts_failing = true;
                }
            }
            if state.slack_view.selected.is_none() {
                state.slack_view.selected = first(state);
            }
            vec![]
        }
        SlackEvent::History { channel, result } => {
            let Some(on) = state.slack.on_mut() else {
                return vec![];
            };
            on.fetching.remove(&history_key(&channel));
            match result {
                Ok(messages) => {
                    on.history.insert(channel, Loadable::Ready(messages));
                }
                Err(error) => {
                    if matches!(on.history.get(&channel), Some(Loadable::Ready(_))) {
                        tracing::debug!(%channel, %error, "keeping the messages shown");
                    } else {
                        on.history.insert(channel, Loadable::Failed(error));
                    }
                }
            }
            let mut cmds = mark_read(state);
            cmds.extend(fetch_images(state));
            cmds
        }
        SlackEvent::Replies {
            channel,
            thread,
            result,
        } => {
            let Some(on) = state.slack.on_mut() else {
                return vec![];
            };
            on.fetching.remove(&thread_key(&channel, &thread));
            let key = (channel, thread);
            match result {
                Ok(messages) => {
                    on.threads.insert(key, Loadable::Ready(messages));
                }
                Err(error) => {
                    if matches!(on.threads.get(&key), Some(Loadable::Ready(_))) {
                        tracing::debug!(channel = %key.0, %error, "keeping the thread shown");
                    } else {
                        on.threads.insert(key, Loadable::Failed(error));
                    }
                }
            }
            fetch_images(state)
        }
        SlackEvent::Posted {
            channel,
            thread,
            edit,
            result,
        } => {
            let Some(on) = state.slack.on_mut() else {
                return vec![];
            };
            on.posting = None;
            match result {
                Ok(_) => {
                    let here = state
                        .slack_view
                        .pane
                        .open()
                        .is_some_and(|(id, open)| id == channel && open == thread.as_deref());
                    if here && let Some(reading) = state.slack_view.pane.reading_mut() {
                        reading.writing = Writing::default();
                        // An edited message keeps the cursor and the keys go
                        // back to it; after a new one the box stays, to go on.
                        if edit.is_some() {
                            reading.keys = KeysIn::Messages;
                        } else {
                            reading.selected = None;
                        }
                    } else {
                        tracing::debug!(%channel, "Slack message sent from a pane no longer shown");
                    }
                    refresh_open(state)
                }
                Err(error) => {
                    let to = title(state, &channel);
                    state.notice = Some(Notice::error(match edit {
                        Some(_) => format!("Not changed in {to}: {error}"),
                        None => format!("Not sent to {to}: {error}"),
                    }));
                    vec![]
                }
            }
        }
        SlackEvent::Deleted {
            channel,
            thread,
            ts,
            result,
        } => match result {
            Ok(()) => {
                if let Some(on) = state.slack.on_mut() {
                    let gone = |list: &mut Loadable<Vec<Message>>| {
                        if let Loadable::Ready(messages) = list {
                            messages.retain(|m| m.ts != ts);
                        }
                    };
                    on.history.get_mut(&channel).map(gone);
                    if let Some(thread) = &thread {
                        on.threads
                            .get_mut(&(channel.clone(), thread.clone()))
                            .map(gone);
                    }
                }
                // The cursor was on it: the newest is followed again.
                if let Some(reading) = state.slack_view.pane.reading_mut()
                    && reading.selected.as_ref().is_some_and(|spot| spot.ts == ts)
                {
                    reading.selected = None;
                }
                refresh_open(state)
            }
            Err(error) => {
                let from = title(state, &channel);
                state.notice = Some(Notice::error(format!("Not deleted from {from}: {error}")));
                vec![]
            }
        },
        SlackEvent::Image { url, result } => {
            if let Some(on) = state.slack.on_mut() {
                on.images.insert(
                    url,
                    match result {
                        Ok(image) => Loadable::Ready(image),
                        Err(error) => Loadable::Failed(error),
                    },
                );
            }
            vec![]
        }
    }
}

/// What `c` asks Claude in the Slack view: about the selected message's
/// thread, the open thread, or a conversation's latest messages. When they
/// name a ticket or merge request Kanso knows, Claude works on that one.
pub fn task(state: &State) -> Result<Task, String> {
    let on = state.slack.on().ok_or("Slack is not set up")?;
    let directory = on.directory();
    let (id, messages): (String, Vec<&Message>) = match state.slack_view.pane.base() {
        SlackPane::Image { .. } => return Err("No conversation open".to_owned()),
        SlackPane::List => {
            let id = state
                .slack_view
                .conversation()
                .map(str::to_owned)
                .ok_or("No conversation selected")?;
            let Some(Loadable::Ready(messages)) = on.history.get(&id) else {
                return Err("Open the conversation first".to_owned());
            };
            let skip = messages.len().saturating_sub(CLAUDE_MESSAGES);
            (id, messages.iter().skip(skip).collect())
        }
        SlackPane::Conversation { id, .. } => {
            let message = selected(state).ok_or("No message selected")?;
            let thread = on.threads.get(&(id.clone(), message.thread().to_owned()));
            match thread {
                Some(Loadable::Ready(thread)) => (id.clone(), thread.iter().collect()),
                _ => (id.clone(), vec![message]),
            }
        }
        SlackPane::Thread { id, .. } => match messages(state) {
            Some(Loadable::Ready(thread)) => (id.clone(), thread.iter().collect()),
            _ => return Err("The thread is still loading".to_owned()),
        },
    };
    let channel = title(state, &id);
    let names = name_of(directory);
    let text = messages
        .iter()
        .map(|m| {
            let at = crate::domain::slack::time_of(&m.ts)
                .map(|at| {
                    let at = at.to_zoned_datetime(jiff::tz::TimeZone::system());
                    format!(" ({})", at.strftime("%d %b %H:%M"))
                })
                .unwrap_or_default();
            format!(
                "{}{at}:\n{}",
                author(directory, &m.author),
                m.markdown(&names)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let named: Vec<Reference> = messages.iter().flat_map(|m| references(&m.text)).collect();
    let ticket = named.iter().find_map(|r| match r {
        Reference::Ticket(key) => state.issue(&IssueKey(key.clone())),
        Reference::MergeRequest { .. } => None,
    });
    let mr = named.iter().find_map(|r| match r {
        Reference::MergeRequest { project, iid } => state.gitlab.mrs.values().find(|mr| {
            mr.iid == *iid
                && (mr.project == *project || mr.project.ends_with(&format!("/{project}")))
        }),
        Reference::Ticket(_) => None,
    });
    let base = match (ticket, mr) {
        (Some(issue), _) => super::claude_task::ticket(state, &issue.key)?,
        (None, Some(mr)) => super::claude_task::merge_request(state, mr, None),
        (None, None) => super::claude_task::new_chat(),
    };
    let mut vars = base.vars.clone();
    for name in ["key", "summary", "mr", "title", "url"] {
        if !vars.iter().any(|(n, _)| n == name) {
            vars.push((name.to_owned(), String::new()));
        }
    }
    vars.push(("channel".to_owned(), channel.clone()));
    vars.push(("thread".to_owned(), text));
    let label = match &base.subject {
        Subject::Unlinked => format!("slack {channel}"),
        _ => format!("slack {}", base.label),
    };
    Ok(Task {
        label,
        kind: PromptKind::SlackThread,
        vars,
        prompt: None,
        cwd: None,
        model: None,
        effort: None,
        ..base
    })
}

/// The list changed under the cursor (a filter, a fold, a group): the
/// selection stays on a shown row, the section of a conversation folded
/// away, else the first.
pub fn reselect(state: &mut State) {
    let shown: Vec<SlackKey> = rows(state).iter().map(ListRow::key).collect();
    let Some(selected) = state.slack_view.selected.clone() else {
        state.slack_view.selected = first(state);
        return;
    };
    if shown.contains(&selected) {
        return;
    }
    let mut section = None;
    let mut found = None;
    for row in list(state, true) {
        match row {
            ListRow::Section(row) => section = Some(SlackKey::Section(row.section)),
            ListRow::Conversation(row) if matches!(&selected, SlackKey::Conversation(id) if *id == row.id) =>
            {
                found = section.take();
                break;
            }
            ListRow::Conversation(_) => {}
        }
    }
    let section = found;
    state.slack_view.selected = section
        .filter(|section| shown.contains(section))
        .or_else(|| first(state));
}
