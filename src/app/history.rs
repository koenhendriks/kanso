//! Back and forward through where you have been, as in a browser: each key
//! or click that takes you somewhere else (another view, a ticket, a merge
//! request, a session, a conversation) adds a `Place`; going back and then
//! forward again returns to it, until going somewhere new drops what was
//! ahead.
//!
//! Places follow from the state after each key (`Place::of`), so no handler
//! records anything itself. A place is what is open, not where the cursor
//! is, so moving through a list adds nothing.

use super::cmd::Cmd;
use super::state::{ClaudePane, MailPane, MrPane, OutlookPane, SentryPane, SlackPane, State, View};
use super::update;
use crate::domain::{IssueKey, MrId};

/// How many places are kept; the oldest go first.
const KEPT: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// A view's list, with nothing opened from it.
    View(View),
    /// The ticket detail on the board.
    Ticket(IssueKey),
    /// The Merge requests view with this one's panel in focus.
    Mr(MrId),
    /// A Claude session shown in the Claude view.
    Session(String),
    /// A Slack conversation or thread, by conversation.
    Slack(String),
    /// A meeting's detail in the Calendar.
    Meeting(String),
    /// A Sentry issue's details, by short id.
    Sentry(String),
    /// A mail conversation's thread, in focus.
    Mail(String),
}

impl Place {
    pub fn of(state: &State) -> Self {
        let view = state.view;
        let opened = match view {
            View::Board => state
                .detail
                .as_ref()
                .and_then(|_| state.selected_key().cloned())
                .map(Self::Ticket),
            View::MergeRequests if state.gitlab.pane != MrPane::List => {
                state.gitlab.selected().map(|mr| Self::Mr(mr.id.clone()))
            }
            View::Claude => state
                .claude_view
                .pane
                .session_id()
                .map(|id| Self::Session(id.to_owned())),
            View::Slack => match &state.slack_view.pane {
                SlackPane::Conversation { id, .. } | SlackPane::Thread { id, .. } => {
                    Some(Self::Slack(id.clone()))
                }
                SlackPane::Image { back, .. } => match back.as_ref() {
                    SlackPane::Conversation { id, .. } | SlackPane::Thread { id, .. } => {
                        Some(Self::Slack(id.clone()))
                    }
                    _ => None,
                },
                SlackPane::List => None,
            },
            // A colleague's calendar is only passing by: no place to return to.
            View::Outlook if state.outlook.on().is_some_and(|on| on.colleague.is_some()) => None,
            View::Outlook if matches!(state.outlook_view.pane, OutlookPane::Event { .. }) => {
                state.outlook_view.selected.clone().map(Self::Meeting)
            }
            View::Sentry if matches!(state.sentry_view.pane, SentryPane::Detail { .. }) => {
                state.sentry_view.selected.clone().map(Self::Sentry)
            }
            View::Mail if matches!(state.mail_view.pane, MailPane::Thread { .. }) => {
                state.mail_view.selected.clone().map(Self::Mail)
            }
            _ => None,
        };
        opened.unwrap_or(Self::View(view))
    }
}

#[derive(Debug, Default)]
pub struct History {
    places: Vec<Place>,
    /// Into `places`: where you are.
    at: usize,
}

impl History {
    /// Notes where a key took you: a new place drops what was ahead of the
    /// current one.
    pub fn visit(&mut self, place: Place) {
        if self.places.get(self.at) == Some(&place) {
            return;
        }
        if !self.places.is_empty() {
            self.places.truncate(self.at + 1);
        }
        self.places.push(place);
        if self.places.len() > KEPT {
            self.places.remove(0);
        }
        self.at = self.places.len() - 1;
    }

    pub fn started(&self) -> bool {
        !self.places.is_empty()
    }

    pub fn can_go(&self, by: isize) -> bool {
        self.at
            .checked_add_signed(by)
            .is_some_and(|at| at < self.places.len())
    }

    /// Where going back or forward lands, replacing the current place
    /// with what it turned out to be.
    fn replace(&mut self, place: Place) {
        match self.places.get_mut(self.at) {
            Some(current) => *current = place,
            None => self.visit(place),
        }
    }
}

/// Back (`by` -1) or forward (1): the nearest place that can still be
/// shown, skipping those gone since (a view turned off, a ticket no longer
/// listed).
pub fn go(state: &mut State, by: isize) -> Vec<Cmd> {
    while state.history.can_go(by) {
        let at = state.history.at.saturating_add_signed(by);
        state.history.at = at;
        let place = state.history.places[at].clone();
        if let Some(cmds) = show(state, &place) {
            let now = Place::of(state);
            state.history.replace(now);
            return cmds;
        }
        tracing::debug!(?place, "skipped a place that is gone");
        state.history.places.remove(at);
        if by < 0 {
            state.history.at = at;
        } else {
            state.history.at = at.saturating_sub(1);
        }
    }
    vec![]
}

/// Opens `place`, or `None` when it cannot be shown any more.
fn show(state: &mut State, place: &Place) -> Option<Vec<Cmd>> {
    let view = match place {
        Place::View(view) => *view,
        Place::Ticket(_) => View::Board,
        Place::Mr(_) => View::MergeRequests,
        Place::Session(_) => View::Claude,
        Place::Slack(_) => View::Slack,
        Place::Meeting(_) => View::Outlook,
        Place::Sentry(_) => View::Sentry,
        Place::Mail(_) => View::Mail,
    };
    if !state.shows(view) {
        return None;
    }
    Some(match place {
        Place::View(view) => {
            let mut cmds = close(state, *view);
            state.view = *view;
            cmds.extend(update::shown(state));
            cmds
        }
        Place::Ticket(key) => update::open_ticket(state, key),
        Place::Mr(id) => {
            state.gitlab.get(id)?;
            let ticket = state
                .ticket_of(id)
                .cloned()
                .unwrap_or_else(|| IssueKey(id.0.clone()));
            let cmds = update::show_mr(state, &ticket, id.clone());
            state.gitlab.pane = MrPane::Panel {
                cursor: 0,
                scroll: 0,
            };
            cmds
        }
        Place::Session(id) => {
            state.sessions.get(id)?;
            state.view = View::Claude;
            super::claude_view::open(state, id)
        }
        Place::Slack(id) => super::slack_view::open_conversation(state, id.clone()),
        Place::Meeting(id) => {
            super::colleague::leave(state);
            state.view = View::Outlook;
            state.outlook_view.selected = Some(id.clone());
            state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
            update::shown(state)
        }
        Place::Sentry(id) => {
            state.view = View::Sentry;
            state.sentry_view.selected = Some(id.clone());
            state.sentry_view.pane = SentryPane::Detail { scroll: 0 };
            update::shown(state)
        }
        // Not through the view's Enter, which would mark it read again.
        Place::Mail(id) => {
            state.view = View::Mail;
            state.mail_view.selected = Some(id.clone());
            state.mail_view.pane = MailPane::Thread { scroll: 0 };
            update::shown(state)
        }
    })
}

/// Closes what is open in `view`, for its list.
fn close(state: &mut State, view: View) -> Vec<Cmd> {
    match view {
        View::Board => state.close_detail(),
        View::MergeRequests => state.gitlab.pane = MrPane::List,
        View::Claude if state.claude_view.pane != ClaudePane::List => {
            state.claude_view.pane = ClaudePane::List;
            return vec![Cmd::Detach];
        }
        View::Slack => state.slack_view.pane = SlackPane::List,
        View::Outlook => {
            super::colleague::leave(state);
            state.outlook_view.pane = OutlookPane::List;
        }
        View::Sentry => state.sentry_view.pane = SentryPane::List,
        View::Mail => state.mail_view.pane = MailPane::List,
        View::Claude | View::Dashboard | View::Settings | View::Notifications => {}
    }
    vec![]
}
