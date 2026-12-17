//! A mail's HTML as lines: laid out by `html2text`, links drawn as their
//! text with the address kept aside (made a terminal link once drawn, see
//! [`link`]), pictures drawn where they are, the quoted history left out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use html2text::render::{RichAnnotation, TaggedLine};
use ratatui::layout::Size;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::thread::Placed;
use super::{SPINNER, theme};
use crate::app::state::{ImageData, Loadable};
use crate::domain::mail::{quote_start, strip_quoted_html};

/// The tallest a picture in a mail is drawn.
const IMAGE_ROWS: u16 = 12;

/// Pictures this many pixels wide or high or less are left out, as are
/// ones declared that small (`domain::mail::tiny_image`).
const ICON: u32 = 32;

type Rendered = Rc<Vec<TaggedLine<Vec<RichAnnotation>>>>;

thread_local! {
    /// Laid-out bodies by message and width: laying out a long HTML mail on
    /// every frame would be slow.
    static CACHE: RefCell<HashMap<(String, u16), Rendered>> = RefCell::new(HashMap::new());
}

/// A link's text on screen: the line it is on (among the lines appended),
/// its columns there, and where it goes.
pub(super) struct LinkAt {
    pub line: usize,
    pub cols: std::ops::Range<u16>,
    pub url: String,
}

fn layout(key: &str, html: &str, width: u16) -> Rendered {
    let id = (key.to_owned(), width);
    if let Some(found) = CACHE.with(|c| c.borrow().get(&id).cloned()) {
        return found;
    }
    let lines = html2text::config::rich()
        // Mail lays out with tables: a cell per row keeps text in a column
        // beside a picture from being cut up by the picture's rows.
        .raw_mode(true)
        .allow_width_overflow()
        .lines_from_read(
            fill_alt(strip_quoted_html(html)).as_bytes(),
            usize::from(width.max(20)),
        )
        .unwrap_or_else(|err| {
            tracing::debug!(%err, "a mail's HTML could not be laid out");
            vec![]
        });
    let lines = Rc::new(lines);
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.len() > 64 {
            cache.clear();
        }
        cache.insert(id, lines.clone());
    });
    lines
}

/// `html` with every picture given alt text: `html2text` leaves a picture
/// without any out, and with it its place.
fn fill_alt(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 64);
    let mut at = 0;
    while let Some(found) = lower[at..].find("<img") {
        let tag_start = at + found;
        let Some(len) = lower[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + len;
        let tag = &lower[tag_start..tag_end];
        if crate::domain::mail::tiny_image(tag) {
            out.push_str(&html[at..tag_start]);
            at = tag_end + 1;
            continue;
        }
        let has_alt = tag
            .find("alt=")
            .map(|i| &tag[i + 4..])
            .is_some_and(|v| !(v.starts_with("\"\"") || v.starts_with("''")));
        out.push_str(&html[at..tag_start + 4]);
        if !has_alt {
            out.push_str(" alt=\"image\"");
        }
        at = tag_start + 4;
        if !has_alt {
            // An empty alt after the one put in is ignored by the parser.
            out.push_str(&html[at..tag_end]);
            at = tag_end;
        }
    }
    out.push_str(&html[at..]);
    out
}

fn style(tags: &[RichAnnotation]) -> Style {
    let current = theme::current();
    tags.iter().fold(Style::new(), |style, tag| match tag {
        RichAnnotation::Link(_) => style.fg(current.blue).add_modifier(Modifier::UNDERLINED),
        RichAnnotation::Strong => style.add_modifier(Modifier::BOLD),
        RichAnnotation::Emphasis => style.add_modifier(Modifier::ITALIC),
        RichAnnotation::Strikeout => style.add_modifier(Modifier::CROSSED_OUT),
        RichAnnotation::Code | RichAnnotation::Preformat(_) => style.bg(current.surface),
        _ => style,
    })
}

fn link_of(tags: &[RichAnnotation]) -> Option<&str> {
    tags.iter().find_map(|t| match t {
        RichAnnotation::Link(url) => Some(url.as_str()),
        _ => None,
    })
}

fn image_of(tags: &[RichAnnotation]) -> Option<&str> {
    tags.iter().find_map(|t| match t {
        RichAnnotation::Image(src) => Some(src.as_str()),
        _ => None,
    })
}

type Parts = Vec<(String, Vec<RichAnnotation>)>;

/// The laid-out lines, with a label cell (`Assignee:`, a diff's line
/// number) joined to the value cell under it: a table is laid out a cell
/// per row.
fn joined(laid: &[TaggedLine<Vec<RichAnnotation>>], width: u16) -> Vec<Parts> {
    let text = |parts: &Parts| -> String { parts.iter().map(|(s, _)| s.as_str()).collect() };
    let mut out: Vec<Parts> = Vec::with_capacity(laid.len());
    let mut label = false;
    for line in laid {
        let parts: Parts = line
            .tagged_strings()
            .map(|s| (s.s.clone(), s.tag.clone()))
            .collect();
        let line_text = text(&parts);
        let value = line_text.trim();
        let has_image = parts.iter().any(|(_, tag)| image_of(tag).is_some());
        if label
            && !value.is_empty()
            && !has_image
            && let Some(last) = out.last_mut()
            && text(last).width() + 1 + value.width() <= usize::from(width)
        {
            let lead = line_text.len() - line_text.trim_start().len();
            let mut parts = parts;
            if let Some((s, _)) = parts.first_mut() {
                *s = s[lead.min(s.len())..].to_owned();
            }
            if let Some((s, _)) = last.last_mut() {
                *s = s.trim_end().to_owned();
            }
            last.push((" ".to_owned(), vec![]));
            last.extend(parts);
            label = false;
            continue;
        }
        // A line number in a diff's table is a label too.
        let number =
            !value.is_empty() && value.len() <= 5 && value.bytes().all(|b| b.is_ascii_digit());
        label = ((value.ends_with(':') && value.width() <= 30) || number) && !has_image;
        out.push(parts);
    }
    out
}

/// A piece of a laid-out line: text, or a picture.
enum Piece {
    Text(Vec<(String, Vec<RichAnnotation>)>),
    Image { src: String, alt: String },
}

/// The pieces of one line: its text up to a picture, the picture, the text
/// after it.
fn pieces(line: &[(String, Vec<RichAnnotation>)]) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut text: Vec<(String, Vec<RichAnnotation>)> = Vec::new();
    let mut image: Option<(String, String)> = None;
    let flush_image = |image: &mut Option<(String, String)>, out: &mut Vec<Piece>| {
        if let Some((src, alt)) = image.take() {
            out.push(Piece::Image { src, alt });
        }
    };
    for (s, tag) in line {
        match image_of(tag) {
            Some(src) => {
                if image.as_ref().is_some_and(|(s, _)| s != src) {
                    flush_image(&mut image, &mut out);
                }
                if !text.is_empty() {
                    out.push(Piece::Text(std::mem::take(&mut text)));
                }
                let entry = image.get_or_insert_with(|| (src.to_owned(), String::new()));
                entry.1.push_str(s);
            }
            None => {
                flush_image(&mut image, &mut out);
                text.push((s.clone(), tag.clone()));
            }
        }
    }
    flush_image(&mut image, &mut out);
    if !text.is_empty() || out.is_empty() {
        out.push(Piece::Text(text));
    }
    // Text beside a picture in a layout table sits after the picture's
    // column; on its own row that would be an indent.
    if out.len() > 1 {
        for piece in &mut out {
            if let Piece::Text(parts) = piece {
                while parts.first().is_some_and(|(s, _)| s.trim().is_empty()) {
                    parts.remove(0);
                }
                if let Some((s, _)) = parts.first_mut() {
                    *s = s.trim_start().to_owned();
                }
            }
        }
    }
    // Table columns are padded to their width.
    for piece in &mut out {
        if let Piece::Text(parts) = piece {
            while parts.last().is_some_and(|(s, _)| s.trim().is_empty()) {
                parts.pop();
            }
            if let Some((s, _)) = parts.last_mut() {
                *s = s.trim_end().to_owned();
            }
        }
    }
    out
}

/// Appends the mail `html` (of the message `key`) to `lines`, laid out to
/// `width`: its links into `links` and its pictures into `placed`, drawn
/// from `images` once there (loading, a caption with a spinner).
pub(super) fn render(
    key: &str,
    html: &str,
    width: u16,
    (images, spinner): (&HashMap<String, Loadable<ImageData>>, usize),
    lines: &mut Vec<Line<'static>>,
    placed: &mut Vec<Placed>,
    links: &mut Vec<LinkAt>,
) {
    let laid = joined(&layout(key, html, width), width);
    // The history a reply quotes, when the HTML did not mark it.
    let plain: Vec<String> = laid
        .iter()
        .map(|l| l.iter().map(|(s, _)| s.as_str()).collect())
        .collect();
    let plain_refs: Vec<&str> = plain.iter().map(String::as_str).collect();
    let end = quote_start(&plain_refs).unwrap_or(laid.len());

    let start = lines.len();
    let blank = |lines: &Vec<Line<'static>>| lines.last().is_none_or(|l| l.width() == 0);
    let mut last_image: Option<(String, usize)> = None;
    for (at, line) in laid[..end].iter().enumerate() {
        for piece in pieces(line) {
            match piece {
                Piece::Text(parts) => {
                    let empty = parts.iter().all(|(s, _)| s.trim().is_empty());
                    // At most one empty line in a row, none at the start:
                    // layout tables leave many.
                    if empty {
                        if lines.len() > start && !blank(lines) {
                            lines.push(Line::default());
                        }
                        continue;
                    }
                    let mut col: u16 = 0;
                    let mut spans = Vec::new();
                    for (text, tags) in parts {
                        let w = text.width() as u16;
                        if let Some(url) = link_of(&tags) {
                            match links.last_mut() {
                                Some(last)
                                    if last.line == lines.len()
                                        && last.url == url
                                        && last.cols.end == col =>
                                {
                                    last.cols.end = col + w;
                                }
                                _ => links.push(LinkAt {
                                    line: lines.len(),
                                    cols: col..col + w,
                                    url: url.to_owned(),
                                }),
                            }
                        }
                        spans.push(Span::styled(text, style(&tags)));
                        col += w;
                    }
                    lines.push(Line::from(spans));
                }
                Piece::Image { src, alt } => {
                    // Alt text wrapped over lines is the same picture.
                    let wrapped = last_image
                        .as_ref()
                        .is_some_and(|(last, line)| *last == src && line + 1 >= at);
                    last_image = Some((src.clone(), at));
                    if !wrapped {
                        image(&src, &alt, width, (images, spinner), lines, placed);
                    }
                }
            }
        }
    }
    while lines.len() > start && blank(lines) {
        lines.pop();
    }
}

/// A picture: its rows once loaded, a caption while it loads, nothing when
/// it failed or is a tracking pixel or spacer.
fn image(
    src: &str,
    alt: &str,
    width: u16,
    (images, spinner): (&HashMap<String, Loadable<ImageData>>, usize),
    lines: &mut Vec<Line<'static>>,
    placed: &mut Vec<Placed>,
) {
    match images.get(src) {
        Some(Loadable::Ready(data)) => {
            // Icons and spacers say little and would cut the text up.
            if data.0.width() <= ICON || data.0.height() <= ICON {
                return;
            }
            let Some(size) = super::images::inline_size(&data.0, Size::new(width, IMAGE_ROWS))
            else {
                return;
            };
            placed.push(Placed::new(
                lines.len(),
                0,
                src.to_owned(),
                data.clone(),
                size,
            ));
            lines.extend((0..size.height).map(|_| Line::default()));
        }
        Some(Loadable::Failed(_)) => {}
        None | Some(Loadable::Loading) => {
            let label = alt.trim().trim_start_matches('[').trim_end_matches(']');
            let label = if label.is_empty() || label.eq_ignore_ascii_case("image") {
                src.rsplit('/').next().unwrap_or(src)
            } else {
                label
            };
            lines.push(Line::from(vec![
                Span::styled("▣ ", theme::muted()),
                Span::styled(label.to_owned(), theme::muted()),
                Span::styled(
                    format!("  {}", SPINNER[spinner % SPINNER.len()]),
                    theme::muted(),
                ),
            ]));
        }
    }
}

/// Makes the links of a body drawn in `inner` at `scroll` terminal links:
/// `rows[i]` is the row line `i` starts on.
pub(super) fn link(
    buffer: &mut ratatui::buffer::Buffer,
    inner: ratatui::layout::Rect,
    links: &[LinkAt],
    rows: &[u16],
    scroll: u16,
) {
    for link in links {
        let Some(row) = rows.get(link.line) else {
            continue;
        };
        let Some(y) = row.checked_sub(scroll) else {
            continue;
        };
        if y >= inner.height {
            continue;
        }
        let xs = inner.x + link.cols.start..(inner.x + link.cols.end).min(inner.right());
        super::links::link_cells(buffer, inner.y + y, xs, &link.url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"<html><body>
<table><tr><td><img src="https://cdn.acme.example/avatar.png" alt=""></td>
<td><p>Mila Peters <b>assigned</b> <a href="https://jira.acme.example/browse/SHOP-142?atlOrigin=abc">SHOP-142</a> to you</p></td></tr></table>
<p><a href="https://jira.acme.example/browse/SHOP-142?atlOrigin=abc">View work item</a></p>
<div id="appendonsend"></div><hr><p>From: Lars</p><p>Older mail</p>
</body></html>"#;

    #[test]
    fn links_are_their_text_and_pictures_their_own_rows() {
        let mut lines = Vec::new();
        let mut placed = Vec::new();
        let mut links = Vec::new();
        render(
            "INBOX:1",
            HTML,
            60,
            (&HashMap::new(), 0),
            &mut lines,
            &mut placed,
            &mut links,
        );
        let text: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(text[0].starts_with("▣ avatar.png"), "{text:?}");
        assert!(
            text.iter()
                .any(|l| l == "Mila Peters assigned SHOP-142 to you"),
            "{text:?}"
        );
        assert!(
            !text
                .iter()
                .any(|l| l.contains("atlOrigin") || l.contains("Older mail")),
            "{text:?}"
        );
        let urls: Vec<(&str, u16)> = links
            .iter()
            .map(|l| (l.url.as_str(), l.cols.len() as u16))
            .collect();
        assert_eq!(
            urls,
            [
                ("https://jira.acme.example/browse/SHOP-142?atlOrigin=abc", 8),
                (
                    "https://jira.acme.example/browse/SHOP-142?atlOrigin=abc",
                    14
                ),
            ]
        );
        let first = &links[0];
        assert_eq!(
            &text[first.line][first.cols.start as usize..first.cols.end as usize],
            "SHOP-142"
        );
    }
}
