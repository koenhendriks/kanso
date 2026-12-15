//! `M`: a comment on the Jira ticket in view, written in an editor and
//! shown among the ticket's comments as soon as it is sent.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::state::{Loadable, Modal, Notice, State};
use super::textarea::TextArea;
use crate::domain::{Comment, IssueKey};

pub fn open(state: &mut State) -> Vec<Cmd> {
    match state.ticket_in_view() {
        Some(key) => open_for(state, key),
        None => state.notice = Some(Notice::info("No ticket here")),
    }
    vec![]
}

pub fn open_for(state: &mut State, key: IssueKey) {
    state.modal = Some(Modal::Comment {
        key,
        editor: TextArea::new(""),
    });
}

/// Ctrl-S sends, Esc drops it; everything else edits.
pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Comment { editor, .. }) = &mut state.modal else {
        return vec![];
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc => state.modal = None,
        KeyCode::Char('c') if ctrl => state.modal = None,
        KeyCode::Char('s') if ctrl => {
            let body = editor.text().trim().to_owned();
            if body.is_empty() {
                state.notice = Some(Notice::info("The comment is empty"));
                return vec![];
            }
            let Some(Modal::Comment { key, .. }) = state.modal.take() else {
                return vec![];
            };
            return send(state, key, body);
        }
        _ => {
            editor.handle(key);
        }
    }
    vec![]
}

pub fn paste(state: &mut State, text: &str) {
    if let Some(Modal::Comment { editor, .. }) = &mut state.modal {
        editor.insert_str(text);
    }
}

/// The comment shows on top of the ticket's comments right away; Jira's
/// own copy replaces it when the ticket's comments are fetched again.
fn send(state: &mut State, key: IssueKey, body: String) -> Vec<Cmd> {
    let author = state
        .me
        .as_ref()
        .map_or_else(|| "You".to_owned(), |me| me.display_name.clone());
    if let Some((_, Loadable::Ready(comments))) = state.comments.get_mut(&key) {
        comments.latest.insert(
            0,
            Comment {
                author,
                created: Some(jiff::Timestamp::now()),
                body_md: body.clone(),
            },
        );
        comments.total += 1;
    }
    state.notice = Some(Notice::info(format!("Commenting on {key}…")));
    vec![Cmd::AddComment { key, body }]
}

/// Jira's answer. A refused comment leaves the list and comes back in the
/// editor, so nothing written is lost.
pub fn added(state: &mut State, key: IssueKey, body: String, result: Result<(), String>) {
    match result {
        Ok(()) => state.notice = Some(Notice::info(format!("Commented on {key}"))),
        Err(error) => {
            if let Some((_, Loadable::Ready(comments))) = state.comments.get_mut(&key)
                && let Some(at) = comments.latest.iter().position(|c| c.body_md == body)
            {
                comments.latest.remove(at);
                comments.total = comments.total.saturating_sub(1);
            }
            state.notice = Some(Notice::error(format!("Not commented on {key}: {error}")));
            if state.modal.is_none() {
                state.modal = Some(Modal::Comment {
                    key,
                    editor: TextArea::new(&body),
                });
            }
        }
    }
    state.dirty = true;
}
