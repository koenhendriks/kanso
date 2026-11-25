use super::cmd::Cmd;
use super::keymap::{self, Action};
use super::launch;
use super::msg::{Msg, SyncEvent};
use super::state::{LaneKind, Modal, Mode, Notice, State, View};
use crate::claude::Intent;
use crate::domain::Scope;

const BOARD_PAGE: usize = 5;
const DETAIL_PAGE: u16 = 10;
/// Lines the detail view renders above the description (title, meta, spacing).
const DETAIL_HEADER_LINES: usize = 6;

pub fn update(state: &mut State, msg: Msg) -> Vec<Cmd> {
    match msg {
        Msg::Key(key) => {
            state.dirty = true;
            state.notice = None;
            if matches!(state.modal, Some(Modal::AddRepo { .. })) {
                return launch::add_repo_key(state, key);
            }
            if state.modal.is_some() {
                return keymap::modal_action(key)
                    .map(|action| launch::modal_key(state, action))
                    .unwrap_or_default();
            }
            match keymap::action(state.view, state.mode, key) {
                Some(action) => act(state, action),
                None => vec![],
            }
        }
        Msg::Paste(text) => {
            if let Some(Modal::AddRepo { input, error, .. }) = &mut state.modal {
                crate::ui::input::paste(&mut input.0, &text);
                *error = None;
                state.dirty = true;
            }
            vec![]
        }
        Msg::Resize => {
            state.dirty = true;
            vec![]
        }
        Msg::Tick => {
            if state.animating() {
                state.spinner = state.spinner.wrapping_add(1);
                state.dirty = true;
            }
            vec![]
        }
        Msg::Quit => {
            state.quit = true;
            vec![]
        }
        Msg::Sync(event) => {
            state.dirty = true;
            sync(state, event)
        }
        Msg::Launch(event) => {
            state.dirty = true;
            launch::event(state, event)
        }
        Msg::Error(error) => {
            state.notice = Some(Notice::error(error));
            state.dirty = true;
            vec![]
        }
        Msg::Theme(_) => {
            state.dirty = true;
            vec![]
        }
        Msg::TmuxLive(live) => {
            if live != state.tmux_live {
                state.tmux_live = live;
                state.dirty = true;
            }
            vec![]
        }
    }
}

fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    if let Action::SwitchView(number) = action {
        if let Some(view) = View::from_number(number) {
            state.view = view;
        }
        return vec![];
    }
    match (state.mode, action) {
        (_, Action::Quit) => state.quit = true,
        (_, Action::Refresh) => return vec![Cmd::Refresh],
        (_, Action::Claude) => return launch::start(state, Intent::Claude { resume: false }),
        (_, Action::Worktree) => return launch::start(state, Intent::WorktreeOnly),
        (_, Action::OpenInBrowser) => {
            return state
                .selected_issue()
                .map(|issue| vec![Cmd::OpenUrl(issue.url.clone())])
                .unwrap_or_default();
        }

        (Mode::Board, Action::Left) => state.board.col = state.board.col.saturating_sub(1),
        (Mode::Board, Action::Right) => {
            state.board.col =
                (state.board.col + 1).min(state.board.columns.len().saturating_sub(1));
        }
        (Mode::Board, Action::Up) => move_row(state, |row, _| row.saturating_sub(1)),
        (Mode::Board, Action::Down) => move_row(state, |row, last| (row + 1).min(last)),
        (Mode::Board, Action::HalfPageUp) => {
            move_row(state, |row, _| row.saturating_sub(BOARD_PAGE))
        }
        (Mode::Board, Action::HalfPageDown) => {
            move_row(state, |row, last| (row + BOARD_PAGE).min(last))
        }
        (Mode::Board, Action::Top) => move_row(state, |_, _| 0),
        (Mode::Board, Action::Bottom) => move_row(state, |_, last| last),
        (Mode::Board, Action::Open) => {
            if state.selected_issue().is_some() {
                state.mode = Mode::Detail;
                state.detail_scroll = 0;
            }
        }
        (Mode::Board, Action::Back) => state.preview = false,
        (Mode::Board, Action::TogglePreview) => state.preview = !state.preview,
        (Mode::Board, Action::ToggleScope) => {
            state.scope = state.scope.next();
            state.rebuild_board();
        }
        (Mode::Board, Action::ToggleUnassigned) => {
            if state.scope != Scope::MineAndUnassigned {
                state.notice = Some(Notice::info(
                    "The unassigned lane is part of the Mine + unassigned view (m)",
                ));
                return vec![];
            }
            state.lane_prefs.unassigned_collapsed = !state.lane_prefs.unassigned_collapsed;
            state.rebuild_board();
            return vec![Cmd::SaveLanePrefs(state.lane_prefs)];
        }
        (Mode::Board, Action::ToggleBacklog) => {
            if !state
                .board
                .lanes
                .iter()
                .any(|l| l.kind == LaneKind::Backlog)
            {
                state.notice = Some(Notice::info(
                    "No backlog lane: set team or backlog_sprint under [jira] in config.toml",
                ));
                return vec![];
            }
            state.lane_prefs.backlog_collapsed = !state.lane_prefs.backlog_collapsed;
            state.rebuild_board();
            return vec![Cmd::SaveLanePrefs(state.lane_prefs)];
        }
        (Mode::Board, Action::ToggleTeam) => match &state.team {
            Some(team) => {
                state.team_only = !state.team_only;
                let text = if state.team_only {
                    format!("Showing {team} sprints")
                } else {
                    "Showing all active sprints".to_owned()
                };
                state.notice = Some(Notice::info(text));
                state.rebuild_board();
            }
            None => {
                state.notice = Some(Notice::info(
                    "No team set: add team = \"...\" under [jira] in config.toml",
                ));
            }
        },

        (Mode::Detail, Action::Back) => state.mode = Mode::Board,
        (Mode::Detail, Action::Up) => state.detail_scroll = state.detail_scroll.saturating_sub(1),
        (Mode::Detail, Action::Down) => scroll_detail(state, 1),
        (Mode::Detail, Action::HalfPageUp) => {
            state.detail_scroll = state.detail_scroll.saturating_sub(DETAIL_PAGE);
        }
        (Mode::Detail, Action::HalfPageDown) => scroll_detail(state, DETAIL_PAGE),
        (Mode::Detail, Action::Top) => state.detail_scroll = 0,
        (Mode::Detail, Action::Bottom) => scroll_detail(state, u16::MAX),

        _ => {}
    }
    vec![]
}

fn move_row(state: &mut State, f: impl Fn(usize, usize) -> usize) {
    let col = state.board.col;
    if let Some(column) = state.board.columns.get_mut(col)
        && !column.keys.is_empty()
    {
        column.row = f(column.row, column.keys.len() - 1);
    }
}

fn scroll_detail(state: &mut State, by: u16) {
    let max = state
        .selected_issue()
        .map(|i| i.description_md.lines().count() + DETAIL_HEADER_LINES)
        .unwrap_or(0);
    let max = u16::try_from(max).unwrap_or(u16::MAX);
    state.detail_scroll = state.detail_scroll.saturating_add(by).min(max);
}

fn sync(state: &mut State, event: SyncEvent) -> Vec<Cmd> {
    match event {
        SyncEvent::Started => {
            state.sync.in_flight = true;
            vec![]
        }
        SyncEvent::Finished { snapshot, at } => {
            state.sync.in_flight = false;
            state.sync.error = None;
            state.sync.last_ok = Some(at);
            state.sync.from_cache = false;
            state.apply_snapshot((*snapshot).clone());
            if state.mode == Mode::Detail && state.selected_issue().is_none() {
                state.mode = Mode::Board;
            }
            vec![Cmd::SaveBoard { snapshot, at }]
        }
        SyncEvent::Failed { error, retry_in } => {
            state.sync.in_flight = false;
            state.sync.error = Some(format!("{error} (retry in {}s)", retry_in.as_secs()));
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use jiff::Timestamp;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::app::state::LaneKind;
    use crate::domain::board::tests::{issue, layout};
    use crate::domain::{Issue, IssueKey, Me, Person, Scope, Sprint};
    use crate::jira::JiraSnapshot;

    fn key(c: char) -> Msg {
        Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn snapshot(issues: Vec<Issue>) -> Msg {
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
            }),
            at: Timestamp::UNIX_EPOCH,
        })
    }

    fn assigned_to(mut issue: Issue, account: &str) -> Issue {
        issue.assignee = Some(Person {
            account_id: account.into(),
            display_name: account.into(),
        });
        issue
    }

    fn board_state() -> State {
        let mut state = State::new(Scope::All);
        update(
            &mut state,
            snapshot(vec![
                issue("A-1", "1", 0),
                issue("A-2", "1", 1),
                issue("A-3", "1", 2),
                issue("B-1", "2", 3),
            ]),
        );
        state
    }

    fn selected(state: &State) -> Option<&str> {
        state.board.selected_key().map(|k| k.0.as_str())
    }

    #[test]
    fn vim_keys_move_the_cursor_within_bounds() {
        let mut state = board_state();
        assert_eq!(selected(&state), Some("A-1"));

        for msg in [key('j'), key('j'), key('j')] {
            update(&mut state, msg);
        }
        assert_eq!(selected(&state), Some("A-3"));

        update(&mut state, key('l'));
        assert_eq!(selected(&state), Some("B-1"));
        update(&mut state, key('l'));
        update(&mut state, key('l'));
        assert_eq!(state.board.col, 2, "stops at the last column");
        assert_eq!(selected(&state), None, "Done column is empty");

        update(&mut state, key('h'));
        update(&mut state, key('h'));
        assert_eq!(selected(&state), Some("A-3"), "column remembers its row");
        update(&mut state, key('g'));
        assert_eq!(selected(&state), Some("A-1"));
        update(&mut state, key('G'));
        assert_eq!(selected(&state), Some("A-3"));
    }

    #[test]
    fn refresh_keeps_selection_on_the_same_ticket() {
        let mut state = board_state();
        update(&mut state, key('j'));
        assert_eq!(selected(&state), Some("A-2"));

        // A-2 moved to the second column and a new ticket was ranked first.
        update(
            &mut state,
            snapshot(vec![
                issue("A-0", "1", 0),
                issue("A-1", "1", 1),
                issue("A-2", "2", 2),
                issue("A-3", "1", 3),
                issue("B-1", "2", 4),
            ]),
        );
        assert_eq!(selected(&state), Some("A-2"));
        assert_eq!(state.board.col, 1);
    }

    #[test]
    fn refresh_that_removes_selected_ticket_clamps_row() {
        let mut state = board_state();
        update(&mut state, key('G'));
        update(
            &mut state,
            snapshot(vec![issue("A-1", "1", 0), issue("A-2", "1", 1)]),
        );
        assert_eq!(selected(&state), Some("A-2"));
    }

    #[test]
    fn scope_toggle_filters_on_assignee() {
        let mut state = State::new(Scope::Mine);
        update(
            &mut state,
            snapshot(vec![
                assigned_to(issue("A-1", "1", 0), "me"),
                assigned_to(issue("A-2", "1", 1), "someone-else"),
            ]),
        );
        assert_eq!(state.visible_issue_count(), 1);
        update(&mut state, key('m'));
        assert_eq!(state.scope, Scope::All);
        assert_eq!(state.visible_issue_count(), 2);
    }

    #[test]
    fn enter_opens_detail_and_escape_returns() {
        let mut state = board_state();
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert_eq!(state.mode, Mode::Detail);
        update(&mut state, key('q'));
        assert_eq!(state.mode, Mode::Board);
        assert!(!state.quit, "q in detail goes back instead of quitting");
        update(&mut state, key('q'));
        assert!(state.quit);
    }

    #[test]
    fn sync_results_update_status_and_persist() {
        let mut state = State::new(Scope::All);
        update(&mut state, Msg::Sync(SyncEvent::Started));
        assert!(state.sync.in_flight);

        let cmds = update(&mut state, snapshot(vec![issue("A-1", "1", 0)]));
        assert!(matches!(cmds.as_slice(), [Cmd::SaveBoard { .. }]));
        assert!(!state.sync.in_flight);

        update(
            &mut state,
            Msg::Sync(SyncEvent::Failed {
                error: "could not reach Jira".into(),
                retry_in: Duration::from_secs(30),
            }),
        );
        assert_eq!(
            state.sync.error.as_deref(),
            Some("could not reach Jira (retry in 30s)")
        );
        assert_eq!(
            state.board.selected_key(),
            Some(&IssueKey::from("A-1")),
            "board survives errors"
        );
    }

    #[test]
    fn r_requests_a_refresh() {
        let mut state = board_state();
        assert!(matches!(
            update(&mut state, key('r')).as_slice(),
            [Cmd::Refresh]
        ));
    }

    fn in_sprint(mut issue: Issue, id: u64, name: &str) -> Issue {
        issue.sprint = Some(Sprint {
            id,
            name: name.into(),
        });
        issue
    }

    fn sprint_board(team: Option<&str>) -> State {
        let mut state = State::new(Scope::All);
        state.team = team.map(str::to_owned);
        update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(JiraSnapshot {
                    me: Me {
                        account_id: "me".into(),
                        display_name: "Me".into(),
                    },
                    layout: layout(),
                    issues: vec![
                        in_sprint(issue("O-1", "1", 0), 1, "Otter Sprint 42"),
                        in_sprint(issue("O-2", "2", 1), 1, "Otter Sprint 42"),
                        in_sprint(issue("B-1", "1", 2), 2, "Birch Sprint 42"),
                    ],
                    sprints: vec![
                        Sprint {
                            id: 1,
                            name: "Otter Sprint 42".into(),
                        },
                        Sprint {
                            id: 2,
                            name: "Birch Sprint 42".into(),
                        },
                    ],
                    backlog: None,
                }),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        state
    }

    #[test]
    fn team_filter_shows_only_the_teams_sprint_and_toggles() {
        let mut state = sprint_board(Some("otter"));
        assert_eq!(state.visible_issue_count(), 2);
        assert_eq!(
            state.sprint_label(),
            Some(("Otter Sprint 42".into(), false))
        );

        update(&mut state, key('S'));
        assert_eq!(state.visible_issue_count(), 3);
        assert_eq!(state.sprint_label(), Some(("all sprints".into(), false)));
    }

    #[test]
    fn team_without_a_matching_sprint_shows_everything_with_a_warning() {
        let state = sprint_board(Some("forest"));
        assert_eq!(state.visible_issue_count(), 3);
        assert_eq!(
            state.sprint_label(),
            Some(("no active forest sprint, showing all sprints".into(), true))
        );
    }

    #[test]
    fn no_team_configured_shows_all_sprints() {
        let mut state = sprint_board(None);
        assert_eq!(state.visible_issue_count(), 3);
        update(&mut state, key('S'));
        assert_eq!(state.visible_issue_count(), 3);
        assert!(state.notice.is_some());
    }

    #[test]
    fn unassigned_lane_sits_below_my_tickets_and_j_crosses_into_it() {
        let mut state = State::new(Scope::MineAndUnassigned);
        let mut unassigned = issue("U-1", "1", 0);
        unassigned.assignee = None;
        update(
            &mut state,
            snapshot(vec![
                unassigned,
                assigned_to(issue("M-1", "1", 1), "me"),
                assigned_to(issue("X-1", "1", 2), "someone-else"),
            ]),
        );
        let column = &state.board.columns[0];
        assert_eq!(lane_kinds(&state), [LaneKind::Main, LaneKind::Unassigned]);
        assert_eq!(column.keys, [IssueKey::from("M-1"), "U-1".into()]);
        assert_eq!(column.lane_range(1), 1..2);

        assert_eq!(selected(&state), Some("M-1"));
        update(&mut state, key('j'));
        assert_eq!(selected(&state), Some("U-1"));

        update(&mut state, key('m'));
        assert_eq!(state.scope, Scope::Mine);
        assert_eq!(lane_kinds(&state), [LaneKind::Main]);
        assert_eq!(state.visible_issue_count(), 1);
    }

    fn lane_kinds(state: &State) -> Vec<LaneKind> {
        state.board.lanes.iter().map(|l| l.kind).collect()
    }

    /// Mine + unassigned board with an active "Otter Sprint 42" and the
    /// inactive "Otter Backlog" sprint.
    fn board_with_backlog() -> State {
        let mut state = State::new(Scope::MineAndUnassigned);
        state.team = Some("otter".into());
        state.backlog_name = Some("otter backlog".into());
        let backlog = Sprint {
            id: 9,
            name: "Otter Backlog".into(),
        };
        let mut unassigned = in_sprint(issue("U-1", "1", 1), 1, "Otter Sprint 42");
        unassigned.assignee = None;
        let mut idea = in_sprint(issue("B-1", "1", 2), 9, "Otter Backlog");
        idea.assignee = None;
        update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(JiraSnapshot {
                    me: Me {
                        account_id: "me".into(),
                        display_name: "Me".into(),
                    },
                    layout: layout(),
                    issues: vec![
                        in_sprint(issue("M-1", "1", 0), 1, "Otter Sprint 42"),
                        unassigned,
                        idea,
                        in_sprint(issue("B-2", "2", 3), 9, "Otter Backlog"),
                    ],
                    sprints: vec![Sprint {
                        id: 1,
                        name: "Otter Sprint 42".into(),
                    }],
                    backlog: Some(backlog),
                }),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        state
    }

    #[test]
    fn backlog_sprint_gets_its_own_lane_below_unassigned() {
        let mut state = board_with_backlog();
        assert_eq!(
            lane_kinds(&state),
            [LaneKind::Main, LaneKind::Unassigned, LaneKind::Backlog]
        );
        let backlog = &state.board.lanes[2];
        assert_eq!(backlog.title, "Otter Backlog");
        assert_eq!(backlog.total, 2, "backlog shows tickets of every assignee");
        assert_eq!(
            state.board.columns[0].keys,
            [IssueKey::from("M-1"), "U-1".into(), "B-1".into()]
        );

        for _ in 0..3 {
            update(&mut state, key('j'));
        }
        assert_eq!(selected(&state), Some("B-1"));
    }

    #[test]
    fn lanes_collapse_individually_and_remember_it() {
        let mut state = board_with_backlog();
        let cmds = update(&mut state, key('u'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveLanePrefs(p)] if p.unassigned_collapsed && !p.backlog_collapsed
        ));
        assert_eq!(
            state.board.columns[0].keys,
            [IssueKey::from("M-1"), "B-1".into()]
        );
        assert_eq!(state.board.lanes[1].total, 1, "collapsed lanes still count");

        update(&mut state, key('b'));
        assert_eq!(state.board.columns[0].keys, [IssueKey::from("M-1")]);
        assert!(state.board.lanes[2].collapsed);

        update(&mut state, key('u'));
        assert_eq!(
            state.board.columns[0].keys,
            [IssueKey::from("M-1"), "U-1".into()]
        );
    }

    #[test]
    fn missing_backlog_sprint_is_flagged_on_the_lane() {
        let mut state = board_with_backlog();
        state.backlog = None;
        state.rebuild_board();
        let backlog = &state.board.lanes[2];
        assert_eq!(backlog.title, "otter backlog");
        assert!(backlog.warning.is_some());
    }

    fn alt(c: char) -> Msg {
        Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT))
    }

    #[test]
    fn alt_number_switches_views_and_board_keys_stay_on_the_board() {
        let mut state = board_state();
        update(&mut state, alt('2'));
        assert_eq!(state.view, View::MergeRequests);

        update(&mut state, key('j'));
        assert_eq!(
            selected(&state),
            Some("A-1"),
            "board keys do nothing in other views"
        );
        assert!(update(&mut state, key('c')).is_empty());

        update(&mut state, alt('9'));
        assert_eq!(
            state.view,
            View::MergeRequests,
            "unknown view numbers are ignored"
        );
        update(&mut state, alt('1'));
        assert_eq!(state.view, View::Board);
        update(&mut state, key('j'));
        assert_eq!(selected(&state), Some("A-2"));
    }

    #[test]
    fn views_are_numbered_in_tab_order() {
        for (i, view) in View::ALL.iter().enumerate() {
            assert_eq!(view.number(), i + 1);
            assert_eq!(View::from_number(i + 1), Some(*view));
        }
        assert_eq!(View::from_number(0), None);
    }
}
