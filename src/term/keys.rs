//! Keys as the bytes a terminal sends for them, for typing into an embedded
//! Claude session. Kanso reads crossterm key events; the program in the
//! pseudo terminal expects what a real terminal would have written.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEventKind};
use tui_term::vt100;

/// `application_cursor` is the program's cursor key mode (vt100's `DECCKM`),
/// which changes what plain arrows send.
pub fn bytes(key: KeyEvent, application_cursor: bool) -> Vec<u8> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    // xterm's modifier parameter: 1 plus shift 1, alt 2, ctrl 4.
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);

    let mut out = match key.code {
        KeyCode::Char(c) if ctrl => match control(c) {
            Some(byte) => vec![byte],
            None => c.to_string().into_bytes(),
        },
        KeyCode::Char(c) => c.to_string().into_bytes(),
        // Claude Code takes Alt+Enter for a new line; Shift+Enter, where
        // the terminal reports it (the kitty protocol), means the same.
        KeyCode::Enter if shift || alt => return b"\x1b\r".to_vec(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => return b"\x1b[Z".to_vec(),
        KeyCode::Backspace if ctrl => vec![0x08],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Right
        | KeyCode::Left
        | KeyCode::Home
        | KeyCode::End => {
            let letter = match key.code {
                KeyCode::Up => 'A',
                KeyCode::Down => 'B',
                KeyCode::Right => 'C',
                KeyCode::Left => 'D',
                KeyCode::Home => 'H',
                _ => 'F',
            };
            return if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}").into_bytes()
            } else if application_cursor {
                format!("\x1bO{letter}").into_bytes()
            } else {
                format!("\x1b[{letter}").into_bytes()
            };
        }
        KeyCode::Insert => return tilde(2, modifier),
        KeyCode::Delete => return tilde(3, modifier),
        KeyCode::PageUp => return tilde(5, modifier),
        KeyCode::PageDown => return tilde(6, modifier),
        KeyCode::F(n @ 1..=4) => {
            let letter = (b'P' + n - 1) as char;
            return if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}").into_bytes()
            } else {
                format!("\x1bO{letter}").into_bytes()
            };
        }
        KeyCode::F(n) => {
            let code = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => return vec![],
            };
            return tilde(code, modifier);
        }
        _ => return vec![],
    };
    if alt {
        out.insert(0, 0x1b);
    }
    out
}

/// Pasted text, wrapped in bracketed paste markers when the program asked
/// for them, so a pasted newline does not send the message.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.as_bytes().to_vec()
    }
}

/// A mouse event as the SGR sequence (`CSI < b ; col ; row M/m`) a program
/// in SGR mouse mode reads. `col`/`row` are 1-based, inside the program's
/// grid. `None` when the program asked for no mouse, the encoding is not
/// SGR (Claude Code uses SGR), or this kind is not reported in the mode it
/// asked for.
pub fn mouse_sgr(
    kind: MouseEventKind,
    mode: vt100::MouseProtocolMode,
    encoding: vt100::MouseProtocolEncoding,
    col: u16,
    row: u16,
) -> Option<Vec<u8>> {
    use vt100::MouseProtocolMode as Mode;
    if mode == Mode::None || encoding != vt100::MouseProtocolEncoding::Sgr {
        return None;
    }
    let (button, press) = mouse_button(kind)?;
    // Motion (drag, hover) only when the program asked for it.
    let is_motion = button & 0x20 != 0;
    let is_hover = matches!(kind, MouseEventKind::Moved);
    if is_hover && mode != Mode::AnyMotion {
        return None;
    }
    if is_motion && !is_hover && !matches!(mode, Mode::ButtonMotion | Mode::AnyMotion) {
        return None;
    }
    let end = if press { 'M' } else { 'm' };
    Some(format!("\x1b[<{button};{col};{row}{end}").into_bytes())
}

/// The SGR button code and whether it is a press (`M`) or release (`m`).
fn mouse_button(kind: MouseEventKind) -> Option<(u16, bool)> {
    use crossterm::event::MouseButton::{Left, Middle, Right};
    let code = |b| match b {
        Left => 0,
        Middle => 1,
        Right => 2,
    };
    Some(match kind {
        MouseEventKind::Down(b) => (code(b), true),
        MouseEventKind::Up(b) => (code(b), false),
        // Motion carries bit 0x20; held-button drags add the button.
        MouseEventKind::Drag(b) => (code(b) + 32, true),
        MouseEventKind::Moved => (35, true),
        MouseEventKind::ScrollUp => (64, true),
        MouseEventKind::ScrollDown => (65, true),
        MouseEventKind::ScrollLeft => (66, true),
        MouseEventKind::ScrollRight => (67, true),
    })
}

fn control(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        ' ' | '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '/' | '7' => Some(0x1f),
        _ => None,
    }
}

fn tilde(code: u8, modifier: u8) -> Vec<u8> {
    if modifier > 1 {
        format!("\x1b[{code};{modifier}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Vec<u8> {
        bytes(KeyEvent::new(code, modifiers), false)
    }

    #[test]
    fn letters_and_control_keys() {
        assert_eq!(key(KeyCode::Char('é'), KeyModifiers::NONE), "é".as_bytes());
        assert_eq!(key(KeyCode::Char('c'), KeyModifiers::CONTROL), [3]);
        assert_eq!(key(KeyCode::Char('x'), KeyModifiers::ALT), b"\x1bx");
        assert_eq!(key(KeyCode::Enter, KeyModifiers::NONE), b"\r");
        assert_eq!(key(KeyCode::Enter, KeyModifiers::SHIFT), b"\x1b\r");
        assert_eq!(key(KeyCode::Enter, KeyModifiers::ALT), b"\x1b\r");
        assert_eq!(key(KeyCode::Esc, KeyModifiers::NONE), [0x1b]);
        assert_eq!(key(KeyCode::Backspace, KeyModifiers::NONE), [0x7f]);
        assert_eq!(key(KeyCode::BackTab, KeyModifiers::SHIFT), b"\x1b[Z");
    }

    #[test]
    fn arrows_follow_the_cursor_mode_and_carry_modifiers() {
        assert_eq!(key(KeyCode::Up, KeyModifiers::NONE), b"\x1b[A");
        assert_eq!(
            bytes(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), true),
            b"\x1bOA"
        );
        assert_eq!(key(KeyCode::Left, KeyModifiers::CONTROL), b"\x1b[1;5D");
        assert_eq!(key(KeyCode::PageDown, KeyModifiers::NONE), b"\x1b[6~");
        assert_eq!(key(KeyCode::F(5), KeyModifiers::NONE), b"\x1b[15~");
    }

    #[test]
    fn paste_is_bracketed_when_asked_for() {
        assert_eq!(paste("a\nb", true), b"\x1b[200~a\nb\x1b[201~");
        assert_eq!(paste("a", false), b"a");
    }

    #[test]
    fn mouse_is_sgr_only_for_what_the_program_asked_for() {
        use vt100::MouseProtocolEncoding::{Default, Sgr};
        use vt100::MouseProtocolMode::{AnyMotion, ButtonMotion, None as Off, Press};

        let wheel = MouseEventKind::ScrollUp;
        assert_eq!(
            mouse_sgr(wheel, Press, Sgr, 5, 3).unwrap(),
            b"\x1b[<64;5;3M"
        );
        // Nothing when the program wants no mouse, or a non-SGR encoding.
        assert!(mouse_sgr(wheel, Off, Sgr, 5, 3).is_none());
        assert!(mouse_sgr(wheel, Press, Default, 5, 3).is_none());

        // A left press and its release.
        let down = MouseEventKind::Down(crossterm::event::MouseButton::Left);
        let up = MouseEventKind::Up(crossterm::event::MouseButton::Left);
        assert_eq!(mouse_sgr(down, Press, Sgr, 1, 1).unwrap(), b"\x1b[<0;1;1M");
        assert_eq!(mouse_sgr(up, Press, Sgr, 1, 1).unwrap(), b"\x1b[<0;1;1m");

        // Drag only once the program asked for motion; hover only for AnyMotion.
        let drag = MouseEventKind::Drag(crossterm::event::MouseButton::Left);
        assert!(mouse_sgr(drag, Press, Sgr, 2, 2).is_none());
        assert_eq!(
            mouse_sgr(drag, ButtonMotion, Sgr, 2, 2).unwrap(),
            b"\x1b[<32;2;2M"
        );
        let moved = MouseEventKind::Moved;
        assert!(mouse_sgr(moved, ButtonMotion, Sgr, 2, 2).is_none());
        assert_eq!(
            mouse_sgr(moved, AnyMotion, Sgr, 2, 2).unwrap(),
            b"\x1b[<35;2;2M"
        );
    }
}
