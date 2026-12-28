//! A small multi-line text editor for prompts, comments and messages. Columns
//! count characters, not bytes, so the cursor never splits a multi-byte one.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextArea {
    lines: Vec<String>,
    row: usize,
    col: usize,
    /// Where a selection started; it runs from here to the cursor.
    anchor: Option<(usize, usize)>,
}

impl TextArea {
    /// The cursor starts at the end, where additions usually go.
    pub fn new(text: &str) -> Self {
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        let row = lines.len() - 1;
        let col = lines[row].chars().count();
        Self {
            lines,
            row,
            col,
            anchor: None,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Row and character column of the cursor.
    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// The selected text's start and end, as rows and character columns.
    pub fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.anchor?;
        let cursor = self.cursor();
        (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)))
    }

    /// Inserts at the cursor, in place of the selection.
    pub fn insert_str(&mut self, text: &str) {
        self.delete_selection();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                self.newline();
            }
            for c in part.chars() {
                self.insert_char(c);
            }
        }
    }

    /// Edits for a key press; false when the key is not an editing key.
    pub fn handle(&mut self, key: KeyEvent) -> bool {
        if self.move_cursor(key) {
            return true;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('u') if ctrl => self.delete_by(|area| area.col = 0),
            KeyCode::Char('k') if ctrl => self.delete_by(|area| area.col = area.line_len()),
            KeyCode::Char('w') if ctrl => self.delete_by(Self::word_left),
            KeyCode::Char(_) if ctrl => return false,
            KeyCode::Char(c) => self.insert_str(c.encode_utf8(&mut [0; 4])),
            KeyCode::Tab => self.insert_str("  "),
            KeyCode::Enter => self.insert_str("\n"),
            KeyCode::Backspace if ctrl || alt => self.delete_by(Self::word_left),
            KeyCode::Backspace => self.delete_by(Self::left),
            KeyCode::Delete if ctrl || alt => self.delete_by(Self::word_right),
            KeyCode::Delete => self.delete_by(Self::right),
            _ => return false,
        }
        true
    }

    /// Keys that only move the cursor: with Shift they select, without it
    /// they drop the selection.
    fn move_cursor(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let selects = key.modifiers.contains(KeyModifiers::SHIFT);
        let before = self.cursor();
        let selection = self.selection();
        match key.code {
            KeyCode::Char('b') if alt && !ctrl => self.word_left(),
            KeyCode::Char('f') if alt && !ctrl => self.word_right(),
            KeyCode::Left if ctrl || alt => self.word_left(),
            KeyCode::Right if ctrl || alt => self.word_right(),
            KeyCode::Left | KeyCode::Right if !selects && selection.is_some() => {
                if let Some((start, end)) = selection {
                    (self.row, self.col) = if key.code == KeyCode::Left {
                        start
                    } else {
                        end
                    };
                }
            }
            KeyCode::Left => self.left(),
            KeyCode::Right => self.right(),
            KeyCode::Up => self.vertical(-1),
            KeyCode::Down => self.vertical(1),
            KeyCode::Home if ctrl => (self.row, self.col) = (0, 0),
            KeyCode::End if ctrl => {
                self.row = self.lines.len() - 1;
                self.col = self.line_len();
            }
            KeyCode::Home => self.col = 0,
            KeyCode::End => self.col = self.line_len(),
            KeyCode::Char('a') if ctrl => self.col = 0,
            KeyCode::Char('e') if ctrl => self.col = self.line_len(),
            _ => return false,
        }
        self.anchor = selects.then(|| self.anchor.unwrap_or(before));
        true
    }

    /// Deletes the selection, or without one what `to` moves the cursor over.
    fn delete_by(&mut self, to: impl FnOnce(&mut Self)) {
        if self.selection().is_none() {
            self.anchor = Some(self.cursor());
            to(self);
        }
        self.delete_selection();
    }

    fn delete_selection(&mut self) {
        let selection = self.selection();
        self.anchor = None;
        let Some((start, end)) = selection else {
            return;
        };
        (self.row, self.col) = end;
        let at = self.byte(self.col);
        let rest = self.lines[self.row].split_off(at);
        (self.row, self.col) = start;
        let at = self.byte(self.col);
        self.lines[self.row].truncate(at);
        self.lines[self.row].push_str(&rest);
        self.lines.drain(start.0 + 1..=end.0);
    }

    fn line_len(&self) -> usize {
        self.lines[self.row].chars().count()
    }

    fn byte(&self, col: usize) -> usize {
        let line = &self.lines[self.row];
        line.char_indices().nth(col).map_or(line.len(), |(i, _)| i)
    }

    fn insert_char(&mut self, c: char) {
        let at = self.byte(self.col);
        self.lines[self.row].insert(at, c);
        self.col += 1;
    }

    fn newline(&mut self) {
        let at = self.byte(self.col);
        let rest = self.lines[self.row].split_off(at);
        self.lines.insert(self.row + 1, rest);
        self.row += 1;
        self.col = 0;
    }

    fn left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.line_len();
        }
    }

    fn right(&mut self) {
        if self.col < self.line_len() {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    /// To the start of the word before the cursor; from the start of a line
    /// to the end of the one above.
    fn word_left(&mut self) {
        if self.col == 0 {
            return self.left();
        }
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        while self.col > 0 && !is_word(chars[self.col - 1]) {
            self.col -= 1;
        }
        while self.col > 0 && is_word(chars[self.col - 1]) {
            self.col -= 1;
        }
    }

    /// To the end of the word after the cursor; from the end of a line to
    /// the start of the one below.
    fn word_right(&mut self) {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        if self.col == chars.len() {
            return self.right();
        }
        while self.col < chars.len() && !is_word(chars[self.col]) {
            self.col += 1;
        }
        while self.col < chars.len() && is_word(chars[self.col]) {
            self.col += 1;
        }
    }

    /// Past the first or last line, to the start or end of the text.
    fn vertical(&mut self, by: isize) {
        match self.row.checked_add_signed(by) {
            None => self.col = 0,
            Some(row) if row < self.lines.len() => {
                self.row = row;
                self.col = self.col.min(self.line_len());
            }
            Some(_) => self.col = self.line_len(),
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(area: &mut TextArea, code: KeyCode) {
        area.handle(KeyEvent::from(code));
    }

    #[test]
    fn edits_across_lines() {
        let mut area = TextArea::new("Fix it\nnow");
        assert_eq!(area.cursor(), (1, 3));
        press(&mut area, KeyCode::Home);
        press(&mut area, KeyCode::Backspace);
        assert_eq!(area.text(), "Fix itnow");
        press(&mut area, KeyCode::Enter);
        area.insert_str("é, then\r\nship");
        assert_eq!(area.text(), "Fix it\né, then\nshipnow");
        press(&mut area, KeyCode::Up);
        press(&mut area, KeyCode::End);
        press(&mut area, KeyCode::Delete);
        assert_eq!(area.text(), "Fix it\né, thenshipnow");
        assert_eq!(area.cursor(), (1, 7));
    }

    #[test]
    fn control_keys_are_left_to_the_caller() {
        let mut area = TextArea::new("");
        assert!(!area.handle(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)));
        assert_eq!(area.text(), "");
    }

    fn press_with(area: &mut TextArea, code: KeyCode, modifiers: KeyModifiers) {
        assert!(area.handle(KeyEvent::new(code, modifiers)));
    }

    const CTRL: KeyModifiers = KeyModifiers::CONTROL;
    const SHIFT: KeyModifiers = KeyModifiers::SHIFT;

    #[test]
    fn control_moves_and_deletes_by_word() {
        let mut area = TextArea::new("Fix the café, now\nplease");
        press_with(&mut area, KeyCode::Left, CTRL);
        assert_eq!(area.cursor(), (1, 0));
        press_with(&mut area, KeyCode::Left, CTRL);
        assert_eq!(area.cursor(), (0, 17));
        press_with(&mut area, KeyCode::Left, CTRL);
        press_with(&mut area, KeyCode::Left, CTRL);
        assert_eq!(area.cursor(), (0, 8));
        press_with(&mut area, KeyCode::Right, CTRL);
        assert_eq!(area.cursor(), (0, 12));
        press_with(&mut area, KeyCode::Backspace, CTRL);
        assert_eq!(area.text(), "Fix the , now\nplease");
        press_with(&mut area, KeyCode::Delete, CTRL);
        assert_eq!(area.text(), "Fix the \nplease");
        press_with(&mut area, KeyCode::Char('w'), CTRL);
        assert_eq!(area.text(), "Fix \nplease");
        press_with(&mut area, KeyCode::End, CTRL);
        assert_eq!(area.cursor(), (1, 6));
        press_with(&mut area, KeyCode::Home, CTRL);
        assert_eq!(area.cursor(), (0, 0));
    }

    #[test]
    fn shift_selects_what_typing_or_deleting_replaces() {
        let mut area = TextArea::new("one two");
        press_with(&mut area, KeyCode::Left, CTRL | SHIFT);
        assert_eq!(area.selection(), Some(((0, 4), (0, 7))));
        press_with(&mut area, KeyCode::Char('T'), SHIFT);
        assert_eq!(area.text(), "one T");
        assert_eq!(area.selection(), None);

        let mut area = TextArea::new("é one\ntwo\nthree");
        press_with(&mut area, KeyCode::Up, SHIFT);
        press_with(&mut area, KeyCode::Up, SHIFT);
        assert_eq!(area.selection(), Some(((0, 3), (2, 5))));
        press(&mut area, KeyCode::Backspace);
        assert_eq!(area.text(), "é o");
        assert_eq!(area.cursor(), (0, 3));

        press_with(&mut area, KeyCode::Home, SHIFT);
        area.insert_str("a\nb");
        assert_eq!(area.text(), "a\nb");
    }

    #[test]
    fn moving_without_shift_drops_the_selection() {
        let mut area = TextArea::new("one two");
        press_with(&mut area, KeyCode::Left, CTRL | SHIFT);
        press(&mut area, KeyCode::Right);
        assert_eq!((area.selection(), area.cursor()), (None, (0, 7)));
        press_with(&mut area, KeyCode::Home, SHIFT);
        press_with(&mut area, KeyCode::End, SHIFT);
        assert_eq!(area.selection(), None);
        press(&mut area, KeyCode::Backspace);
        assert_eq!(area.text(), "one tw");
    }
}
