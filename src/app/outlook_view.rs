//! The Outlook view (Alt+7): this week's calendar as an agenda grouped by day,
//! with previous/next week navigation. Read-only, from the ICS feed (see
//! `docs/OUTLOOK.md`); `c` opts out (`claude_task`).

use jiff::civil::Date;
use jiff::tz::TimeZone;

use super::cmd::Cmd;
use super::keymap::Action;
use super::msg::OutlookEvent;
use super::state::{Loadable, Notice, Outlook, State, View};
use crate::domain::filter::TextFilter;
use crate::domain::outlook::CalendarEvent;

/// A row of the agenda: a day's header, or an event under it.
pub enum ListRow<'a> {
    Day(Date),
    Event(&'a CalendarEvent),
}

/// Today, in the local time zone.
pub fn today() -> Date {
    jiff::Timestamp::now()
        .to_zoned_datetime(TimeZone::system())
        .date()
}

/// The Monday of the current local week.
pub fn this_week() -> Date {
    crate::outlook::Window::week_of(today()).start
}

/// The Sunday that ends `week_start`'s week.
pub fn week_end(week_start: Date) -> Date {
    crate::outlook::shift_days(week_start, 6)
}

/// The agenda rows for the shown week, filtered. Empty when the events are not
/// loaded yet (the renderer shows the loading or error state itself).
pub fn rows(state: &State) -> Vec<ListRow<'_>> {
    let Some(on) = state.outlook.on() else {
        return vec![];
    };
    let Loadable::Ready(events) = &on.events else {
        return vec![];
    };
    let mut filter = TextFilter::words(state.outlook_view.filter.query());
    let mut matching: Vec<&CalendarEvent> = events
        .iter()
        .filter(|e| match &mut filter {
            Some(f) => f.matches_text(&haystack(e)),
            None => true,
        })
        .collect();
    matching.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| a.subject.cmp(&b.subject))
    });
    let mut rows = Vec::new();
    let mut last: Option<Date> = None;
    for event in matching {
        let day = event.day();
        if last != Some(day) {
            rows.push(ListRow::Day(day));
            last = Some(day);
        }
        rows.push(ListRow::Event(event));
    }
    rows
}

/// What the filter matches an event against: its subject and location.
fn haystack(e: &CalendarEvent) -> String {
    match &e.location {
        Some(loc) => format!("{} {loc}", e.subject),
        None => e.subject.clone(),
    }
}

/// The event ids in list order, for moving the cursor.
fn event_ids(state: &State) -> Vec<String> {
    rows(state)
        .into_iter()
        .filter_map(|row| match row {
            ListRow::Event(e) => Some(e.id.clone()),
            ListRow::Day(_) => None,
        })
        .collect()
}

pub fn selected(state: &State) -> Option<&CalendarEvent> {
    let id = state.outlook_view.selected.as_deref()?;
    let Loadable::Ready(events) = &state.outlook.on()?.events else {
        return None;
    };
    events.iter().find(|e| e.id == id)
}

pub fn shown(state: &mut State) -> Vec<Cmd> {
    if state.outlook_view.selected.is_none() {
        state.outlook_view.selected = event_ids(state).into_iter().next();
    }
    // Fetch on entry when the week is not loaded yet.
    let fetch = state
        .outlook
        .on()
        .is_some_and(|on| matches!(on.events, Loadable::Loading) && !on.fetching);
    if fetch { fetch_week(state) } else { vec![] }
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    if state.outlook.on().is_none() {
        state.notice = Some(Notice::info(match &state.outlook {
            Outlook::Broken(error) => error.clone(),
            _ => "Outlook is not set up: kanso outlook login".to_owned(),
        }));
        return vec![];
    }
    match action {
        Action::Refresh => fetch_week(state),
        Action::Down | Action::Up | Action::Top | Action::Bottom => {
            move_cursor(state, action);
            vec![]
        }
        Action::HalfPageDown | Action::HalfPageUp => {
            move_cursor(state, action);
            vec![]
        }
        Action::StepLeft => change_week(state, -7),
        Action::StepRight => change_week(state, 7),
        Action::Today => {
            let week = this_week();
            if state.outlook.on().is_some_and(|on| on.week_start == week) {
                fetch_week(state)
            } else {
                set_week(state, week)
            }
        }
        Action::OpenInBrowser => match selected(state).and_then(join_or_web) {
            Some(url) => vec![Cmd::OpenUrl(url)],
            None => {
                state.notice = Some(Notice::info("No link for this meeting"));
                vec![]
            }
        },
        _ => vec![],
    }
}

/// The online meeting link, else the Outlook web link.
fn join_or_web(e: &CalendarEvent) -> Option<String> {
    e.online_join_url.clone().or_else(|| e.web_link.clone())
}

pub fn event(state: &mut State, event: OutlookEvent) -> Vec<Cmd> {
    let Some(on) = state.outlook.on_mut() else {
        return vec![];
    };
    match event {
        OutlookEvent::Started => vec![],
        OutlookEvent::Finished {
            week_start,
            events,
            at,
        } => {
            on.fetching = false;
            // A late answer for a week no longer shown is dropped.
            if on.week_start != week_start {
                tracing::debug!(%week_start, "dropping Outlook events for a week no longer shown");
                return vec![];
            }
            on.events = Loadable::Ready(events);
            on.at = Some(at);
            reselect(state);
            vec![]
        }
        OutlookEvent::Failed { week_start, error } => {
            on.fetching = false;
            if on.week_start == week_start {
                // Keep the old events on a refresh failure; only the first
                // load has nothing to fall back to.
                if matches!(on.events, Loadable::Loading) {
                    on.events = Loadable::Failed(error.clone());
                }
                tracing::warn!(%error, "Outlook feed fetch failed");
            }
            vec![]
        }
        OutlookEvent::Tick => {
            if state.view == View::Outlook && !on.fetching {
                fetch_week(state)
            } else {
                vec![]
            }
        }
    }
}

/// Keeps the cursor on its event after the list changes, else the first.
pub fn reselect(state: &mut State) {
    let ids = event_ids(state);
    let keep = state
        .outlook_view
        .selected
        .as_ref()
        .filter(|id| ids.contains(id))
        .cloned();
    state.outlook_view.selected = keep.or_else(|| ids.into_iter().next());
}

fn move_cursor(state: &mut State, action: Action) {
    let ids = event_ids(state);
    let Some(last) = ids.len().checked_sub(1) else {
        return;
    };
    let at = state
        .outlook_view
        .selected
        .as_ref()
        .and_then(|id| ids.iter().position(|i| i == id));
    let to = match (action, at) {
        (Action::Top, _) | (_, None) => 0,
        (Action::Bottom, _) => last,
        (Action::Down, Some(at)) => (at + 1).min(last),
        (Action::Up, Some(at)) => at.saturating_sub(1),
        (Action::HalfPageDown, Some(at)) => (at + 8).min(last),
        (Action::HalfPageUp, Some(at)) => at.saturating_sub(8),
        (_, Some(at)) => at,
    };
    state.outlook_view.selected = Some(ids[to].clone());
}

fn change_week(state: &mut State, days: i64) -> Vec<Cmd> {
    let Some(week) = state
        .outlook
        .on()
        .map(|on| crate::outlook::shift_days(on.week_start, days))
    else {
        return vec![];
    };
    set_week(state, week)
}

fn set_week(state: &mut State, week: Date) -> Vec<Cmd> {
    let Some(on) = state.outlook.on_mut() else {
        return vec![];
    };
    on.week_start = week;
    on.events = Loadable::Loading;
    state.outlook_view.selected = None;
    fetch_week(state)
}

fn fetch_week(state: &mut State) -> Vec<Cmd> {
    let Some(on) = state.outlook.on_mut() else {
        return vec![];
    };
    on.fetching = true;
    vec![Cmd::OutlookFetch {
        week_start: on.week_start,
    }]
}
