//! ASCII mode (`ui.ascii`): once a frame is drawn, every box-drawing
//! character, arrow and mark in it is swapped for plain ASCII, so a font
//! without them still shows a readable screen. Doing it on the finished
//! frame covers every widget, and each swap is one cell for one cell, so
//! nothing shifts.

use std::sync::atomic::{AtomicBool, Ordering};

use ratatui::buffer::Buffer;

static ASCII: AtomicBool = AtomicBool::new(false);

pub fn set_ascii(on: bool) {
    ASCII.store(on, Ordering::Relaxed);
}

pub fn ascii() -> bool {
    ASCII.load(Ordering::Relaxed)
}

pub fn apply(buffer: &mut Buffer) {
    if ascii() {
        convert(buffer);
    }
}

fn convert(buffer: &mut Buffer) {
    for cell in &mut buffer.content {
        if let Some(plain) = plain(cell.symbol()) {
            cell.set_symbol(plain);
        }
    }
}

fn plain(symbol: &str) -> Option<&'static str> {
    let mut chars = symbol.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    Some(match c {
        '─' | '━' | '═' | '┄' | '┈' | '╌' => "-",
        '│' | '┃' | '║' | '┆' | '┊' | '╎' | '▍' | '▎' | '▏' | '▌' => "|",
        '┌' | '┐' | '└' | '┘' | '╭' | '╮' | '╰' | '╯' | '┏' | '┓' | '┗' | '┛' | '╔' | '╗' | '╚'
        | '╝' | '├' | '┤' | '┬' | '┴' | '┼' | '┣' | '┫' | '┳' | '┻' | '╋' | '╠' | '╣' | '╦'
        | '╩' | '╬' => "+",
        '▸' | '▶' | '›' | '→' | '↳' => ">",
        '‹' | '←' => "<",
        '▾' | '↓' => "v",
        '▴' | '↑' | '↗' => "^",
        '·' => ".",
        '…' => "~",
        '•' | '●' | '◆' | '⚙' => "*",
        '○' => "o",
        '✓' => "+",
        '✗' => "x",
        '⚠' => "!",
        '✎' => "#",
        '▣' => "#",
        '⊘' => "-",
        '⚑' => "!",
        '★' => "*",
        '✦' => "*",
        '⊕' => "+",
        '⏎' => "<",
        '⣾' | '⡿' => "|",
        '⣽' | '⣟' => "/",
        '⣻' | '⣯' => "-",
        '⢿' | '⣷' => "\\",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;
    use ratatui::widgets::{Block, BorderType, Widget};

    use super::*;

    #[test]
    fn borders_and_marks_become_ascii_and_text_stays() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 12, 3));
        Block::bordered()
            .border_type(BorderType::Rounded)
            .title("✓ café ▸")
            .render(buffer.area, &mut buffer);
        convert(&mut buffer);
        assert_eq!(
            buffer,
            Buffer::with_lines(["++ café >--+", "|          |", "+----------+"])
        );
    }
}
