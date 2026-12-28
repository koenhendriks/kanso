//! The Outlook view (Alt+6): this week's calendar as an agenda grouped by day,
//! with previous/next week navigation and a meeting's detail. Read-only, from
//! the ICS feed (see `docs/OUTLOOK.md`); `c` opts out (`claude_task`).
//!
//! Weeks are kept by their Monday once fetched, and the current one is cached
//! between runs: a week shows at once from what is kept and refreshes behind
//! it when that is older than [`STALE`].

use jiff::civil::Date;
use jiff::tz::TimeZone;

use super::cmd::Cmd;
use super::colleague;
use super::keymap::Action;
use super::msg::OutlookEvent;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::state::{
    Loadable, MeetingMenu, Modal, Notice, Outlook, OutlookLayout, OutlookPane, RsvpMenu, State,
    TextField, View,
};
use crate::domain::filter::TextFilter;
use crate::domain::outlook::{CalendarEvent, OutlookWeek, Response, Rsvp, Upcoming};

/// How old a kept week may be before showing it also fetches it again.
const STALE: jiff::SignedDuration = jiff::SignedDuration::from_mins(2);
/// What `o` says on a busy block of a colleague's.
const NOT_SHARED: &str = "Only when they are busy is shared, not the meeting";
/// Rows `Ctrl-d` / `Ctrl-u` scroll a meeting's description.
const PAGE: u16 = 10;

/// A row of the agenda: a day's header, an event under it, or the line that
/// marks the present moment among today's events.
pub enum ListRow<'a> {
    Day(Date),
    Event(&'a CalendarEvent),
    Now(jiff::Timestamp),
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

/// The agenda rows for the shown week as of `now`, filtered. Empty when the
/// events are not loaded yet (the renderer shows the loading or error state
/// itself). When the week shown holds today, no filter is typed
/// and no meeting is under way, a [`ListRow::Now`] sits after the events that
/// have started and before the first that has not, under today's header
/// (added when today has no events).
pub fn rows_at(state: &State, now: jiff::Timestamp) -> Vec<ListRow<'_>> {
    let Some(on) = state.outlook.on() else {
        return vec![];
    };
    let Some(events) = on.events() else {
        return vec![];
    };
    let today = now.to_zoned_datetime(TimeZone::system()).date();
    // A filtered list is a search, not a timeline.
    // During a meeting the renderer boxes it instead, so no line then.
    let mut now_pending = state.outlook_view.filter.query().trim().is_empty()
        && (on.week()..=week_end(on.week())).contains(&today)
        && !events.iter().any(|e| e.is_on_at(now));
    let matching = shown_events(state);
    let mut rows = Vec::new();
    let mut last: Option<Date> = None;
    // Today's header first when today has nothing before now.
    let mark_now = |rows: &mut Vec<ListRow>, last: &mut Option<Date>| {
        if *last != Some(today) {
            rows.push(ListRow::Day(today));
            *last = Some(today);
        }
        rows.push(ListRow::Now(now));
    };
    for event in matching {
        if now_pending && event.start.timestamp() > now {
            mark_now(&mut rows, &mut last);
            now_pending = false;
        }
        let day = event.day();
        if last != Some(day) {
            rows.push(ListRow::Day(day));
            last = Some(day);
        }
        rows.push(ListRow::Event(event));
    }
    if now_pending {
        mark_now(&mut rows, &mut last);
    }
    rows
}

/// The shown week's events the filter keeps, in time order: the agenda's rows
/// and the grid's blocks, and the order `j`/`k` step through in both.
pub fn shown_events(state: &State) -> Vec<&CalendarEvent> {
    let Some(events) = state.outlook.on().and_then(|on| on.events()) else {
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
    matching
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
    shown_events(state)
        .into_iter()
        .map(|e| e.id.clone())
        .collect()
}

pub fn selected(state: &State) -> Option<&CalendarEvent> {
    let id = state.outlook_view.selected.as_deref()?;
    state.outlook.on()?.events()?.iter().find(|e| e.id == id)
}

/// On entry: the kept week at once, fetched again when missing, failed or
/// older than [`STALE`].
pub fn shown(state: &mut State) -> Vec<Cmd> {
    reselect(state);
    let Some(on) = state.outlook.on() else {
        return vec![];
    };
    let fresh = |week: Option<&Loadable<OutlookWeek>>| match week {
        Some(Loadable::Ready(week)) => jiff::Timestamp::now().duration_since(week.at) < STALE,
        _ => false,
    };
    let week = on.week();
    // Mine too beside a colleague's: what of theirs I can answer is in it.
    let mine = fresh(on.weeks.get(&week));
    let theirs = fresh(on.shown());
    let mut cmds = vec![];
    if !mine {
        cmds.extend(fetch(state, week));
    }
    if !theirs {
        cmds.extend(colleague::fetch(state, week));
    }
    cmds
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    if state.outlook.on().is_none() {
        state.notice = Some(Notice::info(match &state.outlook {
            Outlook::Broken(error) => error.clone(),
            _ => "The calendar is not set up: kanso mail login".to_owned(),
        }));
        return vec![];
    }
    let pane = state.outlook_view.pane;
    let grid = state.outlook_view.layout == OutlookLayout::Grid;
    match action {
        Action::Layout => {
            state.outlook_view.layout = if grid {
                OutlookLayout::Agenda
            } else {
                OutlookLayout::Grid
            };
            state.outlook_view.pane = OutlookPane::List;
            state.lane_prefs.outlook_agenda = grid;
            vec![Cmd::SaveLanePrefs(state.lane_prefs.clone())]
        }
        Action::Left | Action::Right if grid && pane == OutlookPane::List => {
            step_day(state, action == Action::Right);
            vec![]
        }
        Action::Refresh => {
            let week = state.outlook.on().map(|on| on.week());
            week.map_or_else(Vec::new, |week| fetch_both(state, week))
        }
        Action::Colleague => colleague::open(state),
        Action::Back if pane == OutlookPane::List && colleague::leave(state) => shown(state),
        Action::Down | Action::Up | Action::Top | Action::Bottom => {
            move_cursor(state, action);
            if let OutlookPane::Event { .. } = pane {
                state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
            }
            vec![]
        }
        Action::HalfPageDown | Action::HalfPageUp => {
            match pane {
                // The render clamps it to the description (`Msg::Drawn`).
                OutlookPane::Event { scroll } => {
                    state.outlook_view.pane = OutlookPane::Event {
                        scroll: if action == Action::HalfPageDown {
                            scroll.saturating_add(PAGE)
                        } else {
                            scroll.saturating_sub(PAGE)
                        },
                    };
                }
                OutlookPane::List => move_cursor(state, action),
            }
            vec![]
        }
        Action::Open => open_menu(state),
        Action::Right if pane == OutlookPane::List => {
            if selected(state).is_some() {
                state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
            }
            vec![]
        }
        Action::Back | Action::Left => {
            state.outlook_view.pane = OutlookPane::List;
            vec![]
        }
        Action::StepLeft => change_week(state, -7),
        Action::StepRight => change_week(state, 7),
        Action::Today => set_week(state, this_week()),
        Action::OpenInBrowser => match selected(state) {
            Some(event) => match colleague::web_url(state, event) {
                Some(url) => vec![Cmd::OpenUrl(url)],
                None => {
                    state.notice = Some(Notice::info(NOT_SHARED));
                    vec![]
                }
            },
            None => {
                state.notice = Some(Notice::info("No meeting selected"));
                vec![]
            }
        },
        Action::Respond => open_rsvp(state),
        Action::JoinMeeting => match selected(state).and_then(|e| e.online_join_url.clone()) {
            Some(url) => vec![Cmd::JoinMeeting(url)],
            None => {
                state.notice = Some(Notice::info("Not an online meeting"));
                vec![]
            }
        },
        _ => vec![],
    }
}

pub fn event(state: &mut State, event: OutlookEvent) -> Vec<Cmd> {
    let showing = state.view == View::Outlook;
    let Some(on) = state.outlook.on_mut() else {
        return vec![];
    };
    match event {
        OutlookEvent::Finished {
            week_start,
            events,
            at,
        } => {
            on.fetching.remove(&week_start);
            let week = OutlookWeek {
                start: week_start,
                events,
                at,
            };
            // Only the current week is worth keeping across runs: it is the
            // one the view opens on.
            let save =
                (week_start == this_week()).then(|| Cmd::SaveOutlookWeek(Box::new(week.clone())));
            on.weeks.insert(week_start, Loadable::Ready(week));
            if on.week() == week_start {
                reselect(state);
            }
            let mut cmds: Vec<Cmd> = save.into_iter().collect();
            cmds.extend(remind(state, jiff::Timestamp::now()));
            cmds
        }
        OutlookEvent::Failed { week_start, error } => {
            on.fetching.remove(&week_start);
            // A refresh that fails keeps what the week showed.
            if !matches!(on.weeks.get(&week_start), Some(Loadable::Ready(_))) {
                on.weeks.insert(week_start, Loadable::Failed(error));
            }
            vec![]
        }
        OutlookEvent::Responded {
            id,
            rsvp,
            before,
            result,
        } => {
            let subject = find(state, &id)
                .map(|e| e.subject.clone())
                .unwrap_or_default();
            match result {
                Ok(()) => {
                    tracing::info!(answer = rsvp.label(), "meeting answered");
                    state.notice = Some(Notice::info(format!("{} {subject}", rsvp.done())));
                    // A new change key, and a declined meeting leaves the
                    // calendar: what Exchange has now.
                    refetch(state)
                }
                Err(error) => {
                    set_response(state, &id, before);
                    state.notice = Some(Notice::error(format!("{subject}: {error}")));
                    vec![]
                }
            }
        }
        OutlookEvent::Colleagues { query, result } => {
            colleague::found(state, &query, result);
            vec![]
        }
        OutlookEvent::ColleagueWeek {
            email,
            week_start,
            at,
            result,
        } => {
            colleague::fetched(state, &email, week_start, at, result);
            vec![]
        }
        OutlookEvent::Minute => remind(state, jiff::Timestamp::now()),
        // This week always, for the Dashboard and the reminders; the week
        // shown too while the view is up.
        OutlookEvent::Tick => {
            let shown = on.week();
            let mut cmds = fetch(state, this_week());
            if showing {
                cmds.extend(fetch_both(state, shown));
            }
            cmds
        }
    }
}

/// The shown week and this one, fetched again.
fn refetch(state: &mut State) -> Vec<Cmd> {
    let Some(shown) = state.outlook.on().map(|on| on.week()) else {
        return vec![];
    };
    let mut cmds = fetch_both(state, shown);
    if shown != this_week() {
        cmds.extend(fetch(state, this_week()));
    }
    cmds
}

/// My week, and the colleague's looked at beside it.
fn fetch_both(state: &mut State, week: Date) -> Vec<Cmd> {
    let mut cmds = fetch(state, week);
    cmds.extend(colleague::fetch(state, week));
    cmds
}

/// The event `id` in any week kept, or of the colleague looked at.
pub fn find<'a>(state: &'a State, id: &str) -> Option<&'a CalendarEvent> {
    find_mine(state, id).or_else(|| colleague::find(state, id))
}

fn find_mine<'a>(state: &'a State, id: &str) -> Option<&'a CalendarEvent> {
    state
        .outlook
        .on()?
        .weeks
        .values()
        .find_map(|week| match week {
            Loadable::Ready(week) => week.events.iter().find(|e| e.id == id),
            _ => None,
        })
}

fn set_response(state: &mut State, id: &str, response: Response) {
    let Some(on) = state.outlook.on_mut() else {
        return;
    };
    for week in on.weeks.values_mut() {
        if let Loadable::Ready(week) = week {
            for event in week.events.iter_mut().filter(|e| e.id == id) {
                event.meeting.response = response;
            }
        }
    }
}

/// What the `x` menu offers for `event`: the three answers, and for an
/// occurrence of a series the same for the whole series.
pub fn rsvp_choices(event: &CalendarEvent) -> Vec<(Rsvp, bool)> {
    let mut list: Vec<(Rsvp, bool)> = Rsvp::ALL.iter().map(|r| (*r, false)).collect();
    if event.meeting.recurring {
        list.extend(Rsvp::ALL.iter().map(|r| (*r, true)));
    }
    list
}

/// `⏎` on a meeting: what can be done with it, as the palette lists it.
fn open_menu(state: &mut State) -> Vec<Cmd> {
    let Some(id) = selected(state).map(|e| e.id.clone()) else {
        state.notice = Some(Notice::info("No meeting selected"));
        return vec![];
    };
    let open = state.outlook_view.pane == OutlookPane::List;
    let items = super::palette::meeting_actions(state, &id)
        .into_iter()
        .filter_map(|(what, label, key)| match what {
            super::palette::Do::Open if open => Some((what, "Open details", key)),
            super::palette::Do::Open => None,
            _ => Some((what, label, key)),
        })
        .collect();
    state.modal = Some(Modal::MeetingMenu(Box::new(MeetingMenu {
        id,
        items,
        cursor: 0,
    })));
    vec![]
}

/// Keys of the meeting menu: `j`/`k` and `⏎` pick an item, its own key
/// does it at once, `esc` closes it.
pub fn menu_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::MeetingMenu(menu)) = &mut state.modal else {
        return vec![];
    };
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    let count = menu.items.len().max(1);
    let picked = match key.code {
        _ if ctrl_c => None,
        KeyCode::Esc | KeyCode::Char('q' | 'h') | KeyCode::Left => None,
        KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => {
            menu.cursor = (menu.cursor + 1) % count;
            return vec![];
        }
        KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => {
            menu.cursor = (menu.cursor + count - 1) % count;
            return vec![];
        }
        KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
            menu.items.get(menu.cursor).map(|(what, ..)| *what)
        }
        KeyCode::Char(c) => {
            let mut buf = [0; 4];
            let pressed: &str = c.encode_utf8(&mut buf);
            match menu.items.iter().find(|(_, _, key)| *key == pressed) {
                Some((what, ..)) => Some(*what),
                None => return vec![],
            }
        }
        _ => return vec![],
    };
    let Some(Modal::MeetingMenu(menu)) = state.modal.take() else {
        return vec![];
    };
    match picked {
        Some(what) => from_palette(state, &menu.id, what),
        None => vec![],
    }
}

/// Why `event` cannot be answered, if it cannot.
pub fn unanswerable(event: &CalendarEvent) -> Option<&'static str> {
    if event.meeting.item.is_none() {
        Some("Answering needs the calendar over Exchange: kanso mail login")
    } else if event.meeting.response == Response::Organizer {
        Some("You organize this meeting")
    } else if !event.meeting.answerable() {
        Some("This is not an invitation")
    } else if event.cancelled {
        Some("This meeting is cancelled")
    } else {
        None
    }
}

fn open_rsvp(state: &mut State) -> Vec<Cmd> {
    let found = match selected(state) {
        None => Err("No meeting selected"),
        Some(e) => colleague::invitation(state, &e.id).map(|mine| mine.id.clone()),
    };
    let message = match found {
        Err(why) => why,
        Ok(id) => {
            state.modal = Some(Modal::Rsvp(Box::new(RsvpMenu {
                id,
                cursor: 0,
                note: TextField::default(),
                typing: false,
            })));
            return vec![];
        }
    };
    state.notice = Some(Notice::info(message));
    vec![]
}

/// Keys of the `x` menu: `a`/`t`/`d` answer, `A`/`T`/`D` answer for the
/// series, `n` writes a note first (`⏎` then sends, `esc` leaves the note).
pub fn rsvp_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Rsvp(menu)) = &state.modal else {
        return vec![];
    };
    let Some(event) = find(state, &menu.id) else {
        state.modal = None;
        return vec![];
    };
    let choices = rsvp_choices(event);
    let Some(Modal::Rsvp(menu)) = &mut state.modal else {
        return vec![];
    };
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    if menu.typing {
        match key.code {
            _ if ctrl_c => state.modal = None,
            KeyCode::Esc => menu.typing = false,
            KeyCode::Enter => {
                let chosen = choices.get(menu.cursor).copied();
                return answer(state, chosen);
            }
            _ => {
                if let Some(request) = crate::ui::input::request(key) {
                    menu.note.0.handle(request);
                }
            }
        }
        return vec![];
    }
    let chosen = match key.code {
        _ if ctrl_c => None,
        KeyCode::Esc | KeyCode::Char('q' | 'h') | KeyCode::Left => None,
        KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => {
            menu.cursor = (menu.cursor + 1).min(choices.len() - 1);
            return vec![];
        }
        KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => {
            menu.cursor = menu.cursor.saturating_sub(1);
            return vec![];
        }
        KeyCode::Char('n') => {
            menu.typing = true;
            return vec![];
        }
        KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => choices.get(menu.cursor).copied(),
        KeyCode::Char(c) => {
            match choices.iter().find(|(rsvp, series)| {
                let key = rsvp.key();
                c == if *series {
                    key.to_ascii_uppercase()
                } else {
                    key
                }
            }) {
                Some(choice) => Some(*choice),
                None => return vec![],
            }
        }
        _ => return vec![],
    };
    answer(state, chosen)
}

/// Shows the answer at once and sends it; `OutlookEvent::Responded` puts
/// the old one back when Exchange refuses.
fn answer(state: &mut State, chosen: Option<(Rsvp, bool)>) -> Vec<Cmd> {
    let Some(Modal::Rsvp(menu)) = state.modal.take() else {
        return vec![];
    };
    let Some((rsvp, series)) = chosen else {
        return vec![];
    };
    respond(
        state,
        menu.id,
        rsvp,
        series,
        menu.note.0.value().trim().to_owned(),
    )
}

/// Answers the meeting `id` as `rsvp` (for its whole series with `series`),
/// with `note` for the organizer when not empty.
pub fn respond(state: &mut State, id: String, rsvp: Rsvp, series: bool, note: String) -> Vec<Cmd> {
    let id = match colleague::invitation(state, &id) {
        Ok(mine) => mine.id.clone(),
        Err(why) => {
            state.notice = Some(Notice::info(why));
            return vec![];
        }
    };
    let Some((item, before, subject)) = find(state, &id).and_then(|e| {
        Some((
            e.meeting.item.clone()?,
            e.meeting.response,
            e.subject.clone(),
        ))
    }) else {
        return vec![];
    };
    set_response(state, &id, rsvp.response());
    state.notice = Some(Notice::info(format!(
        "{} {subject}{}…",
        rsvp.doing(),
        if series { ", the whole series" } else { "" }
    )));
    vec![Cmd::OutlookRespond {
        id,
        item,
        rsvp,
        note,
        series,
        before,
    }]
}

/// Shows the meeting `id` in the Calendar, at its week, and does `what`.
pub fn from_palette(state: &mut State, id: &str, what: super::palette::Do) -> Vec<Cmd> {
    use super::palette::Do;
    let Some(event) = find(state, id) else {
        tracing::debug!(id, "the palette asked for a meeting no longer kept");
        state.notice = Some(Notice::info("That meeting is no longer in the calendar"));
        return vec![];
    };
    let week = crate::outlook::Window::week_of(event.day()).start;
    let (url, join) = (
        colleague::web_url(state, event),
        event.online_join_url.clone(),
    );
    if find_mine(state, id).is_some() {
        colleague::leave(state);
    }
    state.view = View::Outlook;
    let mut cmds = match state.outlook.on() {
        Some(on) if on.week() != week => set_week(state, week),
        _ => shown(state),
    };
    if !shown_events(state).iter().any(|e| e.id == id) {
        state.outlook_view.filter = super::state::ListFilter::Off;
    }
    state.outlook_view.selected = Some(id.to_owned());
    cmds.extend(match what {
        Do::Open => {
            state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
            vec![]
        }
        Do::Answer(rsvp, series) => respond(state, id.to_owned(), rsvp, series, String::new()),
        Do::AnswerMenu => open_rsvp(state),
        Do::Join => join.map(Cmd::JoinMeeting).into_iter().collect(),
        Do::Browser => url.map(Cmd::OpenUrl).into_iter().collect(),
        Do::CopyLink => url
            .map(|text| Cmd::Copy {
                text,
                what: "the link to the meeting".to_owned(),
            })
            .into_iter()
            .collect(),
        _ => vec![],
    });
    cmds
}

/// This week's events, whatever week the view shows.
pub fn this_weeks_events(state: &State) -> Option<&[CalendarEvent]> {
    match state.outlook.on()?.weeks.get(&this_week())? {
        Loadable::Ready(week) => Some(&week.events),
        _ => None,
    }
}

/// Today's meeting under way, else the next one today, for the Dashboard.
pub fn upcoming(state: &State, now: jiff::Timestamp) -> Option<Upcoming<'_>> {
    let today = now.to_zoned_datetime(TimeZone::system()).date();
    crate::domain::outlook::upcoming(this_weeks_events(state)?, now, today)
}

/// `J` outside the Outlook view: the meeting under way, else the next.
pub fn join_upcoming(state: &mut State) -> Vec<Cmd> {
    let found = upcoming(state, jiff::Timestamp::now()).map(|u| u.event().online_join_url.clone());
    let message = match found {
        Some(Some(url)) => return vec![Cmd::JoinMeeting(url)],
        Some(None) => "That meeting is not online",
        None if state.outlook.on().is_none() => "The calendar is not set up: kanso mail login",
        None => "No meeting left today",
    };
    state.notice = Some(Notice::info(message));
    vec![]
}

/// Reminders due at `now` that this run has not asked for yet; whether one
/// shows, and only once across restarts, is `Cmd::Notify`'s to decide.
fn remind(state: &mut State, now: jiff::Timestamp) -> Vec<Cmd> {
    let due = match (this_weeks_events(state), state.outlook.on()) {
        (Some(events), Some(on)) => crate::domain::outlook::reminders(events, now, on.remind),
        _ => return vec![],
    };
    let Some(on) = state.outlook.on_mut() else {
        return vec![];
    };
    let fresh: Vec<_> = due
        .into_iter()
        .filter(|n| on.reminded.insert(n.id.clone()))
        .collect();
    if fresh.is_empty() {
        vec![]
    } else {
        vec![Cmd::Notify(fresh)]
    }
}

/// Keeps the cursor on its event after the list changes, else puts it on
/// the meeting under way or the next one (the first, in a week that is over).
pub fn reselect(state: &mut State) {
    let now = jiff::Timestamp::now();
    let (kept, current) = {
        let rows = rows_at(state, now);
        let events = || {
            rows.iter().filter_map(|row| match row {
                ListRow::Event(e) => Some(*e),
                _ => None,
            })
        };
        let kept = state
            .outlook_view
            .selected
            .as_ref()
            .filter(|id| events().any(|e| &e.id == *id))
            .cloned();
        let current = events()
            .find(|e| !e.all_day && e.end.timestamp() > now)
            .or_else(|| events().next())
            .map(|e| e.id.clone());
        (kept, current)
    };
    state.outlook_view.selected = kept.or(current);
    if state.outlook_view.selected.is_none() {
        state.outlook_view.pane = OutlookPane::List;
    }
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

/// `h`/`l` in the grid: the meeting on the previous or next day that has
/// any, nearest in time of day to the one selected.
fn step_day(state: &mut State, forward: bool) {
    let events = shown_events(state);
    let Some(current) = selected(state) else {
        let first = events.first().map(|e| e.id.clone());
        state.outlook_view.selected = first;
        return;
    };
    let day = current.day();
    let minute = |e: &CalendarEvent| {
        if e.all_day {
            0
        } else {
            i32::from(e.start.hour()) * 60 + i32::from(e.start.minute())
        }
    };
    let at = minute(current);
    let days = events.iter().map(|e| e.day());
    let target = if forward {
        days.filter(|d| *d > day).min()
    } else {
        days.filter(|d| *d < day).max()
    };
    let Some(target) = target else {
        return;
    };
    let id = events
        .iter()
        .filter(|e| e.day() == target)
        .min_by_key(|e| (minute(e) - at).abs())
        .map(|e| e.id.clone());
    state.outlook_view.selected = id;
}

fn change_week(state: &mut State, days: i64) -> Vec<Cmd> {
    match state.outlook.on() {
        Some(on) => set_week(state, crate::outlook::shift_days(on.week(), days)),
        None => vec![],
    }
}

/// Shows `week`: what is kept of it at once, fetched again unless fresh.
fn set_week(state: &mut State, week: Date) -> Vec<Cmd> {
    let Some(on) = state.outlook.on_mut() else {
        return vec![];
    };
    on.go_to(week);
    state.outlook_view.selected = None;
    state.outlook_view.pane = OutlookPane::List;
    shown(state)
}

/// Fetches `week` unless a fetch of it is already under way.
fn fetch(state: &mut State, week: Date) -> Vec<Cmd> {
    let Some(on) = state.outlook.on_mut() else {
        return vec![];
    };
    if on.fetching.insert(week) {
        vec![Cmd::OutlookFetch { week_start: week }]
    } else {
        vec![]
    }
}
