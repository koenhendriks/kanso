//! The action menu that Enter opens on a ticket, and moving tickets.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::launch;
use super::state::{
    ActionMenu, Direction, Loadable, MenuAction, MenuItem, Modal, MoveTarget, MrAction, Notice,
    PendingAssign, PendingMove, PendingSprint, State, Submenu,
};
use crate::claude::Intent;
use crate::claude::prompt::PromptKind;
use crate::domain::mr::MrRole;
use crate::domain::{IssueKey, Person, Status, Transition};

/// How long a move made here wins over what Jira's search still reports;
/// its index can lag a few seconds behind a transition.
pub const PENDING_MOVE_TTL: Duration = Duration::from_secs(60);

pub fn open(state: &mut State, with_move: bool) -> Vec<Cmd> {
    let Some(issue) = state.selected_issue() else {
        return vec![];
    };
    let key = issue.key.clone();
    let assigned_to_me = state
        .me
        .as_ref()
        .zip(issue.assignee.as_ref())
        .is_some_and(|(me, assignee)| assignee.account_id == me.account_id);
    let mrs = state.linked_mrs(&key);
    let me_username = state
        .gitlab
        .me
        .as_ref()
        .map(|me| me.username.clone())
        .unwrap_or_default();
    let mut items = vec![
        item("Open details", Some('⏎'), MenuAction::OpenDetail, false),
        item("Move to", Some('t'), MenuAction::MoveTo, true),
    ];
    // Until the first sync says who "me" is, there is nobody to assign.
    if state.me.is_some() {
        items.push(if assigned_to_me {
            item("Unassign me", Some('a'), MenuAction::UnassignMe, false)
        } else {
            item("Assign to me", Some('a'), MenuAction::AssignToMe, false)
        });
    }
    if state.me.is_some()
        && state.in_backlog(&key)
        && let Some(sprint) = state.current_sprint()
    {
        items.push(item(
            &format!("Take into {}", sprint.name),
            Some('s'),
            MenuAction::TakeIntoSprint,
            false,
        ));
    }
    let claude = if state.sessions.resumable(&key, PromptKind::Ticket).is_some() {
        "Resume Claude"
    } else {
        "Start Claude"
    };
    items.push(item(claude, Some('c'), MenuAction::Claude, false));
    items.push(item("Worktree", Some('w'), MenuAction::Worktree, false));
    items.push(item("Open in Jira", Some('o'), MenuAction::OpenJira, false));
    items.push(item("Copy link", Some('y'), MenuAction::CopyLink, false));
    if let Some(parent) = &issue.parent {
        items.push(item(
            &format!("Copy parent link ({})", parent.key),
            Some('Y'),
            MenuAction::CopyParentLink,
            false,
        ));
    }
    match mrs.as_slice() {
        [] => {}
        [only] => {
            items.push(item(
                &format!("Open merge request {}", only.reference()),
                Some('O'),
                MenuAction::OpenMr,
                false,
            ));
            items.push(item(
                &format!("Copy merge request link ({})", only.reference()),
                Some('m'),
                MenuAction::CopyMrLink,
                false,
            ));
            if !only.has(MrRole::Assignee, &me_username) {
                items.push(item(
                    &format!("Assign merge request to me ({})", only.reference()),
                    Some('A'),
                    MenuAction::AssignMrToMe,
                    false,
                ));
            }
            if !only.has(MrRole::Reviewer, &me_username) {
                items.push(item(
                    &format!("Review merge request ({})", only.reference()),
                    Some('R'),
                    MenuAction::ReviewMr,
                    false,
                ));
            }
        }
        _ => {
            items.push(item(
                "Open merge request",
                Some('O'),
                MenuAction::OpenMr,
                true,
            ));
            items.push(item(
                "Copy merge request link",
                Some('m'),
                MenuAction::CopyMrLink,
                true,
            ));
            items.push(item(
                "Assign merge request to me",
                Some('A'),
                MenuAction::AssignMrToMe,
                true,
            ));
            items.push(item(
                "Review merge request",
                Some('R'),
                MenuAction::ReviewMr,
                true,
            ));
        }
    }

    let sessions: usize = super::claude_view::item_keys(state, &key)
        .iter()
        .map(|key| state.sessions.for_item(key).len())
        .sum();
    // Without a letter: `s` here takes a backlog ticket into the sprint.
    if sessions > 0 {
        items.push(item(
            &format!("Claude sessions ({sessions})"),
            None,
            MenuAction::ClaudeSessions,
            false,
        ));
    }
    if let Ok(mr) = super::review::of_ticket(state, &key) {
        items.push(item(
            &format!("Approve or request changes ({})", mr.reference()),
            Some('v'),
            MenuAction::Verdict,
            false,
        ));
    }
    items.push(item("Ignore", Some('i'), MenuAction::Ignore, false));

    state.modal = Some(Modal::Actions(ActionMenu {
        key: key.clone(),
        items,
        cursor: 0,
        submenu: with_move.then_some(Submenu::Move { cursor: 0 }),
    }));
    fetch_transitions(state, &key)
}

fn item(label: &str, key: Option<char>, action: MenuAction, submenu: bool) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        key,
        action,
        submenu,
    }
}

/// Transitions depend on the current status, so they are fetched again
/// once the ticket has moved.
fn fetch_transitions(state: &mut State, key: &IssueKey) -> Vec<Cmd> {
    let Some(status) = state.issues.get(key).map(|i| i.status.id.clone()) else {
        return vec![];
    };
    let fresh = state
        .transitions
        .get(key)
        .is_some_and(|(for_status, cached)| {
            *for_status == status && !matches!(cached, Loadable::Failed(_))
        });
    if fresh {
        return vec![];
    }
    state
        .transitions
        .insert(key.clone(), (status.clone(), Loadable::Loading));
    vec![Cmd::FetchTransitions {
        key: key.clone(),
        status,
    }]
}

pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Actions(menu)) = &mut state.modal else {
        return vec![];
    };
    let issue = menu.key.clone();
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    if ctrl_c || key.code == KeyCode::Char('q') {
        state.modal = None;
        return vec![];
    }

    let submenu_len = match &menu.submenu {
        Some(Submenu::Move { .. }) => match state.move_targets(&issue) {
            Loadable::Ready(targets) => targets.len(),
            _ => 0,
        },
        Some(Submenu::Mrs { .. }) => state.linked_mrs(&issue).len(),
        None => 0,
    };
    let Some(Modal::Actions(menu)) = &mut state.modal else {
        return vec![];
    };

    match (&mut menu.submenu, key.code) {
        (
            Some(Submenu::Move { cursor } | Submenu::Mrs { cursor, .. }),
            KeyCode::Char('j') | KeyCode::Down,
        ) => {
            *cursor = (*cursor + 1).min(submenu_len.saturating_sub(1));
        }
        (
            Some(Submenu::Move { cursor } | Submenu::Mrs { cursor, .. }),
            KeyCode::Char('k') | KeyCode::Up,
        ) => {
            *cursor = cursor.saturating_sub(1);
        }
        (Some(_), KeyCode::Char('h') | KeyCode::Left | KeyCode::Esc) => menu.submenu = None,
        (Some(Submenu::Move { cursor } | Submenu::Mrs { cursor, .. }), KeyCode::Char(c))
            if c.is_ascii_digit() =>
        {
            let index = c.to_digit(10).unwrap_or(0) as usize;
            if index >= 1 && index <= submenu_len {
                *cursor = index - 1;
                return choose_in_submenu(state);
            }
        }
        (Some(_), KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right) => {
            return choose_in_submenu(state);
        }
        (None, KeyCode::Char('c' | 'C')) if key.modifiers.contains(KeyModifiers::ALT) => {
            state.modal = None;
            let edit = super::keymap::capital(key) == KeyCode::Char('C');
            return launch::start_staying(state, edit);
        }
        (None, KeyCode::Char('j') | KeyCode::Down) => {
            menu.cursor = (menu.cursor + 1).min(menu.items.len().saturating_sub(1));
        }
        (None, KeyCode::Char('k') | KeyCode::Up) => menu.cursor = menu.cursor.saturating_sub(1),
        (None, KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left) => state.modal = None,
        (None, KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right) => {
            let action = menu.items[menu.cursor].action;
            return activate(state, action);
        }
        (None, KeyCode::Char(c)) => {
            if let Some(index) = menu.items.iter().position(|i| i.key == Some(c)) {
                menu.cursor = index;
                let action = menu.items[index].action;
                return activate(state, action);
            }
        }
        _ => {}
    }
    vec![]
}

pub(super) fn activate(state: &mut State, action: MenuAction) -> Vec<Cmd> {
    let Some(Modal::Actions(menu)) = &state.modal else {
        return vec![];
    };
    let key = menu.key.clone();
    let several_mrs = state.linked_mrs(&key).len() > 1;
    let mrs = |action| several_mrs.then_some(Submenu::Mrs { cursor: 0, action });
    let submenu = match action {
        MenuAction::MoveTo => Some(Submenu::Move { cursor: 0 }),
        MenuAction::OpenMr => mrs(MrAction::Open),
        MenuAction::CopyMrLink => mrs(MrAction::CopyLink),
        MenuAction::AssignMrToMe => mrs(MrAction::AssignToMe),
        MenuAction::ReviewMr => mrs(MrAction::ReviewMe),
        _ => None,
    };
    if let Some(submenu) = submenu {
        if let Some(Modal::Actions(menu)) = &mut state.modal {
            menu.submenu = Some(submenu);
        }
        return match submenu {
            Submenu::Move { .. } => fetch_transitions(state, &key),
            Submenu::Mrs { .. } => vec![],
        };
    }

    state.modal = None;
    match action {
        MenuAction::OpenDetail => {
            state.open_detail(None);
            super::update::fetch_details(state)
        }
        MenuAction::Claude => launch::start(state, Intent::Claude { resume: false }, false),
        MenuAction::Worktree => launch::start(state, Intent::WorktreeOnly, false),
        MenuAction::OpenJira => state
            .issues
            .get(&key)
            .map(|issue| vec![Cmd::OpenUrl(issue.url.clone())])
            .unwrap_or_default(),
        MenuAction::OpenMr => match state.linked_mrs(&key).first().map(|mr| mr.id.clone()) {
            Some(id) => super::update::show_mr(state, &key, id),
            None => vec![],
        },
        MenuAction::AssignToMe => {
            let me = state.me.as_ref().map(|me| Person {
                account_id: me.account_id.clone(),
                display_name: me.display_name.clone(),
            });
            assign(state, &key, me)
        }
        MenuAction::UnassignMe => assign(state, &key, None),
        MenuAction::TakeIntoSprint => take_into_sprint(state, &key),
        MenuAction::CopyLink => match state.issue(&key) {
            Some(issue) => vec![Cmd::Copy {
                text: issue.url.clone(),
                what: format!("the link to {key}"),
            }],
            None => vec![],
        },
        MenuAction::CopyMrLink => state
            .linked_mrs(&key)
            .first()
            .map(|mr| vec![super::update::copy_mr_link(mr)])
            .unwrap_or_default(),
        MenuAction::AssignMrToMe | MenuAction::ReviewMr => {
            let role = if action == MenuAction::ReviewMr {
                MrRole::Reviewer
            } else {
                MrRole::Assignee
            };
            match state.linked_mrs(&key).first().map(|mr| mr.id.clone()) {
                Some(id) => super::update::add_me_to_mr(state, &id, role),
                None => vec![],
            }
        }
        MenuAction::CopyParentLink => match state.issue(&key).and_then(|i| i.parent.as_ref()) {
            Some(parent) => vec![Cmd::Copy {
                text: parent.url.clone(),
                what: format!("the link to {}", parent.key),
            }],
            None => vec![],
        },
        MenuAction::ClaudeSessions => super::claude_view::show_item(state, key),
        MenuAction::Ignore => {
            super::ignore::ignore(state, crate::domain::ignored::Target::Ticket(key))
        }
        MenuAction::Verdict => match super::review::of_ticket(state, &key) {
            Ok(mr) => {
                let id = mr.id.clone();
                super::review::open_for(state, id)
            }
            Err(why) => {
                state.notice = Some(Notice::info(why));
                vec![]
            }
        },
        MenuAction::MoveTo => vec![],
    }
}

/// Reassigns the card right away and asks Jira to follow; `assigned` puts
/// the previous assignee back if Jira refuses.
fn assign(state: &mut State, key: &IssueKey, to: Option<Person>) -> Vec<Cmd> {
    let Some(issue) = state.issues.get_mut(key) else {
        return vec![];
    };
    let from = std::mem::replace(&mut issue.assignee, to.clone());
    let account_id = to.as_ref().map(|p| p.account_id.clone());
    state.notice = Some(Notice::info(match &to {
        Some(_) => format!("Assigning {key} to you…"),
        None => format!("Unassigning you from {key}…"),
    }));
    state.pending_assigns.insert(
        key.clone(),
        PendingAssign {
            from,
            to,
            since: Instant::now(),
        },
    );
    state.rebuild_board();
    vec![Cmd::Assign {
        key: key.clone(),
        account_id,
    }]
}

/// Puts the card in the sprint and on me right away, like `assign` and
/// `move_to`; `taken` undoes what Jira refused.
fn take_into_sprint(state: &mut State, key: &IssueKey) -> Vec<Cmd> {
    let (Some(sprint), Some(me)) = (state.current_sprint().cloned(), state.me.clone()) else {
        return vec![];
    };
    let Some(issue) = state.issues.get_mut(key) else {
        return vec![];
    };
    let from = issue.sprint.replace(sprint.clone());
    state.pending_sprints.insert(
        key.clone(),
        PendingSprint {
            from,
            to: sprint.clone(),
            since: Instant::now(),
        },
    );
    let mine = issue
        .assignee
        .as_ref()
        .is_some_and(|a| a.account_id == me.account_id);
    let account_id = (!mine).then(|| {
        let to = Person {
            account_id: me.account_id.clone(),
            display_name: me.display_name.clone(),
        };
        let from = issue.assignee.replace(to.clone());
        state.pending_assigns.insert(
            key.clone(),
            PendingAssign {
                from,
                to: Some(to),
                since: Instant::now(),
            },
        );
        me.account_id.clone()
    });
    state.notice = Some(Notice::info(format!("Taking {key} into {}…", sprint.name)));
    state.rebuild_board();
    vec![Cmd::TakeIntoSprint {
        key: key.clone(),
        sprint,
        account_id,
    }]
}

pub fn taken(
    state: &mut State,
    key: IssueKey,
    sprint: String,
    moved: Result<(), String>,
    assigned: Option<Result<(), String>>,
) {
    let undo_assign = |state: &mut State| {
        if let Some(pending) = state.pending_assigns.remove(&key)
            && let Some(issue) = state.issues.get_mut(&key)
        {
            issue.assignee = pending.from;
        }
    };
    match (moved, assigned) {
        (Err(error), _) => {
            if let Some(pending) = state.pending_sprints.remove(&key)
                && let Some(issue) = state.issues.get_mut(&key)
            {
                issue.sprint = pending.from;
            }
            undo_assign(state);
            state.notice = Some(Notice::error(format!(
                "Could not move {key} into {sprint}: {error}"
            )));
        }
        (Ok(()), Some(Err(error))) => {
            undo_assign(state);
            state.notice = Some(Notice::error(format!(
                "Moved {key} into {sprint}, but could not assign it to you: {error}"
            )));
        }
        (Ok(()), _) => {
            state.notice = Some(Notice::info(format!(
                "{key} is in {sprint} and assigned to you"
            )));
        }
    }
    state.rebuild_board();
}

pub fn assigned(state: &mut State, key: IssueKey, result: Result<(), String>) {
    let assigned_to_me = state
        .pending_assigns
        .get(&key)
        .is_some_and(|pending| pending.to.is_some());
    match result {
        Ok(()) => {
            state.notice = Some(Notice::info(if assigned_to_me {
                format!("{key} is assigned to you")
            } else {
                format!("You are no longer assigned to {key}")
            }));
        }
        Err(error) => {
            if let Some(pending) = state.pending_assigns.remove(&key)
                && let Some(issue) = state.issues.get_mut(&key)
            {
                issue.assignee = pending.from;
                state.rebuild_board();
            }
            state.notice = Some(Notice::error(format!(
                "Could not change the assignee of {key}: {error}"
            )));
        }
    }
}

fn choose_in_submenu(state: &mut State) -> Vec<Cmd> {
    let Some(Modal::Actions(menu)) = &state.modal else {
        return vec![];
    };
    let key = menu.key.clone();
    match menu.submenu {
        Some(Submenu::Mrs { cursor, action }) => {
            let Some(id) = state.linked_mrs(&key).get(cursor).map(|mr| mr.id.clone()) else {
                state.modal = None;
                return vec![];
            };
            state.modal = None;
            match action {
                MrAction::Open => super::update::show_mr(state, &key, id),
                MrAction::CopyLink => state
                    .gitlab
                    .get(&id)
                    .map(|mr| vec![super::update::copy_mr_link(mr)])
                    .unwrap_or_default(),
                MrAction::AssignToMe => super::update::add_me_to_mr(state, &id, MrRole::Assignee),
                MrAction::ReviewMe => super::update::add_me_to_mr(state, &id, MrRole::Reviewer),
            }
        }
        Some(Submenu::Move { cursor }) => {
            let Loadable::Ready(targets) = state.move_targets(&key) else {
                return vec![];
            };
            let Some(target) = targets.get(cursor).map(|t| t.transition.clone()) else {
                return vec![];
            };
            state.modal = None;
            move_to(state, &key, target)
        }
        None => vec![],
    }
}

/// Moves the card right away and asks Jira to follow; `transitioned` puts
/// it back if Jira refuses.
fn move_to(state: &mut State, key: &IssueKey, transition: Transition) -> Vec<Cmd> {
    let Some(issue) = state.issues.get_mut(key) else {
        return vec![];
    };
    if transition.needs_input {
        state.notice = Some(Notice::info(format!(
            "Moving to {} needs more fields; opened {key} in Jira",
            transition.to.name
        )));
        return vec![Cmd::OpenUrl(issue.url.clone())];
    }
    let from = std::mem::replace(&mut issue.status, transition.to.clone());
    state.pending_moves.insert(
        key.clone(),
        PendingMove {
            from,
            to: transition.to.clone(),
            since: Instant::now(),
        },
    );
    state.transitions.remove(key);
    state.rebuild_board();
    state.notice = Some(Notice::info(format!(
        "Moving {key} to {}…",
        transition.to.name
    )));
    vec![Cmd::Transition {
        key: key.clone(),
        transition_id: transition.id,
        to: transition.to.name,
    }]
}

pub fn transitioned(state: &mut State, key: IssueKey, to: String, result: Result<(), String>) {
    match result {
        Ok(()) => state.notice = Some(Notice::info(format!("Moved {key} to {to}"))),
        Err(error) => {
            if let Some(pending) = state.pending_moves.remove(&key)
                && let Some(issue) = state.issues.get_mut(&key)
            {
                issue.status = pending.from;
                state.rebuild_board();
            }
            state.notice = Some(Notice::error(format!(
                "Could not move {key} to {to}: {error}"
            )));
        }
    }
}

/// Applied to each fresh Jira snapshot: a recent move or assignment made
/// here wins until Jira reports the same.
pub fn keep_pending_moves(state: &mut State) {
    let pending = std::mem::take(&mut state.pending_moves);
    for (key, mv) in pending {
        let Some(issue) = state.issues.get_mut(&key) else {
            continue;
        };
        if issue.status.id == mv.to.id {
            continue;
        }
        if mv.since.elapsed() >= PENDING_MOVE_TTL {
            tracing::info!(%key, moved_to = %mv.to.name, reported = %issue.status.name, "Jira still reports the old status after the move; showing Jira's");
            continue;
        }
        issue.status = mv.to.clone();
        state.pending_moves.insert(key, mv);
    }

    let pending = std::mem::take(&mut state.pending_assigns);
    for (key, assign) in pending {
        let Some(issue) = state.issues.get_mut(&key) else {
            continue;
        };
        let reported = issue.assignee.as_ref().map(|p| &p.account_id);
        let wanted = assign.to.as_ref().map(|p| &p.account_id);
        if reported == wanted {
            continue;
        }
        if assign.since.elapsed() >= PENDING_MOVE_TTL {
            tracing::info!(%key, "Jira still reports the old assignee after the change; showing Jira's");
            continue;
        }
        issue.assignee = assign.to.clone();
        state.pending_assigns.insert(key, assign);
    }

    let pending = std::mem::take(&mut state.pending_sprints);
    for (key, taken) in pending {
        let Some(issue) = state.issues.get_mut(&key) else {
            continue;
        };
        if issue.sprint.as_ref().map(|s| s.id) == Some(taken.to.id) {
            continue;
        }
        if taken.since.elapsed() >= PENDING_MOVE_TTL {
            tracing::info!(%key, sprint = %taken.to.name, "Jira still reports the old sprint after the move; showing Jira's");
            continue;
        }
        issue.sprint = Some(taken.to.clone());
        state.pending_sprints.insert(key, taken);
    }
}

/// `H` / `L`: moves the selected ticket one board column left or right.
/// Without its transitions loaded yet, the step waits for them in
/// `State::queued_step` and `step_when_loaded` finishes it.
pub fn step(state: &mut State, direction: Direction) -> Vec<Cmd> {
    let Some(issue) = state.selected_issue() else {
        return vec![];
    };
    let key = issue.key.clone();
    if !state.issues.contains_key(&key) {
        state.notice = Some(Notice::info(format!("{key} is not on the board")));
        return vec![];
    }
    match state.move_targets(&key) {
        Loadable::Ready(targets) => {
            state.queued_step = None;
            step_with(state, &key, direction, &targets)
        }
        Loadable::Failed(error) => {
            state.queued_step = None;
            state.notice = Some(Notice::error(format!(
                "Could not load where {key} can move: {error}"
            )));
            // A failed fetch is retried on the next press.
            fetch_transitions(state, &key)
        }
        Loadable::Loading => {
            state.queued_step = Some((key.clone(), direction));
            fetch_transitions(state, &key)
        }
    }
}

/// Finishes a step `step` queued while the transitions of `key` loaded.
pub fn step_when_loaded(state: &mut State, key: &IssueKey) -> Vec<Cmd> {
    match &state.queued_step {
        Some((queued, direction)) if queued == key => {
            let direction = *direction;
            state.queued_step = None;
            match state.move_targets(key) {
                Loadable::Ready(targets) => step_with(state, key, direction, &targets),
                Loadable::Failed(error) => {
                    state.notice = Some(Notice::error(format!(
                        "Could not load where {key} can move: {error}"
                    )));
                    vec![]
                }
                Loadable::Loading => vec![],
            }
        }
        _ => vec![],
    }
}

fn step_with(
    state: &mut State,
    key: &IssueKey,
    direction: Direction,
    targets: &[MoveTarget],
) -> Vec<Cmd> {
    let Some(current) = state
        .issues
        .get(key)
        .and_then(|issue| column_of(state, &issue.status))
    else {
        state.notice = Some(Notice::info(format!("{key} is in no board column")));
        return vec![];
    };
    let columns = state.layout.as_ref().map_or(0, |l| l.columns.len());
    let wanted = match direction {
        Direction::Previous => current.checked_sub(1),
        Direction::Next => Some(current + 1).filter(|c| *c < columns),
    };
    let Some(wanted) = wanted else {
        state.notice = Some(Notice::info(match direction {
            Direction::Previous => format!("{key} is in the first column"),
            Direction::Next => format!("{key} is in the last column"),
        }));
        return vec![];
    };
    match targets.iter().find(|t| t.order == wanted) {
        Some(target) => move_to(state, key, target.transition.clone()),
        None => {
            let column = state
                .layout
                .as_ref()
                .and_then(|l| l.columns.get(wanted))
                .map_or("the next column", |c| c.name.as_str());
            state.notice = Some(Notice::info(format!(
                "Jira has no move from here to {column}; t lists where {key} can go"
            )));
            vec![]
        }
    }
}

/// The board column a status shows in.
fn column_of(state: &State, status: &Status) -> Option<usize> {
    let columns = state.layout.as_ref()?.columns.as_slice();
    columns.iter().position(|c| {
        c.status_ids.contains(&status.id)
            || c.status_names
                .iter()
                .any(|n| *n == status.name.to_lowercase())
    })
}

/// Where a ticket can go, in board column order, without its own status.
pub fn targets(state: &State, transitions: &[Transition], current: &Status) -> Vec<MoveTarget> {
    let columns = state
        .layout
        .as_ref()
        .map(|l| l.columns.as_slice())
        .unwrap_or(&[]);
    let column_of = |status: &Status| column_of(state, status);
    let mut seen = std::collections::HashSet::new();
    let mut targets: Vec<MoveTarget> = transitions
        .iter()
        .filter(|t| t.to.id != current.id && seen.insert(t.to.id.clone()))
        .map(|t| {
            let column = column_of(&t.to);
            MoveTarget {
                transition: t.clone(),
                column: column.map(|i| columns[i].name.clone()),
                order: column.unwrap_or(usize::MAX),
            }
        })
        .collect();
    targets.sort_by(|a, b| {
        a.order.cmp(&b.order).then_with(|| {
            a.transition
                .to
                .name
                .to_lowercase()
                .cmp(&b.transition.to.name.to_lowercase())
        })
    });
    targets
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent};
    use jiff::Timestamp;

    use super::*;
    use crate::app::msg::{Msg, SyncEvent};
    use crate::app::state::Mode;
    use crate::app::update::update;
    use crate::domain::board::tests::{issue, layout};
    use crate::domain::{Me, Scope, StatusCategory};
    use crate::jira::JiraSnapshot;

    fn status(id: &str, name: &str) -> Status {
        Status {
            id: id.into(),
            name: name.into(),
            category: StatusCategory::InProgress,
        }
    }

    fn transitions() -> Vec<Transition> {
        let t = |id: &str, to: Status, needs_input| Transition {
            id: id.into(),
            name: format!("{} (2)", to.name),
            to,
            needs_input,
        };
        vec![
            t("31", status("3", "Done"), false),
            t("11", status("1", "To Do"), false),
            t("21", status("2", "Doing"), false),
            t("91", status("9", "Won't Do"), true),
        ]
    }

    fn snapshot(issues: Vec<crate::domain::Issue>) -> Msg {
        Msg::Sync(SyncEvent::Finished {
            snapshot: Box::new(JiraSnapshot {
                me: Me {
                    account_id: "me".into(),
                    display_name: "Me".into(),
                },
                layout: layout(),
                issues,
                sprints: vec![],
                backlog: None,
                mr_links: Default::default(),
            }),
            at: Timestamp::UNIX_EPOCH,
        })
    }

    fn board() -> State {
        let mut state = State::new(Scope::All);
        update(
            &mut state,
            snapshot(vec![issue("KAN-1", "1", 0), issue("KAN-2", "1", 1)]),
        );
        state
    }

    fn press(state: &mut State, code: KeyCode) -> Vec<Cmd> {
        update(state, Msg::Key(KeyEvent::from(code)))
    }

    /// Transitions of KAN-1 from the status it has now.
    fn transitions_loaded(state: &State) -> Msg {
        Msg::Transitions {
            key: "KAN-1".into(),
            status: state.issues[&"KAN-1".into()].status.id.clone(),
            result: Ok(transitions()),
        }
    }

    fn loaded(state: &mut State) {
        let msg = transitions_loaded(state);
        update(state, msg);
    }

    #[test]
    fn enter_opens_the_menu_and_prefetches_transitions() {
        let mut state = board();
        let cmds = press(&mut state, KeyCode::Enter);
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::FetchTransitions { key, status }] if key.0 == "KAN-1" && status == "1"
        ));
        let Some(Modal::Actions(menu)) = &state.modal else {
            panic!("menu should be open");
        };
        let labels: Vec<&str> = menu.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Open details",
                "Move to",
                "Unassign me",
                "Start Claude",
                "Worktree",
                "Open in Jira",
                "Copy link",
                "Ignore"
            ]
        );

        // Enter on the first item opens the detail view.
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.modal, None);
        assert_eq!(state.mode(), Mode::Detail);
    }

    #[test]
    fn move_targets_follow_column_order_without_the_current_status() {
        let mut state = board();
        press(&mut state, KeyCode::Char('t'));
        loaded(&mut state);
        let Loadable::Ready(targets) = state.move_targets(&"KAN-1".into()) else {
            panic!("loaded");
        };
        let names: Vec<(&str, Option<&str>)> = targets
            .iter()
            .map(|t| (t.transition.to.name.as_str(), t.column.as_deref()))
            .collect();
        // Board columns: To Do (status 1), Doing (2), Done (by name "status 3").
        assert_eq!(
            names,
            [("Doing", Some("Doing")), ("Done", None), ("Won't Do", None)]
        );
    }

    #[test]
    fn moving_is_optimistic_and_rolls_back_on_refusal() {
        let mut state = board();
        press(&mut state, KeyCode::Char('t'));
        loaded(&mut state);
        let cmds = press(&mut state, KeyCode::Char('1'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Transition { transition_id, .. }] if transition_id == "21"
        ));
        assert_eq!(state.modal, None);
        assert_eq!(state.issues[&"KAN-1".into()].status.name, "Doing");
        assert_eq!(state.board.col, 1, "selection follows the card");

        update(
            &mut state,
            Msg::Transitioned {
                key: "KAN-1".into(),
                to: "Doing".into(),
                result: Err("Jira refused: not allowed".into()),
            },
        );
        assert_eq!(state.issues[&"KAN-1".into()].status.id, "1");
        assert_eq!(state.board.col, 0);
        assert!(state.notice.as_ref().is_some_and(|n| n.error));
    }

    #[test]
    fn shift_h_and_l_step_a_card_through_the_columns() {
        let mut state = board();
        let cmds = press(&mut state, KeyCode::Char('H'));
        assert!(
            matches!(cmds.as_slice(), [Cmd::FetchTransitions { .. }]),
            "waits for the transitions"
        );
        let msg = transitions_loaded(&state);
        let cmds = update(&mut state, msg);
        assert!(cmds.is_empty());
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("first column"))
        );
        assert_eq!(state.queued_step, None);

        // Loaded transitions: L moves right away, into the next column.
        let cmds = press(&mut state, KeyCode::Char('L'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Transition { transition_id, .. }] if transition_id == "21"
        ));
        assert_eq!(state.issues[&"KAN-1".into()].status.name, "Doing");
        assert_eq!(state.board.col, 1, "selection follows the card");

        // The move dropped the transitions: the next L waits for new ones.
        assert!(matches!(
            press(&mut state, KeyCode::Char('L')).as_slice(),
            [Cmd::FetchTransitions { status, .. }] if status == "2"
        ));

        // An answer still on its way from before the move leads from the
        // old status: it is dropped, and the step keeps waiting.
        let stale = Msg::Transitions {
            key: "KAN-1".into(),
            status: "1".into(),
            result: Ok(transitions()),
        };
        assert!(update(&mut state, stale).is_empty());
        assert!(state.queued_step.is_some());

        let msg = transitions_loaded(&state);
        let cmds = update(&mut state, msg);
        // The fixture's Done column takes "status 3" by name, which no
        // transition leads to: the step explains instead of guessing.
        assert!(cmds.is_empty());
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("no move from here to Done")),
            "{:?}",
            state.notice
        );
        assert_eq!(state.issues[&"KAN-1".into()].status.name, "Doing");
    }

    #[test]
    fn stale_sync_does_not_undo_a_fresh_move() {
        let mut state = board();
        press(&mut state, KeyCode::Char('t'));
        loaded(&mut state);
        press(&mut state, KeyCode::Char('1'));

        // Jira's search still reports the old status right after the move.
        update(
            &mut state,
            snapshot(vec![issue("KAN-1", "1", 0), issue("KAN-2", "1", 1)]),
        );
        assert_eq!(state.issues[&"KAN-1".into()].status.name, "Doing");

        // Once Jira agrees, the pending move is done with.
        let mut moved = issue("KAN-1", "2", 0);
        moved.status.name = "Doing".into();
        update(&mut state, snapshot(vec![moved, issue("KAN-2", "1", 1)]));
        assert!(state.pending_moves.is_empty());
    }

    #[test]
    fn transitions_with_required_fields_open_jira_instead() {
        let mut state = board();
        press(&mut state, KeyCode::Char('t'));
        loaded(&mut state);
        let cmds = press(&mut state, KeyCode::Char('3'));
        assert!(matches!(cmds.as_slice(), [Cmd::OpenUrl(url)] if url.ends_with("KAN-1")));
        assert_eq!(state.issues[&"KAN-1".into()].status.id, "1", "not moved");
    }

    #[test]
    fn shortcut_letters_and_escape() {
        let mut state = board();
        press(&mut state, KeyCode::Enter);
        let cmds = press(&mut state, KeyCode::Char('o'));
        assert!(matches!(cmds.as_slice(), [Cmd::OpenUrl(_)]));
        assert_eq!(state.modal, None);

        press(&mut state, KeyCode::Char('t'));
        press(&mut state, KeyCode::Esc);
        assert!(matches!(&state.modal, Some(Modal::Actions(m)) if m.submenu.is_none()));
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.modal, None);
    }

    fn assignee(state: &State, key: &str) -> Option<String> {
        state.issues[&IssueKey::from(key)]
            .assignee
            .as_ref()
            .map(|p| p.account_id.clone())
    }

    fn menu_labels(state: &State) -> Vec<String> {
        match &state.modal {
            Some(Modal::Actions(menu)) => menu.items.iter().map(|i| i.label.clone()).collect(),
            _ => vec![],
        }
    }

    #[test]
    fn assign_to_me_takes_over_from_someone_else_and_can_be_undone() {
        let mut state = board();
        state
            .issues
            .get_mut(&IssueKey::from("KAN-1"))
            .unwrap()
            .assignee = Some(Person {
            account_id: "grace".into(),
            display_name: "Grace".into(),
        });

        press(&mut state, KeyCode::Enter);
        assert!(menu_labels(&state).contains(&"Assign to me".to_owned()));
        let cmds = press(&mut state, KeyCode::Char('a'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Assign { account_id: Some(id), .. }] if id == "me"
        ));
        assert_eq!(assignee(&state, "KAN-1").as_deref(), Some("me"));

        // Jira's search still says Grace right after; the change holds.
        let mut stale = issue("KAN-1", "1", 0);
        stale.assignee = Some(Person {
            account_id: "grace".into(),
            display_name: "Grace".into(),
        });
        update(&mut state, snapshot(vec![stale, issue("KAN-2", "1", 1)]));
        assert_eq!(assignee(&state, "KAN-1").as_deref(), Some("me"));

        press(&mut state, KeyCode::Enter);
        assert!(menu_labels(&state).contains(&"Unassign me".to_owned()));
        let cmds = press(&mut state, KeyCode::Char('a'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Assign {
                account_id: None,
                ..
            }]
        ));
        assert_eq!(assignee(&state, "KAN-1"), None);
    }

    fn sprint_board() -> State {
        use crate::domain::Sprint;

        let sprint = |id: u64, name: &str| Sprint {
            id,
            name: name.into(),
        };
        let in_sprint = |key: &str, rank, sprint: Sprint| {
            let mut issue = issue(key, "1", rank);
            issue.sprint = Some(sprint);
            issue.assignee = None;
            issue
        };
        let mut state = State::new(Scope::All);
        state.team = Some("otter".into());
        state.backlog_name = Some("Otter Backlog".into());
        let issues = vec![
            in_sprint("KAN-1", 0, sprint(9, "Otter Backlog")),
            in_sprint("KAN-2", 1, sprint(176, "Otter 176")),
        ];
        update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(JiraSnapshot {
                    me: Me {
                        account_id: "me".into(),
                        display_name: "Me".into(),
                    },
                    layout: layout(),
                    issues,
                    sprints: vec![sprint(176, "Otter 176"), sprint(180, "Coral 180")],
                    backlog: Some(sprint(9, "Otter Backlog")),
                    mr_links: Default::default(),
                }),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        state
    }

    fn sprint_of(state: &State, key: &str) -> Option<u64> {
        state.issues[&IssueKey::from(key)]
            .sprint
            .as_ref()
            .map(|s| s.id)
    }

    #[test]
    fn a_backlog_ticket_is_taken_into_the_teams_sprint_and_assigned() {
        let mut state = sprint_board();
        assert!(state.select(&"KAN-2".into()));
        press(&mut state, KeyCode::Enter);
        assert!(
            !menu_labels(&state)
                .iter()
                .any(|l| l.starts_with("Take into")),
            "only for the backlog"
        );
        press(&mut state, KeyCode::Esc);

        assert!(state.select(&"KAN-1".into()));
        press(&mut state, KeyCode::Enter);
        assert!(menu_labels(&state).contains(&"Take into Otter 176".to_owned()));
        let cmds = press(&mut state, KeyCode::Char('s'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::TakeIntoSprint { sprint, account_id: Some(me), .. }]
                if sprint.id == 176 && me == "me"
        ));
        assert_eq!(sprint_of(&state, "KAN-1"), Some(176));
        assert_eq!(assignee(&state, "KAN-1").as_deref(), Some("me"));
        assert!(!state.in_backlog(&"KAN-1".into()));

        // Jira's search lags behind; the move holds until it catches up.
        let stale = sprint_board();
        let stale_issues: Vec<_> = stale.issues.values().cloned().collect();
        update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(JiraSnapshot {
                    me: Me {
                        account_id: "me".into(),
                        display_name: "Me".into(),
                    },
                    layout: layout(),
                    issues: stale_issues,
                    sprints: stale.sprints.clone(),
                    backlog: stale.backlog.clone(),
                    mr_links: Default::default(),
                }),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        assert_eq!(sprint_of(&state, "KAN-1"), Some(176));
        assert_eq!(assignee(&state, "KAN-1").as_deref(), Some("me"));

        update(
            &mut state,
            Msg::TakenIntoSprint {
                key: "KAN-1".into(),
                sprint: "Otter 176".into(),
                moved: Ok(()),
                assigned: Some(Ok(())),
            },
        );
        assert_eq!(
            state.notice.as_ref().map(|n| n.text.as_str()),
            Some("KAN-1 is in Otter 176 and assigned to you")
        );
    }

    #[test]
    fn a_refused_move_into_the_sprint_puts_the_ticket_back() {
        let mut state = sprint_board();
        assert!(state.select(&"KAN-1".into()));
        press(&mut state, KeyCode::Enter);
        press(&mut state, KeyCode::Char('s'));
        update(
            &mut state,
            Msg::TakenIntoSprint {
                key: "KAN-1".into(),
                sprint: "Otter 176".into(),
                moved: Err("Jira refused: sprint is closed".into()),
                assigned: None,
            },
        );
        assert_eq!(sprint_of(&state, "KAN-1"), Some(9));
        assert_eq!(assignee(&state, "KAN-1"), None);
        assert!(state.in_backlog(&"KAN-1".into()));
        assert!(state.notice.as_ref().is_some_and(|n| n.error));
    }

    #[test]
    fn the_menu_copies_the_link_and_the_parents_link() {
        let mut state = board();
        press(&mut state, KeyCode::Enter);
        assert!(menu_labels(&state).contains(&"Copy link".to_owned()));
        assert!(
            !menu_labels(&state)
                .iter()
                .any(|l| l.starts_with("Copy parent")),
            "only when there is a parent"
        );
        let cmds = press(&mut state, KeyCode::Char('y'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Copy { text, what }]
                if text == "https://example.atlassian.net/browse/KAN-1" && what == "the link to KAN-1"
        ));
        assert!(state.modal.is_none());

        state
            .issues
            .get_mut(&IssueKey::from("KAN-1"))
            .unwrap()
            .parent = Some(crate::domain::Parent {
            key: "KAN-9".into(),
            summary: "Invoices".into(),
            url: "https://example.atlassian.net/browse/KAN-9".into(),
        });
        press(&mut state, KeyCode::Enter);
        assert!(menu_labels(&state).contains(&"Copy parent link (KAN-9)".to_owned()));
        let cmds = press(&mut state, KeyCode::Char('Y'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Copy { text, .. }] if text == "https://example.atlassian.net/browse/KAN-9"
        ));

        update(
            &mut state,
            Msg::Copied {
                what: "the link to KAN-9".into(),
                result: Ok(()),
            },
        );
        assert_eq!(
            state.notice.as_ref().map(|n| n.text.as_str()),
            Some("Copied the link to KAN-9")
        );
    }

    #[test]
    fn refused_assignment_restores_the_previous_assignee() {
        let mut state = board();
        press(&mut state, KeyCode::Enter);
        press(&mut state, KeyCode::Char('a'));
        assert_eq!(assignee(&state, "KAN-1"), None, "unassigned right away");

        update(
            &mut state,
            Msg::Assigned {
                key: "KAN-1".into(),
                result: Err("Jira refused: no permission".into()),
            },
        );
        assert_eq!(assignee(&state, "KAN-1").as_deref(), Some("me"));
        assert!(state.notice.as_ref().is_some_and(|n| n.error));
        assert!(state.pending_assigns.is_empty());
    }
}
