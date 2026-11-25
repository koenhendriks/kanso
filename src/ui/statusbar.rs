use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{SPINNER, theme};
use crate::app::state::{Mode, State};

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let board_name = state.layout.as_ref().map_or("kanso", |l| l.name.as_str());
    let mut left = vec![
        Span::styled(
            format!(" {board_name} "),
            Style::new().fg(theme::on_accent()).bg(theme::accent()),
        ),
        Span::raw(" "),
    ];
    if let Some((sprint, warning)) = state.sprint_label() {
        let style = if warning {
            Style::new().fg(theme::error())
        } else {
            theme::bold()
        };
        left.push(Span::styled(sprint, style));
        left.push(Span::styled(" · ", theme::muted()));
    }
    left.extend([
        Span::styled(state.scope.label(), theme::bold()),
        Span::styled(
            format!(" · {} issues", state.visible_issue_count()),
            theme::muted(),
        ),
    ]);

    let sync = sync_line(state);
    let sync_width = (sync.width() as u16).min(area.width * 2 / 3);
    let [left_area, right_area] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(sync_width)]).areas(area);

    let used: usize = left.iter().map(Span::width).sum();
    if let Some(notice) = &state.notice {
        let style = if notice.error {
            Style::new().fg(theme::error())
        } else {
            Style::new().fg(theme::accent())
        };
        left.push(Span::styled(format!("  {}", notice.text), style));
    } else {
        let hints = match state.mode {
            Mode::Board => {
                "  ⏎ open  c claude  w worktree  o browser  p preview  m scope  S team/all  u/b fold  r refresh  q quit"
            }
            Mode::Detail => "",
        };
        if used + hints.chars().count() + 1 < left_area.width as usize {
            left.push(Span::styled(hints, theme::muted()));
        }
    }

    frame.render_widget(Line::from(left), left_area);
    frame.render_widget(sync.right_aligned(), right_area);
}

fn sync_line(state: &State) -> Line<'static> {
    let sync = &state.sync;
    if sync.in_flight {
        let frame = SPINNER[state.spinner % SPINNER.len()];
        return Line::styled(format!(" {frame} syncing "), theme::muted());
    }
    let age = sync.last_ok.map(|at| {
        let label = if sync.from_cache { "cached" } else { "synced" };
        format!("{label} {}", format_time(at))
    });
    match (&sync.error, age) {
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
