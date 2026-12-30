mod board;
mod chat;
pub mod claude;
mod colleague;
mod dashboard;
mod detail;
pub mod glyphs;
pub mod images;
pub mod input;
mod keys;
pub mod links;
mod mail;
mod mail_body;
mod merge_requests;
mod modal;
mod mr;
mod notifications;
mod outlook;
mod outlook_grid;
mod palette;
mod sections;
mod sentry;
mod settings;
mod share;
mod slack;
pub mod statusbar;
mod summary;
pub mod theme;
mod thread;
mod titlebar;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::text::Line;

use crate::app::state::{Loadable, State, View};

pub const SPINNER: [&str; 8] = ["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"];

/// What a list says when its `/` filter leaves nothing, rather than that
/// there is nothing at all.
fn no_match(filter: &crate::app::state::ListFilter) -> Option<String> {
    let query = filter.query().trim();
    (!query.is_empty()).then(|| format!("Nothing matches /{query}; esc clears the filter"))
}

/// From this width on, an opened ticket shows next to the board.
const SIDE_PANEL_MIN_WIDTH: u16 = 120;

/// What drawing found out that `update` needs to know.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Drawn {
    /// For each row of the focused merge request panel, how far its
    /// content reaches below the view (see `GitlabState::panel_rooms`).
    pub panel_rooms: Vec<u16>,
    /// Where the open Claude session was drawn, for placing mouse events
    /// inside its grid: `(x, y, width, height)`.
    pub claude_session: Option<(u16, u16, u16, u16)>,
    /// How far the open Slack conversation or thread is scrolled.
    pub slack_scroll: Option<u16>,
    /// How far the open Outlook meeting's description is scrolled.
    pub outlook_scroll: Option<u16>,
    /// How far the Sentry issue's details are scrolled.
    pub sentry_scroll: Option<u16>,
    /// How far the open mail conversation is scrolled.
    pub mail_scroll: Option<u16>,
}

pub fn view(frame: &mut Frame, state: &State) -> Drawn {
    merge_requests::take_panel_rooms();
    claude::take_session_rect();
    slack::take_scroll();
    outlook::take_scroll();
    sentry::take_scroll();
    mail::take_scroll();
    draw(frame, state);
    Drawn {
        panel_rooms: merge_requests::take_panel_rooms(),
        claude_session: claude::take_session_rect().map(|r| (r.x, r.y, r.width, r.height)),
        slack_scroll: slack::take_scroll(),
        outlook_scroll: outlook::take_scroll(),
        sentry_scroll: sentry::take_scroll(),
        mail_scroll: mail::take_scroll(),
    }
}

fn draw(frame: &mut Frame, state: &State) {
    let [title, main, status] = Layout::vertical([
        Constraint::Length(titlebar::HEIGHT),
        Constraint::Min(0),
        Constraint::Length(statusbar::HEIGHT),
    ])
    .areas(frame.area());

    titlebar::render(frame, title, state);
    let anchor = match state.view {
        View::Dashboard => {
            dashboard::render(frame, main, state);
            None
        }
        View::Board => board_view(frame, main, state),
        View::MergeRequests => {
            merge_requests::render(frame, main, state);
            None
        }
        View::Claude => {
            claude::render(frame, main, state);
            None
        }
        View::Slack => {
            slack::take_anchor();
            slack::render(frame, main, state);
            slack::take_anchor()
        }
        View::Settings => {
            settings::render(frame, main, state);
            None
        }
        View::Outlook => {
            outlook::take_anchor();
            outlook::render(frame, main, state);
            outlook::take_anchor()
        }
        View::Sentry => {
            sentry::render(frame, main, state);
            None
        }
        View::Mail => {
            mail::render(frame, main, state);
            None
        }
        View::Notifications => {
            notifications::render(frame, main, state);
            None
        }
    };
    statusbar::render(frame, status, state);
    modal::render(frame, state, anchor);
    glyphs::apply(frame.buffer_mut());
}

/// Under a ticket's status: where it was sent in Slack, and the Sentry
/// issues it is linked to.
fn ticket_facts(state: &State, issue: &crate::domain::Issue) -> Vec<ratatui::text::Line<'static>> {
    let mut lines = share::shared_lines(state, &issue.key.0, 7);
    lines.extend(sentry::linked_lines(
        &state.sentry_of_ticket(&issue.key),
        7,
        jiff::Timestamp::now(),
    ));
    lines
}

fn linked<'a>(state: &'a State, issue: &crate::domain::Issue) -> Vec<detail::LinkedMr<'a>> {
    state
        .linked_mrs(&issue.key)
        .into_iter()
        .map(|mr| (mr, state.gitlab.detail(&mr.id)))
        .collect()
}

/// Returns the focused card's area, where the action menu opens.
fn board_view(
    frame: &mut Frame,
    main: ratatui::layout::Rect,
    state: &State,
) -> Option<ratatui::layout::Rect> {
    // A side panel next to the board, like the Merge requests view; too
    // narrow for both and the ticket takes the whole width.
    let split = |main: ratatui::layout::Rect| {
        if main.width >= SIDE_PANEL_MIN_WIDTH {
            let [board_area, panel] =
                Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                    .areas(main);
            (Some(board_area), panel)
        } else {
            (None, main)
        }
    };
    match (&state.detail, state.selected_issue()) {
        (Some(_), None) if let Some(key) = state.opened() => {
            let (board_area, panel) = split(main);
            let anchor = board_area.and_then(|area| board::render(frame, area, state));
            let message = match state.outside.get(key) {
                Some(Loadable::Failed(error)) => Line::styled(
                    format!("Could not load {key}: {error}"),
                    ratatui::style::Style::new().fg(theme::error()),
                ),
                _ => Line::styled(
                    format!(
                        "{} Loading {key} from Jira",
                        SPINNER[state.spinner % SPINNER.len()]
                    ),
                    theme::muted(),
                ),
            };
            detail::render_message(frame, panel, Some(&key.0), message);
            anchor
        }
        (Some(open), Some(issue)) if open.pane == crate::app::state::TicketPane::Chat => {
            let (board_area, panel) = split(main);
            let anchor = board_area.and_then(|area| board::render(frame, area, state));
            chat::render(frame, panel, state.chats.get(&issue.key), state.spinner);
            anchor
        }
        (Some(open), Some(issue)) => {
            let (board_area, panel) = split(main);
            let anchor = board_area.and_then(|area| board::render(frame, area, state));
            let mrs = linked(state, issue);
            detail::render(
                frame,
                panel,
                detail::Ticket {
                    issue,
                    mrs: &mrs,
                    comments: state.comments.get(&issue.key).map(|(_, c)| c),
                    folds: state.ticket_folds,
                    images: &state.ticket_images,
                    shared: ticket_facts(state, issue),
                },
                (open.scroll, open.pane),
                true,
                (&state.gitlab, state.spinner),
            );
            anchor
        }
        _ if state.preview => {
            let [board_area, preview_area] =
                Layout::horizontal([Constraint::Percentage(62), Constraint::Percentage(38)])
                    .areas(main);
            let anchor = board::render(frame, board_area, state);
            match state.selected_issue() {
                Some(issue) => {
                    let linked = linked(state, issue);
                    detail::render(
                        frame,
                        preview_area,
                        detail::Ticket {
                            issue,
                            mrs: &linked,
                            comments: None,
                            folds: state.ticket_folds,
                            images: &state.ticket_images,
                            shared: ticket_facts(state, issue),
                        },
                        (0, crate::app::state::TicketPane::Ticket),
                        false,
                        (&state.gitlab, state.spinner),
                    )
                }
                None => detail::render_empty(frame, preview_area),
            }
            anchor
        }
        _ => board::render(frame, main, state),
    }
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;
    use jiff::Timestamp;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::app::msg::{Msg, SyncEvent};
    use crate::app::update::update;
    use crate::domain::board::tests::{issue, layout};
    use crate::domain::{Issue, Me, Scope};
    use crate::jira::JiraSnapshot;

    fn state() -> State {
        let mut issues: Vec<Issue> = vec![
            issue("KAN-1", "1", 0),
            issue("KAN-2", "1", 1),
            issue("KAN-3", "2", 2),
            issue("KAN-4", "3", 3),
        ];
        issues[0].summary = "Allow exporting invoices as CSV so finance can reconcile".into();
        issues[0].issue_type = "Bug".into();
        issues[0].priority = Some("High".into());
        issues[0].labels = vec!["billing".into()];
        issues[0].description_md = "## Goal\n\nExport **all** invoices.\n\n- one\n- two".into();
        issues[2].assignee = None;

        let mut state = State::new(Scope::All);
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
                    sprints: vec![],
                    backlog: None,
                    mr_links: Default::default(),
                }),
                at: Timestamp::from_second(1_700_000_000).unwrap(),
            }),
        );
        state
    }

    fn render(state: &State, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                view(frame, state);
            })
            .unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn board() {
        assert_snapshot!(render(&state(), 90, 16));
    }

    fn settings_state() -> State {
        use crate::app::state::{Loadable, SettingsView};
        use crate::config::settings::FIELDS;
        let index = |label: &str| FIELDS.iter().position(|f| f.label == label).unwrap();
        let mut file = vec![None; FIELDS.len()];
        file[index("Site")] = Some("https://example.atlassian.net".into());
        file[index("Email")] = Some("me@example.com".into());
        file[index("Token")] = Some("keyring:jira-token".into());
        file[index("Board")] = Some("42".into());
        let mut settings = SettingsView::new(file);
        settings.cursor = crate::app::state::SettingsRow::Field(index("Board"));
        settings.set(index("Board"), Some("50".into()));
        settings.test = Some(Loadable::Ready(vec![crate::doctor::Check {
            name: "jira",
            verdict: crate::doctor::Verdict::Ok,
            detail: "signed in as Me".into(),
        }]));
        let mut state = state();
        state.view = View::Settings;
        state.settings = Loadable::Ready(settings);
        state
    }

    #[test]
    fn settings_show_the_file_with_changes_marked_and_the_field_explained() {
        assert_snapshot!(render(&settings_state(), 110, 18));
    }

    #[test]
    fn a_notification_shows_its_own_sound_and_volume_and_the_sounds_to_pick() {
        use crate::app::state::{EventField, Loadable, SettingsPane, SettingsRow, SoundPicker};
        use crate::config::settings::{Kind, index_of};
        use crate::domain::notify::EventKind;

        let mut state = settings_state();
        let Loadable::Ready(settings) = &mut state.settings else {
            unreachable!()
        };
        settings.test = None;
        settings.user_sounds = vec!["gong".into()];
        settings.set(index_of(Kind::Volume), Some("70".into()));
        settings.set(
            index_of(Kind::EventSound(EventKind::Meeting)),
            Some("gong".into()),
        );
        settings.cursor = SettingsRow::Field(index_of(Kind::Event(EventKind::Meeting)));
        settings.pane = SettingsPane::Event {
            kind: EventKind::Meeting,
            field: EventField::Sound,
        };
        assert_snapshot!("settings_event_pane", render(&state, 110, 18));

        let Loadable::Ready(settings) = &mut state.settings else {
            unreachable!()
        };
        settings.pane = SettingsPane::Sound(Box::new(SoundPicker {
            field: index_of(Kind::EventSound(EventKind::Meeting)),
            options: ["", "off", "default", "pling", "reverb", "wooiewoo", "gong"]
                .map(String::from)
                .to_vec(),
            cursor: 6,
            path: Default::default(),
            error: None,
        }));
        assert_snapshot!("settings_sound_picker", render(&state, 110, 18));
    }

    #[test]
    fn settings_list_the_prompt_files_last() {
        use crate::app::state::{Loadable, SettingsRow};
        let mut state = settings_state();
        if let Loadable::Ready(settings) = &mut state.settings {
            settings.cursor = SettingsRow::Prompt(crate::claude::prompt::PromptKind::ALL[5]);
            settings.test = None;
        }
        assert_snapshot!(render(&state, 110, 16));
    }

    #[test]
    fn the_palette_lists_results_by_kind_and_the_actions_of_one() {
        use crate::app::palette::{Palette, Stage, results};
        use crate::app::state::{Modal, TextField};

        let mut state = state();
        let query = "export";
        state.modal = Some(Modal::Palette(Box::new(Palette {
            query: TextField(tui_input::Input::new(query.into())),
            ..Palette::default()
        })));
        assert_snapshot!("palette_results", render(&state, 100, 16));

        let entry = results(&state, query).remove(0);
        if let Some(Modal::Palette(palette)) = &mut state.modal {
            palette.stage = Stage::Actions {
                entry: Box::new(entry),
                cursor: 1,
            };
        }
        assert_snapshot!("palette_actions", render(&state, 100, 24));
    }

    #[test]
    fn slack_lists_conversations_and_shows_the_open_one() {
        use crate::app::state::{Reading, Slack, SlackOn, SlackPane};
        use crate::app::textarea::TextArea;
        use crate::domain::slack::{
            Activity, Author, Conversation, ConversationKind, Directory, Message, SlackUser,
        };

        let mut state = state();
        let person = |id: &str, name: &str| SlackUser {
            id: id.into(),
            name: name.to_lowercase(),
            real_name: name.into(),
            display_name: String::new(),
            email: None,
        };
        let mut on = SlackOn::new(Loadable::Ready(Directory {
            team_url: "https://acme.slack.com/".into(),
            team_id: "T1".into(),
            me: "U0".into(),
            users: vec![person("U0", "Me"), person("U1", "Mila Peters")],
            conversations: vec![
                Conversation {
                    id: "C1".into(),
                    kind: ConversationKind::Channel { private: false },
                    name: "otter-dev".into(),
                    members: Some(9),
                },
                Conversation {
                    id: "D1".into(),
                    kind: ConversationKind::Direct { user: "U1".into() },
                    name: String::new(),
                    members: None,
                },
            ],
            fetched: None,
        }));
        on.activity.insert(
            "D1".into(),
            Activity {
                last_read: Some("1700000000.000000".into()),
                latest: Some("1700000600.000000".into()),
                mentions: 2,
                unread: true,
            },
        );
        let message = |ts: &str, author: &str, text: &str| Message {
            ts: ts.into(),
            author: Author::User(author.into()),
            text: text.into(),
            thread_ts: None,
            replies: 0,
            latest_reply: None,
            files: vec![],
            edited: false,
        };
        let mut asked = message("1700000000.000100", "U1", "Is *KAN-1* ready, <@U0>?");
        asked.thread_ts = Some(asked.ts.clone());
        asked.replies = 2;
        asked.latest_reply = Some("1700003600.000000".into());
        on.history.insert(
            "C1".into(),
            Loadable::Ready(vec![
                asked,
                message("1700000300.000000", "U0", "Deploying `api` now"),
            ]),
        );
        on.groups = vec![crate::config::SlackGroup {
            name: "Favorites".into(),
            conversations: vec!["D1".into()],
        }];
        on.folded
            .insert(crate::app::state::SlackSection::Group("Favorites".into()));
        state.slack = Slack::On(Box::new(on));
        state.view = View::Slack;
        state.slack_view.selected = Some(crate::app::state::SlackKey::Conversation("C1".into()));
        state.slack_view.pane = SlackPane::Conversation {
            id: "C1".into(),
            reading: Reading {
                selected: Some(crate::app::state::Spot::message("1700000000.000100")),
                writing: Default::default(),
                keys: Default::default(),
                new_from: Some("1700000000.000100".into()),
                scroll: None,
            },
        };
        assert_snapshot!("slack_conversation", render(&state, 100, 14));

        state.slack_view.pane = SlackPane::Conversation {
            id: "C1".into(),
            reading: Reading {
                selected: None,
                writing: crate::app::state::Writing {
                    editor: TextArea::new("On it"),
                    edits: None,
                },
                keys: crate::app::state::KeysIn::Box,
                new_from: None,
                scroll: None,
            },
        };
        assert_snapshot!("slack_writing", render(&state, 100, 14));

        // An image is a stop of its own and opens over the view.
        let url = "https://files.slack.com/shot.png";
        let on = state.slack.on_mut().unwrap();
        on.images
            .insert(url.into(), Loadable::Failed("404 Not Found".into()));
        if let Some(Loadable::Ready(messages)) = on.history.get_mut("C1") {
            messages[1].files.push(crate::domain::slack::File {
                name: "shot.png".into(),
                url: Some(url.into()),
                image: true,
                permalink: None,
            });
        }
        let conversation = SlackPane::Conversation {
            id: "C1".into(),
            reading: Reading {
                selected: Some(crate::app::state::Spot {
                    ts: "1700000300.000000".into(),
                    image: Some(0),
                }),
                writing: Default::default(),
                keys: Default::default(),
                new_from: None,
                scroll: None,
            },
        };
        state.slack_view.pane = conversation.clone();
        assert_snapshot!("slack_image_selected", render(&state, 100, 14));
        state.slack_view.pane = SlackPane::Image {
            back: Box::new(conversation),
            index: 0,
        };
        assert_snapshot!("slack_image_full_size", render(&state, 100, 10));
    }

    /// A fixed week of four meetings, 3 to 9 June 2024, in Berlin time.
    fn outlook_state() -> State {
        use crate::app::state::{Loadable, Outlook, OutlookOn};
        use crate::domain::outlook::{CalendarEvent, OutlookWeek, ShowAs};
        use jiff::civil::{Date, date};
        use jiff::tz::TimeZone;

        // A fixed past week in a named zone, so the snapshot is the same on
        // any machine and never lands on the real "this week" or "today".
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        let monday = date(2024, 6, 3);
        let at = |d: Date, h: i8, m: i8| d.at(h, m, 0, 0).to_zoned_datetime(tz.clone()).unwrap();
        let shift = |offset: i64| crate::outlook::shift_days(monday, offset);
        let event = |id: &str, subject: &str, start, end, status, online: bool, all_day: bool| {
            CalendarEvent {
                id: id.into(),
                subject: subject.into(),
                start,
                end,
                all_day,
                location: (!online).then(|| "Koffiecorner".to_owned()),
                status,
                cancelled: false,
                online_join_url: online
                    .then(|| "https://teams.microsoft.com/l/meetup-join/x".to_owned()),
                body: String::new(),
                web_link: Some("https://outlook.office365.com/calendar/x".into()),
                meeting: Default::default(),
            }
        };
        let events = vec![
            event(
                "e1",
                "Sprint planning",
                at(monday, 10, 0),
                at(monday, 11, 0),
                ShowAs::Busy,
                true,
                false,
            ),
            event(
                "e2",
                "Daily standup",
                at(shift(1), 9, 15),
                at(shift(1), 9, 45),
                ShowAs::Busy,
                true,
                false,
            ),
            event(
                "e3",
                "Day off",
                at(shift(2), 0, 0),
                at(shift(3), 0, 0),
                ShowAs::OutOfOffice,
                false,
                true,
            ),
            event(
                "e4",
                "Design review",
                at(shift(3), 13, 0),
                at(shift(3), 14, 0),
                ShowAs::Tentative,
                true,
                false,
            ),
        ];
        let mut events = events;
        events[1].body = crate::outlook::ics::description_markdown(
            "Agenda:\n- yesterday\n- today *and* blockers\n\n\
             ________________________________________________________________________________\n\
             Microsoft Teams meeting\n\
             Join the meeting now<https://teams.microsoft.com/l/meetup-join/x>\n\
             ________________________________________________________________________________",
        );
        let mut on = OutlookOn::new(monday);
        on.weeks.insert(
            monday,
            Loadable::Ready(OutlookWeek {
                start: monday,
                events,
                at: Timestamp::from_second(1_717_400_000).unwrap(),
            }),
        );
        let mut state = state();
        state.view = View::Outlook;
        state.outlook = Outlook::On(Box::new(on));
        state.outlook_view.selected = Some("e2".into());
        state
    }

    #[test]
    fn outlook_shows_the_week_grouped_by_day() {
        use crate::app::state::{OutlookLayout, OutlookPane};

        let mut state = outlook_state();
        state.outlook_view.layout = OutlookLayout::Agenda;
        assert_snapshot!("outlook_week", render(&state, 100, 20));

        state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
        assert_snapshot!("outlook_meeting_beside_the_week", render(&state, 120, 20));
        assert_snapshot!("outlook_meeting_narrow", render(&state, 80, 20));
    }

    #[test]
    fn a_meeting_over_exchange_shows_who_comes_and_x_answers_it() {
        use crate::app::state::{Loadable, OutlookLayout, OutlookPane};
        use crate::domain::mail::Address;
        use crate::domain::outlook::{Attendee, ItemRef, Meeting, Response};

        let mut state = outlook_state();
        state.outlook_view.layout = OutlookLayout::Agenda;
        let person = |name: &str| Address {
            name: name.into(),
            email: format!("{}@acme.example", name.to_lowercase().replace(' ', ".")),
        };
        let on = state.outlook.on_mut().unwrap();
        let Some(Loadable::Ready(week)) = on.weeks.get_mut(&on.week_start) else {
            panic!("no week");
        };
        let first = &mut week.events[0];
        first.meeting = Meeting {
            organizer: Some(person("Lars Smit")),
            attendees: vec![
                Attendee {
                    person: person("Lars Smit"),
                    required: true,
                    response: Response::Organizer,
                },
                Attendee {
                    person: person("Robin Vos"),
                    required: true,
                    response: Response::NotResponded,
                },
                Attendee {
                    person: person("Mila Peters"),
                    required: true,
                    response: Response::Accepted,
                },
                Attendee {
                    person: person("Sam de Wit"),
                    required: false,
                    response: Response::Declined,
                },
            ],
            response: Response::NotResponded,
            recurring: true,
            item: Some(ItemRef {
                id: "e1".into(),
                change_key: "1".into(),
            }),
            uid: Some("e1".into()),
        };
        state.outlook_view.selected = Some("e1".into());
        assert_snapshot!("outlook_week_with_an_invitation", render(&state, 100, 20));

        let enter = |state: &mut State| {
            crate::app::update::update(
                state,
                crate::app::msg::Msg::Key(crossterm::event::KeyEvent::from(
                    crossterm::event::KeyCode::Enter,
                )),
            )
        };
        enter(&mut state);
        assert_snapshot!("outlook_meeting_menu", render(&state, 100, 20));
        state.modal = None;

        state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
        assert_snapshot!(
            "outlook_invitation_with_its_attendees",
            render(&state, 120, 24)
        );

        crate::app::update::update(
            &mut state,
            crate::app::msg::Msg::Key(crossterm::event::KeyEvent::from(
                crossterm::event::KeyCode::Char('x'),
            )),
        );
        assert_snapshot!("outlook_answer_menu", render(&state, 120, 30));
    }

    #[test]
    fn notifications_list_what_was_shown_by_day_with_the_new_ones_marked() {
        let now = Timestamp::from_second(1_780_480_800).unwrap();
        let mut state = crate::demo::state(now);
        state.view = View::Notifications;
        state.notifications.marked_since = state.notifications.seen;
        let mut terminal = Terminal::new(TestBackend::new(120, 18)).unwrap();
        terminal
            .draw(|frame| notifications::render_at(frame, frame.area(), &state, now))
            .unwrap();
        assert_snapshot!("notifications", terminal.backend().to_string());
    }

    #[test]
    fn the_daily_summary_shows_the_focus_by_priority_and_folds_to_a_line() {
        use crate::app::state::{Summary, SummaryRun};

        let now = Timestamp::from_second(1_780_480_800).unwrap();
        let mut state = state();
        state.view = View::Dashboard;
        state.summary = crate::demo::state(now).summary;
        if let Summary::On(on) = &mut state.summary
            && let Some(shown) = &mut on.shown
        {
            shown.day = jiff::civil::date(2026, 6, 3);
        }
        let draw = |state: &State, width, height| {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    summary::render(frame, frame.area(), state, now);
                })
                .unwrap();
            terminal.backend().to_string()
        };
        // Beside the list on a wide screen, so its own column.
        assert_snapshot!("daily_summary", draw(&state, 160, 34));

        let Summary::On(on) = &mut state.summary else {
            panic!("off");
        };
        on.run = SummaryRun::Failed("Not logged in".into());
        on.folded = true;
        assert_snapshot!("daily_summary_folded", draw(&state, 100, 3));
    }

    #[test]
    fn a_reference_picked_in_the_summary_is_drawn_reversed() {
        use crate::app::state::DashboardPane;
        use ratatui::style::Modifier;

        let now = Timestamp::from_second(1_780_480_800).unwrap();
        let mut state = crate::demo::state(now);
        state.view = View::Dashboard;
        state.dashboard.pane = DashboardPane::Summary {
            item: 1,
            reference: Some(1),
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 40)).unwrap();
        terminal
            .draw(|frame| {
                summary::render(frame, frame.area(), &state, now);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let reversed: String = buffer
            .content()
            .iter()
            .filter(|cell| cell.modifier.contains(Modifier::REVERSED))
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            reversed.contains("SHOP-150"),
            "the picked ticket, beside the badges: {reversed:?}"
        );
        assert!(!reversed.contains("SHOP-142"), "{reversed:?}");
        assert_snapshot!("daily_summary_picking", terminal.backend().to_string());

        state.dashboard.pane = DashboardPane::Summary {
            item: 1,
            reference: None,
        };
        terminal
            .draw(|frame| {
                summary::render(frame, frame.area(), &state, now);
            })
            .unwrap();
        let screen = terminal.backend().to_string();
        assert!(screen.contains("→ pick one"), "{screen}");
        let reversed: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .filter(|cell| cell.modifier.contains(Modifier::REVERSED))
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            reversed.contains("Fix the failing pipeline"),
            "a whole item is marked on its title: {reversed:?}"
        );
        assert!(!reversed.contains("SHOP-150"), "{reversed:?}");
    }

    #[test]
    fn mail_lists_the_conversations_with_the_selected_one_beside() {
        use crate::app::state::MailPane;

        let now = Timestamp::from_second(1_765_800_000).unwrap();
        let mut state = state();
        state.view = View::Mail;
        state.mail = crate::demo::mail_for_tests(now);
        let draw = |state: &State, width, height| {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| mail::render_at(frame, frame.area(), state, now))
                .unwrap();
            terminal.backend().to_string()
        };
        assert_snapshot!("mail_inbox_row", draw(&state, 130, 24));

        let first = crate::app::mail_view::rows(&state)[0].id.to_owned();
        state.mail_view.selected = Some(first);
        assert_snapshot!("mail_conversation_beside_the_list", draw(&state, 130, 34));

        state.mail_view.pane = MailPane::Thread { scroll: 0 };
        assert_snapshot!("mail_conversation_narrow", draw(&state, 80, 34));

        // A mail in HTML: its links as their text, its pictures drawn.
        let rows = crate::app::mail_view::rows(&state);
        let jira = rows.iter().find(|r| r.id.contains("c-assign")).unwrap();
        state.mail_view.selected = Some(jira.id.to_owned());
        state.mail_view.pane = MailPane::List;
        if let crate::app::state::Mail::On(on) = &mut state.mail {
            on.threads.insert(
                "c-assign".into(),
                crate::app::state::Loadable::Ready(crate::demo::mail_thread(now, "c-assign")),
            );
        }
        let shown = draw(&state, 130, 34);
        assert!(!shown.contains("[https://"), "{shown}");
        assert_snapshot!("mail_html_with_links_and_pictures", shown);

        state.mail = crate::app::state::Mail::Off;
        assert!(draw(&state, 100, 10).contains("kanso mail login"));
    }

    #[test]
    fn sentry_lists_the_issues_with_the_selected_ones_details_beside() {
        use crate::app::state::SentryPane;

        // Midday, so the dates read the same in any time zone.
        let now = Timestamp::from_second(1_765_800_000).unwrap();
        let mut state = state();
        state.view = View::Sentry;
        state.sentry = crate::demo::sentry_for_tests(now);
        let ticket = state.issues.get_mut(&"KAN-3".into()).unwrap();
        ticket.description_md = "Customers lose renewals: STOREFRONT-3K".into();
        crate::app::sentry_view::reselect(&mut state);
        let draw = |state: &State, width, height| {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| sentry::render_at(frame, frame.area(), state, now))
                .unwrap();
            terminal.backend().to_string()
        };
        assert_snapshot!("sentry_list_and_details", draw(&state, 130, 34));

        state.sentry_view.pane = SentryPane::Detail { scroll: 0 };
        assert_snapshot!("sentry_details_narrow", draw(&state, 80, 34));

        // The ticket shows the issue it names, under its status.
        state.view = View::Board;
        state.open_detail(Some("KAN-3".into()));
        let screen = render(&state, 140, 30);
        assert!(
            screen.contains("Sentry ● STOREFRONT-3K PaymentDeclined"),
            "{screen}"
        );
    }

    #[test]
    fn the_dashboard_names_the_meeting_under_way_or_next() {
        use crate::app::state::{Loadable, Outlook, OutlookOn};
        use crate::domain::outlook::{CalendarEvent, OutlookWeek, ShowAs};
        use jiff::civil::date;
        use jiff::tz::TimeZone;

        let at = |h: i8, m: i8| {
            date(2026, 12, 9)
                .at(h, m, 0, 0)
                .to_zoned_datetime(TimeZone::get("Europe/Amsterdam").unwrap())
                .unwrap()
        };
        let meeting = |subject: &str, start, end, online: bool| CalendarEvent {
            id: subject.into(),
            subject: subject.into(),
            start,
            end,
            all_day: false,
            location: online.then(|| "Microsoft Teams Meeting".to_owned()),
            status: ShowAs::Busy,
            cancelled: false,
            online_join_url: online.then(|| "https://teams.microsoft.com/l/meetup-join/1".into()),
            body: String::new(),
            web_link: None,
            meeting: Default::default(),
        };
        // Kept under the real current week: that is the one the Dashboard reads.
        let week = crate::app::outlook_view::this_week();
        let mut on = OutlookOn::new(week);
        on.weeks.insert(
            week,
            Loadable::Ready(OutlookWeek {
                start: week,
                events: vec![
                    meeting("AI workgroup", at(11, 0), at(12, 0), true),
                    meeting("Lunch", at(12, 30), at(13, 0), false),
                ],
                at: Timestamp::now(),
            }),
        );
        let mut state = state();
        state.outlook = Outlook::On(Box::new(on));
        let line = |h, m| {
            dashboard::meeting_line(&state, at(h, m).timestamp()).map(|line| line.to_string())
        };
        assert_eq!(
            line(11, 31).as_deref(),
            Some("● now   11:00 - 12:00  AI workgroup  @ Microsoft Teams Meeting  J joins")
        );
        assert_eq!(
            line(11, 2).as_deref().map(|l| l.starts_with("● now")),
            Some(true)
        );
        assert_eq!(
            line(12, 5).as_deref(),
            Some("○ next  12:30 - 13:00  Lunch  in 25 min")
        );
        assert_eq!(line(13, 30), None, "nothing left today");
    }

    #[test]
    fn a_colleagues_calendar_is_picked_and_shown_under_their_name() {
        use crate::app::state::{
            ColleagueCalendar, ColleaguePicker, ColleaguesFound, Loadable, OutlookLayout,
            OutlookPane, OutlookView,
        };
        use crate::domain::mail::Address;
        use crate::domain::outlook::{Colleague, Response, Sharing};

        let mut state = outlook_state();
        state.outlook_view.layout = OutlookLayout::Agenda;
        let colleague = |name: &str, about: &str| Colleague {
            person: Address {
                name: name.into(),
                email: format!("{}@acme.example", name.to_lowercase().replace(' ', ".")),
            },
            about: about.into(),
        };
        let on = state.outlook.on_mut().unwrap();
        on.me = Some("robin@acme.example".into());
        on.recent_colleagues = vec![colleague("Mila Peters", "")];
        let mut picker = ColleaguePicker {
            found: Some(ColleaguesFound {
                query: "mil".into(),
                people: Loadable::Ready(vec![
                    colleague("Mila Peters", "Product Owner, Shop"),
                    colleague("Milan Bos", "Engineer, Platform"),
                ]),
            }),
            ..ColleaguePicker::default()
        };
        crate::ui::input::paste(&mut picker.query.0, "mil");
        state.modal = Some(crate::app::state::Modal::Colleague(Box::new(picker)));
        assert_snapshot!("outlook_colleague_picker", render(&state, 100, 20));
        state.modal = None;

        let on = state.outlook.on_mut().unwrap();
        let monday = on.week_start;
        let Some(Loadable::Ready(mut week)) = on.weeks.get(&monday).cloned() else {
            panic!("no week");
        };
        for event in &mut week.events {
            event.id = format!("theirs-{}", event.id);
            event.meeting.uid = Some(event.id.clone());
            event.meeting.response = Response::Accepted;
        }
        on.colleague = Some(Box::new(ColleagueCalendar {
            who: colleague("Mila Peters", ""),
            week_start: monday,
            weeks: [(monday, Loadable::Ready(week))].into(),
            fetching: Default::default(),
            sharing: Some(Sharing::Full),
            back: OutlookView::default(),
        }));
        state.outlook_view.selected = Some("theirs-e2".into());
        state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
        assert_snapshot!("outlook_colleague_meeting", render(&state, 120, 20));

        state.outlook_view.pane = OutlookPane::List;
        let colleague = state.outlook.on_mut().unwrap().colleague.as_mut().unwrap();
        colleague.sharing = Some(Sharing::FreeBusy);
        assert_snapshot!("outlook_colleague_busy", render(&state, 140, 20));
    }

    #[test]
    fn outlook_marks_now_among_todays_meetings() {
        use jiff::civil::date;
        use jiff::tz::TimeZone;

        let mut state = outlook_state();
        state.outlook_view.layout = crate::app::state::OutlookLayout::Agenda;
        let at = |d: i8, h: i8, m: i8| {
            date(2024, 6, d)
                .at(h, m, 0, 0)
                .to_zoned_datetime(TimeZone::get("Europe/Berlin").unwrap())
                .unwrap()
                .timestamp()
        };
        let draw = |now| {
            let mut terminal = Terminal::new(TestBackend::new(70, 16)).unwrap();
            terminal
                .draw(|frame| outlook::render_at(frame, frame.area(), &state, now))
                .unwrap();
            terminal.backend().to_string()
        };
        // Wednesday late morning: after its all-day event, before Thursday.
        // Tests show clocks in UTC (`thread::local`), so it reads 09:17.
        assert_snapshot!("outlook_now_after_todays_events", draw(at(5, 11, 17)));
        // During a meeting: a box around it, and no line.
        assert_snapshot!("outlook_now_inside_a_meeting", draw(at(6, 13, 31)));
        // Friday has no meetings: its own header, with the line under it.
        assert_snapshot!("outlook_now_on_a_free_day", draw(at(7, 9, 30)));
    }

    #[test]
    fn outlook_draws_the_week_as_a_grid() {
        use crate::app::state::{Loadable, OutlookPane};
        use jiff::civil::date;
        use jiff::tz::TimeZone;

        let mut state = outlook_state();
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        let at = |d: i8, h: i8, m: i8| {
            date(2024, 6, d)
                .at(h, m, 0, 0)
                .to_zoned_datetime(tz.clone())
                .unwrap()
        };
        let Some(Loadable::Ready(week)) = state
            .outlook
            .on_mut()
            .and_then(|on| on.weeks.get_mut(&date(2024, 6, 3)))
        else {
            panic!("the week is loaded");
        };
        let mut one_on_one = week.events[3].clone();
        one_on_one.id = "e5".into();
        one_on_one.subject = "One on one".into();
        one_on_one.status = crate::domain::outlook::ShowAs::Busy;
        one_on_one.start = at(6, 13, 30);
        one_on_one.end = at(6, 14, 30);
        let mut cancelled = week.events[1].clone();
        cancelled.id = "e6".into();
        cancelled.subject = "Retro".into();
        cancelled.cancelled = true;
        cancelled.start = at(7, 15, 0);
        cancelled.end = at(7, 16, 30);
        let mut saturday = week.events[0].clone();
        saturday.id = "e7".into();
        saturday.subject = "Release".into();
        saturday.start = at(8, 7, 0);
        saturday.end = at(8, 8, 0);
        week.events.extend([one_on_one, cancelled, saturday]);

        let draw = |state: &State, width, height, now| {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| outlook::render_at(frame, frame.area(), state, now))
                .unwrap();
            terminal.backend().to_string()
        };
        // Thursday during the design review, which the one on one overlaps:
        // side by side, the present's line through the free part of the day.
        let now = at(6, 13, 40).timestamp();
        assert_snapshot!("outlook_grid", draw(&state, 120, 30, now));
        // Too short for the day: scrolled to the working hours.
        assert_snapshot!("outlook_grid_short", draw(&state, 120, 14, now));
        state.outlook_view.pane = OutlookPane::Event { scroll: 0 };
        assert_snapshot!("outlook_grid_meeting_beside", draw(&state, 170, 24, now));
    }

    #[test]
    fn claude_view_lists_the_sessions_and_shows_one_between_the_bars() {
        use crate::app::state::ClaudePane;
        use crate::claude::prompt::PromptKind;
        use crate::claude::transcript::Activity;
        use crate::domain::session::tests::session;
        use crate::term::embed::Screen;

        let mut state = state();
        // Running ones are listed whatever their age, so the times are fixed.
        let mut work = session("KAN-1", "work", Some(PromptKind::Ticket), 1_700_000_000);
        work.tmux_target = Some("work".into());
        let mut review = session("KAN-3", "review", Some(PromptKind::Review), 1_700_003_600);
        review.tmux_target = Some("review".into());
        review.label = "review api!6".into();
        state.sessions.insert(work);
        state.sessions.insert(review);
        state
            .tmux_live
            .extend(["work".to_owned(), "review".to_owned()]);
        state
            .claude
            .insert("review".into(), Activity::Waiting { since: None });
        state.session_models.insert(
            "review".into(),
            crate::claude::transcript::Model {
                id: "claude-opus-5-5".into(),
                effort: Some("high".into()),
            },
        );
        state.view = View::Claude;
        assert_snapshot!("claude_view_list", render(&state, 100, 10));

        let size = claude::terminal_size(ratatui::layout::Size::new(100, 10));
        let screen = Screen::new(size);
        screen
            .lock()
            .process(b"Welcome to Claude Code\r\n\r\n> fix the export\r\n");
        state.claude_view.pane = ClaudePane::Shown {
            session_id: "work".into(),
            screen,
            side: crate::app::state::Side::Session,
        };
        assert_snapshot!("claude_view_session", render(&state, 100, 10));

        state
            .claude_view
            .pane
            .focus(crate::app::state::Side::Sidebar);
        state.claude_view.selected = Some("review".into());
        assert_snapshot!("claude_view_sidebar", render(&state, 100, 10));
    }

    #[test]
    fn settings_list_the_ignored_items_and_search_them() {
        use crate::app::state::{Loadable, SettingsPane, SettingsRow, TextField};
        use crate::domain::ignored::{Ignored, Target};
        let mut state = settings_state();
        let at = |second: i64| Timestamp::from_second(1_700_000_000 + second).unwrap();
        state.set_ignored(Ignored {
            target: Target::Ticket("KAN-1".into()),
            label: "KAN-1".into(),
            title: "Allow exporting invoices as CSV".into(),
            at: at(0),
        });
        state.set_ignored(Ignored {
            target: Target::Mr(crate::domain::MrId::new("group/api", 6)),
            label: "api!6".into(),
            title: "Add logging".into(),
            at: at(60),
        });
        if let Loadable::Ready(settings) = &mut state.settings {
            settings.cursor = SettingsRow::Ignored;
            settings.test = None;
        }
        assert_snapshot!("settings_ignored_preview", render(&state, 110, 16));

        if let Loadable::Ready(settings) = &mut state.settings {
            settings.pane = SettingsPane::Ignored {
                query: TextField(tui_input::Input::new("csv".into())),
                cursor: 0,
            };
        }
        assert_snapshot!("settings_ignored_search", render(&state, 110, 16));
    }

    #[test]
    fn settings_list_the_repos_and_add_one() {
        use crate::app::state::{Loadable, SettingsPane, SettingsRow, TextField};
        let mut state = settings_state();
        let repo = |name: &str, path: &str| crate::config::RepoConfig {
            name: name.into(),
            path: path.into(),
            matches: Default::default(),
            default: false,
            strategy: None,
            post_worktree: vec![],
            aliases: vec![],
        };
        state.repos = vec![repo("api", "~/Code/api"), repo("shop", "~/Code/shop")];
        state.repos[1].matches.components = vec!["Checkout".into()];
        state.repos[1].post_worktree = vec!["composer install".into()];
        if let Loadable::Ready(settings) = &mut state.settings {
            settings.cursor = SettingsRow::Repo(1);
            settings.changes.clear();
            settings.test = None;
        }
        assert_snapshot!("settings_repo", render(&state, 110, 18));

        if let Loadable::Ready(settings) = &mut state.settings {
            settings.pane = SettingsPane::RepoEdit {
                name: "shop".into(),
                field: crate::config::settings::RepoField::Aliases,
                input: TextField(tui_input::Input::new("sh, store".into())),
                pick: None,
            };
        }
        assert_snapshot!("settings_repo_edit", render(&state, 110, 18));

        use crate::app::state::MatchValue;
        use crate::config::settings::RepoField;
        let key = crate::app::settings::match_key(
            &state.repos,
            &state.issues,
            "shop",
            RepoField::Components,
        );
        if let Loadable::Ready(settings) = &mut state.settings {
            let value = |value: &str, on_board| MatchValue {
                value: value.into(),
                detail: "KAN".into(),
                on_board,
            };
            settings.match_values.insert(
                key,
                Loadable::Ready(vec![
                    value("Checkout", 4),
                    value("Cart", 0),
                    value("Catalog", 0),
                    value("Search", 0),
                ]),
            );
            settings.pane = SettingsPane::RepoEdit {
                name: "shop".into(),
                field: RepoField::Components,
                input: TextField(tui_input::Input::new("Checkout, ca".into())),
                pick: Some(1),
            };
        }
        assert_snapshot!("settings_repo_search", render(&state, 110, 24));

        if let Loadable::Ready(settings) = &mut state.settings {
            settings.cursor = SettingsRow::AddRepo;
            settings.pane = SettingsPane::AddRepo {
                input: TextField(tui_input::Input::new("~/Code/notes".into())),
                error: Some("/home/me/Code/notes is not a git repository".into()),
            };
        }
        assert_snapshot!("settings_add_repo", render(&state, 110, 18));
    }

    #[test]
    fn settings_edit_a_prompt_file_over_the_screen() {
        use crate::app::state::{Loadable, SettingsPane};
        use crate::app::textarea::TextArea;
        use crate::claude::prompt::PromptKind;
        let mut state = settings_state();
        if let Loadable::Ready(settings) = &mut state.settings {
            settings.pane = SettingsPane::Prompt {
                kind: PromptKind::Review,
                editor: TextArea::new("Review {mr}.\n\nBe kind."),
            };
        }
        assert_snapshot!(render(&state, 80, 12));
    }

    #[test]
    fn settings_edit_a_prompt_file_beside_the_list_when_wide() {
        use crate::app::state::{Loadable, SettingsPane, SettingsRow};
        use crate::app::textarea::TextArea;
        use crate::claude::prompt::PromptKind;
        let mut state = settings_state();
        if let Loadable::Ready(settings) = &mut state.settings {
            settings.cursor = SettingsRow::Prompt(PromptKind::Review);
            settings.pane = SettingsPane::Prompt {
                kind: PromptKind::Review,
                editor: TextArea::new("Review {mr}.\n\nBe kind."),
            };
        }
        assert_snapshot!(render(&state, 110, 14));
    }

    #[test]
    fn settings_edit_a_value_in_place() {
        use crate::app::state::{Loadable, SettingsPane, TextField};
        let mut state = settings_state();
        if let Loadable::Ready(settings) = &mut state.settings {
            settings.pane = SettingsPane::Editing(TextField(tui_input::Input::new("51".into())));
        }
        assert_snapshot!(render(&state, 80, 30));
    }

    #[test]
    fn dashboard_names_finished_claude_sessions() {
        use crate::claude::transcript::Activity;

        let mut state = with_merge_requests(state());
        let mr = state.gitlab.mrs.keys().min().unwrap().0.clone();
        for (id, key, label) in [
            ("a", "chat", "Fix link copying"),
            ("b", "chat", "chat"),
            ("c", "KAN-1", "KAN-1"),
            ("d", "KAN-3", "Try the other approach"),
            ("e", mr.as_str(), "feedback api"),
            ("f", "shop/storefront!8", "Round VAT per invoice !8"),
        ] {
            state.sessions.insert(crate::domain::ClaudeSession {
                key: key.into(),
                repo: "api".into(),
                cwd: "/code/api".into(),
                branch: None,
                session_id: id.into(),
                tmux_target: Some(id.into()),
                created_at: Timestamp::UNIX_EPOCH,
                last_used_at: Timestamp::UNIX_EPOCH,
                kind: None,
                label: label.into(),
                finished_at: None,
            });
            state.tmux_live.insert(id.into());
            state
                .claude
                .insert(id.into(), Activity::Waiting { since: None });
        }
        state.view = View::Dashboard;
        assert_snapshot!(render(&state, 130, 24));
    }

    #[test]
    fn dashboard_lists_what_needs_me_by_section() {
        use crate::domain::link::tests::mr;
        use crate::domain::{GitlabUser, PipelineStatus};

        let mut state = state();
        let mut red = mr(2, "KAN-1-export", "Export invoices");
        red.pipeline = Some(PipelineStatus::Failed);
        red.conflicts = true;
        red.unresolved_threads = 1;
        let mut green = mr(3, "fix", "Fix rounding");
        green.approved = true;
        green.approvals_left = 0;
        green.pipeline = Some(PipelineStatus::Success);
        let mut asked = mr(6, "other", "Add logging");
        asked.authored_by_me = false;
        asked.review_requested = true;
        asked.author = GitlabUser {
            username: "bob".into(),
            name: "Bob".into(),
        };
        update(
            &mut state,
            Msg::Gitlab(crate::app::msg::GitlabEvent::Finished {
                snapshot: Box::new(crate::gitlab::GitlabSnapshot {
                    me: GitlabUser {
                        username: "me".into(),
                        name: "Me".into(),
                    },
                    me_id: Some(1),
                    mrs: vec![red, green, asked],
                    warnings: vec![],
                }),
                at: Timestamp::from_second(1_700_000_000).unwrap(),
            }),
        );
        state.view = View::Dashboard;
        state.dashboard.row = 1;
        assert_snapshot!(render(&state, 100, 16));

        state.gitlab.by_project = true;
        assert_snapshot!("dashboard_grouped_by_project", render(&state, 100, 18));
        state.gitlab.by_project = false;

        // ⏎ on the merge request: its panel beside the list.
        update(
            &mut state,
            Msg::Key(crossterm::event::KeyEvent::from(
                crossterm::event::KeyCode::Enter,
            )),
        );
        assert_snapshot!(
            "dashboard_with_a_merge_request_panel",
            render(&state, 130, 16)
        );
    }

    #[test]
    fn help_lists_the_keys_of_the_screen_under_it() {
        let mut state = state();
        state.modal = Some(crate::app::state::Modal::Help);
        assert_snapshot!(render(&state, 90, 32));
    }

    #[test]
    fn filtering_the_board() {
        use crate::app::state::{ListFilter, TextField};

        let mut state = state();
        state.filter = ListFilter::Typing(TextField(tui_input::Input::new("kan-1".into())));
        state.rebuild_board();
        assert_snapshot!("filter_typing", render(&state, 90, 12));
        state.filter = ListFilter::Applied("kan-1".into());
        assert_snapshot!("filter_applied", render(&state, 90, 12));
    }

    #[test]
    fn board_with_preview() {
        let mut state = state();
        state.preview = true;
        assert_snapshot!(render(&state, 110, 18));
    }

    #[test]
    fn detail() {
        let mut state = state();
        state.open_detail(None);
        assert_snapshot!(render(&state, 70, 16));
    }

    #[test]
    fn narrow_terminal_scrolls_columns_to_the_cursor() {
        let mut state = state();
        state.board.col = 2;
        assert_snapshot!(render(&state, 40, 10));
    }

    #[test]
    fn unassigned_lane_below_divider() {
        let mut state = state();
        state.scope = Scope::MineAndUnassigned;
        state.rebuild_board();
        assert_snapshot!(render(&state, 90, 16));
    }

    #[test]
    fn a_lane_per_person_with_a_folded_lane_title_selected() {
        let mut state = state();
        let ada = crate::domain::Person {
            account_id: "ada".into(),
            display_name: "Ada Lovelace".into(),
        };
        state.issues.get_mut(&"KAN-2".into()).unwrap().assignee = Some(ada.clone());
        state.lane_prefs.by_person = true;
        state.lane_prefs.collapsed_people = vec!["ada".into()];
        state.rebuild_board();
        state.board.cursor = crate::app::state::BoardCursor::Lane("person:ada".into());
        assert_snapshot!(render(&state, 100, 20));
    }

    #[test]
    fn backlog_lane_and_a_collapsed_unassigned_lane() {
        let mut state = state();
        state.scope = Scope::MineAndUnassigned;
        state.backlog_name = Some("Otter Backlog".into());
        state.backlog = Some(crate::domain::Sprint {
            id: 9,
            name: "Otter Backlog".into(),
        });
        let mut idea = crate::domain::board::tests::issue("KAN-9", "1", 9);
        idea.summary = "Idea for later".into();
        idea.sprint = state.backlog.clone();
        state.issues.insert(idea.key.clone(), idea);
        state.lane_prefs.unassigned_collapsed = true;
        state.rebuild_board();
        assert_snapshot!(render(&state, 90, 16));
    }

    #[test]
    fn merge_requests_view() {
        let mut state = state();
        state.view = View::MergeRequests;
        assert_snapshot!(render(&state, 90, 12));
    }

    #[test]
    fn merge_requests_filtered_while_typing() {
        use crate::app::state::{ListFilter, TextField};

        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        state.gitlab.filter = ListFilter::Typing(TextField(tui_input::Input::new("round".into())));
        assert_snapshot!(render(&state, 100, 12));
        state.gitlab.filter =
            ListFilter::Typing(TextField(tui_input::Input::new("nothing".into())));
        assert_snapshot!("merge_requests_filtered_to_nothing", render(&state, 100, 8));
    }

    fn with_merge_requests(mut state: State) -> State {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{FailedJob, ReviewThread};
        use crate::domain::{MrDetail, PipelineStatus};

        let mut export = mr(482, "KAN-1-export", "Export invoices as CSV");
        export.pipeline = Some(PipelineStatus::Success);
        export.approved_by = vec!["ada".into()];
        export.approvals_left = 1;
        export.unresolved_threads = 2;
        let mut review = mr(77, "KAN-4-fix", "Fix rounding");
        review.authored_by_me = false;
        review.review_requested = true;
        review.pipeline = Some(PipelineStatus::Running);
        review.author.name = "Grace".into();
        state.apply_gitlab(crate::gitlab::GitlabSnapshot {
            me: crate::domain::GitlabUser {
                username: "me".into(),
                name: "Me".into(),
            },
            me_id: Some(1),
            mrs: vec![export.clone(), review],
            warnings: vec![],
        });
        state.gitlab.enabled = true;
        state.gitlab.details.insert(
            export.id.clone(),
            (
                export.updated_at,
                crate::app::state::DetailState::Ready(MrDetail {
                    description: "Adds a **CSV** export.\n\n```sql\nselect * from invoices;\n```"
                        .into(),
                    threads: vec![ReviewThread {
                        id: String::new(),
                        author: "Ada".into(),
                        location: Some("app/Export.php:41".into()),
                        body: "This loads every invoice into memory.".into(),
                        created_at: None,
                        replies: vec![crate::domain::mr::ThreadNote {
                            author: "Me".into(),
                            body: "Good point, it streams now.\nSee the second commit.".into(),
                            created_at: None,
                        }],
                    }],
                    failed_jobs: vec![FailedJob {
                        id: Some(9001),
                        name: "phpstan".into(),
                        stage: "lint".into(),
                        web_url: None,
                    }],
                }),
            ),
        );
        state
    }

    #[test]
    fn card_shows_merge_request_badge_next_to_assignee() {
        let state = with_merge_requests(state());
        assert_snapshot!(render(&state, 110, 12));
    }

    #[test]
    fn detail_lists_merge_request_threads_and_failed_jobs() {
        let mut state = with_merge_requests(state());
        state.open_detail(None);
        assert_snapshot!(render(&state, 90, 22));
    }

    #[test]
    fn merge_requests_view_lists_mine_and_reviews() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        assert_snapshot!(render(&state, 100, 14));
    }

    #[test]
    fn review_verdict_opens_over_the_merge_requests_view() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        let key = |c| {
            crate::app::msg::Msg::Key(crossterm::event::KeyEvent::from(
                crossterm::event::KeyCode::Char(c),
            ))
        };
        crate::app::update::update(&mut state, key('j'));
        crate::app::update::update(&mut state, key('v'));
        crate::app::update::update(&mut state, key('j'));
        assert_snapshot!(render(&state, 100, 16));
    }

    #[test]
    fn action_menu_drops_down_from_the_card_with_move_submenu() {
        use crate::app::state::Loadable;
        use crate::domain::{Status, StatusCategory, Transition};

        let mut state = with_merge_requests(state());
        crate::app::update::update(
            &mut state,
            crate::app::msg::Msg::Key(crossterm::event::KeyEvent::from(
                crossterm::event::KeyCode::Char('t'),
            )),
        );
        let to = |id: &str, name: &str, category| Status {
            id: id.into(),
            name: name.into(),
            category,
        };
        state.transitions.insert(
            "KAN-1".into(),
            (
                "1".into(),
                Loadable::Ready(vec![
                    Transition {
                        id: "21".into(),
                        name: "Start".into(),
                        to: to("2", "Doing", StatusCategory::InProgress),
                        needs_input: false,
                    },
                    Transition {
                        id: "41".into(),
                        name: "Block".into(),
                        to: to("4", "Blocked", StatusCategory::ToDo),
                        needs_input: false,
                    },
                ]),
            ),
        );
        assert_snapshot!(render(&state, 100, 18));
    }

    #[test]
    fn merge_requests_view_shows_selected_detail_side_by_side() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        assert_snapshot!(render(&state, 130, 18));
    }

    #[test]
    fn merge_requests_grouped_by_project() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        let mut infra = crate::domain::link::tests::mr(12, "KAN-2-ci", "Speed up CI");
        infra.project = "group/infra".into();
        infra.id = crate::domain::MrId::new("group/infra", 12);
        state.gitlab.mrs.insert(infra.id.clone(), infra);
        state.gitlab.by_project = true;
        assert_snapshot!(render(&state, 100, 20));

        // The two project headers ("▍api", "▍infra") get different colors.
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| {
                view(frame, &state);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let header_colors: Vec<_> = (0..20)
            .filter(|&y| buffer[(3, y)].symbol() == "▍")
            .map(|y| buffer[(3, y)].fg)
            .take(2)
            .collect();
        assert_eq!(header_colors.len(), 2);
        assert_ne!(header_colors[0], header_colors[1]);
    }

    #[test]
    fn recently_merged_with_load_more() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        let mut done = crate::domain::link::tests::mr(466, "KAN-2-done", "Done already");
        done.state = crate::domain::MrState::Merged;
        done.merged_at = Some(jiff::Timestamp::from_second(1_800_000_000).unwrap());
        state.gitlab.merged = vec![done];
        state.gitlab.merged_more = true;
        state.gitlab.cursor = 3;
        assert_snapshot!(render(&state, 100, 20));
    }

    #[test]
    fn picking_a_review_thread_in_the_merge_request_pane() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        state.gitlab.folds.threads = false;
        // Rows: Description, Open threads, the thread, Failed jobs.
        state.gitlab.pane = crate::app::state::MrPane::Panel {
            cursor: 2,
            scroll: 0,
        };
        assert_snapshot!(render(&state, 130, 22));
    }

    #[test]
    fn opened_review_thread_shows_its_replies() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        state.gitlab.pane = crate::app::state::MrPane::Item(crate::app::state::ItemView::Thread {
            index: 0,
            scroll: 0,
        });
        assert_snapshot!(render(&state, 130, 16));
    }

    #[test]
    fn a_thread_names_its_image_in_the_panel_and_shows_it_when_opened() {
        use crate::app::state::{DetailState, ItemView, MrPane};

        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        for (_, detail) in state.gitlab.details.values_mut() {
            if let DetailState::Ready(detail) = detail {
                detail.threads[0].body = "Now some variables are `mixed`.\n\nSee:\n![Screenshot_2026-09-22](/uploads/861a/Screenshot.png){width=900 height=362}".into();
            }
        }
        state
            .gitlab
            .folds
            .set(crate::app::state::PanelSection::Threads, false);
        state.gitlab.pane = MrPane::Panel {
            cursor: 0,
            scroll: 0,
        };
        assert_snapshot!("thread_preview_names_the_image", render(&state, 130, 30));
        state.gitlab.pane = MrPane::Item(ItemView::Thread {
            index: 0,
            scroll: 0,
        });
        assert_snapshot!(
            "opened_thread_shows_where_its_image_goes",
            render(&state, 130, 18)
        );
    }

    #[test]
    fn reply_editor_opens_over_the_thread() {
        use crate::app::state::{ItemView, Modal, MrPane};
        use crate::app::textarea::TextArea;
        use crate::app::thread::ThreadTarget;

        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        state.gitlab.pane = MrPane::Item(ItemView::Thread {
            index: 0,
            scroll: 0,
        });
        state.modal = Some(Modal::Reply {
            target: Box::new(ThreadTarget {
                mr: crate::domain::MrId::new("group/api", 482),
                project: "group/api".into(),
                iid: 482,
                discussion: "gid://gitlab/Discussion/abc".into(),
                label: "!482 · Ada".into(),
            }),
            editor: TextArea::new("Streams now, see the second commit."),
        });
        assert_snapshot!(render(&state, 110, 18));
    }

    #[test]
    fn prompt_editor_wraps_long_lines_and_shows_its_file() {
        use crate::app::state::Modal;
        use crate::app::textarea::TextArea;
        use crate::claude::prompt::PromptKind;
        use crate::claude::task::{Subject, Task};

        let mut state = state();
        let issue = state.issues[&"KAN-1".into()].clone();
        state.modal = Some(Modal::Prompt {
            task: Box::new(Task {
                key: "KAN-1".into(),
                label: "KAN-1".into(),
                kind: PromptKind::Ticket,
                vars: vec![],
                subject: Subject::Ticket {
                    issue: Box::new(issue),
                    mrs: vec![],
                    comments: None,
                },
                prompt: None,
                cwd: None,
                model: None,
                effort: None,
                stay: false,
            }),
            editor: TextArea::new(
                "We're working on KAN-1: Allow exporting invoices as CSV. Propose a plan first.\n\nAlso run the tests.",
            ),
            dir: crate::app::state::TextField(tui_input::Input::new(
                "/code/shop.worktrees/KAN-1".into(),
            )),
            suggested: "/code/shop.worktrees/KAN-1".into(),
            choices: crate::app::state::ClaudeChoices {
                model: 2,
                effort: 0,
            },
            field: crate::app::state::PromptField::Prompt,
        });
        assert_snapshot!(render(&state, 100, 20));
    }

    #[test]
    fn the_editor_highlights_a_selection_over_wrapped_and_empty_lines() {
        use crate::app::textarea::TextArea;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut editor = TextArea::new("abcdefghij\n\nxyz");
        for code in [KeyCode::Left, KeyCode::Up, KeyCode::Up, KeyCode::End] {
            editor.handle(KeyEvent::new(code, KeyModifiers::SHIFT));
        }
        for _ in 0..4 {
            editor.handle(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
        }
        // Eight columns of text between the borders and their padding.
        let mut terminal = Terminal::new(TestBackend::new(12, 8)).unwrap();
        terminal
            .draw(|frame| modal::render_editor(frame, frame.area(), "", "", &editor))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let highlighted: Vec<String> = (1..7)
            .map(|y| {
                (2..10)
                    .filter(|&x| buffer[(x, y)].bg == theme::accent())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect();
        assert_eq!(highlighted, ["gh", "ij ", " ", "xyz", "", ""]);
    }

    #[test]
    fn the_repo_picker_offers_a_directory_to_type() {
        use crate::app::state::{Modal, TextField};
        use crate::claude::prompt::PromptKind;
        use crate::claude::task::{Subject, Task};

        let repo = |name: &str, path: &str| crate::config::RepoConfig {
            name: name.into(),
            path: path.into(),
            matches: Default::default(),
            default: false,
            strategy: None,
            post_worktree: vec![],
            aliases: vec![],
        };
        let mut state = state();
        state.repos = vec![repo("api", "~/Code/api"), repo("shop", "~/Code/shop")];
        state.modal = Some(Modal::PickRepo {
            task: Box::new(Task {
                key: "chat".into(),
                label: "chat".into(),
                kind: PromptKind::Chat,
                vars: vec![],
                subject: Subject::Unlinked,
                prompt: None,
                cwd: None,
                model: None,
                effort: None,
                stay: false,
            }),
            options: vec![1, 0],
            cursor: 2,
            intent: crate::claude::Intent::Claude { resume: false },
            dir: TextField(tui_input::Input::new("~/Code/notes".into())),
            error: Some("/home/me/Code/notes is not a directory".into()),
            choices: crate::app::state::ClaudeChoices {
                model: 2,
                effort: 4,
            },
            field: crate::app::state::PickField::Place,
        });
        assert_snapshot!(render(&state, 90, 20));
    }

    #[test]
    fn j_and_k_scroll_through_a_long_description() {
        use crate::app::msg::Msg;
        use crate::app::state::{DetailState, MrPane, PanelRow, PanelSection};
        use crate::app::update::update;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        state.gitlab.folds.description = false;
        let id = state.gitlab.selected().unwrap().id.clone();
        let mut body = String::from("Intro.\n\n| Step | What happens |\n|---|---|\n");
        for i in 0..30 {
            body.push_str(&format!("| {i} | the export writes line {i} |\n"));
        }
        body.push_str("\nLast words of the description.\n");
        if let Some((_, DetailState::Ready(detail))) = state.gitlab.details.get_mut(&id) {
            detail.description = body;
        }
        state.gitlab.pane = MrPane::Panel {
            cursor: 0,
            scroll: 0,
        };
        let shown = |state: &mut State| {
            let mut terminal = Terminal::new(TestBackend::new(130, 26)).unwrap();
            let mut drawn = Drawn::default();
            terminal.draw(|frame| drawn = view(frame, state)).unwrap();
            update(state, Msg::Drawn(drawn));
            terminal.backend().to_string()
        };
        let press = |state: &mut State, c: char| {
            update(
                state,
                Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)),
            );
        };
        let on_threads = |state: &State| {
            let MrPane::Panel { cursor, .. } = state.gitlab.pane else {
                return false;
            };
            state.gitlab.panel_rows()[cursor] == PanelRow::Section(PanelSection::Threads)
        };

        let mut screen = shown(&mut state);
        assert!(!screen.contains("Last words"));
        let mut presses = 0;
        while !on_threads(&state) {
            assert!(presses < 100, "j never left the description");
            let before = screen;
            press(&mut state, 'j');
            presses += 1;
            screen = shown(&mut state);
            assert_ne!(screen, before, "every j moves something");
            if on_threads(&state) {
                assert!(before.contains("Last words"), "j moved on before the end");
            }
        }
        assert!(presses > 10, "j scrolls a line at a time");
        assert!(screen.contains("Last words") && screen.contains("Open threads"));
        let presses = presses - 1;

        // Up from the threads lands at the description's end, then scrolls.
        press(&mut state, 'k');
        assert!(!on_threads(&state));
        assert!(shown(&mut state).contains("Last words"));
        for _ in 0..presses {
            press(&mut state, 'k');
            shown(&mut state);
        }
        assert_eq!(
            state.gitlab.pane,
            MrPane::Panel {
                cursor: 0,
                scroll: 0
            }
        );
    }

    #[test]
    fn merge_request_panel_focused_shows_the_description() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        state.gitlab.pane = crate::app::state::MrPane::Panel {
            cursor: 0,
            scroll: 0,
        };
        state.gitlab.folds.description = false;
        assert_snapshot!(render(&state, 130, 26));
    }

    #[test]
    fn description_images_are_rows_and_open_over_the_view() {
        use crate::app::state::{DetailState, Loadable, MrPane};

        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        state.gitlab.folds.description = false;
        let id = state.gitlab.selected().unwrap().id.clone();
        if let Some((_, DetailState::Ready(detail))) = state.gitlab.details.get_mut(&id) {
            detail.description = "Adds a CSV export.\n\n![image](/uploads/a1/export-dialog.png){width=400}\n\n![Result](/uploads/b2/result.png)".into();
        }
        state.gitlab.images.insert(
            "/uploads/b2/result.png".into(),
            Loadable::Failed("404 Not Found".into()),
        );
        // Rows: Description, the two images.
        state.gitlab.pane = MrPane::Panel {
            cursor: 1,
            scroll: 0,
        };
        assert_snapshot!("image_rows", render(&state, 130, 22));

        state.gitlab.pane = MrPane::Image { index: 1 };
        assert_snapshot!("image_full_size", render(&state, 90, 10));
    }

    #[test]
    fn ticket_description_images_are_rows_with_their_status() {
        use crate::app::state::Loadable;

        let mut state = state();
        let key = crate::domain::IssueKey::from("KAN-1");
        if let Some(issue) = state.issues.get_mut(&key) {
            issue.description_md = "Adds a CSV export.\n\n![Dialog](https://x.test/content/1)\n\n![Result](https://x.test/content/2)".into();
        }
        state.open_detail(Some(key));
        state
            .ticket_images
            .insert("https://x.test/content/1".into(), Loadable::Loading);
        state.ticket_images.insert(
            "https://x.test/content/2".into(),
            Loadable::Failed("404 Not Found".into()),
        );
        assert_snapshot!(render(&state, 100, 20));
    }

    #[test]
    fn opened_ticket_shows_next_to_the_board_on_wide_screens() {
        let mut state = with_merge_requests(state());
        state.open_detail(None);
        assert_snapshot!(render(&state, 140, 20));
    }

    #[test]
    fn chat_beside_the_board() {
        use crate::app::state::{Chat, ChatEntry, ChatStatus, TicketPane};

        let mut state = state();
        state.open_detail(None);
        state.detail.as_mut().unwrap().pane = TicketPane::Chat;
        let key = state.selected_key().unwrap().clone();
        let task = crate::app::claude_task::ticket(&state, &key).unwrap();
        let mut chat = Chat::new(task);
        chat.entries = vec![
            ChatEntry::You("Where are invoices exported?".into()),
            ChatEntry::Tool {
                name: "Grep".into(),
                detail: "export_invoices".into(),
            },
            ChatEntry::Claude("In `app/Export.php`, which loads **every** invoice at once.".into()),
            ChatEntry::You("Can it stream?".into()),
        ];
        chat.streaming = "Yes: a cursor over".into();
        chat.status = ChatStatus::Replying { thinking: false };
        chat.input.0 = tui_input::Input::new("and the tests".into());
        state.chats.insert(key, chat);
        assert_snapshot!(render(&state, 120, 24));
    }

    #[test]
    fn ticket_detail_ends_with_the_latest_comments() {
        use crate::app::state::Loadable;
        use crate::domain::{Comment, Comments};

        let mut state = state();
        state.open_detail(None);
        let key = state.selected_key().unwrap().clone();
        let updated = state.issues[&key].updated;
        let comment = |author: &str, body: &str, day: i64| Comment {
            author: author.into(),
            created: Some(Timestamp::from_second(1_763_000_000 + day * 86_400).unwrap()),
            body_md: body.into(),
        };
        state.comments.insert(
            key,
            (
                updated,
                Loadable::Ready(Comments {
                    latest: vec![
                        comment("Ada", "Finance wants **semicolons**, not commas.", 0),
                        comment("Grace", "Agreed, and a header row please.", 1),
                    ],
                    total: 5,
                }),
            ),
        );
        assert_snapshot!(render(&state, 70, 24));
    }

    #[test]
    fn ticket_detail_picks_and_opens_threads() {
        let mut state = with_merge_requests(state());
        state.open_detail(None);
        state.detail.as_mut().unwrap().pane = crate::app::state::TicketPane::Picking { cursor: 1 };
        assert_snapshot!("ticket_detail_picking_a_thread", render(&state, 90, 22));
        state.detail.as_mut().unwrap().pane =
            crate::app::state::TicketPane::Item(crate::app::state::ItemView::Thread {
                index: 0,
                scroll: 0,
            });
        assert_snapshot!("ticket_detail_open_thread", render(&state, 90, 16));
    }

    #[test]
    fn failed_job_log_opens_at_its_end_with_colors() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        // The fixture has one thread, then the failed phpstan job.
        state.gitlab.pane = crate::app::state::MrPane::Item(crate::app::state::ItemView::Job {
            index: 1,
            from_bottom: 0,
        });
        let mut log: Vec<String> = (1..=30).map(|n| format!("$ step {n}")).collect();
        log.push("\u{1b}[31;1mERROR: Job failed: exit code 1\u{1b}[0;m".into());
        state
            .gitlab
            .job_logs
            .insert(9001, crate::app::state::Loadable::Ready(log));
        assert_snapshot!(render(&state, 130, 12));

        let mut terminal = Terminal::new(TestBackend::new(130, 12)).unwrap();
        terminal
            .draw(|frame| {
                view(frame, &state);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let error_row = (0..12)
            .find(|&y| {
                (0..130)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .contains("ERROR: Job failed")
            })
            .expect("the last line is in view");
        assert!(
            (0..130).any(|x| buffer[(x, error_row)].fg == ratatui::style::Color::Red),
            "ANSI colors are kept"
        );
    }

    #[test]
    fn opened_thread_renders_markdown_with_separators() {
        let mut state = with_merge_requests(state());
        state.view = View::MergeRequests;
        state.gitlab.pane = crate::app::state::MrPane::Item(crate::app::state::ItemView::Thread {
            index: 0,
            scroll: 0,
        });
        for (_, detail) in state.gitlab.details.values_mut() {
            if let crate::app::state::DetailState::Ready(detail) = detail {
                detail.threads[0].replies[0].body = "### Checked\n\nIt **streams** now:\n\n\
                    ```php\n$rows = $query->cursor();\n```\n\n\
                    | rows | memory |\n| --- | --- |\n| 10k | 4 MB |\n"
                    .into();
            }
        }
        assert_snapshot!(render(&state, 130, 30));

        // The text snapshot cannot show colors: check that the PHP line got
        // syntax colors rather than the plain text style.
        let mut terminal = Terminal::new(TestBackend::new(130, 30)).unwrap();
        terminal
            .draw(|frame| {
                view(frame, &state);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = (0..30)
            .find(|&y| {
                (0..130)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .contains("$rows = $query")
            })
            .expect("code line is rendered");
        let colors: std::collections::HashSet<_> = (0..130).map(|x| buffer[(x, row)].fg).collect();
        assert!(
            colors
                .iter()
                .any(|c| matches!(c, ratatui::style::Color::Rgb(..))),
            "code is syntax highlighted: {colors:?}"
        );
    }

    #[test]
    fn empty_board_before_first_sync() {
        let mut state = State::new(Scope::Mine);
        state.sync.in_flight = true;
        assert_snapshot!(render(&state, 50, 6));
    }
}
