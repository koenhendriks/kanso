//! The Mail view: the inbox as conversations, newest first, under a row for
//! the whole inbox, with the selected conversation beside them. A thread is
//! fetched (with the replies from Sent) when its conversation is selected,
//! one at a time. `x`, `u` and `!` change every inbox message of the
//! conversation, shown at once and put back when the server refuses. `c`
//! starts Claude on the conversation, or on the whole inbox from its row
//! (`task`).

use super::cmd::Cmd;
use super::keymap::Action;
use super::msg::MailEvent;
use super::state::{Loadable, Mail, MailPane, Notice, State, View};
use crate::claude::prompt::PromptKind;
use crate::claude::task::{Subject, Task};
use crate::domain::IssueKey;
use crate::domain::filter::TextFilter;
use crate::domain::mail::{Conversation, MailChange, MailMessage, conversations, strip_quoted};

/// How old the list may be before opening the view lists again.
/// Pictures fetched from the web for one conversation at most.
const IMAGES_PER_THREAD: usize = 40;
const STALE: jiff::SignedDuration = jiff::SignedDuration::from_mins(2);
/// Rows `Ctrl-d` / `Ctrl-u` scroll the thread.
const PAGE: u16 = 10;
/// How many conversations the inbox task lists for Claude to start from.
const OVERVIEW: usize = 60;

/// Every conversation in the inbox, newest first.
pub fn rows_unfiltered(state: &State) -> Vec<Conversation<'_>> {
    let Some(on) = state.mail.on() else {
        return vec![];
    };
    let all: Vec<&MailMessage> = on.messages().iter().collect();
    conversations(&all)
}

/// The conversations the filter keeps, newest first.
pub fn rows(state: &State) -> Vec<Conversation<'_>> {
    let mut list = rows_unfiltered(state);
    if let Some(mut filter) = TextFilter::words(state.mail_view.filter.query()) {
        list.retain(|c| {
            let text: String = c
                .messages
                .iter()
                .map(|m| m.text())
                .collect::<Vec<_>>()
                .join(" ");
            filter.matches_text(&text)
        });
    }
    list
}

/// The selected conversation; `None` while the cursor is on the inbox row.
pub fn selected(state: &State) -> Option<Conversation<'_>> {
    let id = state.mail_view.selected.as_deref()?;
    rows(state).into_iter().find(|c| c.id == id)
}

pub fn shown(state: &mut State) -> Vec<Cmd> {
    reselect(state);
    let Some(on) = state.mail.on() else {
        return vec![];
    };
    let fresh = on
        .at
        .is_some_and(|at| jiff::Timestamp::now().duration_since(at) < STALE);
    let mut cmds = if fresh { vec![] } else { list(state) };
    cmds.extend(fetch_thread(state));
    cmds
}

fn list(state: &mut State) -> Vec<Cmd> {
    let Some(on) = state.mail.on_mut() else {
        return vec![];
    };
    if on.fetching {
        return vec![];
    }
    on.fetching = true;
    vec![Cmd::MailList]
}

/// The selected conversation's thread, unless it is in or another fetch
/// runs (which asks for the selected one again when it ends).
fn fetch_thread(state: &mut State) -> Vec<Cmd> {
    let Some((id, uid)) = selected(state).map(|c| (c.id.to_owned(), c.latest().uid)) else {
        return vec![];
    };
    let Some(on) = state.mail.on_mut() else {
        return vec![];
    };
    if on.thread_fetching.is_some() || matches!(on.threads.get(&id), Some(Loadable::Ready(_))) {
        return vec![];
    }
    on.threads.insert(id.clone(), Loadable::Loading);
    on.thread_fetching = Some(id.clone());
    vec![Cmd::MailThread {
        conversation: id,
        uid,
    }]
}

fn off_notice(state: &mut State) -> bool {
    match &state.mail {
        Mail::On(_) => false,
        Mail::Off => {
            state.notice = Some(Notice::info("Mail is not signed in: run kanso mail login"));
            true
        }
        Mail::Broken(error) => {
            state.notice = Some(Notice::error(error.clone()));
            true
        }
    }
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    if action == Action::Quit {
        state.quit = true;
        return vec![];
    }
    if off_notice(state) {
        return vec![];
    }
    let pane = state.mail_view.pane;
    match action {
        Action::Refresh => {
            let mut cmds = list(state);
            if let (Some(id), Some(on)) = (state.mail_view.selected.clone(), state.mail.on_mut())
                && on.thread_fetching.is_none()
            {
                on.threads.remove(&id);
            }
            cmds.extend(fetch_thread(state));
            cmds
        }
        Action::HalfPageDown | Action::HalfPageUp if pane != MailPane::List => {
            if let MailPane::Thread { scroll } = pane {
                state.mail_view.pane = MailPane::Thread {
                    scroll: if action == Action::HalfPageDown {
                        scroll.saturating_add(PAGE)
                    } else {
                        scroll.saturating_sub(PAGE)
                    },
                };
            }
            vec![]
        }
        Action::Down | Action::Up | Action::Top | Action::Bottom => match pane {
            MailPane::Thread { scroll } => {
                let scroll = match action {
                    Action::Down => scroll.saturating_add(1),
                    Action::Up => scroll.saturating_sub(1),
                    Action::Top => 0,
                    _ => u16::MAX,
                };
                state.mail_view.pane = MailPane::Thread { scroll };
                vec![]
            }
            MailPane::List => {
                move_cursor(state, action);
                fetch_thread(state)
            }
        },
        Action::HalfPageDown | Action::HalfPageUp => {
            move_cursor(state, action);
            fetch_thread(state)
        }
        // On the inbox row, Enter asks Claude about it, as `c` does.
        Action::Open if pane == MailPane::List && state.mail_view.selected.is_none() => {
            super::launch::start(
                state,
                crate::claude::Intent::Claude { resume: false },
                false,
            )
        }
        Action::Open | Action::Right if pane == MailPane::List => {
            let Some(unread) = selected(state).map(|c| c.unread() > 0) else {
                return vec![];
            };
            state.mail_view.pane = MailPane::Thread { scroll: 0 };
            let mut cmds = fetch_thread(state);
            // Opening a conversation reads it, as in Outlook.
            if unread {
                cmds.extend(change(state, MailChange::Read, false));
            }
            cmds
        }
        Action::Back | Action::Left => {
            state.mail_view.pane = MailPane::List;
            vec![]
        }
        Action::Archive => change(state, MailChange::Archive, true),
        Action::ToggleRead => {
            let unread = selected(state).is_some_and(|c| c.unread() > 0);
            let what = if unread {
                MailChange::Read
            } else {
                MailChange::Unread
            };
            change(state, what, true)
        }
        Action::ToggleFlag => {
            let flagged = selected(state).is_some_and(|c| c.flagged());
            let what = if flagged {
                MailChange::Unflag
            } else {
                MailChange::Flag
            };
            change(state, what, true)
        }
        Action::OpenInBrowser => vec![Cmd::OpenUrl("https://outlook.office.com/mail/".to_owned())],
        _ => vec![],
    }
}

/// Changes the selected conversation's inbox messages and shows it at once;
/// `MailEvent::Changed` puts them back when the server refuses. An archived
/// conversation leaves the list, and the cursor goes to the next one.
fn change(state: &mut State, what: MailChange, say: bool) -> Vec<Cmd> {
    let Some((id, before)) = selected(state).map(|c| {
        let before: Vec<MailMessage> = c
            .messages
            .iter()
            .filter(|m| m.folder == "INBOX")
            .map(|m| (*m).clone())
            .collect();
        (c.id.to_owned(), before)
    }) else {
        state.notice = Some(Notice::info("No conversation selected"));
        return vec![];
    };
    if what == MailChange::Archive {
        move_cursor(state, Action::Down);
        if state.mail_view.selected.as_deref() == Some(id.as_str()) {
            move_cursor(state, Action::Up);
        }
        if state.mail_view.selected.as_deref() == Some(id.as_str()) {
            state.mail_view.selected = None;
        }
        state.mail_view.pane = MailPane::List;
    }
    if let Some(Loadable::Ready(messages)) = state.mail.on_mut().map(|on| &mut on.messages) {
        if what == MailChange::Archive {
            messages.retain(|m| m.conversation != id);
        } else {
            for m in messages.iter_mut().filter(|m| m.conversation == id) {
                what.apply(m);
            }
        }
    }
    if say {
        let count = before.len();
        state.notice = Some(Notice::info(format!(
            "{} {}…",
            what.doing(),
            if count == 1 {
                "1 message".to_owned()
            } else {
                format!("{count} messages")
            }
        )));
    }
    let mut cmds = vec![Cmd::MailChange {
        conversation: id,
        change: what,
        before,
    }];
    cmds.extend(fetch_thread(state));
    cmds
}

pub fn event(state: &mut State, event: MailEvent) -> Vec<Cmd> {
    let showing = state.view == View::Mail;
    let Some(on) = state.mail.on_mut() else {
        tracing::debug!("a mail answer while mail is off");
        return vec![];
    };
    match event {
        MailEvent::Listed(Ok(list)) => {
            on.fetching = false;
            on.error = None;
            tracing::debug!(messages = list.messages.len(), "mail inbox listed");
            // A conversation with a new message, or gone, is fetched anew.
            let latest = |messages: &[MailMessage], id: &str| {
                messages
                    .iter()
                    .filter(|m| m.conversation == id)
                    .map(|m| m.uid)
                    .max()
            };
            let old = on.messages().to_vec();
            let fetching = on.thread_fetching.clone();
            on.threads.retain(|id, _| {
                Some(id) == fetching.as_ref()
                    || (latest(&list.messages, id).is_some()
                        && latest(&list.messages, id) == latest(&old, id))
            });
            on.messages = Loadable::Ready(list.messages.clone());
            on.at = Some(list.at);
            reselect(state);
            let mut cmds = vec![Cmd::SaveMail(Box::new(list))];
            if showing {
                cmds.extend(fetch_thread(state));
            }
            cmds
        }
        MailEvent::Listed(Err(error)) => {
            on.fetching = false;
            if matches!(on.messages, Loadable::Ready(_)) {
                if on.error.as_ref() != Some(&error) {
                    tracing::warn!(%error, "mail not listed; keeping the last list");
                }
                on.error = Some(error);
            } else {
                on.messages = Loadable::Failed(error);
            }
            vec![]
        }
        MailEvent::Image { src, result } => {
            if let Err(error) = &result {
                tracing::debug!(%src, %error, "a mail picture did not load");
            }
            on.images.insert(
                src,
                match result {
                    Ok(image) => Loadable::Ready(image),
                    Err(error) => Loadable::Failed(error),
                },
            );
            vec![]
        }
        MailEvent::Thread {
            conversation,
            result,
        } => {
            if on.thread_fetching.as_ref() == Some(&conversation) {
                on.thread_fetching = None;
            }
            let mut fetch: Vec<Cmd> = Vec::new();
            if let Ok(thread) = &result
                && on.remote_images
            {
                for src in thread
                    .iter()
                    .filter_map(|(_, body)| body.html.as_deref())
                    .flat_map(crate::domain::mail::image_sources)
                    .take(IMAGES_PER_THREAD)
                {
                    if !on.images.contains_key(&src) {
                        on.images.insert(src.clone(), Loadable::Loading);
                        fetch.push(Cmd::FetchMailImage(src));
                    }
                }
            }
            on.threads.insert(
                conversation,
                match result {
                    Ok(thread) => Loadable::Ready(thread),
                    Err(error) => Loadable::Failed(error),
                },
            );
            if showing {
                fetch.extend(fetch_thread(state));
            }
            fetch
        }
        MailEvent::Changed {
            conversation,
            change,
            before,
            result,
        } => {
            let count = before.len();
            match result {
                Ok(folder) => {
                    tracing::info!(count, change = ?change, "mail changed");
                    if change == MailChange::Archive {
                        on.threads.remove(&conversation);
                        state.notice = Some(Notice::info(format!(
                            "Archived {} to {folder}",
                            messages(count)
                        )));
                    } else if change != MailChange::Read {
                        state.notice = Some(Notice::info(format!(
                            "{} {}",
                            change.done(),
                            messages(count)
                        )));
                    }
                }
                Err(error) => {
                    // Put the messages back as they were, then let the
                    // next listing settle what the server has.
                    if let Loadable::Ready(messages) = &mut on.messages {
                        messages.retain(|m| m.conversation != conversation);
                        messages.extend(before);
                        messages.sort_by_key(|m| std::cmp::Reverse((m.date, m.uid)));
                    }
                    state.notice = Some(Notice::error(error));
                }
            }
            vec![]
        }
        MailEvent::Tick => list(state),
    }
}

fn messages(count: usize) -> String {
    if count == 1 {
        "1 message".to_owned()
    } else {
        format!("{count} messages")
    }
}

/// Keeps the cursor on its conversation after the list changes; one that
/// is gone puts it on the inbox row.
pub fn reselect(state: &mut State) {
    let ids: Vec<String> = rows(state).iter().map(|c| c.id.to_owned()).collect();
    let kept = state
        .mail_view
        .selected
        .as_ref()
        .filter(|id| ids.contains(id))
        .cloned();
    state.mail_view.selected = kept;
    if state.mail_view.selected.is_none() {
        state.mail_view.pane = MailPane::List;
    }
}

/// The inbox row is row 0, the conversations follow.
fn move_cursor(state: &mut State, action: Action) {
    let ids: Vec<Option<String>> = std::iter::once(None)
        .chain(rows(state).iter().map(|c| Some(c.id.to_owned())))
        .collect();
    let last = ids.len() - 1;
    let at = ids
        .iter()
        .position(|id| *id == state.mail_view.selected)
        .unwrap_or(0);
    let to = match action {
        Action::Top => 0,
        Action::Bottom => last,
        Action::Down => (at + 1).min(last),
        Action::Up => at.saturating_sub(1),
        Action::HalfPageDown => (at + 10).min(last),
        Action::HalfPageUp => at.saturating_sub(10),
        _ => at,
    };
    state.mail_view.selected = ids[to].clone();
}

/// A conversation chosen in the palette: selected in the view, then `what`.
pub fn from_palette(state: &mut State, id: &str, what: super::palette::Do) -> Vec<Cmd> {
    use super::palette::Do;
    state.view = View::Mail;
    if !rows(state).iter().any(|c| c.id == id) {
        state.mail_view.filter = super::state::ListFilter::Off;
    }
    state.mail_view.selected = Some(id.to_owned());
    state.mail_view.pane = MailPane::List;
    let mut cmds = shown(state);
    cmds.extend(match what {
        Do::Open => act(state, Action::Open),
        Do::Archive => act(state, Action::Archive),
        Do::ToggleRead => act(state, Action::ToggleRead),
        Do::ToggleFlag => act(state, Action::ToggleFlag),
        Do::Claude | Do::EditPrompt => super::launch::start(
            state,
            crate::claude::Intent::Claude { resume: false },
            what == Do::EditPrompt,
        ),
        _ => vec![],
    });
    cmds
}

fn local(at: Option<jiff::Timestamp>) -> String {
    at.map(|at| {
        let tz = if cfg!(test) {
            jiff::tz::TimeZone::UTC
        } else {
            jiff::tz::TimeZone::system()
        };
        at.to_zoned_datetime(tz)
            .strftime("%a %-d %b %H:%M")
            .to_string()
    })
    .unwrap_or_default()
}

/// One line per conversation, for Claude to start from: its newest
/// message's uid, when, from whom, the subject, and how many unread.
fn overview(list: &[Conversation]) -> String {
    list.iter()
        .take(OVERVIEW)
        .map(|c| {
            let m = c.latest();
            let unread = match c.unread() {
                0 => String::new(),
                n => format!(", {n} unread"),
            };
            let count = if c.messages.len() > 1 {
                format!(", {} messages", c.messages.len())
            } else {
                String::new()
            };
            format!(
                "- uid {} | {} | {} <{}> | {}{count}{unread}{}",
                m.uid,
                local(m.date),
                m.from.label(),
                m.from.email,
                m.subject,
                if c.flagged() { ", flagged" } else { "" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `c`: Claude on the selected conversation, or on the whole inbox from
/// its row, in the mail folder whose CLAUDE.md explains `kanso mail`.
pub fn task(state: &State) -> Result<Task, String> {
    let (on, base) = base(state)?;
    let Some(conversation) = selected(state) else {
        let all = rows(state);
        let unread: usize = all.iter().map(Conversation::unread).sum();
        let mut vars = base.vars.clone();
        vars.extend([
            ("conversations".to_owned(), all.len().to_string()),
            ("unread".to_owned(), unread.to_string()),
            ("overview".to_owned(), overview(&all)),
        ]);
        return Ok(Task {
            label: "inbox".to_owned(),
            vars,
            ..base
        });
    };
    Ok(conversation_task(on, base, &conversation))
}

/// `c` on a conversation shown outside the Mail view (a mail the daily
/// summary names).
pub fn task_of(state: &State, id: &str) -> Result<Task, String> {
    let (on, base) = base(state)?;
    let conversation = rows_unfiltered(state)
        .into_iter()
        .find(|c| c.id == id)
        .ok_or("That mail is no longer in the inbox")?;
    Ok(conversation_task(on, base, &conversation))
}

fn base(state: &State) -> Result<(&super::state::MailOn, Task), String> {
    let on = match &state.mail {
        Mail::On(on) => on,
        Mail::Off => return Err("Mail is not signed in: run kanso mail login".to_owned()),
        Mail::Broken(error) => return Err(error.clone()),
    };
    let base = Task {
        key: IssueKey::mail(),
        label: String::new(),
        kind: PromptKind::Inbox,
        vars: vec![("user".to_owned(), on.user.clone())],
        subject: Subject::Unlinked,
        prompt: None,
        cwd: on.workspace.clone(),
        model: None,
        effort: None,
        stay: false,
    };
    Ok((on, base))
}

fn conversation_task(on: &super::state::MailOn, base: Task, conversation: &Conversation) -> Task {
    let latest = conversation.latest();
    let thread = match on.threads.get(conversation.id) {
        Some(Loadable::Ready(thread)) => thread
            .iter()
            .map(|(m, body)| {
                format!(
                    "### {} <{}>, {} (uid {} in {})\n\n{}",
                    m.from.label(),
                    m.from.email,
                    local(m.date),
                    m.uid,
                    m.folder,
                    strip_quoted(&body.text)
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        // Not fetched yet: Claude reads it with `kanso mail thread`.
        _ => String::new(),
    };
    let people: Vec<String> = conversation.people().iter().map(|a| a.full()).collect();
    let mut vars = base.vars.clone();
    vars.extend(
        [
            ("subject", latest.subject.clone()),
            ("uid", latest.uid.to_string()),
            ("people", people.join(", ")),
            ("thread", thread),
        ]
        .map(|(name, value)| (name.to_owned(), value)),
    );
    let subject: String = latest.subject.chars().take(40).collect();
    Task {
        label: format!("mail {subject}"),
        kind: PromptKind::Mail,
        vars,
        ..base
    }
}
