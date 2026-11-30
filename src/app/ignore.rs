//! `i`: setting a ticket or merge request aside, and bringing it back from
//! Settings. What is ignored lives in `State::ignored_tickets` and
//! `GitlabState::ignored`; the lists leave those out themselves.

use jiff::Timestamp;

use super::cmd::Cmd;
use super::state::{Notice, State};
use crate::domain::ignored::{Ignored, Target};

pub fn ignore(state: &mut State, target: Target) -> Vec<Cmd> {
    let (label, title) = describe(state, &target);
    let ignored = Ignored {
        target,
        label,
        title,
        at: Timestamp::now(),
    };
    state.notice = Some(Notice::info(format!(
        "Ignored {}: Settings brings it back",
        ignored.label
    )));
    state.set_ignored(ignored.clone());
    vec![Cmd::Ignore(Box::new(ignored))]
}

pub fn unignore(state: &mut State, target: Target) -> Vec<Cmd> {
    match state.unignore(&target) {
        Some(ignored) => {
            state.notice = Some(Notice::info(format!("{} is back", ignored.label)));
            vec![Cmd::Unignore(target)]
        }
        None => {
            tracing::debug!(item = %target.id(), "unignore of an item that was not ignored");
            vec![]
        }
    }
}

/// The label and title Settings lists it with.
fn describe(state: &State, target: &Target) -> (String, String) {
    match target {
        Target::Ticket(key) => (
            key.0.clone(),
            state
                .issue(key)
                .map(|issue| issue.summary.clone())
                .unwrap_or_default(),
        ),
        Target::Mr(id) => match state.gitlab.get(id) {
            Some(mr) => {
                let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
                (format!("{project}{}", mr.reference()), mr.title.clone())
            }
            None => (id.0.clone(), String::new()),
        },
    }
}
