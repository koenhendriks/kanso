use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::theme;
use crate::app::state::State;
use crate::domain::Issue;

const MIN_COLUMN_WIDTH: u16 = 24;
const COLUMN_GAP: u16 = 1;
const CARD_HEIGHT: u16 = 4;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let columns = &state.board.columns;
    if columns.is_empty() {
        render_placeholder(frame, area, state);
        return;
    }

    let fit = ((area.width + COLUMN_GAP) / (MIN_COLUMN_WIDTH + COLUMN_GAP)).max(1) as usize;
    let visible = fit.min(columns.len());
    let first = window_start(state.board.col, visible, columns.len());

    let areas = Layout::horizontal(vec![Constraint::Fill(1); visible])
        .spacing(COLUMN_GAP)
        .split(area);
    for (slot, column_area) in areas.iter().enumerate() {
        render_column(
            frame,
            *column_area,
            state,
            first + slot,
            first + slot == first && first > 0,
            slot + 1 == visible && first + visible < columns.len(),
        );
    }
}

/// First index of a window of `visible` items that keeps `cursor` in view.
fn window_start(cursor: usize, visible: usize, total: usize) -> usize {
    if visible == 0 || cursor < visible {
        0
    } else {
        (cursor + 1 - visible).min(total.saturating_sub(visible))
    }
}

fn render_column(
    frame: &mut Frame,
    area: Rect,
    state: &State,
    index: usize,
    more_left: bool,
    more_right: bool,
) {
    let column = &state.board.columns[index];
    let active = index == state.board.col;
    let [header, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);

    let per_page = (body.height / CARD_HEIGHT).max(1) as usize;
    let offset = window_start(column.row, per_page, column.keys.len());
    let hidden_above = offset > 0;
    let hidden_below = offset + per_page < column.keys.len();

    let name_style = if active {
        theme::bold().fg(theme::accent())
    } else {
        theme::bold()
    };
    let mut spans = Vec::new();
    if more_left {
        spans.push(Span::styled("‹ ", theme::muted()));
    }
    spans.push(Span::styled(column.name.clone(), name_style));
    spans.push(Span::styled(
        format!(" {}", column.keys.len()),
        theme::muted(),
    ));
    if hidden_above {
        spans.push(Span::styled(" ↑", theme::muted()));
    }
    if hidden_below {
        spans.push(Span::styled(" ↓", theme::muted()));
    }
    frame.render_widget(Line::from(spans), header);
    if more_right {
        frame.render_widget(Line::styled("›", theme::muted()).right_aligned(), header);
    }

    for (slot, key) in column.keys.iter().enumerate().skip(offset).take(per_page) {
        let Some(issue) = state.issues.get(key) else {
            continue;
        };
        let y = body.y + (slot - offset) as u16 * CARD_HEIGHT;
        let height = CARD_HEIGHT.min(body.bottom().saturating_sub(y));
        if height < 3 {
            break;
        }
        let card_area = Rect { y, height, ..body };
        let selected = slot == column.row;
        let session = state
            .sessions
            .contains_key(key)
            .then(|| state.session_is_live(key));
        render_card(frame, card_area, issue, selected, active, session);
    }
}

/// `session` is `Some(live)` when the ticket has a Claude session.
fn render_card(
    frame: &mut Frame,
    area: Rect,
    issue: &Issue,
    selected: bool,
    active_column: bool,
    session: Option<bool>,
) {
    let focused = selected && active_column;
    let border = if focused {
        Style::new()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD)
    } else if selected {
        theme::selected_border()
    } else {
        theme::border()
    };
    let key_style = if focused {
        theme::bold().fg(theme::accent())
    } else {
        theme::bold()
    };
    let assignee = issue
        .assignee
        .as_ref()
        .map(|a| a.initials())
        .unwrap_or_else(|| "--".into());

    let mut block = Block::bordered()
        .border_type(if focused {
            BorderType::Thick
        } else {
            BorderType::Rounded
        })
        .border_style(border)
        .title(Line::from(Span::styled(
            format!(" {} ", issue.key),
            key_style,
        )))
        .title(
            Line::from(Span::styled(
                format!(" {} ", issue.issue_type),
                theme::issue_type(&issue.issue_type),
            ))
            .right_aligned(),
        )
        .title_bottom(
            Line::from(Span::styled(format!(" {assignee} "), theme::muted())).right_aligned(),
        );
    if let Some(live) = session {
        let style = if live {
            theme::bold().fg(theme::accent())
        } else {
            theme::muted()
        };
        block = block.title_bottom(Line::from(Span::styled(" ◆ ", style)));
    }

    let summary_style = if focused { theme::bold() } else { Style::new() };
    frame.render_widget(
        Paragraph::new(issue.summary.as_str())
            .style(summary_style)
            .wrap(Wrap { trim: true })
            .block(block),
        area,
    );
}

fn render_placeholder(frame: &mut Frame, area: Rect, state: &State) {
    let message = if state.sync.in_flight {
        Line::styled("Loading board…", theme::muted())
    } else if let Some(error) = &state.sync.error {
        Line::styled(
            format!("Could not load the board: {error}"),
            Style::new().fg(theme::error()),
        )
    } else {
        Line::styled("Waiting for the first sync…", theme::muted())
    };
    let [middle] = Layout::vertical([Constraint::Length(1)])
        .flex(ratatui::layout::Flex::Center)
        .areas(area);
    frame.render_widget(
        Paragraph::new(message)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        middle,
    );
}

#[cfg(test)]
mod tests {
    use super::window_start;

    #[test]
    fn window_follows_cursor() {
        assert_eq!(window_start(0, 3, 10), 0);
        assert_eq!(window_start(2, 3, 10), 0);
        assert_eq!(window_start(3, 3, 10), 1);
        assert_eq!(window_start(9, 3, 10), 7);
        assert_eq!(window_start(5, 3, 2), 0);
        assert_eq!(window_start(4, 0, 10), 0);
    }
}
