use std::collections::HashMap;

use jiff::civil::Date;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::thread::{self, BodyLayout};
use super::{SPINNER, theme};
use crate::app::outlook_view::{self, ListRow};
use crate::app::state::{Loadable, Outlook, OutlookOn, OutlookPane, State};
use crate::domain::outlook::{CalendarEvent, ShowAs};

/// Width of the time-range column, wide enough for `12:00 - 13:00`.
const TIME: usize = 15;
/// From this width on, an open meeting shows beside the agenda.
const SIDE_BY_SIDE: u16 = 110;

thread_local! {
    /// What only the render knows, for `Msg::Drawn`: how far the open
    /// meeting's description is scrolled, clamped to its length.
    static SCROLL: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

pub fn take_scroll() -> Option<u16> {
    SCROLL.take()
}

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    render_at(frame, area, state, jiff::Timestamp::now());
}

/// [`render`] as of `now`, which places the line marking the present.
pub(super) fn render_at(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) {
    let on = match &state.outlook {
        Outlook::Off => {
            return note(
                frame,
                area,
                "Outlook is not set up. Run kanso outlook login.",
                theme::muted(),
            );
        }
        Outlook::Broken(error) => {
            return note(
                frame,
                area,
                &format!("⚠ Outlook: {error}"),
                Style::new().fg(theme::error()),
            );
        }
        Outlook::On(on) => on,
    };

    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
    frame.render_widget(
        Paragraph::new(header_line(state, on)),
        head.inner(Margin::new(1, 0)),
    );

    let spin = SPINNER[state.spinner % SPINNER.len()];
    match on.shown() {
        Some(Loadable::Ready(_)) => {}
        Some(Loadable::Failed(error)) if !on.fetching.contains(&on.week_start) => {
            return note(
                frame,
                body,
                &format!("⚠ Outlook: {error}"),
                Style::new().fg(theme::error()),
            );
        }
        _ => {
            return note(
                frame,
                body,
                &format!("{spin} Loading the calendar…"),
                Style::new().fg(theme::accent()),
            );
        }
    }
    let open = match state.outlook_view.pane {
        OutlookPane::Event { scroll } => outlook_view::selected(state).map(|e| (e, scroll)),
        OutlookPane::List => None,
    };
    match open {
        Some((event, scroll)) if body.width >= SIDE_BY_SIDE => {
            let [list, panel] =
                Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                    .areas(body);
            agenda(frame, list, state, now);
            detail(frame, panel, event, scroll);
        }
        Some((event, scroll)) => detail(frame, body, event, scroll),
        None => agenda(frame, body, state, now),
    }
}

fn header_line(state: &State, on: &OutlookOn) -> Line<'static> {
    let week_start = on.week_start;
    let week_end = outlook_view::week_end(week_start);
    let range = format!(
        "{} {} - {} {}",
        week_start.day(),
        month_name(week_start.month()),
        week_end.day(),
        month_name(week_end.month()),
    );
    let mut spans = vec![
        Span::styled("Outlook  ", theme::bold().fg(theme::accent())),
        Span::styled(range, theme::bold()),
    ];
    if outlook_view::this_week() == week_start {
        spans.push(Span::styled("  this week", theme::muted()));
    }
    if on.fetching.contains(&week_start) {
        let spin = SPINNER[state.spinner % SPINNER.len()];
        spans.push(Span::styled(
            format!("  {spin} updating"),
            Style::new().fg(theme::accent()),
        ));
    } else if let Some(Loadable::Ready(week)) = on.shown() {
        spans.push(Span::styled(
            format!("  updated {}", thread::format_clock(week.at)),
            theme::muted(),
        ));
    }
    Line::from(spans)
}

fn agenda(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) {
    let rows = outlook_view::rows_at(state, now);
    if rows.is_empty() {
        if let Some(text) = super::no_match(&state.outlook_view.filter) {
            return note(frame, area, &text, theme::muted());
        }
        return note(frame, area, "No meetings this week.", theme::muted());
    }
    let selected = state.outlook_view.selected.as_deref();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut selected_line = 0;
    for row in &rows {
        match row {
            ListRow::Day(day) => {
                if !lines.is_empty() {
                    lines.push(Line::default());
                }
                lines.push(Line::styled(day_header(*day), theme::bold()));
            }
            ListRow::Event(event) => {
                let is_selected = selected == Some(event.id.as_str());
                if is_selected {
                    selected_line = lines.len();
                }
                lines.push(event_line(event, is_selected, now));
            }
            ListRow::Now(at) => {
                lines.push(now_marker(*at, area.width.saturating_sub(2)));
            }
        }
    }
    let area = area.inner(Margin::new(1, 0));
    let height = usize::from(area.height);
    let offset = (selected_line + 1).saturating_sub(height) as u16;
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), area);
}

/// The open meeting: when and where, how it shows, whether it is online,
/// then its description through the shared Markdown renderer.
fn detail(frame: &mut Frame, area: Rect, event: &CalendarEvent, scroll: u16) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::accent()))
        .title(Span::styled(
            format!(" {} ", subject(event)),
            theme::bold().fg(theme::accent()),
        ));
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);

    let field = |name: &str, value: Span<'static>| {
        Line::from(vec![
            Span::styled(format!("{name:<10}"), theme::muted()),
            value,
        ])
    };
    let mut lines = vec![field(
        "When",
        Span::raw(format!(
            "{}, {}",
            day_header(event.day()),
            event.time_range()
        )),
    )];
    if let Some(location) = &event.location {
        lines.push(field("Where", Span::raw(location.clone())));
    }
    lines.push(field(
        "Shows as",
        match status_tag(event) {
            Some((label, color)) => Span::styled(label, Style::new().fg(color)),
            None => Span::raw(event.status.label()),
        },
    ));
    if event.cancelled {
        lines.push(field(
            "Status",
            Span::styled("cancelled", Style::new().fg(theme::error())),
        ));
    }
    if event.online_join_url.is_some() {
        lines.push(field(
            "Online",
            Span::styled("Teams meeting, J joins", Style::new().fg(theme::accent())),
        ));
    }
    lines.push(Line::default());
    if event.body.trim().is_empty() {
        lines.push(Line::styled("No description.", theme::muted()));
    } else {
        let mut placed = Vec::new();
        // A feed's description is plain text, so it holds no images to fetch.
        thread::markdown_body(
            &event.body,
            BodyLayout {
                inner_width: inner.width,
                max_rows: thread::DESCRIPTION_IMAGE_ROWS,
                indent: "",
            },
            (&HashMap::new(), 0),
            |_, _| false,
            &mut lines,
            &mut placed,
        );
    }
    let rows = thread::wrapped_rows(&lines, inner.width);
    let scroll = scroll.min(rows.saturating_sub(inner.height));
    SCROLL.set(Some(scroll));
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        inner,
    );
}

fn subject(event: &CalendarEvent) -> String {
    if event.subject.is_empty() {
        "(no subject)".to_owned()
    } else {
        event.subject.clone()
    }
}

/// `   11:17 ─────────`: where the present falls among today's events.
fn now_marker(at: jiff::Timestamp, width: u16) -> Line<'static> {
    let red = Style::new().fg(theme::current().red);
    let clock = thread::format_clock(at);
    let rule = usize::from(width).saturating_sub(3 + TIME);
    Line::from(vec![
        Span::styled(" ● ", red),
        Span::styled(
            format!("{clock:<TIME$}"),
            red.add_modifier(ratatui::style::Modifier::BOLD),
        ),
        Span::styled("─".repeat(rule), red),
    ])
}

fn event_line(event: &CalendarEvent, selected: bool, now: jiff::Timestamp) -> Line<'static> {
    let marker = if selected { " ▸ " } else { "   " };
    let strong = if selected {
        theme::bold().fg(theme::accent())
    } else {
        Style::new().fg(theme::current().text)
    };
    let mut spans = vec![
        Span::styled(marker, strong),
        Span::styled(
            format!("{:<TIME$}", event.time_range()),
            if event.is_on_at(now) {
                theme::bold().fg(theme::current().red)
            } else {
                theme::muted()
            },
        ),
        Span::styled(subject(event), strong),
    ];
    if let Some(location) = &event.location {
        spans.push(Span::styled(format!("  @ {location}"), theme::muted()));
    }
    if event.online_join_url.is_some() {
        spans.push(Span::styled("  (online)", Style::new().fg(theme::accent())));
    }
    if let Some(tag) = status_tag(event) {
        spans.push(Span::styled(
            format!("  [{}]", tag.0),
            Style::new().fg(tag.1),
        ));
    }
    if event.cancelled {
        spans.push(Span::styled(
            "  [cancelled]".to_owned(),
            Style::new().fg(theme::error()),
        ));
    }
    Line::from(spans)
}

/// The busy status as a short tag and its color, left off for the plain
/// `busy` case that most meetings carry.
fn status_tag(event: &CalendarEvent) -> Option<(&'static str, ratatui::style::Color)> {
    let theme = theme::current();
    match event.status {
        ShowAs::Busy => None,
        ShowAs::Free => Some((event.status.label(), theme.dim)),
        ShowAs::Tentative => Some((event.status.label(), theme.blue)),
        ShowAs::OutOfOffice => Some((event.status.label(), theme.magenta)),
    }
}

fn day_header(day: Date) -> String {
    let today = outlook_view::today();
    let suffix = if day == today { "  (today)" } else { "" };
    format!(
        "{} {} {}{suffix}",
        weekday_name(day),
        day.day(),
        month_name(day.month()),
    )
}

fn weekday_name(day: Date) -> &'static str {
    use jiff::civil::Weekday::*;
    match day.weekday() {
        Monday => "Monday",
        Tuesday => "Tuesday",
        Wednesday => "Wednesday",
        Thursday => "Thursday",
        Friday => "Friday",
        Saturday => "Saturday",
        Sunday => "Sunday",
    }
}

fn month_name(month: i8) -> &'static str {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    NAMES
        .get((month - 1).clamp(0, 11) as usize)
        .copied()
        .unwrap_or("")
}

fn note(frame: &mut Frame, area: Rect, text: &str, style: Style) {
    let lines = vec![
        Line::styled("Outlook", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(text.to_owned(), style),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
