use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{mr, theme};
use crate::app::state::{ColumnView, Lane, LaneKind, State};
use crate::domain::{Issue, MergeRequest};

const MIN_COLUMN_WIDTH: u16 = 24;
const COLUMN_GAP: u16 = 1;
const CARD_HEIGHT: u16 = 4;

/// Returns where the focused card was drawn, for anchoring its menu.
pub fn render(frame: &mut Frame, area: Rect, state: &State) -> Option<Rect> {
    let columns = &state.board.columns;
    if columns.is_empty() {
        render_placeholder(frame, area, state);
        return None;
    }

    let fit = ((area.width + COLUMN_GAP) / (MIN_COLUMN_WIDTH + COLUMN_GAP)).max(1) as usize;
    let visible = fit.min(columns.len());
    let first = window_start(state.board.col, visible, columns.len());
    let lanes = &state.board.lanes;
    let shown = &columns[first..first + visible];
    let heights = lane_heights(lanes, shown, area.height, current_lane(state));

    let areas = Layout::horizontal(vec![Constraint::Fill(1); visible])
        .spacing(COLUMN_GAP)
        .split(area);
    let mut focused = None;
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
            &heights,
            &mut focused,
        );
    }

    // Under the column names; every lane but the main one starts with its
    // title line.
    let selected = state.board.selected_lane().map(|lane| lane.id.as_str());
    let mut y = area.y + 1;
    for (index, (lane, height)) in lanes.iter().zip(&heights).enumerate() {
        if y >= area.bottom() {
            break;
        }
        if lane.titled() {
            render_divider(
                frame,
                Rect {
                    y,
                    height: 1,
                    ..area
                },
                lane,
                selected == Some(lane.id.as_str()),
            );
            // What each column cannot show of this lane, on its stretch of
            // the divider, so a squeezed lane does not look complete.
            for (column, column_area) in shown.iter().zip(areas.iter()) {
                let hidden = column
                    .lane_range(index)
                    .len()
                    .saturating_sub(usize::from(*height / CARD_HEIGHT));
                if hidden > 0 {
                    let mark = Line::styled(format!(" +{hidden} more "), theme::muted());
                    frame.render_widget(
                        mark.right_aligned(),
                        Rect {
                            y,
                            height: 1,
                            ..*column_area
                        },
                    );
                }
            }
            y += 1;
        }
        y += height;
    }
    focused
}

/// The lane the cursor is in: its title, or the lane of the selected card.
fn current_lane(state: &State) -> Option<usize> {
    let board = &state.board;
    if let Some(lane) = board.selected_lane() {
        return board.lanes.iter().position(|l| l.id == lane.id);
    }
    let column = board.columns.get(board.col)?;
    (0..board.lanes.len()).find(|lane| column.lane_range(*lane).contains(&column.row))
}

/// First index of a window of `visible` items that keeps `cursor` in view.
fn window_start(cursor: usize, visible: usize, total: usize) -> usize {
    if visible == 0 || cursor < visible {
        0
    } else {
        (cursor + 1 - visible).min(total.saturating_sub(visible))
    }
}

/// Rows per lane, shared by all columns so every divider is one straight
/// line. Each lane gets what its fullest column needs when that fits.
/// Otherwise every lane with cards keeps one row of them, the lane the
/// cursor is in (`current`) then gets what it needs, and what is left goes
/// round robin, so no lane is pushed off screen by a long one above it.
fn lane_heights(
    lanes: &[Lane],
    columns: &[ColumnView],
    height: u16,
    current: Option<usize>,
) -> Vec<u16> {
    let dividers = lanes.iter().filter(|lane| lane.titled()).count() as u16;
    let available = height.saturating_sub(1 + dividers); // column header + dividers
    let needs: Vec<usize> = (0..lanes.len())
        .map(|lane| {
            columns
                .iter()
                .map(|c| c.lane_range(lane).len())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let rows = |cards: usize| {
        u16::try_from(cards)
            .unwrap_or(u16::MAX)
            .saturating_mul(CARD_HEIGHT)
    };
    let total: u16 = needs.iter().map(|n| rows(*n)).fold(0, u16::saturating_add);
    if total <= available {
        return needs.into_iter().map(rows).collect();
    }

    let mut cards = vec![0usize; needs.len()];
    let mut left = usize::from(available / CARD_HEIGHT);
    let current = current.filter(|lane| needs.get(*lane).is_some_and(|n| *n > 0));
    let firsts = current
        .into_iter()
        .chain((0..needs.len()).filter(|lane| Some(*lane) != current));
    for lane in firsts {
        if left > 0 && needs[lane] > 0 {
            cards[lane] = 1;
            left -= 1;
        }
    }
    if let Some(lane) = current {
        let more = (needs[lane] - cards[lane]).min(left);
        cards[lane] += more;
        left -= more;
    }
    while left > 0 {
        let mut gave = false;
        for (lane, need) in needs.iter().enumerate() {
            if left > 0 && cards[lane] < *need {
                cards[lane] += 1;
                left -= 1;
                gave = true;
            }
        }
        if !gave {
            break;
        }
    }
    cards.into_iter().map(rows).collect()
}

fn render_divider(frame: &mut Frame, area: Rect, lane: &Lane, selected: bool) {
    let marker = if lane.collapsed { "▸" } else { "▾" };
    let key = match lane.kind {
        LaneKind::Unassigned => "u",
        LaneKind::Backlog => "b",
        LaneKind::Main | LaneKind::Person => "",
    };
    let (line, title, muted) = if selected {
        let accent = theme::bold().fg(theme::accent());
        (accent, accent, Style::new().fg(theme::accent()))
    } else {
        (theme::border(), theme::bold(), theme::muted())
    };
    let mut spans = vec![
        Span::styled("── ", line),
        Span::styled(format!("{marker} "), muted),
        Span::styled(lane.title.clone(), title),
        Span::styled(format!(" {} ", lane.total), muted),
    ];
    if let Some(warning) = &lane.warning {
        spans.push(Span::styled(
            format!("⚠ {warning} "),
            Style::new().fg(theme::error()),
        ));
    }
    let hint = match (selected, key) {
        (true, _) if lane.collapsed => "⏎ unfold ".to_owned(),
        (true, _) => "⏎ fold ".to_owned(),
        (false, "") => String::new(),
        (false, key) => format!("({key}) "),
    };
    spans.push(Span::styled(hint, muted));
    let used: usize = spans.iter().map(Span::width).sum();
    spans.push(Span::styled(
        "─".repeat(usize::from(area.width).saturating_sub(used)),
        line,
    ));
    frame.render_widget(Line::from(spans), area);
}

fn render_column(
    frame: &mut Frame,
    area: Rect,
    state: &State,
    index: usize,
    (more_left, more_right): (bool, bool),
    heights: &[u16],
    focused: &mut Option<Rect>,
) {
    let column = &state.board.columns[index];
    let active = index == state.board.col;
    let [header, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);

    let (mut hidden_above, mut hidden_below) = (false, false);
    let mut y = body.y;
    for (lane, height) in heights.iter().enumerate() {
        if state.board.lanes.get(lane).is_some_and(|l| l.titled()) {
            y += 1; // its title line
        }
        let top = y.min(body.bottom());
        let rect = Rect {
            y: top,
            height: (*height).min(body.bottom() - top),
            ..body
        };
        // With the cursor on a lane title no card has focus; the column's
        // row still shows where it goes back to.
        let on_card = state.board.cursor == crate::app::state::BoardCursor::Card;
        let (above, below) = render_cards(
            frame,
            rect,
            state,
            (column, column.lane_range(lane)),
            active && on_card,
            focused,
        );
        hidden_above |= above;
        hidden_below |= below;
        y += height;
    }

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
}

/// Draws the cards `range` of the column into `area`, scrolled so the
/// selected card is visible when it is in this range. Returns whether cards
/// are hidden above and below.
fn render_cards(
    frame: &mut Frame,
    area: Rect,
    state: &State,
    (column, range): (&ColumnView, Range<usize>),
    active: bool,
    focused: &mut Option<Rect>,
) -> (bool, bool) {
    let keys = &column.keys[range.clone()];
    if keys.is_empty() {
        return (false, false);
    }
    if area.height < 3 {
        return (false, true);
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
        let session = state.sessions.has(key).then(|| state.item_running(key));
        let card_area = Rect { y, height, ..area };
        if selected && active {
            *focused = Some(card_area);
        }
        render_card(
            frame,
            card_area,
            issue,
            (selected, active),
            session,
            &state.linked_mrs(key),
        );
    }
    (offset > 0, offset + per_page < keys.len())
}

/// `session` is `Some(live)` when the ticket has a Claude session. The
/// bottom border shows the most relevant merge request next to the assignee.
fn render_card(
    frame: &mut Frame,
    area: Rect,
    issue: &Issue,
    (selected, active_column): (bool, bool),
    session: Option<bool>,
    mrs: &[&MergeRequest],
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
        .title_bottom(card_footer(mrs, &assignee).right_aligned());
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

fn card_footer(mrs: &[&MergeRequest], assignee: &str) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    if let Some(first) = mrs.first() {
        spans.extend(mr::badge(first));
        if mrs.len() > 1 {
            spans.push(Span::styled(format!(" +{}", mrs.len() - 1), theme::muted()));
        }
        spans.push(Span::styled(" · ", theme::muted()));
    }
    spans.push(Span::styled(format!("{assignee} "), theme::muted()));
    Line::from(spans)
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
    use crate::domain::IssueKey;

    fn lane(kind: LaneKind) -> Lane {
        Lane {
            kind,
            id: format!("{kind:?}"),
            title: format!("{kind:?}"),
            collapsed: false,
            total: 0,
            warning: None,
        }
    }

    fn column(per_lane: &[usize]) -> ColumnView {
        let mut keys = Vec::new();
        let mut starts = Vec::new();
        for (lane, count) in per_lane.iter().enumerate() {
            starts.push(keys.len());
            keys.extend((0..*count).map(|i| IssueKey(format!("L{lane}-{i}"))));
        }
        ColumnView {
            name: "c".into(),
            keys,
            starts,
            row: 0,
        }
    }

    fn three_lanes() -> Vec<Lane> {
        vec![
            lane(LaneKind::Main),
            lane(LaneKind::Unassigned),
            lane(LaneKind::Backlog),
        ]
    }

    #[test]
    fn lanes_get_what_they_need_when_it_fits() {
        // 40 rows: 37 for cards after the header and two dividers.
        let heights = lane_heights(
            &three_lanes(),
            &[column(&[2, 1, 3]), column(&[1, 2, 0])],
            40,
            None,
        );
        assert_eq!(heights, [8, 8, 12]);
    }

    #[test]
    fn crowded_lanes_share_space_a_card_at_a_time() {
        // 27 rows: 24 for cards, room for 6. Needs 10, 1 and 10.
        let heights = lane_heights(&three_lanes(), &[column(&[10, 1, 10])], 27, None);
        assert_eq!(heights, [12, 4, 8]);
    }

    #[test]
    fn the_lane_with_the_cursor_gets_its_cards_and_the_others_keep_one() {
        // Room for 6 cards. Needs 10, 1 and 10; the cursor is in the last.
        let heights = lane_heights(&three_lanes(), &[column(&[10, 1, 10])], 27, Some(2));
        assert_eq!(heights, [4, 4, 16]);
        // A lane needing less than it could get leaves the rest to others.
        let heights = lane_heights(&three_lanes(), &[column(&[10, 1, 2])], 27, Some(2));
        assert_eq!(heights, [12, 4, 8]);
    }

    #[test]
    fn collapsed_lane_takes_no_rows() {
        // A collapsed lane has an empty range in every column.
        let heights = lane_heights(&three_lanes(), &[column(&[2, 0, 1])], 40, None);
        assert_eq!(heights, [8, 0, 4]);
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
