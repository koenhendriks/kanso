use jiff::Timestamp;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect, Size};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use tui_term::widget::PseudoTerminal;

use super::{sections, statusbar, theme, thread, titlebar};
use crate::app::claude_view::{self, Row, Section};
use crate::app::state::{ClaudePane, Others, State};
use crate::claude::transcript::Activity;
use crate::domain::ClaudeSession;

/// Columns and rows a shown session gets: the whole view between the
/// title bar and the status bar.
pub fn terminal_size(screen: Size) -> (u16, u16) {
    let rows = screen
        .height
        .saturating_sub(titlebar::HEIGHT + statusbar::HEIGHT)
        .max(1);
    (screen.width.max(1), rows)
}

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    match &state.claude_view.pane {
        ClaudePane::Shown { screen, .. } => {
            let parser = screen.lock();
            frame.render_widget(PseudoTerminal::new(parser.screen()), area);
        }
        ClaudePane::Opening { session_id } => {
            let label = state
                .sessions
                .get(session_id)
                .map_or("Claude", |s| s.label.as_str());
            message(frame, area, &format!("Starting Claude for {label}…"));
        }
        ClaudePane::List => render_list(frame, area, state),
    }
}

fn render_list(frame: &mut Frame, area: Rect, state: &State) {
    let area = area.inner(Margin::new(1, 0));
    let now = Timestamp::now();
    let rows = claude_view::rows(state, now);
    let mut header = Vec::new();
    if let Some(key) = &state.claude_view.item {
        header.push(Line::from(vec![
            Span::styled(format!("Sessions of {key}"), theme::bold()),
            Span::styled("  esc shows all", theme::muted()),
        ]));
        header.push(Line::default());
    }
    if rows.is_empty() {
        let text = if state.claude_view.item.is_some() {
            "No running or recent sessions for it."
        } else {
            "No Claude sessions yet. c on a ticket, merge request, review thread or failed job starts one, and it shows here."
        };
        header.push(Line::styled(text, theme::muted()));
        frame.render_widget(
            Paragraph::new(header).wrap(ratatui::widgets::Wrap { trim: false }),
            area,
        );
        return;
    }

    let cursor = claude_view::cursor(state, &rows);
    let mut boxes: Vec<sections::Section> = Vec::new();
    let mut cursor_at = None;
    for (index, row) in rows.iter().enumerate() {
        let section = row.section();
        let title = section.title();
        if boxes.last().is_none_or(|b| b.title != title) {
            boxes.push(sections::Section {
                title: title.to_owned(),
                count: None,
                lines: Vec::new(),
                active: false,
            });
        }
        let at = boxes.len() - 1;
        let selected = cursor == Some(index);
        if selected {
            cursor_at = Some((at, boxes[at].lines.len()));
            boxes[at].active = true;
        }
        let line = match row {
            Row::Session { session, .. } => session_line(state, session, selected),
            Row::OthersTitle { count } => {
                let open = state.claude_view.others == Others::Open;
                let what = if open {
                    "⏎ folds them"
                } else {
                    "⏎ shows them"
                };
                Line::from(vec![
                    marker(selected),
                    Span::styled(
                        format!("{count} running elsewhere  "),
                        title_style(selected),
                    ),
                    Span::styled(what, theme::muted()),
                ])
            }
            Row::Other(other) => {
                let mut spans = vec![
                    marker(selected),
                    Span::styled(
                        other
                            .ticket
                            .as_ref()
                            .map_or_else(|| "claude".to_owned(), |key| key.0.clone()),
                        title_style(selected),
                    ),
                    Span::raw(format!("  {}", other.cwd.display())),
                ];
                if let Some(branch) = &other.branch {
                    spans.push(Span::styled(format!("  {branch}"), theme::muted()));
                }
                if let Some(tty) = &other.tty {
                    spans.push(Span::styled(format!("  on {tty}"), theme::muted()));
                }
                Line::from(spans)
            }
        };
        boxes[at].lines.push(line);
    }
    for b in &mut boxes {
        b.count = Some(match b.title.as_str() {
            t if t == Section::Others.title() => state.other_sessions.len(),
            _ => b.lines.len(),
        });
    }
    let width = area.width;
    let (mut lines, starts) = sections::boxed(boxes, width);
    let offset_lines = header.len();
    header.append(&mut lines);
    let selected_line = cursor_at.map_or(0, |(at, line)| offset_lines + starts[at] + line);
    let height = usize::from(area.height);
    // Keep the box's bottom edge in view under the selected row.
    let offset = (selected_line + 2).saturating_sub(height);
    frame.render_widget(Paragraph::new(header).scroll((offset as u16, 0)), area);
}

fn session_line(state: &State, session: &ClaudeSession, selected: bool) -> Line<'static> {
    let current = theme::current();
    let running = state.session_running(session);
    let (dot, dot_style, status) = match (running, state.claude.get(&session.session_id)) {
        (true, Some(Activity::Waiting { .. })) => {
            ("○", Style::new().fg(current.green), "waiting for you")
        }
        (true, _) => ("●", Style::new().fg(theme::accent()), "working"),
        (false, _) => ("·", theme::muted(), "ended"),
    };
    let label = if session.label.is_empty() {
        session.key.0.clone()
    } else {
        session.label.clone()
    };
    let mut spans = vec![
        marker(selected),
        Span::styled(format!("{dot} "), dot_style),
        Span::styled(label, title_style(selected)),
        Span::raw(format!("  {}", session.doing())),
    ];
    if let Some(title) = claude_view::item_title(state, &session.key) {
        spans.push(Span::styled(format!("  {title}"), theme::muted()));
    }
    spans.push(Span::styled(
        format!("  {status}, {}", thread::format_time(session.last_used_at)),
        theme::muted(),
    ));
    Line::from(spans)
}

fn marker(selected: bool) -> Span<'static> {
    Span::styled(
        if selected { "▸ " } else { "  " },
        theme::bold().fg(theme::accent()),
    )
}

fn title_style(selected: bool) -> Style {
    if selected {
        theme::bold().fg(theme::accent())
    } else {
        theme::bold()
    }
}

fn message(frame: &mut Frame, area: Rect, text: &str) {
    let lines = vec![Line::styled(text.to_owned(), theme::muted())];
    let [middle] = Layout::vertical([Constraint::Length(1)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
