use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders};

use super::theme;
use crate::app::state::{State, View};

/// The tabs plus the border line under them.
pub const HEIGHT: u16 = 2;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let block = Block::new()
        .borders(Borders::BOTTOM)
        .border_style(theme::border());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let area = inner;

    let user = state
        .me
        .as_ref()
        .map(|me| format!("{} ", me.display_name))
        .unwrap_or_default();
    let [left, right] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(user.chars().count() as u16),
    ])
    .areas(area);
    // When everything does not fit, the other tabs show their number only.
    let full = tabs(state, false);
    let line = if full.width() + 1 > usize::from(left.width) {
        tabs(state, true)
    } else {
        full
    };
    frame.render_widget(line, left);
    frame.render_widget(
        Line::styled(user, Style::new().fg(theme::current().dim)).right_aligned(),
        right,
    );
}

fn tabs(state: &State, compact: bool) -> Line<'static> {
    let mut spans = vec![
        Span::styled(
            " kanso ",
            theme::bold().fg(theme::on_accent()).bg(theme::accent()),
        ),
        Span::raw(" "),
    ];
    for view in View::ALL {
        let active = view == state.view;
        let (number, title) = if active {
            (
                theme::bold().fg(theme::accent()),
                theme::bold()
                    .fg(theme::accent())
                    .add_modifier(Modifier::UNDERLINED),
            )
        } else {
            (theme::muted(), theme::muted())
        };
        if active || !compact {
            spans.push(Span::styled(format!(" {} ", view.number()), number));
            spans.push(Span::styled(view.title(), title));
            spans.push(Span::raw("  "));
        } else {
            spans.push(Span::styled(format!(" {}", view.number()), number));
        }
    }
    if compact && spans.last().is_some_and(|s| s.content != "  ") {
        spans.push(Span::raw("  "));
    }
    // What the board shows, up here so the bottom line keeps room for the
    // shortcuts.
    if state.view == View::Board && state.layout.is_some() {
        spans.push(Span::styled("│ ", theme::border()));
        spans.extend(super::statusbar::board_summary(state));
    }
    Line::from(spans)
}
