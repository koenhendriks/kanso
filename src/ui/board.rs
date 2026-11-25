use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::theme;
use crate::app::state::{ColumnView, State};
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
    let shown = &columns[first..first + visible];
    let top_lane = state
        .board
        .lanes
        .then(|| top_lane_height(shown, area.height));

    let areas = Layout::horizontal(vec![Constraint::Fill(1); visible])
        .spacing(COLUMN_GAP)
        .split(area);
    for (slot, column_area) in areas.iter().enumerate() {
        render_column(
            frame,
            *column_area,
            state,
            first + slot,
            (
                slot == 0 && first > 0,
                slot + 1 == visible && first + visible < columns.len(),
            ),
            top_lane,
        );
    }

    if let Some(top) = top_lane {
        let unassigned: usize = columns.iter().map(|c| c.keys.len() - c.split).sum();
        let y = area.y + 1 + top;
        if y < area.bottom() {
            render_divider(
                frame,
                Rect {
                    y,
                    height: 1,
                    ..area
                },
                unassigned,
            );
        }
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

/// Rows for the top lane, shared by all columns so the divider is one
/// straight line. It gets what its fullest column needs, but never so much
/// that a non-empty unassigned lane is pushed below the bottom of the screen.
fn top_lane_height(columns: &[ColumnView], height: u16) -> u16 {
    let available = height.saturating_sub(2); // column header + divider
    let rows = |cards: usize| {
        u16::try_from(cards)
            .unwrap_or(u16::MAX)
            .saturating_mul(CARD_HEIGHT)
    };
    let top = rows(columns.iter().map(|c| c.split).max().unwrap_or(0));
    let bottom = rows(
        columns
            .iter()
            .map(|c| c.keys.len() - c.split)
            .max()
            .unwrap_or(0),
    );
    if top.saturating_add(bottom) <= available {
        return top;
    }
    let squeezed = top.min(available.saturating_sub(bottom).max(available / 2));
    // Whole cards only, so the divider sits directly under the last card.
    squeezed - squeezed % CARD_HEIGHT
}

fn render_divider(frame: &mut Frame, area: Rect, unassigned: usize) {
    let label = format!(" Unassigned {unassigned} ");
    let used = 2 + label.chars().count();
    frame.render_widget(
        Line::from(vec![
            Span::styled("──", theme::border()),
            Span::styled(label, theme::muted()),
            Span::styled(
                "─".repeat(usize::from(area.width).saturating_sub(used)),
                theme::border(),
            ),
        ]),
        area,
    );
}

fn render_column(
    frame: &mut Frame,
    area: Rect,
    state: &State,
    index: usize,
    (more_left, more_right): (bool, bool),
    top_lane: Option<u16>,
) {
    let column = &state.board.columns[index];
    let active = index == state.board.col;
    let [header, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);

    let len = column.keys.len();
    let (hidden_above, hidden_below) = match top_lane {
        None => render_cards(frame, body, state, column, 0..len, active),
        Some(top) => {
            let top_rect = Rect {
                height: top.min(body.height),
                ..body
            };
            let bottom_y = (body.y + top + 1).min(body.bottom());
            let bottom_rect = Rect {
                y: bottom_y,
                height: body.bottom() - bottom_y,
                ..body
            };
            let mine = render_cards(frame, top_rect, state, column, 0..column.split, active);
            let unassigned =
                render_cards(frame, bottom_rect, state, column, column.split..len, active);
            (mine.0 || unassigned.0, mine.1 || unassigned.1)
        }
    };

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
    spans.push(Span::styled(format!(" {len}"), theme::muted()));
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
}

/// Draws the cards `range` of the column into `area`, scrolled so the
/// selected card is visible when it is in this range. Returns whether cards
/// are hidden above and below.
fn render_cards(
    frame: &mut Frame,
    area: Rect,
    state: &State,
    column: &ColumnView,
    range: Range<usize>,
    active: bool,
) -> (bool, bool) {
    let keys = &column.keys[range.clone()];
    if area.height < 3 {
        return (false, !keys.is_empty());
    }
    let per_page = (area.height / CARD_HEIGHT).max(1) as usize;
    let cursor = column
        .row
        .checked_sub(range.start)
        .filter(|row| *row < keys.len())
        .unwrap_or(0);
    let offset = window_start(cursor, per_page, keys.len());

    for (i, key) in keys.iter().enumerate().skip(offset).take(per_page) {
        let Some(issue) = state.issues.get(key) else {
            continue;
        };
        let y = area.y + (i - offset) as u16 * CARD_HEIGHT;
        let height = CARD_HEIGHT.min(area.bottom().saturating_sub(y));
        if height < 3 {
            break;
        }
        let selected = range.start + i == column.row;
        let session = state
            .sessions
            .contains_key(key)
            .then(|| state.session_is_live(key));
        render_card(
            frame,
            Rect { y, height, ..area },
            issue,
            selected,
            active,
            session,
        );
    }
    (offset > 0, offset + per_page < keys.len())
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
    use super::*;

    fn column(mine: usize, unassigned: usize) -> ColumnView {
        ColumnView {
            name: "c".into(),
            keys: (0..mine + unassigned)
                .map(|i| format!("K-{i}").as_str().into())
                .collect(),
            split: mine,
            row: 0,
        }
    }

    #[test]
    fn top_lane_fits_content_when_there_is_room() {
        // 30 rows: 28 for cards after header and divider.
        assert_eq!(top_lane_height(&[column(2, 1), column(1, 3)], 30), 8);
        assert_eq!(top_lane_height(&[column(0, 2)], 30), 0);
    }

    #[test]
    fn crowded_top_lane_leaves_room_for_unassigned() {
        // 22 rows for cards; 10 of mine need 40, 2 unassigned need 8.
        assert_eq!(top_lane_height(&[column(10, 2)], 24), 12);
        // Both lanes overflowing: top gets about half, in whole cards.
        assert_eq!(top_lane_height(&[column(10, 10)], 24), 8);
    }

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
