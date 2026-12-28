//! Whose calendar to look at (`p` in the Calendar).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::share::fit;
use super::{SPINNER, input, theme};
use crate::app::colleague::choices;
use crate::app::state::{ColleaguePicker, Loadable, State};

pub fn render(frame: &mut Frame, state: &State, picker: &ColleaguePicker) {
    let screen = frame.area();
    let width = (screen.width * 6 / 10).clamp(56.min(screen.width), 80.min(screen.width));
    let height = 16.min(screen.height.saturating_sub(2));
    let rect = super::modal::centered(screen, width, height);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::accent()))
        .title(Line::styled(" A colleague's calendar ", theme::bold()))
        .title_bottom(
            Line::styled(
                " type to search · ↑/↓ pick · ⏎ look · esc cancel ",
                theme::muted(),
            )
            .right_aligned(),
        );
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    let inner = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    let [search_area, status_area, list_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(inner);
    let [prompt_area, input_area] =
        Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(search_area);
    frame.render_widget(
        Span::styled("> ", theme::bold().fg(theme::accent())),
        prompt_area,
    );
    input::render(
        frame,
        input_area,
        &picker.query.0,
        true,
        false,
        "a name or email address",
    );

    let choices = choices(state, picker);
    let status = match picker.found.as_ref().map(|f| &f.people) {
        Some(Loadable::Loading) => Line::styled(
            format!(
                "{} Searching the directory…",
                SPINNER[state.spinner % SPINNER.len()]
            ),
            Style::new().fg(theme::accent()),
        ),
        Some(Loadable::Failed(error)) => {
            Line::styled(format!("⚠ {error}"), Style::new().fg(theme::error()))
        }
        Some(Loadable::Ready(_)) if choices.is_empty() => {
            Line::styled("Nobody found", theme::muted())
        }
        _ => Line::default(),
    };
    frame.render_widget(status, status_area);

    let height = usize::from(list_area.height);
    let skip = (picker.cursor + 1).saturating_sub(height);
    let label_width = usize::from(list_area.width).saturating_sub(4) / 2;
    let detail_width = usize::from(list_area.width).saturating_sub(label_width + 4);
    let lines: Vec<Line> = choices
        .iter()
        .enumerate()
        .skip(skip)
        .take(height)
        .map(|(i, colleague)| {
            let (marker, style) = if i == picker.cursor {
                ("▸ ", theme::bold().fg(theme::accent()))
            } else {
                ("  ", Style::new())
            };
            let label = fit(colleague.person.label(), label_width);
            let pad = " ".repeat(label_width.saturating_sub(label.width()) + 2);
            let detail = if colleague.about.is_empty() {
                &colleague.person.email
            } else {
                &colleague.about
            };
            Line::from(vec![
                Span::styled(marker, style),
                Span::styled(label, style),
                Span::raw(pad),
                Span::styled(fit(detail, detail_width), theme::muted()),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), list_area);
}
