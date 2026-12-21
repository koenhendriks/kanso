use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{SPINNER, theme};
use crate::app::state::{Focus, ListFilter, State, View};

pub const HEIGHT: u16 = 1;

/// Shortcuts on the left, always: when the line is too narrow they are cut
/// off at the end rather than dropped. Notices and sync state sit on the right.
pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let hints = super::keys::hint_line(state.focus(), &super::keys::here(state), &state.keymap);

    let mut right = Vec::new();
    if let Some(notice) = &state.notice {
        let style = if notice.error {
            Style::new().fg(theme::error())
        } else {
            Style::new().fg(theme::accent())
        };
        right.push(Span::styled(format!(" {} ", notice.text), style));
    }
    right.extend(sync_line(state).spans);
    let right = Line::from(right);
    let right_width = (right.width() as u16).min(area.width * 2 / 3);
    let [left_area, right_area] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)]).areas(area);

    let left_area = match (state.list_filter(), state.focus()) {
        (Some(ListFilter::Typing(input)), Focus::Filter(view)) => {
            let [label, field, rest] = Layout::horizontal([
                Constraint::Length(3),
                Constraint::Length(FILTER_WIDTH.min(left_area.width.saturating_sub(3))),
                Constraint::Min(0),
            ])
            .areas(left_area);
            frame.render_widget(
                Span::styled(" / ", theme::bold().fg(theme::accent())),
                label,
            );
            super::input::render(
                frame,
                field,
                &input.0,
                true,
                false,
                match view {
                    View::Board => "key, summary, label, person",
                    View::Dashboard => "key, title, project, reason",
                    View::MergeRequests => "title, project, author, branch",
                    View::Claude => "title, ticket, folder, prompt",
                    View::Slack => "person, channel",
                    View::Settings => "setting, section, prompt",
                    View::Outlook => "subject, location",
                    View::Sentry => "id, title, culprit, project, level",
                    View::Mail => "sender, recipient, subject",
                    View::Notifications => "kind, title, text",
                },
            );
            if view == View::Claude {
                let deep = if state.claude_view.deep {
                    Span::styled(" deep search on ", theme::bold().fg(theme::accent()))
                } else {
                    Span::styled(" deep search off ", theme::muted())
                };
                let [shown, rest] = Layout::horizontal([
                    Constraint::Length(deep.width() as u16),
                    Constraint::Min(0),
                ])
                .areas(rest);
                frame.render_widget(deep, shown);
                rest
            } else {
                rest
            }
        }
        // A kept filter stays in sight on the list it filters.
        (Some(ListFilter::Applied(query)), _) => {
            let shown = Line::from(vec![
                Span::styled(" / ", theme::bold().fg(theme::accent())),
                Span::styled(query.clone(), theme::bold()),
                Span::styled("  esc clears ", theme::muted()),
            ]);
            let [label, rest] =
                Layout::horizontal([Constraint::Length(shown.width() as u16), Constraint::Min(0)])
                    .areas(left_area);
            frame.render_widget(shown, label);
            rest
        }
        _ => left_area,
    };
    frame.render_widget(Line::styled(hints, theme::muted()), left_area);
    frame.render_widget(right.right_aligned(), right_area);
}

/// Columns the `/` filter's input takes while typing.
const FILTER_WIDTH: u16 = 30;

/// Board name, sprint, scope and count; shown in the title bar.
pub fn board_summary(state: &State) -> Vec<Span<'static>> {
    let board_name = state.layout.as_ref().map_or("Board", |l| l.name.as_str());
    let mut spans = vec![
        Span::styled(board_name.to_owned(), theme::bold()),
        Span::styled(" · ", theme::muted()),
    ];
    if let Some((sprint, warning)) = state.sprint_label() {
        let style = if warning {
            Style::new().fg(theme::error())
        } else {
            theme::bold()
        };
        spans.push(Span::styled(sprint, style));
        spans.push(Span::styled(" · ", theme::muted()));
    }
    spans.extend([
        Span::styled(
            if state.scope == crate::domain::Scope::All && state.lane_prefs.by_person {
                format!("{} per person", state.scope.label())
            } else {
                state.scope.label().to_owned()
            },
            theme::bold(),
        ),
        Span::styled(
            match state.visible_issue_count() {
                1 => " · 1 issue".to_owned(),
                count => format!(" · {count} issues"),
            },
            theme::muted(),
        ),
    ]);
    spans
}

fn sync_line(state: &State) -> Line<'static> {
    let sync = &state.sync;
    if sync.in_flight || state.gitlab.sync.in_flight {
        let frame = SPINNER[state.spinner % SPINNER.len()];
        return Line::styled(format!(" {frame} syncing "), theme::muted());
    }
    let age = sync.last_ok.map(|at| {
        let label = if sync.from_cache { "cached" } else { "synced" };
        format!("{label} {}", format_time(at))
    });
    // Jira problems first: without Jira there is no board at all.
    let error = sync.error.clone().or_else(|| {
        state.gitlab.sync.error.as_ref().map(|e| {
            if e.starts_with("GitLab") {
                e.clone()
            } else {
                format!("GitLab: {e}")
            }
        })
    });
    match (&error, age) {
        (Some(error), Some(age)) => Line::from(vec![
            Span::styled(format!(" {age} · "), theme::muted()),
            Span::styled(format!("⚠ {error} "), Style::new().fg(theme::error())),
        ]),
        (Some(error), None) => {
            Line::styled(format!(" ⚠ {error} "), Style::new().fg(theme::error()))
        }
        (None, Some(age)) => Line::styled(format!(" {age} "), theme::muted()),
        (None, None) => Line::default(),
    }
}

fn format_time(at: Timestamp) -> String {
    let tz = if cfg!(test) {
        TimeZone::UTC
    } else {
        TimeZone::system()
    };
    let zoned = at.to_zoned_datetime(tz.clone());
    let today = Timestamp::now().to_zoned_datetime(tz).date();
    if zoned.date() == today {
        zoned.strftime("%H:%M").to_string()
    } else {
        zoned.strftime("%d %b %H:%M").to_string()
    }
}
