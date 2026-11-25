use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::widgets::Paragraph;
use tui_input::{Input, InputRequest};

use super::theme;

/// Readline-style editing keys for a single-line text field.
pub fn request(key: KeyEvent) -> Option<InputRequest> {
    use InputRequest::*;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Char('a') if ctrl => Some(GoToStart),
        KeyCode::Char('e') if ctrl => Some(GoToEnd),
        KeyCode::Char('u') if ctrl => Some(DeleteFromStart),
        KeyCode::Char('k') if ctrl => Some(DeleteTillEnd),
        KeyCode::Char('w') if ctrl => Some(DeletePrevWord),
        KeyCode::Backspace if alt || ctrl => Some(DeletePrevWord),
        KeyCode::Char('b') if alt => Some(GoToPrevWord),
        KeyCode::Char('f') if alt => Some(GoToNextWord),
        KeyCode::Char(c) if !ctrl && !alt => Some(InsertChar(c)),
        KeyCode::Backspace => Some(DeletePrevChar),
        KeyCode::Delete => Some(DeleteNextChar),
        KeyCode::Left if ctrl => Some(GoToPrevWord),
        KeyCode::Right if ctrl => Some(GoToNextWord),
        KeyCode::Left => Some(GoToPrevChar),
        KeyCode::Right => Some(GoToNextChar),
        KeyCode::Home => Some(GoToStart),
        KeyCode::End => Some(GoToEnd),
        _ => None,
    }
}

/// Inserts pasted text at the cursor. Line breaks and other control
/// characters are dropped: these are single-line fields, and a token copied
/// from a web page often carries a trailing newline.
pub fn paste(input: &mut Input, text: &str) {
    for c in text.chars().filter(|c| !c.is_control()) {
        input.handle(tui_input::InputRequest::InsertChar(c));
    }
}

/// Renders the field and, when focused, places the terminal cursor in it.
pub fn render(
    frame: &mut Frame,
    area: Rect,
    input: &Input,
    focused: bool,
    masked: bool,
    placeholder: &str,
) {
    let width = area.width.max(1) as usize;
    let scroll = input.visual_scroll(width.saturating_sub(1));
    let paragraph = if input.value().is_empty() && !placeholder.is_empty() {
        Paragraph::new(placeholder.to_owned()).style(theme::muted())
    } else {
        let text = if masked {
            "•".repeat(input.value().chars().count())
        } else {
            input.value().to_owned()
        };
        let style = if focused {
            Style::new()
        } else {
            theme::muted()
        };
        Paragraph::new(text).style(style).scroll((0, scroll as u16))
    };
    frame.render_widget(paragraph, area);
    if focused {
        let x = (input.visual_cursor().saturating_sub(scroll)) as u16;
        frame.set_cursor_position(Position::new(
            area.x + x.min(area.width.saturating_sub(1)),
            area.y,
        ));
    }
}
