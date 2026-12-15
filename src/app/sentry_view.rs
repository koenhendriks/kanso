//! The Sentry view: the issues the `sentry` CLI lists, newest first, with
//! the selected one's latest event beside them. Each CLI call takes about a
//! second, so details are fetched one at a time, for the issue selected.
//! An issue is tied to tickets and merge requests that mention it
//! (`State::sentry_tickets`, `State::sentry_mrs`), and `c` starts Claude in
//! that work (`task`).

use super::cmd::Cmd;
use super::keymap::Action;
use super::msg::SentryEvent;
use super::state::{Loadable, Notice, Sentry, SentryPane, State, View};
use crate::claude::prompt::PromptKind;
use crate::claude::task::{Subject, Task};
use crate::domain::filter::TextFilter;
use crate::domain::sentry::SentryIssue;

/// How old the list may be before opening the view lists again.
const STALE: jiff::SignedDuration = jiff::SignedDuration::from_mins(2);
/// Rows `Ctrl-d` / `Ctrl-u` scroll the details.
const PAGE: u16 = 10;

/// The issues the filter keeps, in the order listed.
pub fn rows(state: &State) -> Vec<&SentryIssue> {
    let Some(on) = state.sentry.on() else {
        return vec![];
    };
    let mut filter = TextFilter::words(state.sentry_view.filter.query());
    on.issues()
        .iter()
        .filter(|issue| match &mut filter {
            Some(f) => f.matches_text(&haystack(issue)),
            None => true,
        })
        .collect()
}

fn haystack(issue: &SentryIssue) -> String {
    format!(
        "{} {} {} {} {} {}",
        issue.short_id,
        issue.title,
        issue.culprit,
        issue.project,
        issue.level,
        issue.assignee.as_deref().unwrap_or("")
    )
}

pub fn selected(state: &State) -> Option<&SentryIssue> {
    state.sentry.issue(state.sentry_view.selected.as_deref()?)
}

pub fn shown(state: &mut State) -> Vec<Cmd> {
    reselect(state);
    let Some(on) = state.sentry.on() else {
        return vec![];
    };
    let fresh = on
        .at
        .is_some_and(|at| jiff::Timestamp::now().duration_since(at) < STALE);
    let mut cmds = if fresh { vec![] } else { list(state) };
    cmds.extend(fetch_detail(state));
    cmds
}

fn list(state: &mut State) -> Vec<Cmd> {
    let Some(on) = state.sentry.on_mut() else {
        return vec![];
    };
    if on.fetching {
        return vec![];
    }
    on.fetching = true;
    vec![Cmd::SentryList]
}

/// The selected issue's details, unless they are in or another fetch runs
/// (which asks for the selected one again when it ends).
fn fetch_detail(state: &mut State) -> Vec<Cmd> {
    let Some(short_id) = state.sentry_view.selected.clone() else {
        return vec![];
    };
    let Some(on) = state.sentry.on_mut() else {
        return vec![];
    };
    if on.detail_fetching.is_some() || matches!(on.details.get(&short_id), Some(Loadable::Ready(_)))
    {
        return vec![];
    }
    on.details.insert(short_id.clone(), Loadable::Loading);
    on.detail_fetching = Some(short_id.clone());
    vec![Cmd::SentryDetail(short_id)]
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    match &state.sentry {
        Sentry::On(_) => {}
        Sentry::Off => {
            state.notice = Some(Notice::info(
                "Sentry is turned off: turn it on in the settings",
            ));
            return vec![];
        }
        Sentry::Broken(error) => {
            state.notice = Some(Notice::error(error.clone()));
            return vec![];
        }
    }
    let pane = state.sentry_view.pane;
    match action {
        Action::Quit => {
            state.quit = true;
            vec![]
        }
        Action::Refresh => {
            let mut cmds = list(state);
            if let (Some(short_id), Some(on)) =
                (state.sentry_view.selected.clone(), state.sentry.on_mut())
                && on.detail_fetching.is_none()
            {
                on.details.remove(&short_id);
            }
            cmds.extend(fetch_detail(state));
            cmds
        }
        Action::HalfPageDown | Action::HalfPageUp if pane != SentryPane::List => {
            if let SentryPane::Detail { scroll } = pane {
                state.sentry_view.pane = SentryPane::Detail {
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
            SentryPane::Detail { scroll } => {
                let scroll = match action {
                    Action::Down => scroll.saturating_add(1),
                    Action::Up => scroll.saturating_sub(1),
                    Action::Top => 0,
                    _ => u16::MAX,
                };
                state.sentry_view.pane = SentryPane::Detail { scroll };
                vec![]
            }
            SentryPane::List => {
                move_cursor(state, action);
                fetch_detail(state)
            }
        },
        Action::HalfPageDown | Action::HalfPageUp => {
            move_cursor(state, action);
            fetch_detail(state)
        }
        Action::Open | Action::Right if pane == SentryPane::List => {
            if selected(state).is_some() {
                state.sentry_view.pane = SentryPane::Detail { scroll: 0 };
            }
            fetch_detail(state)
        }
        Action::Back | Action::Left => {
            state.sentry_view.pane = SentryPane::List;
            vec![]
        }
        Action::OpenInBrowser => match selected(state) {
            Some(issue) if !issue.permalink.is_empty() => {
                vec![Cmd::OpenUrl(issue.permalink.clone())]
            }
            _ => {
                state.notice = Some(Notice::info("No Sentry issue selected"));
                vec![]
            }
        },
        Action::CopyLink => match selected(state) {
            Some(issue) if !issue.permalink.is_empty() => vec![Cmd::Copy {
                text: issue.permalink.clone(),
                what: format!("the link to {}", issue.short_id),
            }],
            _ => {
                state.notice = Some(Notice::info("No Sentry issue selected"));
                vec![]
            }
        },
        _ => vec![],
    }
}

pub fn event(state: &mut State, event: SentryEvent) -> Vec<Cmd> {
    let showing = state.view == View::Sentry;
    let Some(on) = state.sentry.on_mut() else {
        tracing::debug!("a Sentry answer while Sentry is off");
        return vec![];
    };
    match event {
        SentryEvent::Listed(Ok(list)) => {
            on.fetching = false;
            on.error = None;
            tracing::debug!(issues = list.issues.len(), "Sentry issues listed");
            // Details of issues that are gone or changed are fetched anew.
            on.details
                .retain(|short_id, _| list.issues.iter().any(|i| &i.short_id == short_id));
            for issue in &list.issues {
                let changed = on
                    .issues()
                    .iter()
                    .find(|old| old.short_id == issue.short_id)
                    .is_some_and(|old| old.last_seen != issue.last_seen);
                if changed && on.detail_fetching.as_ref() != Some(&issue.short_id) {
                    on.details.remove(&issue.short_id);
                }
            }
            on.issues = Loadable::Ready(list.issues.clone());
            on.at = Some(list.at);
            reselect(state);
            let mut cmds = vec![Cmd::SaveSentry(Box::new(list))];
            if showing {
                cmds.extend(fetch_detail(state));
            }
            cmds
        }
        SentryEvent::Listed(Err(error)) => {
            on.fetching = false;
            // A list that fails keeps what it showed, with the error over it.
            if matches!(on.issues, Loadable::Ready(_)) {
                if on.error.as_ref() != Some(&error) {
                    tracing::warn!(%error, "Sentry issues not listed; keeping the last list");
                }
                on.error = Some(error);
            } else {
                on.issues = Loadable::Failed(error);
            }
            vec![]
        }
        SentryEvent::Detail { short_id, result } => {
            if on.detail_fetching.as_ref() == Some(&short_id) {
                on.detail_fetching = None;
            }
            match result {
                Ok(found) => {
                    let (issue, detail) = *found;
                    if let Loadable::Ready(issues) = &mut on.issues
                        && let Some(listed) =
                            issues.iter_mut().find(|i| i.short_id == issue.short_id)
                    {
                        *listed = issue;
                    }
                    on.details.insert(short_id, Loadable::Ready(detail));
                }
                Err(error) => {
                    on.details.insert(short_id, Loadable::Failed(error));
                }
            }
            if showing { fetch_detail(state) } else { vec![] }
        }
        SentryEvent::Tick => list(state),
    }
}

/// Keeps the cursor on its issue after the list changes, else the first.
pub fn reselect(state: &mut State) {
    let shown: Vec<String> = rows(state).iter().map(|i| i.short_id.clone()).collect();
    let kept = state
        .sentry_view
        .selected
        .as_ref()
        .filter(|id| shown.contains(id))
        .cloned();
    state.sentry_view.selected = kept.or_else(|| shown.first().cloned());
    if state.sentry_view.selected.is_none() {
        state.sentry_view.pane = SentryPane::List;
    }
}

fn move_cursor(state: &mut State, action: Action) {
    let ids: Vec<String> = rows(state).iter().map(|i| i.short_id.clone()).collect();
    let Some(last) = ids.len().checked_sub(1) else {
        return;
    };
    let at = state
        .sentry_view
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
    state.sentry_view.selected = Some(ids[to].clone());
}

/// A Sentry issue chosen in the palette: shown in the view, then `what`.
pub fn from_palette(state: &mut State, short_id: &str, what: super::palette::Do) -> Vec<Cmd> {
    use super::palette::Do;
    state.view = View::Sentry;
    // Opening what the filter hides clears it.
    if !rows(state).iter().any(|i| i.short_id == short_id) {
        state.sentry_view.filter = super::state::ListFilter::Off;
    }
    state.sentry_view.selected = Some(short_id.to_owned());
    state.sentry_view.pane = SentryPane::List;
    let mut cmds = shown(state);
    cmds.extend(match what {
        Do::Open => act(state, Action::Open),
        Do::Browser => act(state, Action::OpenInBrowser),
        Do::CopyLink => act(state, Action::CopyLink),
        Do::Claude | Do::EditPrompt => super::launch::start(
            state,
            crate::claude::Intent::Claude { resume: false },
            what == Do::EditPrompt,
        ),
        _ => vec![],
    });
    cmds
}

/// `c`: Claude on the selected issue, in the ticket's or merge request's
/// work that mentions it, else in the repo named like its project.
pub fn task(state: &State) -> Result<Task, String> {
    match &state.sentry {
        Sentry::On(_) => {}
        Sentry::Off => return Err("Sentry is turned off".to_owned()),
        Sentry::Broken(error) => return Err(error.clone()),
    }
    let issue = selected(state).ok_or("No Sentry issue selected")?;
    let ticket = state.sentry_tickets(issue).first().map(|t| t.key.clone());
    let mr = state.sentry_mrs(issue).first().copied();
    let mut base = match (ticket, mr) {
        (Some(key), _) => super::claude_task::ticket(state, &key)?,
        (None, Some(mr)) => super::claude_task::merge_request(state, mr, None),
        (None, None) => super::claude_task::new_chat(),
    };
    if base.subject == Subject::Unlinked {
        base.cwd = state
            .repos
            .iter()
            .find(|repo| repo.name.eq_ignore_ascii_case(&issue.project))
            .map(|repo| repo.path().to_path_buf());
    }
    let details = match state
        .sentry
        .on()
        .and_then(|on| on.details.get(&issue.short_id))
    {
        Some(Loadable::Ready(detail)) => detail.to_text(issue),
        _ => crate::domain::sentry::SentryDetail::default().to_text(issue),
    };
    let mut vars = base.vars.clone();
    for name in ["key", "summary", "mr", "title", "url"] {
        if !vars.iter().any(|(n, _)| n == name) {
            vars.push((name.to_owned(), String::new()));
        }
    }
    // The issue's title, not the merge request's, is what the prompt means.
    vars.retain(|(name, _)| name != "title");
    vars.extend(
        [
            ("issue", issue.short_id.clone()),
            ("title", issue.title.clone()),
            ("project", issue.project.clone()),
            ("level", issue.level.clone()),
            ("culprit", issue.culprit.clone()),
            ("permalink", issue.permalink.clone()),
            ("details", details),
        ]
        .map(|(name, value)| (name.to_owned(), value)),
    );
    Ok(Task {
        label: format!("sentry {}", issue.short_id),
        kind: PromptKind::Sentry,
        vars,
        prompt: None,
        model: None,
        effort: None,
        ..base
    })
}
