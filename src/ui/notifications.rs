//! The Notifications view: what Kanso showed on the desktop, newest first,
//! in a box per day.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use super::{sections, theme, thread};
use crate::app::notifications_view::{cursor, is_new, offers_mark_all, on_mark_all, rows};
use crate::app::state::State;
use crate::domain::notify::Sent;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    render_at(frame, area, state, jiff::Timestamp::now());
}

pub fn render_at(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) {
    let rows = rows(state);
    if rows.is_empty() {
        let text = super::no_match(&state.notifications.filter).unwrap_or_else(|| {
            "No notifications yet. Each one Kanso shows on the desktop is kept here.".to_owned()
        });
        return message(frame, area, &text);
    }
    let cursor = cursor(state, &rows);
    let mut area = area.inner(ratatui::layout::Margin::new(1, 0));
    if offers_mark_all(state) {
        let [top, list] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        let new = rows.iter().filter(|sent| is_new(state, sent)).count();
        frame.render_widget(mark_all(on_mark_all(state), new), top);
        area = list;
    }
    let today = thread::local(now).date();
    let label_width = rows
        .iter()
        .map(|sent| sent.kind.label().width())
        .max()
        .unwrap_or(0);

    let mut boxes: Vec<sections::Section> = Vec::new();
    let mut days = Vec::new();
    let mut selected: Option<(usize, usize)> = None;
    for (index, sent) in rows.iter().enumerate() {
        let day = thread::local(sent.at).date();
        if days.last() != Some(&day) {
            days.push(day);
            boxes.push(sections::Section {
                title: thread::format_day(day, today),
                count: Some(
                    rows.iter()
                        .filter(|s| thread::local(s.at).date() == day)
                        .count(),
                ),
                lines: Vec::new(),
                active: false,
            });
        }
        let at = boxes.len() - 1;
        if cursor == Some(index) {
            selected = Some((at, boxes[at].lines.len()));
        }
        let new = is_new(state, sent);
        boxes[at]
            .lines
            .push(row(sent, cursor == Some(index), new, label_width));
    }
    if let Some((at, _)) = selected {
        boxes[at].active = true;
    }
    let (lines, starts) = sections::boxed(boxes, area.width);
    let selected_line = selected.map_or(0, |(at, line)| starts[at] + line);
    // Keep the box's bottom edge in view under the selected row.
    let offset = (selected_line + 2).saturating_sub(usize::from(area.height));
    frame.render_widget(
        Paragraph::new(lines).scroll((u16::try_from(offset).unwrap_or(u16::MAX), 0)),
        area,
    );
}

/// Indented by the width of a box's border, to line up with the rows below.
fn mark_all(selected: bool, new: usize) -> Line<'static> {
    let (marker, title) = if selected {
        ("  ▸ ", theme::bold().fg(theme::accent()))
    } else {
        ("    ", theme::bold())
    };
    let mut spans = vec![
        Span::styled(marker, Style::new().fg(theme::accent())),
        Span::styled("Mark all as read", title),
    ];
    if new > 0 {
        spans.push(Span::styled(format!("  {new} new"), theme::muted()));
    }
    Line::from(spans)
}

/// ` ▸ 14:07  ● pipeline failed  Pipeline failed: storefront!482  Export invoices`
fn row(sent: &Sent, selected: bool, new: bool, label_width: usize) -> Line<'static> {
    let current = theme::current();
    let marker = if selected { " ▸ " } else { "   " };
    let title = if selected {
        theme::bold().fg(theme::accent())
    } else {
        theme::bold()
    };
    let kind = if sent.urgent {
        Style::new().fg(theme::error())
    } else {
        Style::new().fg(theme::accent())
    };
    let label = sent.kind.label();
    let pad = " ".repeat(label_width.saturating_sub(label.width()));
    let mut spans = vec![
        Span::styled(marker, Style::new().fg(theme::accent())),
        Span::styled(
            thread::local(sent.at).strftime("%H:%M").to_string(),
            theme::muted(),
        ),
        Span::styled(
            if new { " ● " } else { "   " },
            Style::new().fg(current.blue),
        ),
        Span::styled(format!("{label}{pad}  "), kind),
        Span::styled(sent.title.clone(), title),
    ];
    if !sent.body.trim().is_empty() {
        spans.push(Span::styled(
            format!(
                "  {}",
                sent.body.split_whitespace().collect::<Vec<_>>().join(" ")
            ),
            theme::muted(),
        ));
    }
    Line::from(spans)
}

fn message(frame: &mut Frame, area: Rect, text: &str) {
    let lines = vec![
        Line::styled("Notifications", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(text.to_owned(), theme::muted()),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
