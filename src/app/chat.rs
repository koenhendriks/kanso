//! Chatting with Claude inside Kanso (`a`), about the ticket or merge
//! request in front of the user. See `claude::chat` for the process.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::claude_task;
use super::cmd::Cmd;
use super::launch;
use super::state::{
    Chat, ChatEntry, ChatStatus, Focus, MrPane, Notice, State, TextField, TicketPane,
};
use crate::claude::Intent;
use crate::claude::chat::ChatEvent;
use crate::claude::launch::LaunchSpec;
use crate::claude::task::Task;
use crate::domain::{ClaudeSession, IssueKey};

/// Rows `PageUp` / `PageDown` scroll the conversation.
const PAGE: u16 = 10;

/// `a`: the chat about what is in front of the user, started on first use.
/// It continues the Claude session of that ticket or merge request.
pub fn open(state: &mut State) -> Vec<Cmd> {
    // Merge request tasks are keyed by the merge request, also when a
    // thread is focused, so the chat is about the merge request as a whole.
    let task = match state.focus() {
        Focus::Mr(_) => claude_task::current(state),
        Focus::Board | Focus::Ticket(_) => match state.selected_key().cloned() {
            Some(key) => claude_task::ticket(state, &key),
            None => Err("No ticket selected".to_owned()),
        },
        Focus::Filter(_)
        | Focus::Settings(_)
        | Focus::Claude(_)
        | Focus::Slack(_)
        | Focus::Outlook(_)
        | Focus::Sentry(_)
        | Focus::Mail(_)
        | Focus::Notifications
        | Focus::Dashboard => {
            return vec![];
        }
    };
    let task = match task {
        Ok(task) => task,
        Err(message) => {
            state.notice = Some(Notice::info(message));
            return vec![];
        }
    };
    show(state);
    let key = task.key.clone();
    let running = state
        .chats
        .get(&key)
        .is_some_and(|chat| !matches!(chat.status, ChatStatus::Ended { .. }));
    if running {
        return vec![];
    }
    // One process per session: Claude Code in tmux would fight the chat.
    if state
        .sessions
        .resumable(&key, task.kind)
        .is_some_and(|s| state.session_running(s))
    {
        state.notice = Some(Notice::info(format!(
            "Claude is running for {} in tmux; c switches to it",
            task.label
        )));
        hide(state);
        return vec![];
    }
    let mut chat = Chat::new(task.clone());
    if let Some(old) = state.chats.remove(&key) {
        chat.entries = old.entries;
        chat.entries.push(ChatEntry::Note {
            text: "Starting again, on the same session".into(),
            error: false,
        });
    }
    state.chats.insert(key, chat);
    launch::choose_repo(state, task, Intent::Chat)
}

/// The chat pane of the screen the user is on.
fn show(state: &mut State) {
    match state.focus() {
        Focus::Mr(_) => state.gitlab.pane = MrPane::Chat,
        Focus::Board => {
            state.open_detail(None);
            set_ticket_pane(state, TicketPane::Chat);
        }
        Focus::Ticket(_) => set_ticket_pane(state, TicketPane::Chat),
        Focus::Filter(_)
        | Focus::Settings(_)
        | Focus::Claude(_)
        | Focus::Slack(_)
        | Focus::Outlook(_)
        | Focus::Sentry(_)
        | Focus::Mail(_)
        | Focus::Notifications
        | Focus::Dashboard => {}
    }
}

fn hide(state: &mut State) {
    match state.focus() {
        Focus::Mr(MrPane::Chat) => state.gitlab.pane = MrPane::List,
        Focus::Ticket(TicketPane::Chat) => set_ticket_pane(state, TicketPane::Ticket),
        _ => {}
    }
}

fn set_ticket_pane(state: &mut State, pane: TicketPane) {
    if let Some(detail) = &mut state.detail {
        detail.pane = pane;
    }
}

/// The key of the chat the focused chat pane shows.
pub fn shown_key(state: &State) -> Option<IssueKey> {
    match state.focus() {
        Focus::Mr(MrPane::Chat) => state.gitlab.selected().map(|mr| IssueKey(mr.id.0.clone())),
        Focus::Ticket(TicketPane::Chat) => state.selected_key().cloned(),
        _ => None,
    }
}

/// Keys in a chat pane: typing goes to the message; Enter sends it, Esc
/// leaves the chat running, Ctrl-o continues it in Claude Code.
pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(chat_key) = shown_key(state) else {
        return vec![];
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc => {
            hide(state);
            return vec![];
        }
        KeyCode::Char('o') if ctrl => return continue_in_claude(state, &chat_key),
        KeyCode::Char('c') if ctrl => {
            hide(state);
            return vec![];
        }
        _ => {}
    }
    let Some(chat) = state.chats.get_mut(&chat_key) else {
        // Nothing to show; back to where the user came from.
        hide(state);
        return vec![];
    };
    match key.code {
        KeyCode::PageUp => chat.from_bottom = chat.from_bottom.saturating_add(PAGE),
        KeyCode::PageDown => chat.from_bottom = chat.from_bottom.saturating_sub(PAGE),
        KeyCode::Up => chat.from_bottom = chat.from_bottom.saturating_add(1),
        KeyCode::Down => chat.from_bottom = chat.from_bottom.saturating_sub(1),
        KeyCode::Enter => return send(state, &chat_key),
        _ => {
            if let Some(request) = crate::ui::input::request(key) {
                chat.input.0.handle(request);
            }
        }
    }
    vec![]
}

pub fn paste(state: &mut State, text: &str) {
    if let Some(key) = shown_key(state)
        && let Some(chat) = state.chats.get_mut(&key)
    {
        crate::ui::input::paste(&mut chat.input.0, text);
    }
}

fn send(state: &mut State, key: &IssueKey) -> Vec<Cmd> {
    let Some(chat) = state.chats.get_mut(key) else {
        return vec![];
    };
    let text = chat.input.0.value().trim().to_owned();
    if text.is_empty() {
        return vec![];
    }
    if let ChatStatus::Ended { .. } = chat.status {
        state.notice = Some(Notice::info(
            "The chat has ended; press a to start it again",
        ));
        return vec![];
    }
    chat.input = TextField::default();
    chat.from_bottom = 0;
    chat.entries.push(ChatEntry::You(text.clone()));
    if chat.status == ChatStatus::Preparing {
        chat.queued.push(text);
        return vec![];
    }
    chat.status = ChatStatus::Replying { thinking: false };
    vec![Cmd::ChatSend {
        key: key.clone(),
        text,
    }]
}

/// `Ctrl-o`: the chat's process ends and Claude Code resumes its session,
/// with the whole conversation.
fn continue_in_claude(state: &mut State, key: &IssueKey) -> Vec<Cmd> {
    let Some(chat) = state.chats.remove(key) else {
        return vec![];
    };
    hide(state);
    let task = Task {
        prompt: None,
        cwd: None,
        model: None,
        effort: None,
        stay: false,
        ..*chat.task
    };
    let resume = state.sessions.resumable(key, task.kind).is_some();
    let mut cmds = vec![Cmd::ChatClose(key.clone())];
    cmds.extend(launch::choose_repo(state, task, Intent::Claude { resume }));
    cmds
}

/// The worktree is ready: the process starts, and what was typed meanwhile
/// goes to it.
pub fn ready(state: &mut State, spec: Box<LaunchSpec>, session: &ClaudeSession) -> Vec<Cmd> {
    let key = session.key.clone();
    let mut cmds = vec![Cmd::StartChat(spec)];
    if let Some(chat) = state.chats.get_mut(&key) {
        let queued = std::mem::take(&mut chat.queued);
        chat.status = if queued.is_empty() {
            ChatStatus::Ready
        } else {
            ChatStatus::Replying { thinking: false }
        };
        cmds.extend(queued.into_iter().map(|text| Cmd::ChatSend {
            key: key.clone(),
            text,
        }));
    }
    cmds
}

/// The latest step of preparing a chat, shown in its title.
pub fn progress(state: &mut State, line: String) {
    for chat in state.chats.values_mut() {
        if chat.status == ChatStatus::Preparing {
            chat.progress.clone_from(&line);
        }
    }
}

/// The launch failed or was cancelled: chats still preparing end.
pub fn launch_ended(state: &mut State, error: Option<&str>) {
    for chat in state.chats.values_mut() {
        if chat.status == ChatStatus::Preparing {
            chat.status = ChatStatus::Ended {
                error: error.map(str::to_owned),
            };
            chat.queued.clear();
            chat.entries.push(ChatEntry::Note {
                text: match error {
                    Some(error) => format!("Could not start: {error}"),
                    None => "Not started".into(),
                },
                error: error.is_some(),
            });
        }
    }
}

pub fn event(state: &mut State, key: IssueKey, event: ChatEvent) {
    let Some(chat) = state.chats.get_mut(&key) else {
        tracing::debug!(%key, ?event, "dropping an event of a closed chat");
        return;
    };
    match event {
        ChatEvent::Started { model } => {
            if !model.is_empty() {
                tracing::debug!(%key, %model, "chat model");
            }
        }
        ChatEvent::Thinking => chat.status = ChatStatus::Replying { thinking: true },
        ChatEvent::TextDelta(text) => {
            chat.streaming.push_str(&text);
            chat.status = ChatStatus::Replying { thinking: false };
        }
        ChatEvent::Text(text) => {
            chat.streaming.clear();
            chat.entries.push(ChatEntry::Claude(text));
        }
        ChatEvent::Tool { name, detail } => {
            chat.entries.push(ChatEntry::Tool { name, detail });
        }
        ChatEvent::TurnDone { error } => {
            // A reply that never got its finished block still counts.
            let rest = std::mem::take(&mut chat.streaming);
            if !rest.trim().is_empty() {
                chat.entries.push(ChatEntry::Claude(rest));
            }
            if let Some(error) = error {
                chat.entries.push(ChatEntry::Note {
                    text: error,
                    error: true,
                });
            }
            chat.status = ChatStatus::Ready;
        }
        ChatEvent::Exited { error } => {
            let rest = std::mem::take(&mut chat.streaming);
            if !rest.trim().is_empty() {
                chat.entries.push(ChatEntry::Claude(rest));
            }
            chat.entries.push(ChatEntry::Note {
                text: match &error {
                    Some(error) => format!("The chat ended: {error}"),
                    None => "The chat ended; a starts it again".into(),
                },
                error: error.is_some(),
            });
            chat.status = ChatStatus::Ended { error };
        }
    }
}
