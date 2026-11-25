use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

use super::theme;

/// Placeholder until the GitLab integration lands.
pub fn render(frame: &mut Frame, area: Rect) {
    let lines = vec![
        Line::styled("Merge requests", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(
            "Your GitLab merge requests will show up here once the GitLab integration is in.",
            theme::muted(),
        ),
        Line::styled("Press Alt+1 to go back to the board.", theme::muted()),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
