use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::sentry::ago;
use super::{SPINNER, theme, thread};
use crate::app::mail_view;
use crate::app::state::{Loadable, Mail, MailOn, MailPane, State};
use crate::domain::mail::{Conversation, strip_quoted};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// From this width on, the conversation shows beside the list.
const SIDE_BY_SIDE: u16 = 110;

thread_local! {
    /// How far the conversation is scrolled, clamped to its length, for
    /// `Msg::Drawn`.
    static SCROLL: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

pub fn take_scroll() -> Option<u16> {
    SCROLL.take()
}

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    render_at(frame, area, state, jiff::Timestamp::now());
}

pub(super) fn render_at(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) {
    let on = match &state.mail {
        Mail::Off => {
            return note(
                frame,
                area,
                "Mail is not signed in. Run kanso mail login in a terminal, then restart Kanso.",
                theme::muted(),
            );
        }
        Mail::Broken(error) => {
            return note(
                frame,
                area,
                &format!("⚠ Mail: {error}"),
                Style::new().fg(theme::error()),
            );
        }
        Mail::On(on) => on,
    };
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
    frame.render_widget(
        Paragraph::new(header_line(state, on, now)),
        head.inner(Margin::new(1, 0)),
    );
    let spin = SPINNER[state.spinner % SPINNER.len()];
    match &on.messages {
        Loadable::Ready(_) => {}
        Loadable::Failed(error) if !on.fetching => {
            return note(
                frame,
                body,
                &format!("⚠ {error}"),
                Style::new().fg(theme::error()),
            );
        }
        _ => {
            return note(
                frame,
                body,
                &format!("{spin} Reading the inbox…"),
                Style::new().fg(theme::accent()),
            );
        }
    }
    let selected = mail_view::selected(state);
    let scroll = match state.mail_view.pane {
        MailPane::Thread { scroll } => Some(scroll),
        MailPane::List => None,
    };
    if body.width >= SIDE_BY_SIDE {
        let [list_area, panel] =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .areas(body);
        list(frame, list_area, state, now);
        match &selected {
            Some(conversation) => thread_panel(frame, panel, state, conversation, scroll),
            None => inbox_panel(frame, panel, state),
        }
    } else {
        match (&selected, scroll) {
            (Some(conversation), Some(_)) => thread_panel(frame, body, state, conversation, scroll),
            _ => list(frame, body, state, now),
        }
    }
}

fn header_line(state: &State, on: &MailOn, now: jiff::Timestamp) -> Line<'static> {
    let all = mail_view::rows_unfiltered(state);
    let unread: usize = all.iter().map(Conversation::unread).sum();
    let mut spans = vec![
        Span::styled("Mail  ", theme::bold().fg(theme::accent())),
        Span::styled(format!("{}  ", on.user), theme::muted()),
        Span::styled(
            format!(
                "{} conversation{}",
                all.len(),
                if all.len() == 1 { "" } else { "s" }
            ),
            theme::bold(),
        ),
        Span::styled(format!(", {unread} unread"), theme::muted()),
    ];
    if on.fetching {
        let spin = SPINNER[state.spinner % SPINNER.len()];
        spans.push(Span::styled(
            format!("  {spin} updating"),
            Style::new().fg(theme::accent()),
        ));
    } else if let Some(at) = on.at {
        spans.push(Span::styled(
            format!("  updated {} ago", ago(at, now)),
            theme::muted(),
        ));
    }
    if let Some(error) = &on.error {
        spans.push(Span::styled(
            format!("  ⚠ {error}"),
            Style::new().fg(theme::error()),
        ));
    }
    Line::from(spans)
}

fn bar(selected: bool, focused: bool) -> Span<'static> {
    if !selected {
        return Span::raw(" ");
    }
    let color = if focused {
        theme::accent()
    } else {
        theme::current().selected_border
    };
    Span::styled("▌", Style::new().fg(color))
}

fn list(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) {
    let rows = mail_view::rows(state);
    let area = area.inner(Margin::new(1, 0));
    let selected = state.mail_view.selected.as_deref();
    let focused = state.mail_view.pane == MailPane::List;
    let width = usize::from(area.width);
    let on_inbox = selected.is_none();
    let mut lines: Vec<Line<'static>> = vec![
        Line::from(vec![
            bar(on_inbox, focused),
            Span::styled("✦ ", Style::new().fg(theme::accent())),
            Span::styled(
                "The whole inbox",
                if on_inbox {
                    theme::bold()
                } else {
                    Style::new()
                },
            ),
        ]),
        Line::from(vec![
            bar(on_inbox, focused),
            Span::styled(
                clip("  ⏎/c asks Claude what needs you", width.saturating_sub(1)),
                theme::muted(),
            ),
        ]),
    ];
    if rows.is_empty() {
        lines.push(Line::default());
        let text = super::no_match(&state.mail_view.filter)
            .unwrap_or_else(|| "The inbox is empty.".to_owned());
        lines.push(Line::styled(format!("  {text}"), theme::muted()));
    }
    let mut selected_line = 1;
    for conversation in &rows {
        let is_selected = selected == Some(conversation.id);
        if is_selected {
            selected_line = lines.len() + 1;
        }
        let latest = conversation.latest();
        let unread = conversation.unread();
        let people: Vec<&str> = conversation.people().iter().map(|a| a.label()).collect();
        let mut who = people.join(", ");
        if conversation.messages.len() > 1 {
            who = format!("{who} ({})", conversation.messages.len());
        }
        let when = latest.date.map(|at| ago(at, now)).unwrap_or_default();
        let mark = if conversation.flagged() {
            Span::styled("⚑ ", Style::new().fg(theme::error()))
        } else if unread > 0 {
            Span::styled("● ", Style::new().fg(theme::accent()))
        } else {
            Span::raw("  ")
        };
        let room = width.saturating_sub(3 + when.width() + 1);
        let who = clip(&who, room);
        let pad = room.saturating_sub(who.width());
        let style = if unread > 0 || is_selected {
            theme::bold()
        } else {
            Style::new()
        };
        lines.push(Line::from(vec![
            bar(is_selected, focused),
            mark,
            Span::styled(who, style),
            Span::raw(" ".repeat(pad + 1)),
            Span::styled(when, theme::muted()),
        ]));
        let mut second = latest.subject.clone();
        if latest.attachments {
            second = format!("⊕ {second}");
        }
        lines.push(Line::from(vec![
            bar(is_selected, focused),
            Span::raw("  "),
            Span::styled(clip(&second, width.saturating_sub(3)), theme::muted()),
        ]));
    }
    let height = usize::from(area.height);
    let offset = (selected_line + 1).saturating_sub(height) as u16;
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), area);
}

fn panel_block(title: String, focused: bool) -> Block<'static> {
    let border = if focused {
        Style::new().fg(theme::accent())
    } else {
        theme::border()
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Span::styled(
            format!(" {title} "),
            theme::bold().fg(theme::accent()),
        ))
}

/// Beside the inbox row: what Claude can do with the mail.
fn inbox_panel(frame: &mut Frame, area: Rect, state: &State) {
    let block = panel_block("Inbox".to_owned(), false);
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);
    let all = mail_view::rows_unfiltered(state);
    let unread: usize = all.iter().map(Conversation::unread).sum();
    let lines = vec![
        Line::styled(
            format!("{} conversations, {unread} unread messages", all.len()),
            theme::bold(),
        ),
        Line::default(),
        Line::raw(
            "c (or ⏎) starts Claude on the whole inbox: it says what needs you first, and offers to archive what does not.",
        ),
        Line::default(),
        Line::styled(
            "Claude reads and changes mail with the kanso mail commands (list, search, show, thread, archive, move, read, flag), with your own sign-in. It reads without asking; archiving, moving and marking ask first.",
            theme::muted(),
        ),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn thread_panel(
    frame: &mut Frame,
    area: Rect,
    state: &State,
    conversation: &Conversation,
    scroll: Option<u16>,
) {
    let focused = scroll.is_some();
    let latest = conversation.latest();
    let block = panel_block(
        clip(&latest.subject, usize::from(area.width).saturating_sub(6)),
        focused,
    );
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut placed = Vec::new();
    let mut links = Vec::new();
    let no_images = std::collections::HashMap::new();
    let images = state.mail.on().map_or(&no_images, |on| &on.images);
    let loaded = state
        .mail
        .on()
        .and_then(|on| on.threads.get(conversation.id));
    match loaded {
        Some(Loadable::Ready(thread)) => {
            // The newest first, as the list shows it and Outlook does.
            for (index, (message, body)) in thread.iter().rev().enumerate() {
                if index > 0 {
                    lines.push(Line::default());
                    lines.push(Line::styled(
                        "─".repeat(usize::from(inner.width)),
                        theme::border(),
                    ));
                }
                let when = message
                    .date
                    .map(|at| thread::local(at).strftime("%a %-d %b %Y %H:%M").to_string())
                    .unwrap_or_default();
                let mut head = vec![
                    Span::styled(message.from.label().to_owned(), theme::bold()),
                    Span::styled(format!("  {when}"), theme::muted()),
                ];
                if message.folder != "INBOX" {
                    head.push(Span::styled(
                        format!("  {}", message.folder),
                        Style::new().fg(theme::accent()),
                    ));
                }
                lines.push(Line::from(head));
                let to: Vec<String> = message.to.iter().map(|a| a.label().to_owned()).collect();
                if !to.is_empty() {
                    lines.push(Line::styled(
                        format!("to {}", to.join(", ")),
                        theme::muted(),
                    ));
                }
                if !message.cc.is_empty() {
                    let cc: Vec<String> = message.cc.iter().map(|a| a.label().to_owned()).collect();
                    lines.push(Line::styled(
                        format!("cc {}", cc.join(", ")),
                        theme::muted(),
                    ));
                }
                if !body.attachment_names.is_empty() {
                    lines.push(Line::styled(
                        format!("⊕ {}", body.attachment_names.join(", ")),
                        theme::muted(),
                    ));
                }
                lines.push(Line::default());
                match &body.html {
                    Some(html) => super::mail_body::render(
                        &format!("{}:{}", message.folder, message.uid),
                        html,
                        inner.width,
                        (images, state.spinner),
                        &mut lines,
                        &mut placed,
                        &mut links,
                    ),
                    None => {
                        for line in strip_quoted(&body.text).lines() {
                            lines.push(Line::raw(line.to_owned()));
                        }
                    }
                }
            }
        }
        Some(Loadable::Failed(error)) => lines.push(Line::styled(
            format!("⚠ {error}"),
            Style::new().fg(theme::error()),
        )),
        _ => {
            let spin = SPINNER[state.spinner % SPINNER.len()];
            lines.push(Line::styled(
                format!("{spin} Reading the conversation…"),
                Style::new().fg(theme::accent()),
            ));
        }
    }

    // The row each line starts on, for the pictures and links drawn over
    // the text.
    let mut starts = Vec::with_capacity(lines.len());
    let mut rows: u16 = 0;
    for line in &lines {
        starts.push(rows);
        rows = rows.saturating_add(thread::wrapped_rows(
            std::slice::from_ref(line),
            inner.width,
        ));
    }
    let scroll = scroll.unwrap_or(0).min(rows.saturating_sub(inner.height));
    if focused {
        SCROLL.set(Some(scroll));
    }
    let above = thread::rows_above(&lines, &placed, inner.width);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        inner,
    );
    thread::draw_images(frame, inner, &placed, &above, scroll);
    super::mail_body::link(frame.buffer_mut(), inner, &links, &starts, scroll);
}

/// `text` cut to `width` cells with an ellipsis; subjects carry emoji,
/// which take two.
fn clip(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        used += w;
        out.push(c);
    }
    out.push('…');
    out
}

fn note(frame: &mut Frame, area: Rect, text: &str, style: Style) {
    let lines = vec![
        Line::styled("Mail", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(text.to_owned(), style),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: false }),
        middle,
    );
}
