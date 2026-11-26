//! Review threads shown as conversations, with Markdown bodies. Shared by
//! the Merge requests view and the ticket detail.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{SPINNER, theme};
use crate::app::state::Loadable;
use crate::domain::mr::ReviewThread;

/// One thread with all its replies, scrollable, messages separated by a
/// thin rule.
pub fn render(frame: &mut Frame, area: Rect, title: String, thread: &ReviewThread, scroll: u16) {
    let current = theme::current();
    let inner_width = area.width.saturating_sub(2);
    let mut lines = Vec::new();
    if let Some(location) = &thread.location {
        lines.push(Line::styled(location.clone(), theme::muted()));
        lines.push(Line::default());
    }
    let notes = std::iter::once((&thread.author, &thread.body, thread.created_at)).chain(
        thread
            .replies
            .iter()
            .map(|reply| (&reply.author, &reply.body, reply.created_at)),
    );
    for (i, (author, body, created_at)) in notes.enumerate() {
        if i > 0 {
            lines.push(Line::styled(
                "─".repeat(usize::from(inner_width)),
                theme::border(),
            ));
        }
        let mut head = vec![
            Span::styled(
                if i == 0 { "✎ " } else { "↳ " },
                Style::new().fg(current.accent),
            ),
            Span::styled(author.clone(), theme::bold()),
        ];
        if let Some(at) = created_at {
            head.push(Span::styled(
                format!("  {}", format_time(at)),
                theme::muted(),
            ));
        }
        lines.push(Line::from(head));
        // Indented under the author.
        for line in markdown(body, inner_width.saturating_sub(2)) {
            let mut indented = Line::from(Span::raw("  ")).style(line.style);
            indented.spans.extend(line.spans);
            lines.push(indented);
        }
        lines.push(Line::default());
    }

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(current.accent))
        .title(Line::styled(title, theme::bold()))
        .title_bottom(Line::styled(" j/k scroll · h back ", theme::muted()).right_aligned());
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(block),
        area,
    );
}

/// The end of a failed job's log, in its own colors. `from_bottom` counts
/// rows up from the end, where the error usually is.
pub fn render_job(
    frame: &mut Frame,
    area: Rect,
    title: String,
    log: Option<&Loadable<Vec<String>>>,
    (from_bottom, spinner): (u16, usize),
) {
    use ansi_to_tui::IntoText;

    let current = theme::current();
    let lines: Vec<Line<'static>> = match log {
        None => vec![Line::styled(
            "GitLab did not report an id for this job, so its log cannot be fetched.",
            theme::muted(),
        )],
        Some(Loadable::Loading) => vec![Line::styled(
            format!("{} Loading the job log…", SPINNER[spinner % SPINNER.len()]),
            Style::new().fg(current.accent),
        )],
        Some(Loadable::Failed(error)) => vec![Line::styled(
            format!("Could not load the job log: {error}"),
            Style::new().fg(current.red),
        )],
        Some(Loadable::Ready(log)) if log.is_empty() => {
            vec![Line::styled("The job log is empty.", theme::muted())]
        }
        Some(Loadable::Ready(log)) => log
            .iter()
            .map(|line| {
                line.as_bytes()
                    .into_text()
                    .ok()
                    .and_then(|text| text.lines.into_iter().next())
                    .unwrap_or_else(|| Line::raw(line.clone()))
            })
            .collect(),
    };

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(current.red))
        .title(Line::styled(title, theme::bold()))
        .title_bottom(
            Line::styled(" j/k scroll · g start · G end · h back ", theme::muted()).right_aligned(),
        );
    let inner = block.inner(area);
    let total = wrapped_rows(&lines, inner.width);
    let top = total
        .saturating_sub(inner.height)
        .saturating_sub(from_bottom);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((top, 0))
            .block(block),
        area,
    );
}

/// Markdown as terminal lines, `width` wide at most for tables and code.
///
/// Fenced code is rendered here rather than by tui-markdown: it only styles
/// fences naming a language its highlighter knows, so an unlabelled fence
/// (common in review comments) came out as plain text. Every code block now
/// gets a bar and a raised background, and known languages keep their colors.
pub fn markdown(body: &str, width: u16) -> Vec<Line<'static>> {
    let options = tui_markdown::Options::default().table_width(width);
    let mut lines = Vec::new();
    for block in split(body) {
        match block {
            Chunk::Text(text) => lines.extend(
                tui_markdown::from_str_with_options(&text, &options)
                    .lines
                    .into_iter()
                    .map(owned),
            ),
            Chunk::Code { lang, code } => {
                if !lines.is_empty() {
                    lines.push(Line::default());
                }
                lines.extend(code_block(&lang, &code, width));
                lines.push(Line::default());
            }
        }
    }
    while lines.last().is_some_and(|l| l.width() == 0) {
        lines.pop();
    }
    lines
}

enum Chunk {
    Text(String),
    Code { lang: String, code: String },
}

/// Splits Markdown into prose and fenced code blocks (``` or ~~~, at least
/// three, closed by the same character run). An unclosed fence runs to the end.
fn split(body: &str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut text = String::new();
    let mut open: Option<(String, String, String)> = None; // fence, lang, code
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some((fence, lang, code)) = &mut open {
            if trimmed.trim_end().starts_with(fence.as_str())
                && trimmed.trim_end().chars().all(|c| fence.starts_with(c))
            {
                chunks.push(Chunk::Code {
                    lang: std::mem::take(lang),
                    code: std::mem::take(code),
                });
                open = None;
            } else {
                code.push_str(line);
                code.push('\n');
            }
            continue;
        }
        match fence_of(trimmed) {
            Some(fence) => {
                if !text.is_empty() {
                    chunks.push(Chunk::Text(std::mem::take(&mut text)));
                }
                let lang = trimmed[fence.len()..].trim().to_owned();
                open = Some((fence, lang, String::new()));
            }
            None => {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    if let Some((_, lang, code)) = open {
        chunks.push(Chunk::Code { lang, code });
    }
    if !text.is_empty() {
        chunks.push(Chunk::Text(text));
    }
    chunks
}

fn fence_of(line: &str) -> Option<String> {
    let first = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let run = line.chars().take_while(|c| *c == first).count();
    (run >= 3).then(|| first.to_string().repeat(run))
}

/// `suggestion:-0+0` (GitLab) or `php startinline` name `suggestion`, `php`.
fn language(info: &str) -> &str {
    info.split([':', ' ', ',']).next().unwrap_or_default()
}

fn code_block(info: &str, code: &str, width: u16) -> Vec<Line<'static>> {
    let current = theme::current();
    let lang = language(info);
    let background = Style::new().bg(current.surface);
    let bar = Span::styled("▎ ", Style::new().fg(current.accent).bg(current.surface));

    // Let tui-markdown highlight a known language, then drop its fence lines.
    let highlighted: Vec<Line<'static>> = if lang.is_empty() {
        code.lines().map(|l| Line::raw(l.to_owned())).collect()
    } else {
        let source = format!("```{lang}\n{code}```\n");
        tui_markdown::from_str(&source)
            .lines
            .into_iter()
            .map(owned)
            .filter(|line| !line_text(line).starts_with("```"))
            .collect()
    };

    let mut lines = Vec::new();
    if !lang.is_empty() {
        lines.push(pad(
            Line::from(vec![
                bar.clone(),
                Span::styled(lang.to_owned(), theme::muted().bg(current.surface)),
            ]),
            width,
            background,
        ));
    }
    for line in highlighted {
        let mut spans = vec![bar.clone()];
        spans.extend(line.spans.into_iter().map(|span| {
            // Unhighlighted text keeps the normal text color on the band.
            let style = if span.style.fg.is_none() {
                span.style.fg(current.text)
            } else {
                span.style
            };
            Span::styled(span.content, style.bg(current.surface))
        }));
        lines.push(pad(Line::from(spans), width, background));
    }
    lines
}

/// Fills the line to `width` so the background reads as one band.
fn pad(mut line: Line<'static>, width: u16, style: Style) -> Line<'static> {
    let missing = usize::from(width).saturating_sub(line.width());
    if missing > 0 {
        line.spans.push(Span::styled(" ".repeat(missing), style));
    }
    line
}

fn line_text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

fn owned(line: Line<'_>) -> Line<'static> {
    let spans: Vec<Span<'static>> = line
        .spans
        .into_iter()
        .map(|span| Span::styled(span.content.into_owned(), span.style))
        .collect();
    let mut owned = Line::from(spans).style(line.style);
    owned.alignment = line.alignment;
    owned
}

/// Rows `lines` take once a wrapping paragraph lays them out at `width`.
pub fn wrapped_rows(lines: &[Line], width: u16) -> u16 {
    let width = usize::from(width.max(1));
    lines
        .iter()
        .map(|line| line.width().max(1).div_ceil(width) as u16)
        .sum()
}

/// Scroll offset that shows the thread at `picked` (a range of `lines`)
/// in `area`: only as far as needed for its bottom, never past its top.
pub fn scroll_to(lines: &[Line], picked: std::ops::Range<usize>, area: Rect) -> u16 {
    let above = wrapped_rows(&lines[..picked.start], area.width);
    let bottom = above + wrapped_rows(&lines[picked], area.width);
    bottom.saturating_sub(area.height).min(above)
}

pub fn format_time(at: Timestamp) -> String {
    let tz = if cfg!(test) {
        TimeZone::UTC
    } else {
        TimeZone::system()
    };
    at.to_zoned_datetime(tz).strftime("%d %b %H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| line_text(l).trim_end().to_owned())
            .collect()
    }

    #[test]
    fn splits_prose_and_fenced_code() {
        let body = "Before\n\n```\nid;slug\n10;web\n```\n\nAfter\n~~~sql\nselect 1;\n~~~\n";
        let chunks = split(body);
        assert!(matches!(&chunks[0], Chunk::Text(t) if t.starts_with("Before")));
        assert!(
            matches!(&chunks[1], Chunk::Code { lang, code } if lang.is_empty() && code == "id;slug\n10;web\n")
        );
        assert!(matches!(&chunks[2], Chunk::Text(t) if t.contains("After")));
        assert!(matches!(&chunks[3], Chunk::Code { lang, .. } if lang == "sql"));
    }

    #[test]
    fn unlabelled_code_gets_bar_and_band_without_fence_lines() {
        let lines = markdown("Look:\n\n```\nid;slug\n10;web\n```\n", 30);
        let rendered = text(&lines);
        assert!(rendered.contains(&"▎ id;slug".to_owned()), "{rendered:?}");
        assert!(
            !rendered.iter().any(|l| l.contains("```")),
            "fences are dropped: {rendered:?}"
        );
        let code = lines
            .iter()
            .find(|l| line_text(l).contains("10;web"))
            .unwrap();
        assert_eq!(code.width(), 30, "padded to a full band");
    }

    #[test]
    fn labelled_code_shows_language_and_keeps_highlighting() {
        let lines = markdown("```php\n$rows = $query->cursor();\n```", 40);
        let rendered = text(&lines);
        assert_eq!(rendered[0], "▎ php");
        let code = lines
            .iter()
            .find(|l| line_text(l).contains("$rows"))
            .unwrap();
        assert!(
            code.spans
                .iter()
                .any(|s| matches!(s.style.fg, Some(ratatui::style::Color::Rgb(..)))),
            "highlighted: {code:?}"
        );
    }

    #[test]
    fn gitlab_suggestions_name_their_kind() {
        let lines = markdown("```suggestion:-0+0\n$x = 1;\n```", 20);
        assert_eq!(text(&lines)[0], "▎ suggestion");
    }
}
