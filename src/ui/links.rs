//! Web addresses on screen become terminal hyperlinks (OSC 8), so a
//! Ctrl-click opens them, as does a Markdown link's label, which
//! tui-markdown draws as `label (address)` with both underlined.
//!
//! Done on the finished frame, so it covers every view. The first cell of
//! a link carries the escape codes and the whole text, and its forced width
//! keeps ratatui from writing the cells it covers; those are emptied, so
//! they are written again once the link is gone.

use std::num::NonZeroU16;

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthChar;

pub fn apply(buffer: &mut Buffer) {
    let area = buffer.area;
    for y in area.top()..area.bottom() {
        let row: Vec<(u16, String, Style)> = (area.left()..area.right())
            .map(|x| {
                let cell = &buffer[(x, y)];
                (x, cell.symbol().to_owned(), cell.style())
            })
            .collect();
        for link in find(&row) {
            write(buffer, y, &row[link.cells.clone()], &link.url);
        }
    }
}

struct Link {
    cells: std::ops::Range<usize>,
    url: String,
}

fn find(row: &[(u16, String, Style)]) -> Vec<Link> {
    let mut links = Vec::new();
    let mut i = 0;
    while i < row.len() {
        if !starts_url(row, i) {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < row.len() && url_char(&row[end].1) {
            end += 1;
        }
        let end = trim_end(row, i, end);
        let url: String = row[i..end].iter().map(|(_, s, _)| s.as_str()).collect();
        if let Some(label) = label(row, i) {
            links.push(Link {
                cells: label,
                url: url.clone(),
            });
        }
        links.push(Link { cells: i..end, url });
        i = end;
    }
    links
}

fn starts_url(row: &[(u16, String, Style)], at: usize) -> bool {
    let text: String = row[at..]
        .iter()
        .take(8)
        .map(|(_, s, _)| s.as_str())
        .collect();
    let starts = text.starts_with("https://") || text.starts_with("http://");
    let joined = at > 0
        && row[at - 1].1.chars().all(|c| c.is_ascii_alphanumeric())
        && !row[at - 1].1.is_empty();
    starts && !joined
}

/// One character that can be part of an address; box drawing (a border
/// right after it) and anything wide is not.
fn url_char(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if c.is_ascii_graphic())
}

/// Leaves out the punctuation that ends a sentence or closes the
/// parentheses around an address.
fn trim_end(row: &[(u16, String, Style)], start: usize, mut end: usize) -> usize {
    let text = |i: usize| row[i].1.as_str();
    while end > start {
        let last = text(end - 1);
        let open = (start..end).filter(|&i| text(i) == "(").count();
        let close = (start..end).filter(|&i| text(i) == ")").count();
        let unbalanced = last == ")" && close > open;
        if unbalanced || matches!(last, "." | "," | ";" | ":" | "!" | "?" | "'" | "\"" | ">") {
            end -= 1;
        } else {
            break;
        }
    }
    end
}

/// The label of a Markdown link whose address starts at `url`: the
/// underlined run in the address's style before ` (`.
fn label(row: &[(u16, String, Style)], url: usize) -> Option<std::ops::Range<usize>> {
    if url < 3 || row[url - 1].1 != "(" || row[url - 2].1 != " " {
        return None;
    }
    let style = row[url].2;
    if !style.add_modifier.contains(Modifier::UNDERLINED) {
        return None;
    }
    let end = url - 2;
    let mut start = end;
    while start > 0 && row[start - 1].2 == style && !row[start - 1].1.is_empty() {
        start -= 1;
    }
    // Spaces in the label are underlined too, but not ones around it.
    while start < end && row[start].1 == " " {
        start += 1;
    }
    (start < end).then_some(start..end)
}

/// Makes the cells `xs` of row `y` a link to `url`: a label whose address
/// is not on screen, as a mail's links are. Only web and mail addresses of
/// printable characters, since the address goes to the terminal as is.
pub fn link_cells(buffer: &mut Buffer, y: u16, xs: std::ops::Range<u16>, url: &str) {
    let area = buffer.area;
    if !safe(url) || y < area.top() || y >= area.bottom() {
        return;
    }
    let cells: Vec<(u16, String, Style)> = xs
        .filter(|x| (area.left()..area.right()).contains(x))
        .map(|x| {
            let cell = &buffer[(x, y)];
            (x, cell.symbol().to_owned(), cell.style())
        })
        .collect();
    write(buffer, y, &cells, url);
}

fn safe(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:"))
        && url.chars().all(|c| c.is_ascii_graphic())
}

/// The address at `column` of a row as `tmux capture-pane -e` prints it:
/// that of the hyperlink there, else a bare address in the text.
pub fn at(row: &str, column: u16) -> Option<String> {
    let mut cells: Vec<(u16, String, Style)> = Vec::new();
    let mut targets: Vec<Option<String>> = Vec::new();
    let mut target: Option<String> = None;
    let mut chars = row.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            let width = c.width().unwrap_or(0);
            for i in 0..width {
                let symbol = if i == 0 { c.to_string() } else { String::new() };
                cells.push((0, symbol, Style::new()));
                targets.push(target.clone());
            }
            continue;
        }
        match chars.next() {
            Some('[') => {
                chars.by_ref().find(|c| ('@'..='~').contains(c));
            }
            Some(']') => {
                let mut osc = String::new();
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                    osc.push(c);
                }
                if let Some((_, url)) = osc.strip_prefix("8;").and_then(|s| s.split_once(';')) {
                    target = (!url.is_empty()).then(|| url.to_owned());
                }
            }
            // A character set: `ESC ( 0`.
            Some('(' | ')') => {
                chars.next();
            }
            _ => {}
        }
    }
    let column = usize::from(column);
    if let Some(url) = targets.get(column)?.clone() {
        return safe(&url).then_some(url);
    }
    find(&cells)
        .into_iter()
        .find(|link| link.cells.contains(&column))
        .map(|link| link.url)
}

fn write(buffer: &mut Buffer, y: u16, cells: &[(u16, String, Style)], url: &str) {
    let Some(((x, _, _), rest)) = cells.split_first() else {
        return;
    };
    let Some(width) = u16::try_from(cells.len()).ok().and_then(NonZeroU16::new) else {
        return;
    };
    let text: String = cells.iter().map(|(_, s, _)| s.as_str()).collect();
    buffer[(*x, y)]
        .set_symbol(&format!("\x1b]8;;{url}\x1b\\{text}\x1b]8;;\x1b\\"))
        .set_diff_option(CellDiffOption::ForcedWidth(width));
    for (x, _, _) in rest {
        buffer[(*x, y)].set_symbol("");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Color;
    use ratatui::text::{Line, Span};
    use ratatui::widgets::{Paragraph, Widget};

    fn links(line: Line) -> Vec<(String, String)> {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 80, 1));
        Paragraph::new(line).render(buffer.area, &mut buffer);
        let row: Vec<(u16, String, Style)> = (0..80)
            .map(|x| {
                let cell = &buffer[(x, 0)];
                (x, cell.symbol().to_owned(), cell.style())
            })
            .collect();
        find(&row)
            .into_iter()
            .map(|link| {
                let text = row[link.cells].iter().map(|(_, s, _)| s.as_str()).collect();
                (text, link.url)
            })
            .collect()
    }

    #[test]
    fn a_markdown_link_links_its_label_and_its_address() {
        let link = Style::new()
            .fg(Color::Blue)
            .add_modifier(Modifier::UNDERLINED);
        let url = "https://jira.example.com/browse/ORB-18054";
        let line = Line::from(vec![
            Span::raw("Closes: "),
            Span::styled("ORB-18054", link),
            Span::raw(" ("),
            Span::styled(url, link),
            Span::raw(")"),
        ]);
        assert_eq!(
            links(line),
            [
                ("ORB-18054".to_owned(), url.to_owned()),
                (url.to_owned(), url.to_owned()),
            ]
        );
    }

    #[test]
    fn a_bare_address_leaves_out_the_punctuation_after_it() {
        let line = Line::raw(
            "See https://gitlab.example.com/a/b/-/merge_requests/7. Or (http://x.test/a_(b)) │",
        );
        assert_eq!(
            links(line),
            [
                (
                    "https://gitlab.example.com/a/b/-/merge_requests/7".to_owned(),
                    "https://gitlab.example.com/a/b/-/merge_requests/7".to_owned()
                ),
                (
                    "http://x.test/a_(b)".to_owned(),
                    "http://x.test/a_(b)".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_captured_row_gives_the_address_under_a_column() {
        let row = "  \x1b[1m本\x1b[0m \x1b]8;id=a1;https://x.test/7#n\x1b\\\x1b[34m!7\x1b]8;;\x1b\\\x1b[39m, \
                   https://y.test/a. \x1b]8;;file:///etc/hosts\x1b\\hosts\x1b]8;;\x1b\\";
        let at = |column| at(row, column);
        assert_eq!(at(4), None);
        assert_eq!(at(5).as_deref(), Some("https://x.test/7#n"));
        assert_eq!(at(6).as_deref(), Some("https://x.test/7#n"));
        assert_eq!(at(7), None);
        assert_eq!(at(9).as_deref(), Some("https://y.test/a"));
        assert_eq!(at(24).as_deref(), Some("https://y.test/a"));
        assert_eq!(at(25), None, "the full stop");
        assert_eq!(at(27), None, "only web and mail addresses open");
        assert_eq!(at(200), None);
    }

    #[test]
    fn the_link_is_written_once_over_the_cells_it_covers() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 1));
        Paragraph::new("go https://x.test now").render(buffer.area, &mut buffer);
        apply(&mut buffer);
        let first = &buffer[(3, 0)];
        assert_eq!(
            first.symbol(),
            "\x1b]8;;https://x.test\x1b\\https://x.test\x1b]8;;\x1b\\"
        );
        assert_eq!(
            first.diff_option,
            CellDiffOption::ForcedWidth(NonZeroU16::new(14).unwrap())
        );
        assert_eq!(buffer[(4, 0)].symbol(), "");
        assert_eq!(buffer[(17, 0)].symbol(), " ");
    }
}
