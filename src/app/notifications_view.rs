//! The Notifications view: every notification Kanso showed, newest first.
//! `⏎` on one goes where clicking the desktop notification goes (`open`):
//! a merge request in the Merge requests view, a ticket in its detail, a
//! finished Claude session in the Claude view, a meeting in the Calendar.

use super::cmd::Cmd;
use super::keymap::Action;
use super::state::{Notice, NotificationsCursor, State, View};
use crate::domain::notify::{EventKind, Opens, Sent};
use crate::domain::{IssueKey, MergeRequest, MrId};

/// Rows `PageUp` / `PageDown` and `Ctrl-d` / `Ctrl-u` move.
const PAGE: usize = 10;

/// The store's key for when the view was last opened.
pub const SEEN_KEY: &str = "notifications.seen";

impl EventKind {
    /// What the list says about the kind, short.
    pub fn label(self) -> &'static str {
        match self {
            Self::PipelineFailed => "pipeline failed",
            Self::PipelinePassed => "pipeline passed",
            Self::MrApproved => "approved",
            Self::NewThread => "new thread",
            Self::ReviewRequested => "review asked",
            Self::AssignedToMe => "assigned to you",
            Self::StatusChangedByOther => "moved",
            Self::ClaudeDone => "claude done",
            Self::AwaitingReply => "awaits reply",
            Self::Conflicts => "conflicts",
            Self::ReadyToMerge => "ready to merge",
            Self::DraftReady => "draft green",
            Self::TeamReview => "team review",
            Self::NoMergeRequest => "no merge request",
            Self::Meeting => "meeting",
        }
    }
}

/// The notifications the view lists: all, or those its `/` filter matches.
pub fn rows(state: &State) -> Vec<&Sent> {
    let view = &state.notifications;
    let mut filter = view.filter.matcher();
    view.sent
        .iter()
        .filter(|sent| {
            filter.as_mut().is_none_or(|filter| {
                filter.matches_text(&format!(
                    "{} {} {}",
                    sent.kind.label(),
                    sent.title,
                    sent.body
                ))
            })
        })
        .collect()
}

/// Whether the row that marks all as read is on top. Not while filtering:
/// it would mark notifications the list does not show.
pub fn offers_mark_all(state: &State) -> bool {
    let view = &state.notifications;
    !view.sent.is_empty() && view.filter.matcher().is_none()
}

pub fn on_mark_all(state: &State) -> bool {
    state.notifications.cursor == NotificationsCursor::MarkAll && offers_mark_all(state)
}

/// The selected notification's row: the remembered notification, or the
/// remembered row when that one is filtered out. `None` on the row above.
pub fn cursor(state: &State, rows: &[&Sent]) -> Option<usize> {
    if rows.is_empty() || on_mark_all(state) {
        return None;
    }
    match &state.notifications.cursor {
        NotificationsCursor::MarkAll => Some(0),
        NotificationsCursor::Sent { id, row } => id
            .as_ref()
            .and_then(|id| rows.iter().position(|sent| sent.id == *id))
            .or(Some((*row).min(rows.len() - 1))),
    }
}

pub fn selected(state: &State) -> Option<&Sent> {
    let rows = rows(state);
    cursor(state, &rows).map(|at| rows[at])
}

/// The merge request the selected notification is about, for `O`, `y`,
/// `A`, `R`, `v` and `c`.
pub fn mr_in_view(state: &State) -> Option<&MergeRequest> {
    match &selected(state)?.opens {
        Opens::Mr(id) => state.gitlab.get(id),
        _ => None,
    }
}

/// The ticket the selected notification is about.
pub fn ticket_in_view(state: &State) -> Option<IssueKey> {
    match &selected(state)?.opens {
        Opens::Ticket(key) => Some(key.clone()),
        Opens::Mr(id) => state.ticket_of(id).cloned(),
        Opens::Claude { ticket, .. } if !ticket.0.contains('!') => Some(ticket.clone()),
        Opens::Claude { .. } | Opens::Meeting(_) => None,
    }
}

/// Shown: what was new is marked until the view is opened again, and the
/// title bar stops counting it.
pub fn shown(state: &mut State) -> Vec<Cmd> {
    let view = &mut state.notifications;
    let latest = view.sent.first().map(|sent| sent.at);
    view.marked_since = view.seen;
    match latest {
        Some(latest) if view.seen.is_none_or(|seen| seen < latest) => {
            view.seen = Some(latest);
            vec![Cmd::SaveNotificationsSeen(latest)]
        }
        _ => vec![],
    }
}

/// Notifications sent since the view was last opened, for its tab.
pub fn unseen(state: &State) -> usize {
    let view = &state.notifications;
    view.sent
        .iter()
        .take_while(|sent| view.seen.is_none_or(|seen| sent.at > seen))
        .filter(|sent| !sent.read)
        .count()
}

/// Whether `sent` came after the view was opened before this time.
pub fn is_new(state: &State, sent: &Sent) -> bool {
    !sent.read
        && state
            .notifications
            .marked_since
            .is_some_and(|since| sent.at > since)
}

/// A notification opened or put away on the desktop.
pub fn read(state: &mut State, id: &str) -> Vec<Cmd> {
    let Some(entry) = state
        .notifications
        .sent
        .iter_mut()
        .find(|sent| sent.id == id)
    else {
        tracing::debug!(id, "a notification read that is no longer listed");
        return vec![];
    };
    if entry.read {
        return vec![];
    }
    entry.read = true;
    state.dirty = true;
    vec![Cmd::KeepSent(vec![entry.clone()])]
}

/// What you are looking at, as far as notifications are about it.
enum InView {
    Mr(MrId),
    Ticket(IssueKey),
    Session(String),
    Calendar,
}

impl InView {
    fn of(state: &State) -> Option<Self> {
        match state.view {
            View::Dashboard if !state.dashboard_panel_open() => {
                Some(match super::dashboard::selected(state)?.subject {
                    super::dashboard::Subject::Mr(id) => Self::Mr(id),
                    super::dashboard::Subject::Ticket(key) => Self::Ticket(key),
                })
            }
            View::Dashboard | View::MergeRequests => {
                state.gitlab.selected().map(|mr| Self::Mr(mr.id.clone()))
            }
            View::Board => state.selected_key().cloned().map(Self::Ticket),
            View::Claude => state
                .claude_view
                .pane
                .session_id()
                .map(|id| Self::Session(id.to_owned())),
            // A colleague's calendar does not show my meetings.
            View::Outlook => state
                .outlook
                .on()
                .is_some_and(|on| on.colleague.is_none())
                .then_some(Self::Calendar),
            View::Slack | View::Sentry | View::Mail | View::Notifications | View::Settings => None,
        }
    }

    fn shows(&self, opens: &Opens) -> bool {
        match (self, opens) {
            (Self::Mr(shown), Opens::Mr(id)) => shown == id,
            (Self::Ticket(shown), Opens::Ticket(key)) => shown == key,
            (Self::Session(shown), Opens::Claude { session, .. }) => shown == session,
            (Self::Calendar, Opens::Meeting(_)) => true,
            _ => false,
        }
    }
}

/// Marks what is about the item in view as read.
pub fn read_in_view(state: &mut State) -> Vec<Cmd> {
    if state.notifications.sent.iter().all(|sent| sent.read) {
        return vec![];
    }
    match InView::of(state) {
        Some(shown) => read_where(state, |sent| shown.shows(&sent.opens)),
        None => vec![],
    }
}

pub fn read_all(state: &mut State) -> Vec<Cmd> {
    state.notice = Some(Notice::info("All notifications are marked as read"));
    read_where(state, |_| true)
}

fn read_where(state: &mut State, matches: impl Fn(&Sent) -> bool) -> Vec<Cmd> {
    // Oldest first: the store lists the last one written first when several
    // came in the same second.
    let changed: Vec<Sent> = state
        .notifications
        .sent
        .iter_mut()
        .rev()
        .filter(|sent| !sent.read && matches(sent))
        .map(|sent| {
            sent.read = true;
            sent.clone()
        })
        .collect();
    if changed.is_empty() {
        return vec![];
    }
    state.dirty = true;
    vec![Cmd::KeepSent(changed)]
}

/// Says in the status bar what the desktop does not show while Kanso is the
/// active window, leaving out what is in view already.
pub fn tell(state: &mut State, sent: &[Sent]) {
    if state.view == View::Notifications || state.notice.as_ref().is_some_and(|n| n.error) {
        return;
    }
    let shown = InView::of(state);
    let mut news = sent
        .iter()
        .filter(|sent| !shown.as_ref().is_some_and(|shown| shown.shows(&sent.opens)));
    let Some(first) = news.next() else {
        return;
    };
    let text = match news.count() {
        0 => first.title.clone(),
        more => format!("{} (and {more} more)", first.title),
    };
    state.notice = Some(Notice::info(text));
}

/// New notifications, put on top.
pub fn sent(state: &mut State, sent: Vec<Sent>) {
    let view = &mut state.notifications;
    for entry in sent.into_iter().rev() {
        view.sent.retain(|kept| kept.id != entry.id);
        view.sent.insert(0, entry);
    }
    view.sent
        .truncate(usize::try_from(crate::store::SENT_KEPT).unwrap_or(usize::MAX));
    if state.view == View::Notifications {
        // In sight as they come: seen, but marked as new.
        let latest = view.sent.first().map(|s| s.at);
        view.seen = latest.or(view.seen);
    }
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    if action == Action::Quit {
        state.quit = true;
        return vec![];
    }
    let rows = rows(state);
    if rows.is_empty() {
        return vec![];
    }
    let selected = cursor(state, &rows);
    if action == Action::Open {
        let Some(row) = selected else {
            return read_all(state);
        };
        let (id, opens) = (rows[row].id.clone(), rows[row].opens.clone());
        let mut cmds = read(state, &id);
        cmds.extend(open(state, &opens));
        return cmds;
    }
    // Rows as drawn: the one that marks all as read, when shown, then the list.
    let above = usize::from(offers_mark_all(state));
    let at = selected.map_or(0, |row| row + above);
    let last = rows.len() - 1 + above;
    let to = match action {
        Action::Up => at.saturating_sub(1),
        Action::Down => (at + 1).min(last),
        Action::HalfPageUp => at.saturating_sub(PAGE),
        Action::HalfPageDown => (at + PAGE).min(last),
        Action::Top => 0,
        Action::Bottom => last,
        _ => return vec![],
    };
    let cursor = match to.checked_sub(above) {
        Some(row) => NotificationsCursor::Sent {
            id: Some(rows[row].id.clone()),
            row,
        },
        None => NotificationsCursor::MarkAll,
    };
    state.notifications.cursor = cursor;
    vec![]
}

/// Goes where a notification is about, as clicking it does.
pub fn open(state: &mut State, opens: &Opens) -> Vec<Cmd> {
    match opens {
        Opens::Mr(id) => {
            if state.gitlab.get(id).is_none() {
                tracing::debug!(%id, "a notification's merge request is no longer listed");
                state.notice = Some(Notice::info(format!("{} is no longer listed", id.short())));
                return vec![];
            }
            super::update::open_mr(state, id)
        }
        Opens::Ticket(key) => super::update::open_ticket(state, key),
        Opens::Claude { session, ticket } => {
            if state.sessions.get(session).is_some() {
                super::claude_view::open(state, session)
            } else {
                tracing::debug!(%session, "a notification's Claude session is gone; its item instead");
                super::claude_view::show_item(state, ticket.clone())
            }
        }
        Opens::Meeting(id) => {
            if !state.shows(View::Outlook) {
                state.notice = Some(Notice::info("The calendar is turned off"));
                return vec![];
            }
            super::outlook_view::from_palette(state, id, super::palette::Do::Open)
        }
    }
}

/// `c` on a notification: Claude on its merge request or ticket.
pub fn task(state: &State) -> Result<crate::claude::task::Task, String> {
    let sent = selected(state).ok_or("No notification selected")?;
    match &sent.opens {
        Opens::Mr(id) => {
            let mr = state
                .gitlab
                .get(id)
                .ok_or_else(|| format!("{} is no longer listed", id.short()))?;
            Ok(super::claude_task::merge_request(state, mr, None))
        }
        Opens::Ticket(key) => super::claude_task::ticket(state, key),
        Opens::Claude { .. } => Err("⏎ opens the Claude session".to_owned()),
        Opens::Meeting(_) => Err("Claude works on tickets and merge requests".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::msg::Msg;
    use crate::app::state::{Focus, MrPane};
    use crate::app::update::update;
    use crate::domain::MrId;
    use crate::singleton::Window;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn press(code: KeyCode) -> Msg {
        Msg::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn arrived(new: &Sent) -> Msg {
        Msg::Sent {
            sent: vec![new.clone()],
            window: Window::Shown,
        }
    }

    fn about(opens: Opens) -> Sent {
        Sent {
            id: "new".into(),
            at: jiff::Timestamp::now(),
            kind: EventKind::TeamReview,
            title: "News".into(),
            body: String::new(),
            urgent: false,
            opens,
            read: false,
        }
    }

    fn demo() -> State {
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.view = View::Notifications;
        state
    }

    #[test]
    fn enter_goes_where_the_notification_is_about() {
        let mut state = demo();
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.view, View::Claude, "claude is done: its session");

        let mut state = demo();
        update(&mut state, press(KeyCode::Char('j')));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(
            state.view,
            View::MergeRequests,
            "approved: the merge request"
        );
        assert_eq!(state.focus(), Focus::Mr(MrPane::List));
        assert_eq!(
            state.gitlab.selected().map(|mr| mr.id.clone()),
            Some(MrId::new("shop/storefront", 482))
        );

        let mut state = demo();
        update(&mut state, press(KeyCode::Char('G')));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.view, View::Board, "assigned: the ticket");
        assert_eq!(state.selected_key(), Some(&"SHOP-142".into()));
    }

    #[test]
    fn a_click_on_the_desktop_goes_there_from_any_view() {
        let mut state = demo();
        state.view = View::Board;
        update(
            &mut state,
            Msg::OpenNotification(Opens::Meeting("e3".into())),
        );
        assert_eq!(state.view, View::Outlook);
        assert_eq!(state.outlook_view.selected.as_deref(), Some("e3"));
    }

    #[test]
    fn the_keys_for_merge_requests_and_claude_act_on_its_subject() {
        let mut state = demo();
        update(&mut state, press(KeyCode::Char('j')));
        assert_eq!(
            state.mr_in_view().map(|mr| mr.id.clone()),
            Some(MrId::new("shop/storefront", 482))
        );
        let task = super::super::claude_task::current(&state).expect("a task");
        assert!(task.label.contains("!482"), "{}", task.label);
        update(&mut state, press(KeyCode::Char('G')));
        assert_eq!(state.ticket_in_view(), Some("SHOP-142".into()));
    }

    #[test]
    fn new_ones_go_on_top_and_count_until_the_view_is_opened() {
        let mut state = demo();
        state.view = View::Board;
        let before = unseen(&state);
        let new = Sent {
            id: "pipeline_failed:shop/storefront!482:9".into(),
            at: jiff::Timestamp::now(),
            kind: EventKind::PipelineFailed,
            title: "Pipeline failed: storefront!482".into(),
            body: String::new(),
            urgent: true,
            opens: Opens::Mr(MrId::new("shop/storefront", 482)),
            read: false,
        };
        update(&mut state, arrived(&new));
        assert_eq!(state.notifications.sent[0].id, new.id);
        assert_eq!(unseen(&state), before + 1);

        let cmds = shown(&mut state);
        assert_eq!(unseen(&state), 0);
        assert!(is_new(&state, &new), "still marked while looking");
        assert!(matches!(cmds.as_slice(), [Cmd::SaveNotificationsSeen(_)]));
    }

    #[test]
    fn one_put_away_on_the_desktop_is_read() {
        let mut state = demo();
        state.view = View::Board;
        let new = Sent {
            id: "review_requested:shop/storefront!490".into(),
            at: jiff::Timestamp::now(),
            kind: EventKind::ReviewRequested,
            title: "Review requested: storefront!490".into(),
            body: String::new(),
            urgent: false,
            opens: Opens::Mr(MrId::new("shop/storefront", 490)),
            read: false,
        };
        update(&mut state, arrived(&new));
        let before = unseen(&state);

        let cmds = update(&mut state, Msg::NotificationRead(new.id.clone()));
        assert_eq!(unseen(&state), before - 1);
        assert!(state.notifications.sent[0].read);
        assert!(matches!(cmds.as_slice(), [Cmd::KeepSent(kept)] if kept[0].read));

        state.notifications.marked_since = Some(jiff::Timestamp::UNIX_EPOCH);
        assert!(!is_new(&state, &state.notifications.sent[0]));
        assert!(
            update(&mut state, Msg::NotificationRead(new.id)).is_empty(),
            "once"
        );
    }

    #[test]
    fn news_about_what_is_in_view_is_read_as_it_comes() {
        let read = |state: &mut State, opens: Opens| {
            update(state, arrived(&about(opens)));
            state.notifications.sent[0].read
        };
        let mr = |iid| Opens::Mr(MrId::new("shop/storefront", iid));

        let mut state = demo();
        super::super::update::open_mr(&mut state, &MrId::new("shop/storefront", 482));
        assert!(read(&mut state, mr(482)));
        assert!(!read(&mut state, mr(476)), "another merge request");

        let mut state = demo();
        state.view = View::Outlook;
        assert!(read(&mut state, Opens::Meeting("e3".into())));
        assert!(!read(&mut state, mr(482)));

        let claude = Opens::Claude {
            session: "8a7b4c3d-demo-job".into(),
            ticket: "SHOP-142".into(),
        };
        let mut state = demo();
        state.view = View::Claude;
        assert!(!read(&mut state, claude.clone()), "only listed, not open");
        open(&mut state, &claude);
        assert!(read(&mut state, claude));

        let mut state = demo();
        super::super::update::open_ticket(&mut state, &"SHOP-142".into());
        assert!(read(&mut state, Opens::Ticket("SHOP-142".into())));
    }

    #[test]
    fn news_while_kanso_is_hidden_stays_unread_until_the_next_key() {
        let mut state = demo();
        state.view = View::Outlook;
        update(
            &mut state,
            Msg::Sent {
                sent: vec![about(Opens::Meeting("e3".into()))],
                window: Window::Hidden,
            },
        );
        assert!(!state.notifications.sent[0].read);
        let cmds = update(&mut state, press(KeyCode::Char('j')));
        assert!(state.notifications.sent[0].read);
        assert!(cmds.iter().any(|cmd| matches!(cmd, Cmd::KeepSent(_))));
    }

    #[test]
    fn the_active_window_says_only_what_is_not_in_view() {
        let arrive = |state: &mut State, sent: Vec<Sent>, window| {
            state.notice = None;
            update(state, Msg::Sent { sent, window });
            state.notice.as_ref().map(|notice| notice.text.clone())
        };
        let meeting = || about(Opens::Meeting("e3".into()));
        let mr = |iid| about(Opens::Mr(MrId::new("shop/storefront", iid)));

        let mut state = demo();
        state.view = View::Outlook;
        assert_eq!(arrive(&mut state, vec![meeting()], Window::Active), None);
        assert_eq!(
            arrive(&mut state, vec![meeting(), mr(482)], Window::Active).as_deref(),
            Some("News")
        );
        assert_eq!(
            arrive(&mut state, vec![mr(482), mr(476)], Window::Active).as_deref(),
            Some("News (and 1 more)")
        );
        assert_eq!(
            arrive(&mut state, vec![mr(482)], Window::Shown),
            None,
            "the desktop shows it"
        );

        state.notice = Some(Notice::error("Jira refused it"));
        update(
            &mut state,
            Msg::Sent {
                sent: vec![mr(482)],
                window: Window::Active,
            },
        );
        assert_eq!(state.notice.unwrap().text, "Jira refused it");
    }

    #[test]
    fn selecting_a_merge_request_on_the_dashboard_reads_its_news() {
        let mut state = demo();
        state.view = View::Dashboard;
        let mut selected = None;
        for _ in 0..30 {
            update(&mut state, press(KeyCode::Char('j')));
            if let Some(super::super::dashboard::Subject::Mr(id)) =
                super::super::dashboard::selected(&state).map(|entry| entry.subject)
            {
                selected = Some(id);
                break;
            }
        }
        let id = selected.expect("a merge request on the dashboard");
        state.notifications.sent = vec![about(Opens::Mr(id))];
        update(&mut state, press(KeyCode::Char('k')));
        assert!(!state.notifications.sent[0].read, "moved off it");
        update(&mut state, press(KeyCode::Char('j')));
        assert!(state.notifications.sent[0].read);
    }

    #[test]
    fn the_row_on_top_marks_all_as_read() {
        let mut state = demo();
        update(&mut state, press(KeyCode::Char('k')));
        assert!(on_mark_all(&state));
        assert!(selected(&state).is_none());

        let cmds = update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.view, View::Notifications);
        assert!(state.notifications.sent.iter().all(|sent| sent.read));
        let count = state.notifications.sent.len();
        assert!(matches!(cmds.as_slice(), [Cmd::KeepSent(kept)] if kept.len() == count));

        update(&mut state, press(KeyCode::Char('j')));
        assert_eq!(cursor(&state, &rows(&state)), Some(0));

        state.notifications.cursor = NotificationsCursor::MarkAll;
        state.notifications.filter = super::super::state::ListFilter::Applied("standup".into());
        assert!(!on_mark_all(&state), "not while filtering");
        assert_eq!(cursor(&state, &rows(&state)), Some(0));
    }
}
