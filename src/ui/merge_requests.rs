use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{mr, theme};
use crate::app::state::State;
use crate::domain::MergeRequest;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let gitlab = &state.gitlab;
    if !gitlab.enabled {
        let message = gitlab.sync.error.clone().unwrap_or_else(|| {
            "GitLab is not set up: fill in host and token under [gitlab] in config.toml".into()
        });
        render_message(frame, area, &message);
        return;
    }
    if gitlab.mrs.is_empty() {
        let message = if gitlab.sync.in_flight {
            "Loading merge requests…"
        } else {
            "No open merge requests of yours or waiting for your review."
        };
        render_message(frame, area, message);
        return;
    }

    let (authored, reviews) = gitlab.my_lists();
    let mut lines: Vec<Line> = Vec::new();
    let mut selected_line = 0;
    let mut index = 0;
    for (title, list) in [
        ("My merge requests", &authored),
        ("Waiting for my review", &reviews),
    ] {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(vec![
            Span::styled(format!(" {title} "), theme::bold().fg(theme::accent())),
            Span::styled(list.len().to_string(), theme::muted()),
        ]));
        if list.is_empty() {
            lines.push(Line::styled("   none", theme::muted()));
        }
        for mr in list.iter() {
            let selected = index == gitlab.cursor;
            if selected {
                selected_line = lines.len();
            }
            lines.push(row(state, mr, selected));
            index += 1;
        }
    }

    let height = usize::from(area.height);
    let offset = selected_line.saturating_sub(height.saturating_sub(2));
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);
}

fn row(state: &State, mr: &MergeRequest, selected: bool) -> Line<'static> {
    let marker = if selected { " ▸ " } else { "   " };
    let title_style = if selected {
        theme::bold().fg(theme::accent())
    } else {
        Style::new()
    };
    let mut spans = vec![Span::styled(marker, title_style)];
    spans.extend(mr::badge(mr));
    spans.push(Span::styled(format!("  {}", mr.title), title_style));
    spans.push(Span::styled(format!("  {}", mr.project), theme::muted()));
    if !mr.authored_by_me {
        spans.push(Span::styled(
            format!("  by {}", mr.author.name),
            theme::muted(),
        ));
    }
    if let Some(key) = state.ticket_of(&mr.id) {
        spans.push(Span::styled(format!("  {key}"), theme::bold()));
    }
    Line::from(spans)
}

fn render_message(frame: &mut Frame, area: Rect, message: &str) {
    let lines = vec![
        Line::styled("Merge requests", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(message.to_owned(), theme::muted()),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
