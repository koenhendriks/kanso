//! `p` in the Calendar: a colleague's calendar in place of mine, for as long
//! as it is looked at. Nothing of it is stored, and `esc` or leaving the view
//! brings mine back as it was.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jiff::civil::Date;

use super::cmd::Cmd;
use super::outlook_view;
use super::state::{
    ColleagueCalendar, ColleaguePicker, ColleaguesFound, Loadable, Modal, Notice, OutlookOn,
    OutlookView, State, View,
};
use crate::domain::filter::TextFilter;
use crate::domain::outlook::{CalendarEvent, Colleague, OutlookWeek, Response, Sharing};

/// Typed characters from which the directory is searched too.
const SEARCH_FROM: usize = 2;
const RECENTS: usize = 8;

pub fn open(state: &mut State) -> Vec<Cmd> {
    let message = match state.outlook.on() {
        None => "The calendar is not set up: kanso mail login",
        Some(on) if on.me.is_none() => {
            "A colleague's calendar needs the calendar over Exchange: kanso mail login"
        }
        Some(_) => {
            state.modal = Some(Modal::Colleague(Box::default()));
            return vec![];
        }
    };
    state.notice = Some(Notice::info(message));
    vec![]
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The colleagues at hand without asking Exchange: those looked at before,
/// then whoever is in my meetings, by name. Only my own organization's.
fn known(on: &OutlookOn) -> Vec<Colleague> {
    let me = on.me.as_deref().unwrap_or_default();
    let domain = |email: &str| {
        email
            .rsplit_once('@')
            .map(|(_, domain)| domain.to_lowercase())
    };
    let mut met: Vec<Colleague> = on
        .weeks
        .values()
        .filter_map(|week| match week {
            Loadable::Ready(week) => Some(&week.events),
            _ => None,
        })
        .flatten()
        .flat_map(|e| {
            let attendees = e.meeting.attendees.iter().map(|a| &a.person);
            attendees.chain(&e.meeting.organizer)
        })
        .filter(|p| !same(&p.email, me) && domain(&p.email) == domain(me))
        .map(|p| Colleague {
            person: p.clone(),
            about: String::new(),
        })
        .collect();
    met.sort_by_key(|c| c.person.label().to_lowercase());
    let mut list = on.recent_colleagues.clone();
    for colleague in met {
        if !list
            .iter()
            .any(|c| same(&c.person.email, &colleague.person.email))
        {
            list.push(colleague);
        }
    }
    list
}

/// What the picker lists: who is known and matches, then who else the
/// directory has, so the row under the cursor stays when it answers.
pub fn choices(state: &State, picker: &ColleaguePicker) -> Vec<Colleague> {
    let Some(on) = state.outlook.on() else {
        return vec![];
    };
    let mut list = known(on);
    if let Some(mut filter) = TextFilter::words(picker.query.0.value()) {
        list.retain(|c| filter.matches_text(&format!("{} {}", c.person.name, c.person.email)));
    }
    if let Some(ColleaguesFound {
        people: Loadable::Ready(people),
        ..
    }) = &picker.found
    {
        for found in people {
            match list
                .iter_mut()
                .find(|c| same(&c.person.email, &found.person.email))
            {
                Some(kept) => kept.about = found.about.clone(),
                None => list.push(found.clone()),
            }
        }
    }
    list
}

pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Colleague(picker)) = &state.modal else {
        return vec![];
    };
    let choices = choices(state, picker);
    let last = choices.len().saturating_sub(1);
    let Some(Modal::Colleague(picker)) = &mut state.modal else {
        return vec![];
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc => state.modal = None,
        KeyCode::Char('c') if ctrl => state.modal = None,
        KeyCode::Down | KeyCode::Tab => picker.cursor = (picker.cursor + 1).min(last),
        KeyCode::Char('n') if ctrl => picker.cursor = (picker.cursor + 1).min(last),
        KeyCode::Up | KeyCode::BackTab => picker.cursor = picker.cursor.saturating_sub(1),
        KeyCode::Char('p') if ctrl => picker.cursor = picker.cursor.saturating_sub(1),
        KeyCode::Enter => {
            if let Some(who) = choices.into_iter().nth(picker.cursor) {
                state.modal = None;
                return look_at(state, who);
            }
        }
        _ => {
            if let Some(request) = crate::ui::input::request(key) {
                picker.query.0.handle(request);
                return search(picker);
            }
        }
    }
    vec![]
}

pub fn paste(state: &mut State, text: &str) -> Vec<Cmd> {
    let Some(Modal::Colleague(picker)) = &mut state.modal else {
        return vec![];
    };
    crate::ui::input::paste(&mut picker.query.0, text);
    search(picker)
}

/// Asks the directory for what is typed, unless it was asked already.
fn search(picker: &mut ColleaguePicker) -> Vec<Cmd> {
    let query = picker.query.0.value().trim().to_owned();
    if picker.found.as_ref().is_some_and(|f| f.query == query) {
        return vec![];
    }
    picker.cursor = 0;
    if query.chars().count() < SEARCH_FROM {
        picker.found = None;
        return vec![];
    }
    picker.found = Some(ColleaguesFound {
        query: query.clone(),
        people: Loadable::Loading,
    });
    vec![Cmd::FindColleagues(query)]
}

pub fn found(state: &mut State, query: &str, result: Result<Vec<Colleague>, String>) {
    let me = state.outlook.on().and_then(|on| on.me.clone());
    match &mut state.modal {
        Some(Modal::Colleague(picker))
            if picker.found.as_ref().is_some_and(|f| f.query == query) =>
        {
            let people = match result {
                Ok(mut people) => {
                    people.retain(|c| !me.as_deref().is_some_and(|me| same(me, &c.person.email)));
                    Loadable::Ready(people)
                }
                Err(error) => Loadable::Failed(error),
            };
            picker.found = Some(ColleaguesFound {
                query: query.to_owned(),
                people,
            });
        }
        _ => tracing::debug!(query, "dropped colleagues found for an earlier search"),
    }
}

/// Shows `who`'s calendar, at the week in view.
fn look_at(state: &mut State, who: Colleague) -> Vec<Cmd> {
    let Some(on) = state.outlook.on_mut() else {
        return vec![];
    };
    on.recent_colleagues
        .retain(|c| !same(&c.person.email, &who.person.email));
    on.recent_colleagues.insert(0, who.clone());
    on.recent_colleagues.truncate(RECENTS);
    let week_start = on.week();
    let back = match on.colleague.take() {
        Some(other) => other.back,
        None => state.outlook_view.clone(),
    };
    on.colleague = Some(Box::new(ColleagueCalendar {
        who,
        week_start,
        weeks: Default::default(),
        fetching: Default::default(),
        sharing: None,
        back,
    }));
    state.view = View::Outlook;
    state.outlook_view = OutlookView {
        layout: state.outlook_view.layout,
        ..OutlookView::default()
    };
    outlook_view::shown(state)
}

/// Back to my own calendar, as it was left. Whether there was one to leave.
pub fn leave(state: &mut State) -> bool {
    let Some(colleague) = state.outlook.on_mut().and_then(|on| on.colleague.take()) else {
        return false;
    };
    // The layout is a preference, so a switch made meanwhile stays.
    state.outlook_view = OutlookView {
        layout: state.outlook_view.layout,
        ..colleague.back
    };
    outlook_view::reselect(state);
    true
}

pub fn fetch(state: &mut State, week_start: Date) -> Vec<Cmd> {
    let Some(colleague) = state
        .outlook
        .on_mut()
        .and_then(|on| on.colleague.as_deref_mut())
    else {
        return vec![];
    };
    if !colleague.fetching.insert(week_start) {
        return vec![];
    }
    vec![Cmd::FetchColleagueWeek {
        email: colleague.who.person.email.clone(),
        week_start,
    }]
}

pub fn fetched(
    state: &mut State,
    email: &str,
    week_start: Date,
    at: jiff::Timestamp,
    result: Result<(Vec<CalendarEvent>, Sharing), String>,
) {
    let Some(colleague) = state
        .outlook
        .on_mut()
        .and_then(|on| on.colleague.as_deref_mut())
        .filter(|c| same(&c.who.person.email, email))
    else {
        tracing::debug!(%week_start, "dropped the week of a colleague no longer looked at");
        return;
    };
    colleague.fetching.remove(&week_start);
    match result {
        Ok((events, sharing)) => {
            colleague.sharing = Some(sharing);
            let week = OutlookWeek {
                start: week_start,
                events,
                at,
            };
            colleague.weeks.insert(week_start, Loadable::Ready(week));
        }
        // A refresh that fails keeps what the week showed.
        Err(_) if matches!(colleague.weeks.get(&week_start), Some(Loadable::Ready(_))) => {}
        Err(error) => {
            colleague.weeks.insert(week_start, Loadable::Failed(error));
        }
    }
    if colleague.week_start == week_start {
        outlook_view::reselect(state);
    }
}

/// The event `id` of the colleague looked at.
pub fn find<'a>(state: &'a State, id: &str) -> Option<&'a CalendarEvent> {
    let colleague = state.outlook.on()?.colleague.as_deref()?;
    colleague.weeks.values().find_map(|week| match week {
        Loadable::Ready(week) => week.events.iter().find(|e| e.id == id),
        _ => None,
    })
}

/// The meeting `theirs` as it is in my own calendar, when I am in it too.
pub fn my_copy<'a>(state: &'a State, theirs: &CalendarEvent) -> Option<&'a CalendarEvent> {
    let uid = theirs.meeting.uid.as_deref()?;
    let week = crate::outlook::Window::week_of(theirs.day()).start;
    let Some(Loadable::Ready(week)) = state.outlook.on()?.weeks.get(&week) else {
        return None;
    };
    // Every occurrence of a series has the same uid.
    week.events
        .iter()
        .find(|e| e.meeting.uid.as_deref() == Some(uid) && e.start == theirs.start)
}

/// The event of mine that answering `id` answers, or why it cannot be. A
/// colleague's own item is never answered: that would answer for them.
pub fn invitation<'a>(state: &'a State, id: &str) -> Result<&'a CalendarEvent, &'static str> {
    let mine = match find(state, id) {
        Some(theirs) if theirs.meeting.uid.is_none() => {
            return Err("Only when they are busy is shared, not the meeting");
        }
        Some(theirs) => my_copy(state, theirs).ok_or("This meeting is not in your calendar")?,
        None => outlook_view::find(state, id).ok_or("No meeting selected")?,
    };
    match outlook_view::unanswerable(mine) {
        Some(why) => Err(why),
        None => Ok(mine),
    }
}

/// My answer to a colleague's meeting; `None` when I am not in it.
pub fn my_response(state: &State, theirs: &CalendarEvent) -> Option<Response> {
    my_copy(state, theirs).map(|e| e.meeting.response)
}

/// Where `event` opens in Outlook: my own copy where there is one, which is
/// sure to open; `None` for a busy block, which is not an item to open.
pub fn web_url(state: &State, event: &CalendarEvent) -> Option<String> {
    if find(state, &event.id).is_none() {
        return Some(event.web_url());
    }
    my_copy(state, event)
        .map(CalendarEvent::web_url)
        .or_else(|| event.web_link.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::msg::{Msg, OutlookEvent};
    use crate::app::state::{OutlookLayout, OutlookPane};
    use crate::app::update::update;
    use crate::domain::Scope;
    use crate::domain::outlook::Rsvp;

    fn calendar() -> State {
        let mut state = State::new(Scope::MineAndUnassigned);
        state.outlook = crate::demo::outlook_for_tests(jiff::Timestamp::now());
        state.view = View::Outlook;
        state.outlook_view.selected = Some("e2".into());
        state
    }

    fn press(state: &mut State, code: KeyCode) -> Vec<Cmd> {
        update(state, Msg::Key(KeyEvent::from(code)))
    }

    fn type_text(state: &mut State, text: &str) -> Vec<Cmd> {
        text.chars()
            .flat_map(|c| press(state, KeyCode::Char(c)))
            .collect()
    }

    /// Runs `cmds` as the demo answers them.
    fn answer(state: &mut State, cmds: Vec<Cmd>) {
        for cmd in cmds {
            if let Some(msg) = crate::demo::answer(state, cmd) {
                update(state, msg);
            }
        }
    }

    fn look_at(state: &mut State, name: &str) {
        press(state, KeyCode::Char('p'));
        let cmds = type_text(state, name);
        answer(state, cmds);
        let cmds = press(state, KeyCode::Enter);
        answer(state, cmds);
        assert!(state.outlook.on().unwrap().colleague.is_some(), "{name}");
    }

    fn select(state: &mut State, subject: &str) {
        let id = outlook_view::shown_events(state)
            .iter()
            .find(|e| e.subject == subject)
            .unwrap_or_else(|| panic!("no {subject}"))
            .id
            .clone();
        state.outlook_view.selected = Some(id);
    }

    #[test]
    fn a_colleagues_calendar_shows_until_esc_brings_mine_back() {
        let mut state = calendar();
        let monday = state.outlook.on().unwrap().week_start;
        look_at(&mut state, "mila");
        let subjects = |state: &State| -> Vec<String> {
            let events = outlook_view::shown_events(state);
            events.iter().map(|e| e.subject.clone()).collect()
        };
        assert!(subjects(&state).contains(&"Roadmap with sales".to_owned()));
        assert!(!subjects(&state).contains(&"Day off".to_owned()));

        // Its week, layout and cursor move without mine.
        let cmds = press(&mut state, KeyCode::Char('L'));
        answer(&mut state, cmds);
        press(&mut state, KeyCode::Char('w'));
        assert_ne!(state.outlook.on().unwrap().week(), monday);
        press(&mut state, KeyCode::Char('l'));
        press(&mut state, KeyCode::Esc);
        assert!(state.outlook.on().unwrap().colleague.is_some());
        press(&mut state, KeyCode::Esc);
        let on = state.outlook.on().unwrap();
        assert!(on.colleague.is_none());
        assert_eq!(on.week(), monday);
        assert_eq!(state.outlook_view.selected.as_deref(), Some("e2"));
        assert_eq!(state.outlook_view.layout, OutlookLayout::Agenda);
        assert!(subjects(&state).contains(&"Day off".to_owned()));

        // Who was looked at comes first the next time.
        press(&mut state, KeyCode::Char('p'));
        let Some(Modal::Colleague(picker)) = &state.modal else {
            panic!("no picker");
        };
        assert_eq!(choices(&state, picker)[0].person.name, "Mila Peters");
    }

    #[test]
    fn leaving_the_view_ends_it_and_history_does_not_bring_it_back() {
        let mut state = calendar();
        look_at(&mut state, "mila");
        select(&mut state, "Roadmap with sales");
        state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
        let alt = |c| Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT));
        update(&mut state, alt('1'));
        assert_eq!(state.view, View::Dashboard);
        assert!(state.outlook.on().unwrap().colleague.is_none());
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT)),
        );
        assert_eq!(state.view, View::Outlook);
        assert!(state.outlook.on().unwrap().colleague.is_none());
        assert_eq!(state.outlook_view.pane, OutlookPane::List);
    }

    #[test]
    fn only_my_own_copy_of_a_meeting_is_answered() {
        let mut state = calendar();
        look_at(&mut state, "mila");
        // Hers alone: joined, not answered.
        select(&mut state, "Roadmap with sales");
        press(&mut state, KeyCode::Char('x'));
        assert!(state.modal.is_none());
        assert_eq!(
            state.notice.as_ref().unwrap().text,
            "This meeting is not in your calendar"
        );
        let cmds = press(&mut state, KeyCode::Char('J'));
        assert!(matches!(cmds.as_slice(), [Cmd::JoinMeeting(_)]), "{cmds:?}");

        // One I am in as well: mine is the one answered.
        select(&mut state, "Design review: search filters");
        press(&mut state, KeyCode::Char('x'));
        let cmds = press(&mut state, KeyCode::Char('a'));
        let [Cmd::OutlookRespond { id, item, rsvp, .. }] = cmds.as_slice() else {
            panic!("{cmds:?}");
        };
        assert_eq!((id.as_str(), item.id.as_str()), ("e5", "e5"));
        assert_eq!(*rsvp, Rsvp::Accept);
        assert!(state.outlook.on().unwrap().colleague.is_some());
    }

    #[test]
    fn a_busy_block_has_nothing_to_join_open_or_answer() {
        let mut state = calendar();
        look_at(&mut state, "sam");
        assert_eq!(
            state
                .outlook
                .on()
                .unwrap()
                .colleague
                .as_ref()
                .unwrap()
                .sharing,
            Some(Sharing::FreeBusy)
        );
        select(&mut state, "Busy");
        for key in ['x', 'J', 'o'] {
            let cmds = press(&mut state, KeyCode::Char(key));
            assert!(cmds.is_empty(), "{key}: {cmds:?}");
            assert!(state.notice.is_some(), "{key}");
        }
        press(&mut state, KeyCode::Enter);
        let Some(Modal::MeetingMenu(menu)) = &state.modal else {
            panic!("no menu");
        };
        assert_eq!(menu.items.len(), 1, "{:?}", menu.items);
    }

    #[test]
    fn late_answers_are_dropped_and_a_feed_cannot_look() {
        let mut state = calendar();
        press(&mut state, KeyCode::Char('p'));
        let cmds = type_text(&mut state, "sam");
        assert!(
            matches!(cmds.as_slice(), [Cmd::FindColleagues(a), Cmd::FindColleagues(b)] if a == "sa" && b == "sam"),
            "{cmds:?}"
        );
        found(&mut state, "sa", Ok(vec![Colleague::default()]));
        let Some(Modal::Colleague(picker)) = &state.modal else {
            panic!("no picker");
        };
        assert_eq!(picker.found.as_ref().unwrap().people, Loadable::Loading);
        state.modal = None;

        look_at(&mut state, "mila");
        press(&mut state, KeyCode::Esc);
        let week_start = state.outlook.on().unwrap().week_start;
        update(
            &mut state,
            Msg::Outlook(OutlookEvent::ColleagueWeek {
                email: "mila@acme.example".into(),
                week_start,
                at: jiff::Timestamp::now(),
                result: Ok((vec![], Sharing::Full)),
            }),
        );
        assert!(!outlook_view::shown_events(&state).is_empty());

        state.outlook.on_mut().unwrap().me = None;
        press(&mut state, KeyCode::Char('p'));
        assert!(state.modal.is_none());
        assert!(state.notice.as_ref().unwrap().text.contains("Exchange"));
    }
}
