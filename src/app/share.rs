//! `f` / `F`: the ticket or merge request in view, sent to someone or a
//! channel on Slack, as the user (see `docs/SLACK.md`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::msg::SlackEvent;
use super::state::{
    ClaudeFocus, Focus, Loadable, Modal, Notice, SendModal, SendStage, Slack, State, TicketPane,
    TicketRow,
};
use super::textarea::TextArea;
use crate::domain::filter::TextFilter;
use crate::domain::slack::{self, Item, ItemPerson, Recipient, Share, Target};
use crate::domain::{IssueKey, MergeRequest, MrId};

/// Recipients remembered, and sends kept for the "Shared on Slack" lines.
const RECENTS: usize = 8;
const SHARES: usize = 200;
/// Recents shown before anything is typed.
const RECENTS_SHOWN: usize = 5;
/// A long match list is cut here; typing more narrows it.
const MATCHES: usize = 200;

pub fn open(state: &mut State, edit: bool) -> Vec<Cmd> {
    match in_view(state) {
        Some((item, people)) => open_for(state, item, people, edit),
        None => {
            state.notice = Some(Notice::info("No ticket or merge request here"));
            vec![]
        }
    }
}

pub fn open_for(state: &mut State, item: Item, people: Vec<ItemPerson>, edit: bool) -> Vec<Cmd> {
    match &state.slack {
        Slack::Off => {
            state.notice = Some(Notice::info("Slack is not set up: kanso slack login"));
            return vec![];
        }
        Slack::Broken(error) => {
            state.notice = Some(Notice::error(error.clone()));
            return vec![];
        }
        Slack::On(_) => {}
    }
    state.modal = Some(Modal::Send(Box::new(SendModal {
        item,
        people,
        edit,
        stage: SendStage::pick(),
    })));
    // A directory that failed to load is asked for again on opening.
    match state.slack.on().map(|on| &on.directory) {
        Some(Loadable::Failed(_)) => {
            if let Slack::On(on) = &mut state.slack {
                on.directory = Loadable::Loading;
            }
            vec![Cmd::SlackDirectory]
        }
        _ => vec![],
    }
}

/// What `f` sends: the merge request where one is what is looked at (the
/// Merge requests view, one on the dashboard, a thread or job in a
/// ticket's detail, a merge request's Claude session), else the ticket.
pub fn in_view(state: &State) -> Option<(Item, Vec<ItemPerson>)> {
    if let Focus::Sentry(_) = state.focus() {
        let issue = super::sentry_view::selected(state)?;
        return Some(of_sentry(state, issue));
    }
    if mr_is_subject(state, state.focus())
        && let Some(mr) = state.mr_in_view()
    {
        return Some(of_mr(mr));
    }
    if let Some(found) = state
        .ticket_in_view()
        .and_then(|key| of_ticket(state, &key))
    {
        return Some(found);
    }
    state.mr_in_view().map(of_mr)
}

fn mr_is_subject(state: &State, focus: Focus) -> bool {
    match focus {
        Focus::Filter(view) => mr_is_subject(state, view.list_focus()),
        Focus::Mr(_) => true,
        Focus::Dashboard => super::dashboard::selected(state)
            .is_some_and(|entry| matches!(entry.subject, super::dashboard::Subject::Mr(_))),
        Focus::Ticket(TicketPane::Item(_)) => true,
        Focus::Ticket(TicketPane::Picking { cursor }) => state.selected_key().is_some_and(|key| {
            matches!(state.ticket_rows(key).get(cursor), Some(TicketRow::Item(_)))
        }),
        Focus::Claude(ClaudeFocus::List | ClaudeFocus::Sidebar) => {
            use super::claude_view::{Row, cursor, rows};
            let rows = rows(state, jiff::Timestamp::now());
            cursor(state, &rows)
                .and_then(|at| rows.get(at))
                .is_some_and(|row| matches!(row, Row::Session { session, .. } if session.key.0.contains('!')))
        }
        _ => false,
    }
}

pub fn of_ticket(state: &State, key: &IssueKey) -> Option<(Item, Vec<ItemPerson>)> {
    let issue = state.issue(key)?;
    let mrs = state.linked_mrs(key);
    Some((Item::ticket(issue), slack::issue_people(issue, &mrs)))
}

/// An issue, with the people of the ticket or merge request that
/// mentions it.
pub fn of_sentry(
    state: &State,
    issue: &crate::domain::sentry::SentryIssue,
) -> (Item, Vec<ItemPerson>) {
    let people = match state.sentry_tickets(issue).first() {
        Some(ticket) => of_ticket(state, &ticket.key).map(|(_, people)| people),
        None => state.sentry_mrs(issue).first().map(|mr| of_mr(mr).1),
    };
    (Item::sentry(issue), people.unwrap_or_default())
}

pub fn of_mr(mr: &MergeRequest) -> (Item, Vec<ItemPerson>) {
    (Item::merge_request(mr), slack::mr_people(mr))
}

pub fn of_mr_id(state: &State, id: &MrId) -> Option<(Item, Vec<ItemPerson>)> {
    state.gitlab.get(id).map(of_mr)
}

/// A row of the recipient list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickRow {
    Heading(&'static str),
    Choice(Recipient),
}

/// Before typing: recent recipients, the people on the item, then every
/// channel and person. Typing searches them all, names starting with what
/// was typed first.
pub fn rows(state: &State, send: &SendModal, query: &str) -> Vec<PickRow> {
    let Some(Loadable::Ready(directory)) = state.slack.on().map(|on| &on.directory) else {
        return vec![];
    };
    let all = directory.recipients();
    if let Some(mut filter) = TextFilter::words(query) {
        let query = query.trim().to_lowercase();
        let mut found: Vec<Recipient> = all
            .into_iter()
            .filter(|r| filter.matches_text(&format!("{} {}", r.label, r.detail)))
            .collect();
        found.sort_by_key(|r| {
            let label = r.label.trim_start_matches('#').to_lowercase();
            !label.starts_with(&query)
        });
        found.truncate(MATCHES);
        return found.into_iter().map(PickRow::Choice).collect();
    }
    let mut shown: Vec<Target> = Vec::new();
    let mut out = Vec::new();
    let mut section = |title: &'static str, list: Vec<Recipient>, out: &mut Vec<PickRow>| {
        let list: Vec<Recipient> = list
            .into_iter()
            .filter(|r| !shown.contains(&r.target))
            .collect();
        if list.is_empty() {
            return;
        }
        out.push(PickRow::Heading(title));
        for recipient in list {
            shown.push(recipient.target.clone());
            out.push(PickRow::Choice(recipient));
        }
    };
    let recents = state
        .slack
        .on()
        .map(|on| {
            on.recents
                .iter()
                .filter_map(|target| directory.recipient(target))
                .take(RECENTS_SHOWN)
                .collect()
        })
        .unwrap_or_default();
    section("Recent", recents, &mut out);
    let on_item = match send.item {
        Item::Ticket { .. } => "On this ticket",
        Item::MergeRequest { .. } => "On this merge request",
        Item::Sentry { .. } => "On its ticket or merge request",
    };
    section(on_item, directory.people_for(&send.people), &mut out);
    section("Channels and people", all, &mut out);
    out
}

pub fn choices(rows: &[PickRow]) -> Vec<&Recipient> {
    rows.iter()
        .filter_map(|row| match row {
            PickRow::Choice(recipient) => Some(recipient),
            PickRow::Heading(_) => None,
        })
        .collect()
}

pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Send(send)) = &state.modal else {
        return vec![];
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl && key.code == KeyCode::Char('c') {
        state.modal = None;
        return vec![];
    }
    match &send.stage {
        SendStage::Pick { query, cursor } => {
            let (query, cursor) = (query.0.value().to_owned(), *cursor);
            pick_key(state, key, &query, cursor)
        }
        SendStage::Edit { .. } => edit_key(state, key),
        SendStage::Sending { .. } => {
            // The message goes out anyway; its answer becomes a notice.
            if key.code == KeyCode::Esc {
                state.modal = None;
            }
            vec![]
        }
        SendStage::Failed { to, text, .. } => match key.code {
            KeyCode::Enter => {
                let (to, text) = (to.clone(), text.clone());
                send_to(state, to, text)
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                state.modal = None;
                vec![]
            }
            _ => vec![],
        },
    }
}

fn pick_key(state: &mut State, key: KeyEvent, query: &str, cursor: usize) -> Vec<Cmd> {
    let Some(Modal::Send(send)) = &state.modal else {
        return vec![];
    };
    let rows = rows(state, send, query);
    let count = choices(&rows).len();
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let moved = match key.code {
        KeyCode::Down | KeyCode::Tab => Some((cursor + 1).min(count.saturating_sub(1))),
        KeyCode::Char('n') if ctrl => Some((cursor + 1).min(count.saturating_sub(1))),
        KeyCode::Up | KeyCode::BackTab => Some(cursor.saturating_sub(1)),
        KeyCode::Char('p') if ctrl => Some(cursor.saturating_sub(1)),
        KeyCode::PageDown => Some((cursor + 10).min(count.saturating_sub(1))),
        KeyCode::PageUp => Some(cursor.saturating_sub(10)),
        _ => None,
    };
    if let Some(moved) = moved {
        set_stage_cursor(state, moved);
        return vec![];
    }
    match key.code {
        KeyCode::Esc => {
            state.modal = None;
            vec![]
        }
        KeyCode::Enter => {
            let Some(to) = choices(&rows).get(cursor).map(|r| (*r).clone()) else {
                return vec![];
            };
            let Some(Modal::Send(send)) = &mut state.modal else {
                return vec![];
            };
            let text = send.item.message();
            if send.edit {
                send.stage = SendStage::Edit {
                    to,
                    editor: TextArea::new(&text),
                };
                return vec![];
            }
            send_to(state, to, text)
        }
        _ => {
            let Some(Modal::Send(send)) = &mut state.modal else {
                return vec![];
            };
            if let SendStage::Pick { query, cursor } = &mut send.stage
                && let Some(request) = crate::ui::input::request(key)
            {
                query.0.handle(request);
                *cursor = 0;
            }
            vec![]
        }
    }
}

fn set_stage_cursor(state: &mut State, to: usize) {
    if let Some(Modal::Send(send)) = &mut state.modal
        && let SendStage::Pick { cursor, .. } = &mut send.stage
    {
        *cursor = to;
    }
}

fn edit_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Send(send)) = &mut state.modal else {
        return vec![];
    };
    let SendStage::Edit { to, editor } = &mut send.stage else {
        return vec![];
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc => send.stage = SendStage::pick(),
        KeyCode::Char('s') if ctrl => {
            let text = editor.text().trim().to_owned();
            if text.is_empty() {
                state.notice = Some(Notice::info("The message is empty"));
                return vec![];
            }
            let to = to.clone();
            return send_to(state, to, text);
        }
        _ => {
            editor.handle(key);
        }
    }
    vec![]
}

pub fn paste(state: &mut State, text: &str) {
    let Some(Modal::Send(send)) = &mut state.modal else {
        return;
    };
    match &mut send.stage {
        SendStage::Pick { query, cursor } => {
            crate::ui::input::paste(&mut query.0, text);
            *cursor = 0;
        }
        SendStage::Edit { editor, .. } => editor.insert_str(text),
        SendStage::Sending { .. } | SendStage::Failed { .. } => {}
    }
}

fn send_to(state: &mut State, to: Recipient, text: String) -> Vec<Cmd> {
    let Some(Modal::Send(send)) = &mut state.modal else {
        return vec![];
    };
    let item = send.item.name().to_owned();
    send.stage = SendStage::Sending {
        to: to.clone(),
        text: text.clone(),
    };
    vec![Cmd::SlackSend { item, to, text }]
}

pub fn event(state: &mut State, event: SlackEvent) -> Vec<Cmd> {
    match event {
        SlackEvent::Directory(result) => {
            let Slack::On(on) = &mut state.slack else {
                tracing::debug!("Slack directory arrived while Slack is off");
                return vec![];
            };
            match result {
                Ok(directory) => on.directory = Loadable::Ready(directory),
                // The cached one stays good enough to send with.
                Err(error) if matches!(on.directory, Loadable::Ready(_)) => {
                    tracing::debug!(%error, "keeping the cached Slack directory");
                }
                Err(error) => on.directory = Loadable::Failed(error),
            }
            // The list under the cursor changed.
            set_stage_cursor(state, 0);
            vec![]
        }
        SlackEvent::Sent { item, to, result } => sent(state, item, to, result),
        _ => vec![],
    }
}

fn sent(
    state: &mut State,
    item: String,
    to: Recipient,
    result: Result<String, String>,
) -> Vec<Cmd> {
    let waiting = matches!(
        &state.modal,
        Some(Modal::Send(send)) if matches!(&send.stage, SendStage::Sending { to: t, .. } if *t == to)
    );
    match result {
        Ok(permalink) => {
            if waiting {
                state.modal = None;
            }
            state.notice = Some(Notice::info(format!("Sent {item} to {}", to.label)));
            let Slack::On(on) = &mut state.slack else {
                return vec![];
            };
            on.recents.retain(|t| *t != to.target);
            on.recents.insert(0, to.target.clone());
            on.recents.truncate(RECENTS);
            on.shares.insert(
                0,
                Share {
                    item,
                    to: to.label,
                    permalink,
                    at: jiff::Timestamp::now(),
                },
            );
            on.shares.truncate(SHARES);
            vec![Cmd::SaveSlack {
                recents: on.recents.clone(),
                shares: on.shares.clone(),
            }]
        }
        Err(error) => {
            if waiting
                && let Some(Modal::Send(send)) = &mut state.modal
                && let SendStage::Sending { to, text } = &send.stage
            {
                send.stage = SendStage::Failed {
                    to: to.clone(),
                    text: text.clone(),
                    error,
                };
            } else {
                state.notice = Some(Notice::error(format!(
                    "Could not send {item} to {}: {error}",
                    to.label
                )));
            }
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use jiff::Timestamp;

    use super::*;
    use crate::app::msg::Msg;
    use crate::app::state::View;
    use crate::app::update::update;

    fn press(state: &mut State, code: KeyCode) -> Vec<Cmd> {
        update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    fn typed(state: &mut State, text: &str) {
        for c in text.chars() {
            press(state, KeyCode::Char(c));
        }
    }

    fn board() -> State {
        let mut state = crate::demo::state(Timestamp::now());
        state.view = View::Board;
        state
    }

    fn sent(state: &mut State, cmds: &[Cmd], result: Result<String, String>) -> Vec<Cmd> {
        let [Cmd::SlackSend { item, to, .. }] = cmds else {
            panic!("expected one send, got {cmds:?}");
        };
        update(
            state,
            Msg::Slack(SlackEvent::Sent {
                item: item.clone(),
                to: to.clone(),
                result,
            }),
        )
    }

    #[test]
    fn f_sends_the_ticket_in_view_to_whom_the_search_finds() {
        let mut state = board();
        let key = state.selected_key().cloned().unwrap();
        press(&mut state, KeyCode::Char('f'));
        assert!(matches!(&state.modal, Some(Modal::Send(send)) if send.item.name() == key.0));

        typed(&mut state, "release");
        let cmds = press(&mut state, KeyCode::Enter);
        let [Cmd::SlackSend { item, to, text }] = cmds.as_slice() else {
            panic!("{cmds:?}");
        };
        assert_eq!(*item, key.0);
        assert_eq!(to.label, "#releases");
        assert!(text.starts_with('<') && text.contains(&key.0), "{text}");

        let saved = sent(&mut state, &cmds, Ok("https://example.slack.com/p1".into()));
        assert!(state.modal.is_none());
        assert!(matches!(saved.as_slice(), [Cmd::SaveSlack { .. }]));
        assert_eq!(
            state.slack.shares_of(&key.0).next().unwrap().to,
            "#releases"
        );
        let Slack::On(on) = &state.slack else {
            panic!("Slack is on in the demo");
        };
        assert_eq!(on.recents[0], Target::Conversation("C03".into()));
    }

    #[test]
    fn shift_f_opens_the_message_for_editing_first() {
        let mut state = board();
        press(&mut state, KeyCode::Char('F'));
        typed(&mut state, "noor");
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        let Some(Modal::Send(send)) = &state.modal else {
            panic!("the modal stays open");
        };
        let SendStage::Edit { to, editor } = &send.stage else {
            panic!("{:?}", send.stage);
        };
        assert_eq!(to.label, "Noor Bakker");
        assert_eq!(editor.text(), send.item.message());

        press(&mut state, KeyCode::End);
        typed(&mut state, " please");
        let cmds = update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
        );
        let [Cmd::SlackSend { text, .. }] = cmds.as_slice() else {
            panic!("{cmds:?}");
        };
        assert!(text.ends_with(" please"), "{text}");
    }

    #[test]
    fn a_failed_send_says_why_and_enter_tries_again() {
        let mut state = board();
        press(&mut state, KeyCode::Char('f'));
        let cmds = press(&mut state, KeyCode::Enter);
        sent(&mut state, &cmds, Err("channel_not_found".into()));
        let Some(Modal::Send(send)) = &state.modal else {
            panic!("the modal stays open");
        };
        assert!(
            matches!(&send.stage, SendStage::Failed { error, .. } if error == "channel_not_found")
        );
        assert!(matches!(
            press(&mut state, KeyCode::Enter).as_slice(),
            [Cmd::SlackSend { .. }]
        ));
    }

    #[test]
    fn before_typing_recents_and_the_items_people_come_first() {
        let mut state = crate::demo::state(Timestamp::now());
        state.view = View::MergeRequests;
        let mr = state
            .gitlab
            .mrs
            .values()
            .find(|mr| !mr.reviewers.is_empty())
            .cloned()
            .unwrap();
        let (item, people) = of_mr(&mr);
        open_for(&mut state, item, people, false);
        let Some(Modal::Send(send)) = &state.modal else {
            panic!("opened");
        };
        let rows = rows(&state, send, "");
        let headings: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                PickRow::Heading(title) => Some(*title),
                PickRow::Choice(_) => None,
            })
            .collect();
        assert_eq!(
            headings,
            ["Recent", "On this merge request", "Channels and people"]
        );
        let first: Vec<_> = choices(&rows)
            .iter()
            .take(2)
            .map(|r| r.label.clone())
            .collect();
        assert_eq!(first[0], "#otter-dev");
        assert!(
            mr.reviewers.iter().any(|r| r.name == first[1]) || mr.author.name == first[1],
            "{first:?}"
        );
    }

    #[test]
    fn without_slack_f_says_how_to_set_it_up() {
        let mut state = board();
        state.slack = Slack::Off;
        press(&mut state, KeyCode::Char('f'));
        assert!(state.modal.is_none());
        assert_eq!(
            state.notice.as_ref().map(|n| n.text.as_str()),
            Some("Slack is not set up: kanso slack login")
        );
    }
}
