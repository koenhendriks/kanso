use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};

use super::{SPINNER, theme, thread};
use crate::app::state::{Chat, ChatEntry, ChatStatus};

/// The chat in `area`: the conversation, newest at the bottom, and the
/// message being typed under it.
pub fn render(frame: &mut Frame, area: Rect, chat: Option<&Chat>, spinner: usize) {
    let spin = SPINNER[spinner % SPINNER.len()];
    let (label, status) = match chat {
        Some(chat) => (
            chat.task.label.as_str(),
            match &chat.status {
                ChatStatus::Preparing if chat.progress.is_empty() => format!(" {spin} preparing "),
                ChatStatus::Preparing => format!(
                    " {spin} {} ",
                    chat.progress.chars().take(50).collect::<String>()
                ),
                ChatStatus::Ready => " ready ".to_owned(),
                ChatStatus::Replying { thinking: true } => format!(" {spin} thinking "),
                ChatStatus::Replying { thinking: false } => format!(" {spin} replying "),
                ChatStatus::Ended { .. } => " ended ".to_owned(),
            },
        ),
        None => ("", String::new()),
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::accent()))
        .title(Line::styled(format!(" Chat · {label} "), theme::bold()))
        .title(Line::styled(status, theme::muted()).right_aligned())
        .title_bottom(
            Line::styled(" plan mode: Claude reads, never edits ", theme::muted()).right_aligned(),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let Some(chat) = chat else {
        frame.render_widget(
            Paragraph::new(Line::styled("No chat yet; a starts one", theme::muted())),
            inner,
        );
        return;
    };
    let [conversation, _, input] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let lines = conversation_lines(chat, conversation.width, spin);
    let rows = lines.len() as u16;
    let scroll = rows
        .saturating_sub(conversation.height)
        .saturating_sub(chat.from_bottom);
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), conversation);

    let [prompt, field] =
        Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(input);
    frame.render_widget(
        Span::styled("› ", theme::bold().fg(theme::accent())),
        prompt,
    );
    let placeholder = match chat.status {
        ChatStatus::Ended { .. } => "The chat has ended; esc, then a to start it again",
        _ => "Ask Claude about it",
    };
    super::input::render(frame, field, &chat.input.0, true, false, placeholder);
}

/// Every line already wrapped to `width`, so the scroll counts rows.
fn conversation_lines(chat: &Chat, width: u16, spin: &str) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let body = |text: &str| {
        thread::wrap_indented(thread::markdown(text, width.saturating_sub(2)), width, "  ")
    };
    if chat.entries.is_empty() && chat.streaming.is_empty() {
        lines.push(Line::styled(
            format!(
                "Ask anything about {}. Claude has its context and the code, and does not change files here; ctrl-o continues in Claude Code.",
                chat.task.label
            ),
            theme::muted(),
        ));
        return thread::wrap_indented(lines, width, "");
    }
    for entry in &chat.entries {
        match entry {
            ChatEntry::You(text) => {
                lines.push(Line::default());
                lines.push(Line::styled("You", theme::bold().fg(theme::accent())));
                lines.extend(body(text));
            }
            ChatEntry::Claude(text) => {
                lines.push(Line::default());
                lines.push(Line::styled("Claude", theme::bold()));
                lines.extend(body(text));
            }
            ChatEntry::Tool { name, detail } => {
                lines.extend(thread::wrap_indented(
                    vec![Line::styled(format!("⚙ {name} {detail}"), theme::muted())],
                    width,
                    "  ",
                ));
            }
            ChatEntry::Note { text, error } => {
                let style = if *error {
                    Style::new().fg(theme::error())
                } else {
                    theme::muted()
                };
                lines.extend(thread::wrap_indented(
                    vec![Line::styled(format!("· {text}"), style)],
                    width,
                    "  ",
                ));
            }
        }
    }
    if !chat.streaming.is_empty() {
        lines.push(Line::default());
        lines.push(Line::styled("Claude", theme::bold()));
        lines.extend(body(&format!("{}▍", chat.streaming)));
    } else if let ChatStatus::Replying { thinking } = chat.status {
        let what = if thinking { "thinking" } else { "replying" };
        lines.push(Line::styled(format!("  {spin} {what}"), theme::muted()));
    }
    // The first line is a separator only between entries.
    if lines.first().is_some_and(|l| l.width() == 0) {
        lines.remove(0);
    }
    lines
}
