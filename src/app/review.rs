//! `v`: approving a merge request or requesting changes, from any screen
//! that shows one. The verdict is GitLab's own, so it shows there too.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::state::{Modal, Notice, State};
use crate::domain::{IssueKey, MergeRequest, MrId, MrState, MyReview, Verdict};

/// The merge request `v` gives a verdict on: the one in view, as for `O`,
/// or why there is none.
pub fn focused(state: &State) -> Result<&MergeRequest, String> {
    let mr = state
        .mr_in_view()
        .ok_or("Select a merge request to review")?;
    reviewable(mr)
}

pub fn reviewable(mr: &MergeRequest) -> Result<&MergeRequest, String> {
    if mr.authored_by_me {
        return Err(format!("{} is your own merge request", mr.reference()));
    }
    if mr.partial {
        return Err(format!("{} is still loading from GitLab", mr.reference()));
    }
    match mr.state {
        MrState::Opened => Ok(mr),
        MrState::Merged => Err(format!("{} is merged already", mr.reference())),
        MrState::Closed => Err(format!("{} is closed", mr.reference())),
    }
}

/// The one open merge request of someone else that a ticket links to.
pub fn of_ticket<'a>(state: &'a State, key: &IssueKey) -> Result<&'a MergeRequest, String> {
    let open: Vec<&MergeRequest> = state
        .linked_mrs(key)
        .into_iter()
        .filter(|mr| mr.state == MrState::Opened && !mr.authored_by_me)
        .collect();
    match open.as_slice() {
        [] => Err(format!("{key} has no open merge request to review")),
        [only] => Ok(only),
        _ => Err(format!(
            "{key} has several merge requests: review one in the Merge requests view"
        )),
    }
}

pub fn open(state: &mut State) -> Vec<Cmd> {
    match focused(state).map(|mr| mr.id.clone()) {
        Ok(id) => open_for(state, id),
        Err(why) => {
            state.notice = Some(Notice::info(why));
            vec![]
        }
    }
}

pub fn open_for(state: &mut State, mr: MrId) -> Vec<Cmd> {
    state.modal = Some(Modal::Verdict { mr, cursor: 0 });
    vec![]
}

pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Verdict { mr, cursor }) = &mut state.modal else {
        return vec![];
    };
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    let chosen = match key.code {
        _ if ctrl_c => {
            state.modal = None;
            return vec![];
        }
        KeyCode::Esc | KeyCode::Char('q' | 'h') | KeyCode::Left => {
            state.modal = None;
            return vec![];
        }
        KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => {
            *cursor = (*cursor + 1).min(Verdict::ALL.len() - 1);
            return vec![];
        }
        KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => {
            *cursor = cursor.saturating_sub(1);
            return vec![];
        }
        KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => Verdict::ALL[*cursor],
        KeyCode::Char(c) => match Verdict::ALL.into_iter().find(|v| v.key() == c) {
            Some(verdict) => verdict,
            None => return vec![],
        },
        _ => return vec![],
    };
    let mr = mr.clone();
    state.modal = None;
    give(state, mr, chosen)
}

/// Shows the verdict right away, moving the merge request to the section it
/// belongs in; `given` sets things straight when GitLab refuses.
fn give(state: &mut State, id: MrId, verdict: Verdict) -> Vec<Cmd> {
    let Some(mr) = state.gitlab.get(&id) else {
        tracing::debug!(mr = %id, "verdict for a merge request no longer listed");
        return vec![];
    };
    let (project, iid, label) = (mr.project.clone(), mr.iid, label(mr));
    let me = state.gitlab.me.as_ref().map(|me| me.username.clone());
    let before = state.gitlab.selection();
    if let (Some(mr), Some(me)) = (state.gitlab.mrs.get_mut(&id), me) {
        let had_approved = mr.approved_by.contains(&me);
        match verdict {
            Verdict::Approve => {
                if !had_approved {
                    mr.approved_by.push(me);
                    mr.approvals_left = mr.approvals_left.saturating_sub(1);
                }
                mr.my_review = MyReview::Open;
            }
            // GitLab takes my approval back when I request changes.
            Verdict::RequestChanges => {
                if had_approved {
                    mr.approved_by.retain(|user| *user != me);
                    mr.approvals_left += 1;
                }
                mr.my_review = MyReview::ChangesRequested;
            }
        }
    }
    state.gitlab.reselect(before);
    state.notice = Some(Notice::info(match verdict {
        Verdict::Approve => format!("Approving {label}…"),
        Verdict::RequestChanges => format!("Requesting changes on {label}…"),
    }));
    vec![Cmd::GiveVerdict {
        mr: id,
        project,
        iid,
        label,
        verdict,
    }]
}

pub fn given(
    state: &mut State,
    label: String,
    verdict: Verdict,
    result: Result<(), String>,
) -> Vec<Cmd> {
    state.notice = Some(match (result, verdict) {
        (Ok(()), Verdict::Approve) => Notice::info(format!("Approved {label}")),
        (Ok(()), Verdict::RequestChanges) => Notice::info(format!(
            "Requested changes on {label}: it waits for an update"
        )),
        (Err(error), Verdict::Approve) => {
            Notice::error(format!("Could not approve {label}: {error}"))
        }
        (Err(error), Verdict::RequestChanges) => {
            Notice::error(format!("Could not request changes on {label}: {error}"))
        }
    });
    // Either way GitLab knows best now: a refusal undoes what `give` showed.
    vec![Cmd::Refresh]
}

pub fn label(mr: &MergeRequest) -> String {
    let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
    format!("{project}{}", mr.reference())
}
