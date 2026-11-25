use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use super::{SPINNER, theme};
use crate::app::state::{LaunchProgress, Modal, State, TextField};

pub fn render(frame: &mut Frame, state: &State) {
    let Some(modal) = &state.modal else {
        return;
    };
    match modal {
        Modal::AddRepo {
            key, input, error, ..
        } => render_add_repo(frame, key, input, error.as_ref()),
        Modal::PickRepo {
            key,
            options,
            cursor,
            ..
        } => {
            let mut lines = vec![Line::default()];
            for (i, &repo_index) in options.iter().enumerate() {
                let repo = &state.repos[repo_index];
                let selected = i == *cursor;
                let marker = if selected { "▸ " } else { "  " };
                let name_style = if selected {
                    theme::bold().fg(theme::accent())
                } else {
                    Style::new()
                };
                lines.push(Line::from(vec![
                    Span::styled(format!(" {marker}{}", repo.name), name_style),
                    Span::styled(format!("  {}", repo.path), theme::muted()),
                ]));
            }
            lines.push(Line::default());
            popup(
                frame,
                &format!("Open {key} in"),
                lines,
                " j/k choose · ⏎ open · esc cancel ",
                false,
            );
        }
        Modal::ResumeOrNew { key } => {
            let mut lines = vec![Line::default()];
            if let Some(session) = state.sessions.get(key) {
                lines.push(Line::from(format!(
                    " {key} already has a Claude session in {}",
                    session.repo
                )));
                if let Some(branch) = &session.branch {
                    lines.push(Line::styled(format!(" branch {branch}"), theme::muted()));
                }
                if state.session_is_live(key) {
                    lines.push(Line::styled(
                        " running in tmux now",
                        Style::new().fg(theme::accent()),
                    ));
                }
            }
            lines.push(Line::default());
            lines.push(Line::from(vec![
                Span::styled(" r", theme::bold().fg(theme::accent())),
                Span::raw(" resume   "),
                Span::styled("n", theme::bold().fg(theme::accent())),
                Span::raw(" new session   "),
                Span::styled("esc", theme::bold().fg(theme::accent())),
                Span::raw(" cancel"),
            ]));
            lines.push(Line::default());
            popup(frame, "Claude Code", lines, "", false);
        }
        Modal::Launch(progress) => render_progress(frame, progress, state.spinner),
    }
}

fn render_progress(frame: &mut Frame, progress: &LaunchProgress, spinner: usize) {
    const LOG_LINES: usize = 10;
    let mut lines: Vec<Line> = progress
        .lines
        .iter()
        .skip(progress.lines.len().saturating_sub(LOG_LINES))
        .map(|l| Line::styled(format!(" {l}"), theme::muted()))
        .collect();
    let footer = match &progress.error {
        Some(error) => {
            lines.push(Line::default());
            lines.push(Line::styled(
                format!(" {error}"),
                Style::new().fg(theme::error()),
            ));
            " ⏎/esc close "
        }
        None => {
            lines.push(Line::styled(
                format!(" {} working…", SPINNER[spinner % SPINNER.len()]),
                Style::new().fg(theme::accent()),
            ));
            " esc cancel "
        }
    };
    popup(
        frame,
        &progress.title,
        lines,
        footer,
        progress.error.is_some(),
    );
}

fn render_add_repo(
    frame: &mut Frame,
    key: &crate::domain::IssueKey,
    input: &TextField,
    error: Option<&String>,
) {
    const INPUT_ROW: u16 = 4;
    let mut lines = vec![
        Line::default(),
        Line::from(format!(
            " Which local repository should {key} be worked on in?"
        )),
        Line::styled(" Kanso remembers it in your config.", theme::muted()),
        Line::default(),
        Line::from(" Path "),
        Line::default(),
    ];
    if let Some(error) = error {
        lines.push(Line::styled(
            format!(" ⚠ {error}"),
            Style::new().fg(theme::error()),
        ));
        lines.push(Line::default());
    }
    let inner = popup(
        frame,
        "Add a repository",
        lines,
        " tab complete · ⏎ add · esc cancel ",
        false,
    );
    let field = Rect {
        x: inner.x + 7,
        y: inner.y + INPUT_ROW,
        width: inner.width.saturating_sub(8),
        height: 1,
    };
    super::input::render(frame, field, &input.0, true, false, "~/Code/my-project");
}

/// Returns the popup's inner area, for callers that draw widgets on top.
fn popup(frame: &mut Frame, title: &str, lines: Vec<Line>, footer: &str, error: bool) -> Rect {
    let area = frame.area();
    let content_width = lines
        .iter()
        .map(Line::width)
        .max()
        .unwrap_or(0)
        .max(title.len() + 4);
    let width = (content_width as u16 + 4).clamp(40, area.width.saturating_sub(4).max(20));
    let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let rect = centered(area, width, height);

    let border = if error {
        Style::new().fg(theme::error())
    } else {
        Style::new().fg(theme::accent())
    };
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Line::from(Span::styled(
            format!(" {title} "),
            theme::bold(),
        )));
    if !footer.is_empty() {
        block = block.title_bottom(Line::styled(footer.to_owned(), theme::muted()).right_aligned());
    }
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        rect,
    );
    inner
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [row] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    let [rect] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(row);
    rect
}
