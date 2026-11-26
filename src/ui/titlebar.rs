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

    let mut tabs = vec![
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
        tabs.push(Span::styled(format!(" {} ", view.number()), number));
        tabs.push(Span::styled(view.title(), title));
        tabs.push(Span::raw("  "));
    }
    // What the board shows, up here so the bottom line keeps room for the
    // shortcuts.
    if state.view == View::Board && state.layout.is_some() {
        tabs.push(Span::styled("│ ", theme::border()));
        tabs.extend(super::statusbar::board_summary(state));
    }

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
    frame.render_widget(Line::from(tabs), left);
    frame.render_widget(
        Line::styled(user, Style::new().fg(theme::current().dim)).right_aligned(),
        right,
    );
}
