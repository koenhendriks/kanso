use jiff::civil::Date;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{SPINNER, theme};
use crate::app::outlook_view::{self, ListRow};
use crate::app::state::{Loadable, Outlook, State};
use crate::domain::outlook::{CalendarEvent, ShowAs};

/// Width of the time-range column, wide enough for `12:00 - 13:00`.
const TIME: usize = 15;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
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

    let header = header_line(on.week_start);
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
    frame.render_widget(Paragraph::new(header), head.inner(Margin::new(1, 0)));

    match &on.events {
        Loadable::Loading => {
            let spin = SPINNER[state.spinner % SPINNER.len()];
            note(
                frame,
                body,
                &format!("{spin} Loading this week's calendar…"),
                Style::new().fg(theme::accent()),
            );
        }
        Loadable::Failed(error) => note(
            frame,
            body,
            &format!("⚠ Outlook: {error}"),
            Style::new().fg(theme::error()),
        ),
        Loadable::Ready(_) => agenda(frame, body, state),
    }
}

fn header_line(week_start: Date) -> Vec<Line<'static>> {
    let week_end = outlook_view::week_end(week_start);
    let range = format!(
        "{} {} - {} {}",
        week_start.day(),
        month_name(week_start.month()),
        week_end.day(),
        month_name(week_end.month()),
    );
    let suffix = if outlook_view::this_week() == week_start {
        "  (this week)"
    } else {
        ""
    };
    vec![
        Line::from(vec![
            Span::styled("Outlook  ", theme::bold().fg(theme::accent())),
            Span::styled(range, theme::bold()),
            Span::styled(suffix.to_owned(), theme::muted()),
        ]),
        Line::styled(
            "H/L week   t this week   o open   / filter".to_owned(),
            theme::muted(),
        ),
    ]
}

fn agenda(frame: &mut Frame, area: Rect, state: &State) {
    let rows = outlook_view::rows(state);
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
                lines.push(event_line(event, is_selected));
            }
        }
    }
    let area = area.inner(Margin::new(1, 0));
    let height = usize::from(area.height);
    let offset = (selected_line + 1).saturating_sub(height) as u16;
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), area);
}

fn event_line(event: &CalendarEvent, selected: bool) -> Line<'static> {
    let marker = if selected { " ▸ " } else { "   " };
    let strong = if selected {
        theme::bold().fg(theme::accent())
    } else {
        Style::new().fg(theme::current().text)
    };
    let subject = if event.subject.is_empty() {
        "(no subject)".to_owned()
    } else {
        event.subject.clone()
    };
    let mut spans = vec![
        Span::styled(marker, strong),
        Span::styled(format!("{:<TIME$}", event.time_range()), theme::muted()),
        Span::styled(subject, strong),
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
