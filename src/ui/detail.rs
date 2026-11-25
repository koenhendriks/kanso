use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::theme;
use crate::domain::Issue;

pub fn render(frame: &mut Frame, area: Rect, issue: &Issue, scroll: u16, focused: bool) {
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if focused {
            Style::new().fg(theme::accent())
        } else {
            theme::border()
        })
        .title(Line::from(Span::styled(
            format!(" {} ", issue.key),
            theme::bold().fg(theme::accent()),
        )))
        .title(
            Line::from(Span::styled(
                format!(" {} ", issue.issue_type),
                theme::issue_type(&issue.issue_type),
            ))
            .right_aligned(),
        );
    if focused {
        block = block.title_bottom(
            Line::styled(
                " esc back · j/k scroll · c claude · w worktree · o browser ",
                theme::muted(),
            )
            .right_aligned(),
        );
    }

    let mut meta = vec![Span::styled(
        issue.status.name.clone(),
        theme::status(issue.status.category),
    )];
    if let Some(priority) = &issue.priority {
        meta.push(Span::styled(" · ", theme::muted()));
        meta.push(Span::raw(format!("{priority} priority")));
    }
    meta.push(Span::styled(" · ", theme::muted()));
    meta.push(Span::raw(
        issue
            .assignee
            .as_ref()
            .map(|a| a.display_name.clone())
            .unwrap_or_else(|| "Unassigned".into()),
    ));

    let mut lines = vec![
        Line::styled(issue.summary.clone(), theme::bold()),
        Line::default(),
        Line::from(meta),
    ];
    let tags: Vec<&str> = issue
        .labels
        .iter()
        .chain(&issue.components)
        .map(String::as_str)
        .collect();
    if !tags.is_empty() {
        lines.push(Line::styled(tags.join(" · "), theme::muted()));
    }
    lines.push(Line::default());

    let mut text = Text::from(lines);
    if issue.description_md.trim().is_empty() {
        text.push_line(Line::styled("No description.", theme::muted()));
    } else {
        text.extend(tui_markdown::from_str(&issue.description_md).lines);
    }

    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(block),
        area,
    );
}

pub fn render_empty(frame: &mut Frame, area: Rect) {
    frame.render_widget(
        Paragraph::new(Line::styled("No ticket selected", theme::muted())).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme::border()),
        ),
        area,
    );
}
