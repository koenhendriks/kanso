//! Replying to and resolving the review thread that is open, in the Merge
//! requests view, its panel on the dashboard, or the ticket detail. Both
//! show at once and ask GitLab after; what GitLab refuses is put right by
//! fetching the merge request's details again.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::keymap::Action;
use super::state::{
    DetailState, Focus, ItemView, Modal, MrPane, Notice, PanelRow, PanelSection, ReviewItem, State,
    TicketPane,
};
use super::textarea::TextArea;
use crate::domain::MrId;
use crate::domain::mr::ThreadNote;

/// The review thread a reply or resolve goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadTarget {
    pub mr: MrId,
    pub project: String,
    pub iid: u64,
    /// GitLab's id of the discussion.
    pub discussion: String,
    /// `!482 · Ada`, for titles and notices.
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    Reply,
    Resolve,
}

/// The thread open on the screen, if one is.
pub fn open(state: &State) -> Option<ThreadTarget> {
    let item = match state.focus() {
        Focus::Mr(MrPane::Item(ItemView::Thread { index, .. })) => {
            state.gitlab.selected_items().get(index).copied()
        }
        Focus::Ticket(TicketPane::Item(ItemView::Thread { index, .. })) => state
            .selected_key()
            .and_then(|key| state.ticket_items(key).get(index).copied()),
        _ => None,
    };
    match item? {
        ReviewItem::Thread(mr, thread) => Some(ThreadTarget {
            mr: mr.id.clone(),
            project: mr.project.clone(),
            iid: mr.iid,
            discussion: thread.id.clone(),
            label: format!("{} · {}", mr.reference(), thread.author),
        }),
        ReviewItem::Job(..) => None,
    }
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    let Some(target) = open(state) else {
        return vec![];
    };
    if target.discussion.is_empty() {
        tracing::debug!(thread = %target.label, "thread without a GitLab id");
        state.notice = Some(Notice::info("GitLab gave no id for this thread"));
        return vec![];
    }
    match action {
        Action::Reply => {
            state.modal = Some(Modal::Reply {
                target: Box::new(target),
                editor: TextArea::new(""),
            });
            vec![]
        }
        Action::Resolve => resolve(state, target),
        _ => vec![],
    }
}

/// Keys of the reply editor: Ctrl-s sends, Esc drops it.
pub fn reply_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Reply { editor, .. }) = &mut state.modal else {
        return vec![];
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc => state.modal = None,
        KeyCode::Char('c') if ctrl => state.modal = None,
        KeyCode::Char('s') if ctrl => {
            let body = editor.text().trim().to_owned();
            if body.is_empty() {
                state.notice = Some(Notice::info("The reply is empty"));
                return vec![];
            }
            let Some(Modal::Reply { target, .. }) = state.modal.take() else {
                return vec![];
            };
            return send(state, *target, body);
        }
        _ => {
            editor.handle(key);
        }
    }
    vec![]
}

pub fn reply_paste(state: &mut State, text: &str) {
    if let Some(Modal::Reply { editor, .. }) = &mut state.modal {
        editor.insert_str(text);
    }
}

/// The reply shows under the thread right away.
fn send(state: &mut State, target: ThreadTarget, body: String) -> Vec<Cmd> {
    let me = state
        .gitlab
        .me
        .as_ref()
        .map_or_else(|| "You".to_owned(), |me| me.name.clone());
    if let Some(thread) = thread_mut(state, &target) {
        thread.replies.push(ThreadNote {
            author: me,
            body: body.clone(),
            created_at: None,
        });
    }
    state.notice = Some(Notice::info(format!("Replying to {}…", target.label)));
    vec![Cmd::WriteThread {
        target: Box::new(target),
        write: Write::Reply,
        body,
    }]
}

/// The thread leaves the list right away and the view goes back to where
/// threads are listed.
fn resolve(state: &mut State, target: ThreadTarget) -> Vec<Cmd> {
    if let Some((_, DetailState::Ready(detail))) = state.gitlab.details.get_mut(&target.mr) {
        detail.threads.retain(|t| t.id != target.discussion);
    }
    if let Some(mr) = state.gitlab.mrs.get_mut(&target.mr) {
        mr.unresolved_threads = mr.unresolved_threads.saturating_sub(1);
    }
    match state.focus() {
        Focus::Mr(_) => {
            let row = PanelRow::Section(PanelSection::Threads);
            let cursor = state
                .gitlab
                .panel_rows()
                .iter()
                .position(|r| *r == row)
                .unwrap_or(0);
            state.gitlab.pane = MrPane::Panel { cursor, scroll: 0 };
        }
        Focus::Ticket(_) => {
            if let Some(detail) = &mut state.detail {
                detail.pane = TicketPane::Ticket;
            }
        }
        _ => {}
    }
    state.notice = Some(Notice::info(format!("Resolving {}…", target.label)));
    vec![Cmd::WriteThread {
        target: Box::new(target),
        write: Write::Resolve,
        body: String::new(),
    }]
}

/// GitLab's answer. Either way the details are fetched again: they then
/// show the reply as GitLab has it, or undo what it refused.
pub fn written(
    state: &mut State,
    target: ThreadTarget,
    write: Write,
    result: Result<(), String>,
) -> Vec<Cmd> {
    state.notice = Some(match (&result, write) {
        (Ok(()), Write::Reply) => Notice::info(format!("Replied to {}", target.label)),
        (Ok(()), Write::Resolve) => Notice::info(format!("Resolved {}", target.label)),
        (Err(error), Write::Reply) => {
            Notice::error(format!("Could not reply to {}: {error}", target.label))
        }
        (Err(error), Write::Resolve) => {
            Notice::error(format!("Could not resolve {}: {error}", target.label))
        }
    });
    match state.gitlab.get(&target.mr).cloned() {
        Some(mr) => vec![Cmd::FetchMrDetail(Box::new(mr))],
        None => {
            tracing::debug!(mr = %target.mr, "thread written for a merge request no longer listed");
            vec![]
        }
    }
}

fn thread_mut<'a>(
    state: &'a mut State,
    target: &ThreadTarget,
) -> Option<&'a mut crate::domain::mr::ReviewThread> {
    match state.gitlab.details.get_mut(&target.mr) {
        Some((_, DetailState::Ready(detail))) => detail
            .threads
            .iter_mut()
            .find(|t| t.id == target.discussion),
        _ => None,
    }
}
