use std::collections::HashMap;

use jiff::civil::Date;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::thread::{self, BodyLayout};
use super::{SPINNER, theme};
use crate::app::colleague;
use crate::app::outlook_view::{self, ListRow};

thread_local! {
    /// Where the selected meeting was drawn, for its menu to drop down from.
    static ANCHOR: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
}

pub fn take_anchor() -> Option<Rect> {
    ANCHOR.take()
}

pub(super) fn set_anchor(rect: Rect) {
    ANCHOR.set(Some(rect));
}
use crate::app::state::{Loadable, Outlook, OutlookLayout, OutlookOn, OutlookPane, State};
use crate::domain::outlook::{CalendarEvent, Response, Sharing, ShowAs};

/// Width of the time-range column, wide enough for `12:00 - 13:00`.
const TIME: usize = 15;
/// From this width on, an open meeting shows beside the agenda.
const SIDE_BY_SIDE: u16 = 110;
/// The same beside the grid, whose days need the room.
const SIDE_BY_SIDE_GRID: u16 = 160;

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
                "The calendar is not set up. Run kanso mail login, or kanso outlook login for a feed.",
                theme::muted(),
            );
        }
        Outlook::Broken(error) => {
            return note(
                frame,
                area,
                &format!("⚠ Calendar: {error}"),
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
        Some(Loadable::Failed(error)) if !on.updating() => {
            return note(
                frame,
                body,
                &format!("⚠ Calendar: {error}"),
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
    let grid = state.outlook_view.layout == OutlookLayout::Grid;
    let (beside_from, week_share) = if grid {
        (SIDE_BY_SIDE_GRID, 62)
    } else {
        (SIDE_BY_SIDE, 45)
    };
    match open {
        Some((event, scroll)) if body.width >= beside_from => {
            let [list, panel] = Layout::horizontal([
                Constraint::Percentage(week_share),
                Constraint::Percentage(100 - week_share),
            ])
            .areas(body);
            week(frame, list, state, now);
            detail(frame, panel, state, event, scroll);
        }
        Some((event, scroll)) => detail(frame, body, state, event, scroll),
        None => week(frame, body, state, now),
    }
}

fn week(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) {
    match state.outlook_view.layout {
        OutlookLayout::Agenda => agenda(frame, area, state, now),
        OutlookLayout::Grid => {
            if outlook_view::shown_events(state).is_empty()
                && let Some(text) = super::no_match(&state.outlook_view.filter)
            {
                return note(frame, area, &text, theme::muted());
            }
            super::outlook_grid::render(frame, area.inner(Margin::new(1, 0)), state, now);
        }
    }
}

fn header_line(state: &State, on: &OutlookOn) -> Line<'static> {
    let week_start = on.week();
    let week_end = outlook_view::week_end(week_start);
    let range = format!(
        "{} {} - {} {}",
        week_start.day(),
        month_name(week_start.month()),
        week_end.day(),
        month_name(week_end.month()),
    );
    let mut spans = vec![
        Span::styled("Calendar  ", theme::bold().fg(theme::accent())),
        Span::styled(range, theme::bold()),
    ];
    if let Some(colleague) = &on.colleague {
        let name = format!(" {} ", colleague.who.person.label());
        let style = theme::bold().fg(theme::on_accent()).bg(theme::accent());
        spans.splice(1..1, [Span::styled(name, style), Span::raw("  ")]);
        if colleague.sharing == Some(Sharing::FreeBusy) {
            spans.push(Span::styled("  shares only when busy", theme::muted()));
        }
    }
    if outlook_view::this_week() == week_start {
        spans.push(Span::styled("  this week", theme::muted()));
    }
    if on.updating() {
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
    let width = area.width.saturating_sub(2);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut selected_line = None;
    // Meetings under way share a box, its top border carrying the time.
    let mut boxed = false;
    for row in &rows {
        let on = matches!(row, ListRow::Event(event) if event.is_on_at(now));
        if boxed && !on {
            lines.push(box_bottom(width));
        } else if on && !boxed {
            lines.push(box_top(now, width));
        }
        boxed = on;
        match row {
            ListRow::Day(day) => {
                if !lines.is_empty() {
                    lines.push(Line::default());
                }
                lines.push(Line::styled(day_header(*day), theme::bold()));
            }
            ListRow::Event(event) => {
                let is_selected = selected == Some(event.id.as_str());
                let line = event_line(event, is_selected, now);
                if is_selected {
                    // Its box's bottom border in sight too.
                    selected_line = Some(lines.len() + usize::from(on));
                }
                lines.push(if on { in_box(line, width) } else { line });
            }
            ListRow::Now(at) => lines.push(now_marker(*at, width)),
        }
    }
    if boxed {
        lines.push(box_bottom(width));
    }
    let area = area.inner(Margin::new(1, 0));
    let height = usize::from(area.height);
    let offset = (selected_line.unwrap_or(0) + 1).saturating_sub(height) as u16;
    if let Some(row) = selected_line.and_then(|line| (line as u16).checked_sub(offset))
        && row < area.height
    {
        set_anchor(Rect::new(area.x, area.y + row, area.width, 1));
    }
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), area);
}

/// The open meeting: when and where, how it shows, whether it is online,
/// then its description through the shared Markdown renderer.
fn detail(frame: &mut Frame, area: Rect, state: &State, event: &CalendarEvent, scroll: u16) {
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
    let mut placed = Vec::new();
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
    let meeting = &event.meeting;
    if let Some(organizer) = &meeting.organizer
        && meeting.response != Response::Organizer
    {
        lines.push(field("Organizer", Span::raw(organizer.label().to_owned())));
    }
    if colleague::find(state, &event.id).is_some() {
        if let Some((label, style)) = answer_tag(meeting.response) {
            lines.push(field("Answer", Span::styled(label, style)));
        }
        if meeting.uid.is_some() {
            let (label, style) = colleague::my_response(state, event)
                .and_then(answer_tag)
                .unwrap_or(("not in your calendar", theme::muted()));
            let mut line = field("You", Span::styled(label, style));
            if colleague::invitation(state, &event.id).is_ok() {
                line.push_span(Span::styled("  x answers", theme::muted()));
            }
            lines.push(line);
        }
    } else if let Some((label, style)) = answer_tag(meeting.response) {
        let hint = if meeting.answerable() && !event.cancelled {
            "  x answers"
        } else {
            ""
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{:<10}", "You"), theme::muted()),
            Span::styled(label, style),
            Span::styled(hint, theme::muted()),
        ]));
    }
    if !meeting.attendees.is_empty() {
        let answered = |r: Response| meeting.attendees.iter().filter(|a| a.response == r).count();
        lines.push(field(
            "Invited",
            Span::raw(format!(
                "{}: {} accepted, {} tentative, {} declined",
                meeting.attendees.len(),
                answered(Response::Accepted),
                answered(Response::Tentative),
                answered(Response::Declined),
            )),
        ));
        for attendee in &meeting.attendees {
            let (mark, style) = match attendee.response {
                Response::Accepted => ("✓", Style::new().fg(theme::current().green)),
                Response::Tentative => ("?", Style::new().fg(theme::current().blue)),
                Response::Declined => ("✗", Style::new().fg(theme::error())),
                Response::Organizer => ("★", Style::new().fg(theme::accent())),
                _ => ("·", theme::muted()),
            };
            let optional = if attendee.required { "" } else { "  optional" };
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(10)),
                Span::styled(format!("{mark} "), style),
                Span::raw(attendee.person.label().to_owned()),
                Span::styled(optional, theme::muted()),
            ]));
        }
    }
    lines.push(Line::default());
    if event.body.trim().is_empty() {
        lines.push(Line::styled("No description.", theme::muted()));
    } else {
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
    let above = thread::rows_above(&lines, &placed, inner.width);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        inner,
    );
    // The description's links, drawn as their labels.
    thread::draw_images(frame, inner, &placed, &above, scroll);
}

fn subject(event: &CalendarEvent) -> String {
    if event.subject.is_empty() {
        "(no subject)".to_owned()
    } else {
        event.subject.clone()
    }
}

fn now_style() -> Style {
    Style::new().fg(theme::current().red)
}

/// `╭─ 11:17 ───╮` over the meetings under way.
fn box_top(at: jiff::Timestamp, width: u16) -> Line<'static> {
    let label = format!("─ {} ", thread::format_clock(at));
    let rule = usize::from(width).saturating_sub(2 + label.chars().count());
    Line::from(vec![
        Span::styled("╭", now_style()),
        Span::styled(
            label,
            now_style().add_modifier(ratatui::style::Modifier::BOLD),
        ),
        Span::styled(format!("{}╮", "─".repeat(rule)), now_style()),
    ])
}

fn box_bottom(width: u16) -> Line<'static> {
    let rule = usize::from(width).saturating_sub(2);
    Line::styled(format!("╰{}╯", "─".repeat(rule)), now_style())
}

/// An event row between the box's sides: its marker's leading space gives
/// way to the left side, so the columns stay where the other rows have them,
/// and the text is cut to fit before the right side.
fn in_box(line: Line<'static>, width: u16) -> Line<'static> {
    let room = usize::from(width).saturating_sub(2);
    let mut spans = vec![Span::styled("│", now_style())];
    let mut used = 0;
    let mut first = true;
    for span in line.spans {
        let mut text = String::new();
        for c in span.content.chars() {
            if std::mem::take(&mut first) && c == ' ' {
                continue;
            }
            let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
            if used + w > room {
                break;
            }
            used += w;
            text.push(c);
        }
        spans.push(Span::styled(text, span.style));
    }
    spans.push(Span::raw(" ".repeat(room - used)));
    spans.push(Span::styled("│", now_style()));
    Line::from(spans)
}

/// `   11:17 ─────────`: where the present falls among today's events, when
/// no meeting is under way.
fn now_marker(at: jiff::Timestamp, width: u16) -> Line<'static> {
    let red = now_style();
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
    // Only what asks for attention: an invitation not yet answered, or one
    // answered other than yes.
    if let Some((label, style)) = answer_tag(event.meeting.response)
        && !matches!(
            event.meeting.response,
            Response::Accepted | Response::Organizer
        )
    {
        spans.push(Span::styled(format!("  [{label}]"), style));
    }
    Line::from(spans)
}

/// My answer to a meeting, as a word and its color; none from a feed.
fn answer_tag(response: Response) -> Option<(&'static str, Style)> {
    let theme = theme::current();
    let style = match response {
        Response::Unknown => return None,
        Response::Organizer => theme::muted(),
        Response::Accepted => Style::new().fg(theme.green),
        Response::Tentative => Style::new().fg(theme.blue),
        Response::Declined => Style::new().fg(theme::error()),
        Response::NotResponded => theme::bold().fg(theme.accent),
    };
    Some((response.label(), style))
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
        Line::styled("Calendar", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(text.to_owned(), style),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
