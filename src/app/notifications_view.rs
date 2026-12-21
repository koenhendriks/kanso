//! The Notifications view: every notification Kanso showed, newest first.
//! `⏎` on one goes where clicking the desktop notification goes (`open`):
//! a merge request in the Merge requests view, a ticket in its detail, a
//! finished Claude session in the Claude view, a meeting in the Calendar.

use super::cmd::Cmd;
use super::keymap::Action;
use super::state::{Notice, State, View};
use crate::domain::notify::{EventKind, Opens, Sent};
use crate::domain::{IssueKey, MergeRequest};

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

/// The selected row: the remembered notification, or the remembered row
/// when that one is filtered out.
pub fn cursor(state: &State, rows: &[&Sent]) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let view = &state.notifications;
    view.selected
        .as_ref()
        .and_then(|id| rows.iter().position(|sent| sent.id == *id))
        .or(Some(view.row.min(rows.len() - 1)))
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

/// Newly shown notifications, put on top.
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
    let rows = rows(state);
    let Some(row) = cursor(state, &rows) else {
        return match action {
            Action::Quit => {
                state.quit = true;
                vec![]
            }
            _ => vec![],
        };
    };
    let last = rows.len() - 1;
    let ids: Vec<String> = rows.iter().map(|sent| sent.id.clone()).collect();
    let opens = rows[row].opens.clone();
    let go = |state: &mut State, row: usize| {
        state.notifications.row = row;
        state.notifications.selected = Some(ids[row].clone());
    };
    match action {
        Action::Quit => state.quit = true,
        Action::Up => go(state, row.saturating_sub(1)),
        Action::Down => go(state, (row + 1).min(last)),
        Action::HalfPageUp => go(state, row.saturating_sub(PAGE)),
        Action::HalfPageDown => go(state, (row + PAGE).min(last)),
        Action::Top => go(state, 0),
        Action::Bottom => go(state, last),
        Action::Open => return open(state, &opens),
        _ => {}
    }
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
    let sent = selected(state).ok_or("No notifications yet")?;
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
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn press(code: KeyCode) -> Msg {
        Msg::Key(KeyEvent::new(code, KeyModifiers::NONE))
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
        update(&mut state, Msg::Sent(vec![new.clone()]));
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
        update(&mut state, Msg::Sent(vec![new.clone()]));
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
}
