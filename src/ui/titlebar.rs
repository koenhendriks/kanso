use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::theme;
use crate::app::state::{State, View};

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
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
