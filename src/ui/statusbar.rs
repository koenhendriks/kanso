use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{SPINNER, theme};
use crate::app::state::{Mode, State, View};

/// Shortcuts on the left, always: when the line is too narrow they are cut
/// off at the end rather than dropped. Notices and sync state sit on the right.
pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let hints = match (state.view, state.mode()) {
        (View::Board, Mode::Board) => {
            " ⏎ menu  c/C claude  O mr  w worktree  o browser  p preview  m scope  S team/all  u/b fold  r refresh  q quit"
        }
        (View::Board, Mode::Detail) => {
            " j/k scroll  l threads  c/C claude  w worktree  o browser  O mr  esc back"
        }
        _ => {
            " j/k move  ⏎ panel  c/C claude  d desc  t threads  \\ ticket  p by project  o browser  r refresh  q quit"
        }
    };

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

    frame.render_widget(Line::styled(hints, theme::muted()), left_area);
    frame.render_widget(right.right_aligned(), right_area);
}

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
        Span::styled(state.scope.label(), theme::bold()),
        Span::styled(
            format!(" · {} issues", state.visible_issue_count()),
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
