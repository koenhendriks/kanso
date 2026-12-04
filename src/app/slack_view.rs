//! The Slack view (S2 in `docs/SLACK.md`): conversations on the left, the
//! open one (or a thread in it) beside them, read and answered in Kanso.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::keymap::Action;
use super::msg::SlackEvent;
use super::state::{Focus, Loadable, Notice, Reading, SlackFocus, SlackOn, SlackPane, State, View};
use super::textarea::TextArea;
use crate::claude::prompt::PromptKind;
use crate::claude::task::{Subject, Task};
use crate::domain::filter::TextFilter;
use crate::domain::slack::{
    Author, Conversation, ConversationKind, Directory, Message, Reference, permalink, references,
    ts_after,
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
    Heading(&'static str),
    Conversation(Row),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub unread: bool,
    /// Direct messages and mentions not read yet.
    pub mentions: u32,
}

/// Direct messages, then channels, each with the latest activity first;
/// what Slack gave no activity for after, by name.
pub fn rows(state: &State) -> Vec<ListRow> {
    let Some(on) = state.slack.on() else {
        return vec![];
    };
    let Some(directory) = on.directory() else {
        return vec![];
    };
    let mut filter = TextFilter::words(state.slack_view.filter.query());
    let mut direct = Vec::new();
    let mut channels = Vec::new();
    for conversation in &directory.conversations {
        let label = label(directory, conversation);
        if let Some(filter) = &mut filter
            && !filter.matches_text(&label)
        {
            continue;
        }
        let activity = on.activity.get(&conversation.id);
        let latest = activity.and_then(|a| a.latest.clone());
        let unread = activity.is_some_and(|a| {
            a.unread
                && match (&a.latest, &a.last_read) {
                    (Some(latest), Some(read)) => ts_after(latest, read),
                    _ => true,
                }
        });
        let row = (
            latest,
            Row {
                id: conversation.id.clone(),
                label,
                unread,
                mentions: activity.map_or(0, |a| if unread { a.mentions } else { 0 }),
            },
        );
        match conversation.kind {
            ConversationKind::Channel { .. } => channels.push(row),
            ConversationKind::Direct { .. } | ConversationKind::Group => direct.push(row),
        }
    }
    let mut out = Vec::new();
    for (title, mut list) in [("Direct messages", direct), ("Channels", channels)] {
        if list.is_empty() {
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
        out.push(ListRow::Heading(title));
        out.extend(list.into_iter().map(|(_, row)| ListRow::Conversation(row)));
    }
    out
}

pub fn label(directory: &Directory, conversation: &Conversation) -> String {
    match &conversation.kind {
        ConversationKind::Channel { .. } => format!("#{}", conversation.name),
        ConversationKind::Direct { user } => directory
            .users
            .iter()
            .find(|u| u.id == *user)
            .map_or_else(|| user.clone(), |u| u.label().to_owned()),
        ConversationKind::Group => conversation.name.clone(),
    }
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
                .map(|c| label(d, c))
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
    match &state.slack_view.pane {
        SlackPane::List => None,
        SlackPane::Conversation { id, .. } => on.history.get(id),
        SlackPane::Thread { id, thread, .. } => on.threads.get(&(id.clone(), thread.clone())),
    }
}

/// The message the keys are on: the selected one, else the newest.
pub fn selected(state: &State) -> Option<&Message> {
    let Some(Loadable::Ready(messages)) = messages(state) else {
        return None;
    };
    let reading = state.slack_view.pane.reading()?;
    match &reading.selected {
        Some(ts) => messages.iter().find(|m| m.ts == *ts).or(messages.last()),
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

/// The selected message in Slack, or the conversation from the list.
pub fn link_in_view(state: &State) -> Option<String> {
    let directory = state.slack.on()?.directory()?;
    match &state.slack_view.pane {
        SlackPane::List => {
            let id = state.slack_view.selected.as_ref()?;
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

fn first(state: &State) -> Option<String> {
    rows(state).into_iter().find_map(|row| match row {
        ListRow::Conversation(row) => Some(row.id),
        ListRow::Heading(_) => None,
    })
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
        (_, Action::OpenInBrowser) => match link_in_view(state) {
            Some(url) => vec![Cmd::OpenUrl(url)],
            None => vec![],
        },
        (SlackPane::List, Action::Down | Action::Up | Action::Top | Action::Bottom)
        | (SlackPane::List, Action::HalfPageDown | Action::HalfPageUp) => {
            move_in_list(state, action);
            vec![]
        }
        (SlackPane::List, Action::Open | Action::Right) => open_selected(state),
        (SlackPane::List, Action::Write | Action::Reply) => {
            let cmds = open_selected(state);
            start_writing(state);
            cmds
        }
        (SlackPane::List, _) => vec![],
        (_, Action::Down | Action::Up | Action::Top | Action::Bottom)
        | (_, Action::HalfPageDown | Action::HalfPageUp) => {
            move_in_messages(state, action);
            fetch_images(state)
        }
        (SlackPane::Conversation { .. }, Action::Open | Action::Right) => open_thread(state, false),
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
    let ids: Vec<String> = rows(state)
        .into_iter()
        .filter_map(|row| match row {
            ListRow::Conversation(row) => Some(row.id),
            ListRow::Heading(_) => None,
        })
        .collect();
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

fn move_in_messages(state: &mut State, action: Action) {
    let Some(Loadable::Ready(messages)) = messages(state) else {
        return;
    };
    let stamps: Vec<String> = messages.iter().map(|m| m.ts.clone()).collect();
    let Some(last) = stamps.len().checked_sub(1) else {
        return;
    };
    let Some(reading) = state.slack_view.pane.reading_mut() else {
        return;
    };
    let at = reading
        .selected
        .as_ref()
        .and_then(|ts| stamps.iter().position(|s| s == ts))
        .unwrap_or(last);
    let to = match action {
        Action::Top => 0,
        Action::Bottom => last,
        Action::Down => (at + 1).min(last),
        Action::Up => at.saturating_sub(1),
        Action::HalfPageDown => (at + 5).min(last),
        Action::HalfPageUp => at.saturating_sub(5),
        _ => at,
    };
    // The newest selected follows new messages as they come.
    reading.selected = (to != last).then(|| stamps[to].clone());
}

pub fn open_selected(state: &mut State) -> Vec<Cmd> {
    let Some(id) = state.slack_view.selected.clone() else {
        return vec![];
    };
    open_conversation(state, id)
}

pub fn open_conversation(state: &mut State, id: String) -> Vec<Cmd> {
    state.view = View::Slack;
    state.slack_view.selected = Some(id.clone());
    state.slack_view.pane = SlackPane::Conversation {
        id,
        reading: Reading::default(),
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
        from: reading.selected.clone(),
    };
    if write {
        start_writing(state);
    }
    let mut cmds = refresh_open(state);
    cmds.extend(fetch_images(state));
    cmds
}

fn start_writing(state: &mut State) {
    if let Some(reading) = state.slack_view.pane.reading_mut()
        && reading.writing.is_none()
    {
        reading.writing = Some(TextArea::new(""));
    }
}

fn back(state: &mut State) {
    state.slack_view.pane = match std::mem::take(&mut state.slack_view.pane) {
        SlackPane::Thread { id, from, .. } => SlackPane::Conversation {
            id,
            reading: Reading {
                selected: from,
                writing: None,
            },
        },
        SlackPane::Conversation { .. } | SlackPane::List => SlackPane::List,
    };
}

/// Keys of the message box: `⏎` sends, Shift or Alt with it starts a new
/// line, `Esc` drops what was written.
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
    let Some(editor) = &mut reading.writing else {
        return vec![];
    };
    match key.code {
        KeyCode::Esc => reading.writing = None,
        KeyCode::Char('c') if ctrl => reading.writing = None,
        KeyCode::Enter => {
            editor.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        _ => {
            editor.handle(key);
        }
    }
    vec![]
}

pub fn write_paste(state: &mut State, text: &str) {
    if let Some(Reading {
        writing: Some(editor),
        ..
    }) = state.slack_view.pane.reading_mut()
    {
        editor.insert_str(text);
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
    let text = state
        .slack_view
        .pane
        .reading()
        .and_then(|r| r.writing.as_ref())
        .map(|editor| editor.text().trim().to_owned())
        .unwrap_or_default();
    if text.is_empty() {
        return vec![];
    }
    let Some(on) = state.slack.on_mut() else {
        return vec![];
    };
    if on.posting.is_some() {
        return vec![];
    }
    on.posting = Some((id.clone(), thread.clone()));
    vec![Cmd::SlackPost {
        channel: id,
        thread,
        text,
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
                        reading.writing = None;
                        reading.selected = None;
                    }
                    refresh_open(state)
                }
                Err(error) => {
                    let to = title(state, &channel);
                    state.notice = Some(Notice::error(format!("Not sent to {to}: {error}")));
                    vec![]
                }
            }
        }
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
    let (id, messages): (String, Vec<&Message>) = match &state.slack_view.pane {
        SlackPane::List => {
            let id = state
                .slack_view
                .selected
                .clone()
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
        ..base
    })
}

/// The filter of the list was changed: the selection stays on a shown row.
pub fn reselect(state: &mut State) {
    let ids: Vec<String> = rows(state)
        .into_iter()
        .filter_map(|row| match row {
            ListRow::Conversation(row) => Some(row.id),
            ListRow::Heading(_) => None,
        })
        .collect();
    if state
        .slack_view
        .selected
        .as_ref()
        .is_none_or(|id| !ids.contains(id))
    {
        state.slack_view.selected = ids.into_iter().next();
    }
}
