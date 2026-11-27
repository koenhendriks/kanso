//! Lists in boxes, one per section, drawn like the board's cards: a
//! rounded border with the section's title and count in its top edge. The
//! box is made of plain lines, so a list keeps scrolling as one paragraph.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use super::theme;

pub struct Section {
    pub title: String,
    pub count: Option<usize>,
    pub lines: Vec<Line<'static>>,
    /// Holds the cursor: drawn in the accent color, like a focused card.
    pub active: bool,
}

/// The sections boxed `width` wide, a blank line between them, and the
/// row each section's first line ended up on.
pub fn boxed(sections: Vec<Section>, width: u16) -> (Vec<Line<'static>>, Vec<usize>) {
    let width = usize::from(width);
    let inner = width.saturating_sub(2);
    let mut lines = Vec::new();
    let mut starts = Vec::new();
    for (index, section) in sections.into_iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        let border = if section.active {
            Style::new()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            theme::border()
        };
        let title = if section.active {
            theme::bold().fg(theme::accent())
        } else {
            theme::bold()
        };
        let mut top = vec![
            Span::styled("╭ ", border),
            Span::styled(section.title, title),
        ];
        if let Some(count) = section.count {
            top.push(Span::styled(format!(" {count}"), theme::muted()));
        }
        top.push(Span::raw(" "));
        let used: usize = top.iter().map(Span::width).sum();
        top.push(Span::styled(
            format!("{}╮", "─".repeat(width.saturating_sub(used + 1))),
            border,
        ));
        lines.push(fit(Line::from(top), width));
        starts.push(lines.len());
        for line in section.lines {
            let mut row = vec![Span::styled("│", border)];
            row.extend(fit(line, inner).spans);
            row.push(Span::styled("│", border));
            lines.push(Line::from(row));
        }
        lines.push(Line::styled(format!("╰{}╯", "─".repeat(inner)), border));
    }
    (lines, starts)
}

/// `line` cut to `width` columns and padded to exactly that, so the right
/// border lines up.
pub fn fit(line: Line<'static>, width: usize) -> Line<'static> {
    let mut left = width;
    let mut spans = Vec::new();
    for span in line.spans {
        if left == 0 {
            break;
        }
        let mut text = String::new();
        for c in span.content.chars() {
            let w = c.width().unwrap_or(0);
            if w > left {
                left = 0;
                break;
            }
            left -= w;
            text.push(c);
        }
        spans.push(Span::styled(text, span.style));
    }
    if left > 0 {
        spans.push(Span::raw(" ".repeat(left)));
    }
    Line::from(spans).style(line.style)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn sections_are_boxed_with_their_title_in_the_top_edge() {
        let (lines, starts) = boxed(
            vec![
                Section {
                    title: "Reviews".into(),
                    count: Some(2),
                    lines: vec![
                        Line::raw(" !6 waiting"),
                        Line::raw(" !7 a much longer line"),
                    ],
                    active: false,
                },
                Section {
                    title: "Tickets".into(),
                    count: None,
                    lines: vec![Line::raw(" KAN-1")],
                    active: true,
                },
            ],
            20,
        );
        assert_eq!(
            text(&lines),
            [
                "╭ Reviews 2 ───────╮",
                "│ !6 waiting       │",
                "│ !7 a much longer │",
                "╰──────────────────╯",
                "",
                "╭ Tickets ─────────╮",
                "│ KAN-1            │",
                "╰──────────────────╯",
            ]
        );
        assert_eq!(starts, [1, 6]);
    }
}
