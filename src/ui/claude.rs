use jiff::Timestamp;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect, Size};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use tui_term::widget::PseudoTerminal;

use super::{sections, statusbar, theme, thread, titlebar};
use crate::app::claude_view::{self, Row, Section};
use crate::app::state::{ClaudePane, Others, Side, State};
use crate::claude::transcript::Activity;
use crate::domain::local_session::{self, Found, Indexed, Tier};
use crate::domain::{ClaudeSession, OtherSession};

thread_local! {
    /// Where the open Claude session was last drawn, so `update` can place
    /// mouse events inside its grid (see `claude_view::mouse`).
    static SESSION_RECT: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
}

/// The rect the embedded Claude filled on the last frame, if any.
pub fn take_session_rect() -> Option<Rect> {
    SESSION_RECT.take()
}

/// Width of the session list beside an open session.
fn sidebar_width(width: u16) -> u16 {
    (width / 4).clamp(24, 40).min(width / 2)
}

/// The sidebar, the line between it and the session, and the session.
fn split(area: Rect) -> [Rect; 3] {
    Layout::horizontal([
        Constraint::Length(sidebar_width(area.width)),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(area)
}

/// Columns and rows a shown session gets: the view between the title bar
/// and the status bar, right of the session list.
pub fn terminal_size(screen: Size) -> (u16, u16) {
    let rows = screen
        .height
        .saturating_sub(titlebar::HEIGHT + statusbar::HEIGHT)
        .max(1);
    let [_, _, session] = split(Rect::new(0, 0, screen.width, rows));
    (session.width.max(1), rows)
}

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let (session, side) = match &state.claude_view.pane {
        ClaudePane::List => return render_list(frame, area, state),
        ClaudePane::Opening { side, .. } | ClaudePane::Shown { side, .. } => {
            let [sidebar, line, session] = split(area);
            let on_list = *side == Side::Sidebar;
            render_sidebar(frame, sidebar, state, on_list);
            let style = if on_list {
                Style::new().fg(theme::accent())
            } else {
                theme::border()
            };
            let rule = vec![Line::styled("│", style); usize::from(line.height)];
            frame.render_widget(Paragraph::new(rule), line);
            // Mouse over this rect, while it has the keys, goes to Claude.
            SESSION_RECT.set((*side == Side::Session).then_some(session));
            (session, *side)
        }
    };
    match &state.claude_view.pane {
        ClaudePane::Shown { screen, .. } => {
            let parser = screen.lock();
            let mut terminal = PseudoTerminal::new(parser.screen());
            // Claude's cursor only shows while the keys go to it.
            if side == Side::Sidebar {
                let mut cursor = tui_term::widget::Cursor::default();
                cursor.hide();
                terminal = terminal.cursor(cursor);
            }
            frame.render_widget(terminal, session);
        }
        ClaudePane::Opening { session_id, .. } => {
            let text = if state.sessions.get(session_id).is_some() {
                format!(
                    "Starting Claude for {}…",
                    claude_view::shown_label(state, session_id)
                )
            } else {
                format!("Opening {}…", claude_view::shown_label(state, session_id))
            };
            message(frame, session, &text);
        }
        ClaudePane::List => {}
    }
}

/// The sessions, narrow, beside the open one, which stands out; the
/// cursor shows while the list has the keys.
fn render_sidebar(frame: &mut Frame, area: Rect, state: &State, focused: bool) {
    let area = area.inner(Margin::new(1, 0));
    let rows = claude_view::rows(state, Timestamp::now());
    let cursor = claude_view::cursor(state, &rows).filter(|_| focused);
    let open = state.claude_view.pane.session_id();
    let width = usize::from(area.width);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut section = None;
    // The first line of the row to keep in view: the cursor's, or else
    // the open session's.
    let mut keep = 0;
    for (index, row) in rows.iter().enumerate() {
        // New chat is a title of its own.
        if section != Some(row.section()) && row.section() != Section::New {
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.push(Line::styled(row.section().title(), theme::muted()));
        }
        section = Some(row.section());
        let selected = cursor == Some(index);
        let marker = Span::styled(
            if selected { "▸ " } else { "  " },
            theme::bold().fg(theme::accent()),
        );
        match row {
            Row::NewChat => {
                if selected {
                    keep = lines.len();
                }
                lines.push(Line::from(vec![
                    marker,
                    Span::styled("+ New chat", title_style(selected)),
                ]));
            }
            Row::Session { session, .. } => {
                let is_open = open == Some(session.session_id.as_str());
                if selected || (cursor.is_none() && is_open) {
                    keep = lines.len();
                }
                let (dot, dot_style) = activity(state, session);
                let title = Line::from(vec![
                    marker,
                    Span::styled(format!("{dot} "), dot_style),
                    Span::styled(label(session), title_style(selected)),
                ]);
                let doing = match state.session_models.get(&session.session_id) {
                    Some(model) => format!("    {} · {}", model.short(), session.doing()),
                    None => format!("    {}", session.doing()),
                };
                let doing = Line::styled(doing, theme::muted());
                // The open session is a bar across the sidebar, so it
                // stands out wherever the cursor is.
                let (title, doing) = if is_open {
                    (bar(title, width), bar(doing, width))
                } else {
                    (sections::fit(title, width), sections::fit(doing, width))
                };
                lines.push(title);
                lines.push(doing);
            }
            Row::OthersTitle { count } | Row::FinishedTitle { count } => {
                if selected {
                    keep = lines.len();
                }
                let (open, what) = match row {
                    Row::OthersTitle { .. } => {
                        (state.claude_view.others == Others::Open, "elsewhere")
                    }
                    _ => (state.claude_view.finished_open, "finished"),
                };
                let fold = if open { "▾" } else { "▸" };
                lines.push(Line::from(vec![
                    marker,
                    Span::styled(format!("{fold} {count} {what}"), title_style(selected)),
                ]));
            }
            Row::Other(other) => {
                let is_open = other
                    .attach_name()
                    .is_some_and(|name| open == Some(name.as_str()));
                if selected || (cursor.is_none() && is_open) {
                    keep = lines.len();
                }
                let line = Line::from(vec![
                    marker,
                    Span::styled(other_name(other), title_style(selected)),
                ]);
                lines.push(if is_open {
                    bar(line, width)
                } else {
                    sections::fit(line, width)
                });
            }
            Row::Found { session, .. } => {
                let is_open = open == Some(format!("attach-{}", session.session.id).as_str());
                if selected || (cursor.is_none() && is_open) {
                    keep = lines.len();
                }
                let line = Line::from(vec![
                    marker,
                    Span::styled(session.title.clone(), title_style(selected)),
                ]);
                lines.push(if is_open {
                    bar(line, width)
                } else {
                    sections::fit(line, width)
                });
            }
            Row::Indexing => lines.push(Line::styled(format!("  {INDEXING}"), theme::muted())),
        }
    }
    let height = usize::from(area.height);
    let offset = (keep + 3).saturating_sub(height);
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);
}

/// What Claude Code calls a session Kanso did not start, else the ticket
/// its branch names, else its folder.
fn other_name(other: &OtherSession) -> String {
    other
        .name
        .clone()
        .or_else(|| other.ticket.as_ref().map(|key| key.0.clone()))
        .unwrap_or_else(|| other.cwd.display().to_string())
}

/// `line` on the accent color across the whole `width`, in bold.
fn bar(line: Line<'static>, width: usize) -> Line<'static> {
    let fitted = sections::fit(line, width);
    let used: usize = fitted.spans.iter().map(|s| s.width()).sum();
    let style = theme::bold().fg(theme::on_accent()).bg(theme::accent());
    let mut spans: Vec<Span<'static>> = fitted
        .spans
        .into_iter()
        .map(|span| Span::styled(span.content, style))
        .collect();
    spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), style));
    Line::from(spans)
}

fn activity(state: &State, session: &ClaudeSession) -> (&'static str, Style) {
    let current = theme::current();
    if session.finished_at.is_some() {
        return ("✓", theme::muted());
    }
    match (
        state.session_running(session),
        state.claude.get(&session.session_id),
    ) {
        (true, Some(Activity::Waiting { .. })) => ("○", Style::new().fg(current.green)),
        (true, _) => ("●", Style::new().fg(theme::accent())),
        (false, _) => ("·", theme::muted()),
    }
}

fn label(session: &ClaudeSession) -> String {
    if session.label.is_empty() {
        session.key.0.clone()
    } else {
        session.label.clone()
    }
}

fn render_list(frame: &mut Frame, area: Rect, state: &State) {
    let area = area.inner(Margin::new(1, 0));
    let now = Timestamp::now();
    let rows = claude_view::rows(state, now);
    let mut header = Vec::new();
    // Without a filter New chat is always listed.
    if rows.is_empty() {
        let mut message = super::no_match(&state.claude_view.filter).unwrap_or_default();
        if !message.is_empty() && !state.claude_view.deep {
            message.push_str(", ctrl-d also searches what Claude answered");
        }
        header.push(Line::styled(message, theme::muted()));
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
            Row::NewChat => Line::from(vec![
                marker(selected),
                Span::styled("+ Start a chat", title_style(selected)),
                Span::styled(
                    "  ⏎ about nothing in particular, shift-⏎ about a ticket or merge request",
                    theme::muted(),
                ),
            ]),
            Row::Session { session, .. } => session_line(state, session, selected),
            Row::OthersTitle { count } | Row::FinishedTitle { count } => {
                let (open, what) = match row {
                    Row::OthersTitle { .. } => (
                        state.claude_view.others == Others::Open,
                        "running elsewhere",
                    ),
                    _ => (state.claude_view.finished_open, "finished"),
                };
                let hint = if open {
                    "⏎ folds them"
                } else {
                    "⏎ shows them"
                };
                Line::from(vec![
                    marker(selected),
                    Span::styled(format!("{count} {what}  "), title_style(selected)),
                    Span::styled(hint, theme::muted()),
                ])
            }
            Row::Other(other) => {
                let mut spans = vec![
                    marker(selected),
                    Span::styled(other_name(other), title_style(selected)),
                    Span::raw(format!("  {}", other.cwd.display())),
                ];
                if let Some(branch) = &other.branch {
                    spans.push(Span::styled(format!("  {branch}"), theme::muted()));
                }
                if other.attach_name().is_some() {
                    spans.push(Span::styled("  background, ⏎ opens it", theme::muted()));
                } else if let Some(tty) = &other.tty {
                    spans.push(Span::styled(format!("  on {tty}"), theme::muted()));
                }
                Line::from(spans)
            }
            Row::Found { session, found } => found_line(state, session, found, selected),
            Row::Indexing => Line::styled(format!("  {INDEXING}"), theme::muted()),
        };
        boxes[at].lines.push(line);
    }
    // Folded sections count what is in them, not their title.
    let folded_count = |section: Section| {
        rows.iter().find_map(|row| match row {
            Row::OthersTitle { count } | Row::FinishedTitle { count }
                if row.section() == section =>
            {
                Some(*count)
            }
            _ => None,
        })
    };
    for b in &mut boxes {
        if b.title == Section::New.title() {
            continue;
        }
        b.count = Some(match b.title.as_str() {
            t if t == Section::Others.title() => folded_count(Section::Others).unwrap_or(0),
            t if t == Section::Finished.title() => folded_count(Section::Finished).unwrap_or(0),
            t if t == Section::Found.title() => state.claude_view.found.len(),
            _ => b.lines.len(),
        });
    }
    let width = area.width;
    let (mut lines, starts) = sections::boxed(boxes, width);
    let offset_lines = header.len();
    header.append(&mut lines);
    if let [Row::NewChat] = rows.as_slice() {
        header.push(Line::default());
        header.push(Line::styled(
            " No Claude sessions yet. c on a ticket, merge request, review thread or failed job starts one, and it shows here.",
            theme::muted(),
        ));
    }
    let selected_line = cursor_at.map_or(0, |(at, line)| offset_lines + starts[at] + line);
    let height = usize::from(area.height);
    // Keep the box's bottom edge in view under the selected row.
    let offset = (selected_line + 2).saturating_sub(height);
    // Box lines fit the width already; only the message under them wraps.
    let paragraph = Paragraph::new(header)
        .wrap(ratatui::widgets::Wrap { trim: false })
        .scroll((offset as u16, 0));
    frame.render_widget(paragraph, area);
}

fn session_line(state: &State, session: &ClaudeSession, selected: bool) -> Line<'static> {
    let current = theme::current();
    let running = state.session_running(session);
    let (dot, dot_style, status) = match (running, state.claude.get(&session.session_id)) {
        _ if session.finished_at.is_some() => ("✓", theme::muted(), "finished"),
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
        Span::styled(label.clone(), title_style(selected)),
        Span::raw(format!("  {}", session.doing())),
    ];
    if let Some(title) = claude_view::item_title(state, &session.key)
        && !label.contains(title.trim())
    {
        spans.push(Span::styled(format!("  {title}"), theme::muted()));
    }
    if let Some(model) = state.session_models.get(&session.session_id) {
        spans.push(Span::styled(format!("  {}", model.short()), theme::muted()));
    }
    let when = session.finished_at.unwrap_or(session.last_used_at);
    spans.push(Span::styled(
        format!("  {status}, {}", thread::format_time(when)),
        theme::muted(),
    ));
    Line::from(spans)
}

const INDEXING: &str = "Reading the Claude sessions on this PC…";

/// A session the search found on this PC: its title, folder and when it
/// was last used, and what matched when it was not the title.
fn found_line(state: &State, session: &Indexed, found: &Found, selected: bool) -> Line<'static> {
    let s = &session.session;
    let mut spans = vec![
        marker(selected),
        Span::styled(session.title.clone(), title_style(selected)),
    ];
    if let Some(cwd) = &s.cwd {
        spans.push(Span::raw(format!("  {cwd}")));
    }
    if let Ok(at) = jiff::Timestamp::from_second(s.mtime as i64) {
        spans.push(Span::styled(
            format!("  {}", thread::format_time(at)),
            theme::muted(),
        ));
    }
    let query = state.claude_view.filter.query();
    let why = match found.tier {
        Tier::Prompts => local_session::snippet(&s.prompts, query, 80),
        Tier::Chat => {
            local_session::snippet(&s.chat, query, 80).map(|text| format!("Claude: {text}"))
        }
        Tier::Title | Tier::Fuzzy => None,
    };
    if let Some(why) = why {
        spans.push(Span::styled(format!("  {why}"), theme::muted()));
    }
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
