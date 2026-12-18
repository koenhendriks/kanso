//! Review threads shown as conversations, with Markdown bodies. Shared by
//! the Merge requests view and the ticket detail.

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use ratatui::Frame;
use std::collections::HashMap;

use ratatui::layout::{Rect, Size};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{SPINNER, theme};
use crate::app::state::{ImageData, Loadable};
use crate::domain::markdown::{Chunk, ImageRef, split};
use crate::domain::mr::ReviewThread;

/// Rows an image takes at most: more in a thread's own view than in the
/// description, which shares the panel with the rest of the ticket.
pub(super) const IMAGE_ROWS: u16 = 16;
pub(super) const DESCRIPTION_IMAGE_ROWS: u16 = 14;

/// An image waiting to be drawn over the blank rows kept for it, `line` rows
/// into the laid-out panel and `col` columns in (its body's indent). Built by
/// [`markdown_body`], drawn by [`draw_images`].
pub(super) enum Placed {
    Image {
        line: usize,
        col: i16,
        key: String,
        image: ImageData,
        size: Size,
    },
    /// A Markdown link's label on `line`, the cells `cols` of it, which is
    /// drawn without its address and made a terminal link to it once drawn.
    Link {
        line: usize,
        cols: std::ops::Range<u16>,
        url: String,
    },
}

impl Placed {
    pub(super) fn new(line: usize, col: i16, key: String, image: ImageData, size: Size) -> Self {
        Self::Image {
            line,
            col,
            key,
            image,
            size,
        }
    }

    fn line(&self) -> usize {
        match self {
            Self::Image { line, .. } | Self::Link { line, .. } => *line,
        }
    }
}

/// How a Markdown body is laid out in its box: the width inside the borders,
/// the tallest an image may be, and the columns every row (and image) sits in.
pub(super) struct BodyLayout<'a> {
    pub inner_width: u16,
    pub max_rows: u16,
    pub indent: &'a str,
}

/// Appends `body` to `lines` as Markdown wrapped to `layout`, each image a
/// caption row (see [`image_caption`]) with blank rows kept under it for the
/// picture that [`draw_images`] then draws. `on_image(start, rows)` lets the
/// caller mark the image's rows as a selectable target and say whether it is
/// the selected one (which highlights the caption); callers without selection
/// pass `|_, _| false`.
pub(super) fn markdown_body(
    body: &str,
    layout: BodyLayout,
    (images, spinner): (&HashMap<String, Loadable<ImageData>>, usize),
    mut on_image: impl FnMut(usize, usize) -> bool,
    lines: &mut Vec<Line<'static>>,
    placed: &mut Vec<Placed>,
) {
    let BodyLayout {
        inner_width,
        max_rows,
        indent,
    } = layout;
    let col = indent.chars().count() as u16;
    let width = inner_width.saturating_sub(col);
    let mut urls = Vec::new();
    for part in parts(body, width, Some(&mut urls)) {
        match part {
            Part::Lines(text) => {
                for line in wrap_indented(text, inner_width, indent) {
                    let line = place_links(line, lines.len(), &urls, placed);
                    lines.push(line);
                }
            }
            Part::Image(image) => {
                let loaded = images.get(&image.src);
                let size = match loaded {
                    Some(Loadable::Ready(data)) => {
                        super::images::inline_size(&data.0, Size::new(width, max_rows))
                    }
                    _ => None,
                };
                let rows = size.map_or(0, |s| usize::from(s.height));
                let selected = on_image(lines.len(), rows);
                lines.push(image_caption(
                    indent,
                    &image.label(),
                    loaded,
                    selected,
                    spinner,
                ));
                if let (Some(size), Some(Loadable::Ready(data))) = (size, loaded) {
                    placed.push(Placed::Image {
                        line: lines.len(),
                        col: col as i16,
                        key: image.src.clone(),
                        image: data.clone(),
                        size,
                    });
                    // Its rows, and one to keep what follows off the image.
                    lines.extend((0..=rows).map(|_| Line::default()));
                }
            }
        }
    }
}

/// Where each placed image sits once the text is wrapped, read before the
/// lines are handed to a `Paragraph` (which takes them by value).
pub(super) fn rows_above(lines: &[Line], placed: &[Placed], width: u16) -> Vec<u16> {
    placed
        .iter()
        .map(|p| wrapped_rows(&lines[..p.line()], width))
        .collect()
}

/// Draws each placed image over the rows kept for it, scrolled with the text.
pub(super) fn draw_images(
    frame: &mut Frame,
    inner: Rect,
    placed: &[Placed],
    rows_above: &[u16],
    scroll: u16,
) {
    for (p, above) in placed.iter().zip(rows_above) {
        let top = i32::from(*above) - i32::from(scroll);
        match p {
            Placed::Image {
                col,
                key,
                image,
                size,
                ..
            } => super::images::render_inline(
                frame,
                inner,
                key,
                &image.0,
                *size,
                (*col, top.clamp(i16::MIN.into(), i16::MAX.into()) as i16),
            ),
            Placed::Link { cols, url, .. } => {
                if (0..i32::from(inner.height)).contains(&top) {
                    let xs = inner.x + cols.start..(inner.x + cols.end).min(inner.right());
                    super::links::link_cells(frame.buffer_mut(), inner.y + top as u16, xs, url);
                }
            }
        }
    }
}

/// One thread with all its replies, scrollable, messages separated by a
/// thin rule. Images are drawn where they are once fetched (see
/// `GitlabState::images`), like the description's.
pub fn render(
    frame: &mut Frame,
    area: Rect,
    (title, thread, scroll): (String, &ReviewThread, u16),
    (images, spinner): (&HashMap<String, Loadable<ImageData>>, usize),
) {
    let current = theme::current();
    let inner_width = area.width.saturating_sub(2);
    let mut lines = Vec::new();
    let mut placed = Vec::new();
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
        markdown_body(
            body,
            BodyLayout {
                inner_width,
                max_rows: IMAGE_ROWS,
                indent: "  ",
            },
            (images, spinner),
            |_, _| false,
            &mut lines,
            &mut placed,
        );
        lines.push(Line::default());
    }

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(current.accent))
        .title(Line::styled(title, theme::bold()))
        .title_bottom(
            Line::styled(
                " r reply · x resolve · j/k scroll · h back ",
                theme::muted(),
            )
            .right_aligned(),
        );
    let inner = block.inner(area);
    let rows_above = rows_above(&lines, &placed, inner.width);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(block),
        area,
    );
    draw_images(frame, inner, &placed, &rows_above, scroll);
}

/// An image over the whole view, `index` of `count` that `j`/`k` step
/// through: the merge request description's, a Slack conversation's.
pub(super) fn render_full_image(
    frame: &mut Frame,
    area: Rect,
    (label, src): (&str, &str),
    (index, count): (usize, usize),
    (images, spinner): (&HashMap<String, Loadable<ImageData>>, usize),
) {
    let position = if count > 1 {
        format!(" {}/{count}", index + 1)
    } else {
        String::new()
    };
    let hints = if count > 1 {
        " j/k next/previous · esc back "
    } else {
        " esc back "
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::current().accent))
        .title(Line::styled(format!(" {label}{position} "), theme::bold()))
        .title_bottom(Line::styled(hints, theme::muted()).right_aligned());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let message = match images.get(src) {
        Some(Loadable::Ready(data)) if super::images::enabled() => {
            super::images::render_full(frame, inner, src, &data.0);
            return;
        }
        Some(Loadable::Ready(data)) => {
            format!("{}x{} pixels", data.0.width(), data.0.height())
        }
        Some(Loadable::Failed(error)) => format!("Could not load the image: {error}"),
        None | Some(Loadable::Loading) => {
            format!("{} Loading the image", SPINNER[spinner % SPINNER.len()])
        }
    };
    frame.render_widget(
        Paragraph::new(Line::styled(message, theme::muted()))
            .alignment(ratatui::layout::Alignment::Center),
        Rect {
            y: inner.y + inner.height / 2,
            height: 1.min(inner.height),
            ..inner
        },
    );
}

/// The caption row above an image: its name and how fetching it went, with a
/// cursor marker and the key to open it full size when it is selected. `indent`
/// aligns it with the body it sits in.
pub(super) fn image_caption(
    indent: &str,
    label: &str,
    loaded: Option<&Loadable<ImageData>>,
    selected: bool,
    spinner: usize,
) -> Line<'static> {
    let current = theme::current();
    let (glyph, label_style) = if selected {
        (
            "▸ ",
            Style::new()
                .fg(current.on_accent)
                .bg(current.accent)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        ("▣ ", theme::muted())
    };
    let mut spans = vec![
        Span::styled(format!("{indent}{glyph}"), Style::new().fg(current.accent)),
        Span::styled(label.to_owned(), label_style),
    ];
    match loaded {
        None | Some(Loadable::Loading) => spans.push(Span::styled(
            format!("  {} loading", SPINNER[spinner % SPINNER.len()]),
            theme::muted(),
        )),
        Some(Loadable::Failed(error)) => spans.push(Span::styled(
            format!("  could not load: {error}"),
            Style::new().fg(current.red),
        )),
        Some(Loadable::Ready(_)) if selected => {
            spans.push(Span::styled("  ⏎ full size", theme::muted()));
        }
        Some(Loadable::Ready(_)) => {}
    }
    Line::from(spans)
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
    markdown_parts(body, width)
        .into_iter()
        .flat_map(|part| match part {
            Part::Lines(lines) => lines,
            Part::Image(image) => {
                vec![Line::styled(format!("▣ {}", image.label()), theme::muted())]
            }
        })
        .collect()
}

/// Rendered Markdown with the images left for the caller to place.
pub enum Part {
    Lines(Vec<Line<'static>>),
    Image(ImageRef),
}

pub fn markdown_parts(body: &str, width: u16) -> Vec<Part> {
    parts(body, width, None)
}

/// With `links`, each link is drawn as its label alone, marked (see
/// [`LINK`]) with its index in `links`, which gets the address; without,
/// as tui-markdown draws it, `label (address)`, for lines drawn where
/// nothing places the links.
fn parts(body: &str, width: u16, mut links: Option<&mut Vec<String>>) -> Vec<Part> {
    let current = theme::current();
    let options = tui_markdown::Options::new(Styles {
        accent: current.accent,
        text: current.text,
        surface: current.surface,
        link: current.blue,
        quote: current.dim,
    })
    .table_width(width);
    let mut parts = Vec::new();
    let mut lines = Vec::new();
    for block in split(body) {
        match block {
            Chunk::Text(text) => lines.extend(
                tui_markdown::from_str_with_options(&text, &options)
                    .lines
                    .into_iter()
                    .map(owned)
                    .map(quote_bar)
                    .map(|line| match links.as_deref_mut() {
                        Some(links) => label_links(line, links),
                        None => line,
                    }),
            ),
            Chunk::Code { lang, code } => {
                if !lines.is_empty() {
                    lines.push(Line::default());
                }
                lines.extend(code_block(&lang, &code, width));
                lines.push(Line::default());
            }
            Chunk::Image(image) => {
                trim_blank_end(&mut lines);
                if !lines.is_empty() {
                    lines.push(Line::default());
                    parts.push(Part::Lines(std::mem::take(&mut lines)));
                }
                parts.push(Part::Image(image));
                lines.push(Line::default());
            }
        }
    }
    trim_blank_end(&mut lines);
    if !lines.is_empty() {
        parts.push(Part::Lines(lines));
    }
    parts
}

/// The red of a link label's underline color marks it while it is wrapped,
/// its green and blue holding the link's index; [`place_links`] takes it off
/// before anything is drawn.
const LINK: u8 = 0x4b;

const QUOTE_BAR: &str = "▎ ";

/// A quote's `>` (one per level) as a bar, like a code block's.
fn quote_bar(line: Line<'static>) -> Line<'static> {
    let depth = line
        .spans
        .iter()
        .take_while(|span| span.content == ">")
        .count();
    if depth == 0 {
        return line;
    }
    let mut spans: Vec<Span<'static>> = (0..depth)
        .map(|_| Span::styled(QUOTE_BAR, theme::border()))
        .collect();
    let mut rest = line.spans.into_iter().skip(depth).peekable();
    if rest.peek().is_some_and(|span| span.content == " ") {
        rest.next();
    }
    spans.extend(rest);
    Line::from(spans).style(line.style)
}

/// tui-markdown draws a link as `label (address)`, both underlined: here
/// the address goes into `links` and the label is marked with its index.
fn label_links(line: Line<'static>, links: &mut Vec<String>) -> Line<'static> {
    let underlined = |span: &Span| span.style.add_modifier.contains(Modifier::UNDERLINED);
    let mut spans: Vec<Span<'static>> = Vec::with_capacity(line.spans.len());
    let mut input = line.spans.into_iter().peekable();
    while let Some(span) = input.next() {
        let is_link_tail = span.content == " ("
            && spans.last().is_some_and(underlined)
            && input.peek().is_some_and(underlined);
        if !is_link_tail {
            spans.push(span);
            continue;
        }
        let Some(address) = input.next() else {
            break;
        };
        if !input.peek().is_some_and(|close| close.content == ")") {
            spans.push(span);
            spans.push(address);
            continue;
        }
        input.next();
        let index = links.len();
        links.push(address.content.into_owned());
        let marker = Color::Rgb(LINK, (index >> 8) as u8, index as u8);
        // A label right after another link's is not part of that one.
        for label in spans
            .iter_mut()
            .rev()
            .take_while(|s| underlined(s) && s.style.underline_color.is_none())
        {
            label.style.underline_color = Some(marker);
        }
    }
    Line::from(spans).style(line.style)
}

/// Takes the marks [`label_links`] put on `line` (number `at` among the
/// lines) off, placing each label's cells as a link to its address.
fn place_links(
    mut line: Line<'static>,
    at: usize,
    links: &[String],
    placed: &mut Vec<Placed>,
) -> Line<'static> {
    let mut col: u16 = 0;
    let mut open: Option<(usize, std::ops::Range<u16>)> = None;
    for span in &mut line.spans {
        let width = u16::try_from(span.width()).unwrap_or(u16::MAX);
        let index = match span.style.underline_color {
            Some(Color::Rgb(LINK, high, low)) => {
                span.style.underline_color = None;
                Some(usize::from(high) << 8 | usize::from(low))
            }
            _ => None,
        };
        match (&mut open, index) {
            (Some((current, cols)), Some(index)) if *current == index => cols.end = col + width,
            (_, index) => {
                if let Some((current, cols)) = open.take()
                    && let Some(url) = links.get(current)
                {
                    placed.push(Placed::Link {
                        line: at,
                        cols,
                        url: url.clone(),
                    });
                }
                open = index.map(|index| (index, col..col + width));
            }
        }
        col = col.saturating_add(width);
    }
    if let Some((current, cols)) = open
        && let Some(url) = links.get(current)
    {
        placed.push(Placed::Link {
            line: at,
            cols,
            url: url.clone(),
        });
    }
    line
}

fn trim_blank_end(lines: &mut Vec<Line<'static>>) {
    while lines.last().is_some_and(|l| l.width() == 0) {
        lines.pop();
    }
}

/// tui-markdown's defaults use fixed ANSI colors; its H1 is a cyan
/// background that some themes render as an unreadable block.
#[derive(Clone)]
struct Styles {
    accent: Color,
    text: Color,
    surface: Color,
    link: Color,
    quote: Color,
}

impl tui_markdown::StyleSheet for Styles {
    fn heading(&self, level: u8) -> Style {
        match level {
            1 | 2 => Style::new().fg(self.accent).add_modifier(Modifier::BOLD),
            _ => Style::new().add_modifier(Modifier::BOLD),
        }
    }

    fn code(&self) -> Style {
        Style::new().fg(self.text).bg(self.surface)
    }

    fn link(&self) -> Style {
        Style::new()
            .fg(self.link)
            .add_modifier(Modifier::UNDERLINED)
    }

    fn blockquote(&self) -> Style {
        Style::new().fg(self.quote).add_modifier(Modifier::ITALIC)
    }
}

/// Word-wraps `lines` to `width` columns with `indent` in front of every
/// row, so wrapped rows keep the indent a Paragraph's own wrapping drops.
/// Rows after the first also line up under a list item's text.
pub fn wrap_indented(lines: Vec<Line<'static>>, width: u16, indent: &str) -> Vec<Line<'static>> {
    let indent_width = Span::raw(indent).width();
    let room = usize::from(width).saturating_sub(indent_width).max(8);
    let mut out = Vec::new();
    for line in lines {
        // A quote's rows each keep its bars (`quote_bar`).
        let bars = line
            .spans
            .iter()
            .take_while(|span| span.content == QUOTE_BAR)
            .count();
        let hang = if bars > 0 {
            bars * Span::raw(QUOTE_BAR).width()
        } else {
            hanging_width(&line)
        }
        .min(room / 2);
        let mut continuation = vec![Span::raw(indent.to_owned())];
        if bars > 0 {
            continuation.extend((0..bars).map(|_| Span::styled(QUOTE_BAR, theme::border())));
        } else {
            continuation.push(Span::raw(" ".repeat(hang)));
        }
        let mut rows = Rows {
            out: &mut out,
            style: line.style,
            row: vec![Span::raw(indent.to_owned())],
            used: 0,
            fresh: true,
        };
        for (token, style) in tokens(&line) {
            let token_width = Span::raw(token.as_str()).width();
            if token.trim().is_empty() {
                // Spaces never start a row and are cut at its end.
                if rows.used == hang && !rows.fresh {
                    continue;
                }
                let fits = room.saturating_sub(rows.used).min(token_width);
                rows.push(" ".repeat(fits), style, fits);
                continue;
            }
            if rows.used + token_width > room && rows.used > hang {
                rows.next(&continuation, hang);
            }
            if rows.used + token_width <= room {
                rows.push(token, style, token_width);
                continue;
            }
            // A word longer than the row: break it by character.
            for c in token.chars() {
                let w = Span::raw(c.to_string()).width();
                if rows.used + w > room {
                    rows.next(&continuation, hang);
                }
                rows.push(c.to_string(), style, w);
            }
        }
        rows.finish();
    }
    out
}

struct Rows<'a> {
    out: &'a mut Vec<Line<'static>>,
    style: Style,
    row: Vec<Span<'static>>,
    used: usize,
    /// Still on the line's first row, where leading spaces are content.
    fresh: bool,
}

impl Rows<'_> {
    fn push(&mut self, text: String, style: Style, width: usize) {
        if !text.is_empty() {
            self.row.push(Span::styled(text, style));
        }
        self.used += width;
    }

    fn next(&mut self, continuation: &[Span<'static>], hang: usize) {
        self.finish();
        self.row.extend(continuation.iter().cloned());
        self.used = hang;
        self.fresh = false;
    }

    fn finish(&mut self) {
        let spans = std::mem::take(&mut self.row);
        self.out.push(Line::from(spans).style(self.style));
    }
}

/// Words and the whitespace between them, each with its span's style.
fn tokens(line: &Line<'static>) -> Vec<(String, Style)> {
    let mut tokens = Vec::new();
    for span in &line.spans {
        let style = line.style.patch(span.style);
        let mut current = String::new();
        let mut blank = None;
        for c in span.content.chars() {
            let is_blank = c == ' ';
            if blank.is_some_and(|b| b != is_blank) {
                tokens.push((std::mem::take(&mut current), style));
            }
            blank = Some(is_blank);
            current.push(c);
        }
        if !current.is_empty() {
            tokens.push((current, style));
        }
    }
    tokens
}

/// Leading spaces plus a list marker (`- `, `* `, `1. `), if any.
fn hanging_width(line: &Line) -> usize {
    let text = line_text(line);
    let rest = text.trim_start_matches(' ');
    let lead = text.len() - rest.len();
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let mut chars = rest.chars();
    let bullet = matches!(chars.next(), Some('-' | '*' | '+' | '•' | '▸' | '✎' | '✗'))
        && chars.next() == Some(' ');
    let marker = if bullet {
        2
    } else if digits > 0 && rest[digits..].starts_with(". ") {
        digits + 2
    } else {
        0
    };
    lead + marker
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

pub(super) fn local(at: Timestamp) -> ZonedDateTime {
    let tz = if cfg!(test) {
        TimeZone::UTC
    } else {
        TimeZone::system()
    };
    at.to_zoned_datetime(tz)
}

pub fn format_time(at: Timestamp) -> String {
    local(at).strftime("%d %b %H:%M").to_string()
}

pub fn format_clock(at: Timestamp) -> String {
    local(at).strftime("%H:%M").to_string()
}

pub fn day_of(at: Timestamp) -> jiff::civil::Date {
    local(at).date()
}

/// `Today`, `Yesterday`, or `Saturday, December 5th`, with the year when
/// it is not this one.
pub fn format_day(day: jiff::civil::Date, today: jiff::civil::Date) -> String {
    if day == today {
        return "Today".to_owned();
    }
    if today.yesterday().is_ok_and(|y| y == day) {
        return "Yesterday".to_owned();
    }
    let n = day.day();
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    let date = day.strftime("%A, %B ").to_string();
    if day.year() == today.year() {
        format!("{date}{n}{suffix}")
    } else {
        format!("{date}{n}{suffix}, {}", day.year())
    }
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

    fn body(markdown: &str, width: u16) -> (Vec<Line<'static>>, Vec<Placed>) {
        let mut lines = Vec::new();
        let mut placed = Vec::new();
        markdown_body(
            markdown,
            BodyLayout {
                inner_width: width,
                max_rows: 10,
                indent: "  ",
            },
            (&HashMap::new(), 0),
            |_, _| false,
            &mut lines,
            &mut placed,
        );
        (lines, placed)
    }

    /// Each placed link as its label (the text of its cells) and address.
    fn links(lines: &[Line], placed: &[Placed]) -> Vec<(String, String)> {
        placed
            .iter()
            .filter_map(|p| match p {
                Placed::Link { line, cols, url } => {
                    let text: String = line_text(&lines[*line])
                        .chars()
                        .skip(usize::from(cols.start))
                        .take(usize::from(cols.end - cols.start))
                        .collect();
                    Some((text, url.clone()))
                }
                Placed::Image { .. } => None,
            })
            .collect()
    }

    #[test]
    fn links_are_drawn_as_their_label_and_link_to_their_address() {
        let (lines, placed) = body(
            "[Robin Vos](https://git.acme.example/robin) mentioned this in \
             [commit c02dc8db](https://git.acme.example/shop/storefront/-/commit/c02dc8db) \
             of [https://jira.acme.example/browse/SHOP-142](https://jira.acme.example/browse/SHOP-142)",
            40,
        );
        let shown = text(&lines).join("\n");
        assert!(
            !shown.contains("(https"),
            "no address after a label:\n{shown}"
        );
        // A label's pieces on the rows it wraps over, put together again.
        let mut joined: Vec<(String, String)> = Vec::new();
        for (label, url) in links(&lines, &placed) {
            match joined.last_mut() {
                Some((text, last)) if *last == url => text.push_str(&label),
                _ => joined.push((label, url)),
            }
        }
        assert_eq!(
            joined,
            [
                (
                    "Robin Vos".to_owned(),
                    "https://git.acme.example/robin".to_owned()
                ),
                (
                    "commit c02dc8db".to_owned(),
                    "https://git.acme.example/shop/storefront/-/commit/c02dc8db".to_owned()
                ),
                (
                    "https://jira.acme.example/browse/SHOP-142".to_owned(),
                    "https://jira.acme.example/browse/SHOP-142".to_owned()
                ),
            ]
        );
        assert!(
            lines
                .iter()
                .flat_map(|l| &l.spans)
                .all(|span| span.style.underline_color.is_none()),
            "the marks are gone before drawing"
        );
    }

    #[test]
    fn a_label_wrapped_over_two_rows_links_on_both() {
        let (lines, placed) = body(
            "Reviewed in [the invoice export merge request](https://a.example/1) today",
            30,
        );
        let found = links(&lines, &placed);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().all(|(_, url)| url == "https://a.example/1"));
        assert_eq!(found[0].1, found[1].1);
    }

    #[test]
    fn links_side_by_side_keep_their_own_address() {
        let (lines, placed) = body("[one](https://a.example/1)[two](https://a.example/2)", 40);
        assert_eq!(
            links(&lines, &placed),
            [
                ("one".to_owned(), "https://a.example/1".to_owned()),
                ("two".to_owned(), "https://a.example/2".to_owned()),
            ]
        );
    }

    #[test]
    fn quotes_have_a_bar_on_every_row() {
        let (lines, _) = body(
            "Said:\n\n> A failing job now adds its subscription to a separate set\n>\n>> nested",
            36,
        );
        let quoted: Vec<String> = text(&lines).into_iter().skip(2).collect();
        assert!(quoted.len() >= 4, "{quoted:?}");
        assert!(
            quoted.iter().all(|row| row.starts_with("  ▎")),
            "every row, wrapped ones too, has the bar: {quoted:?}"
        );
        assert!(quoted.iter().all(|row| !row.contains('>')), "{quoted:?}");
        assert!(
            quoted.last().unwrap().starts_with("  ▎ ▎ nested"),
            "{quoted:?}"
        );
    }

    #[test]
    fn days_read_as_today_yesterday_or_the_date() {
        use jiff::civil::date;
        let today = date(2026, 12, 7);
        assert_eq!(format_day(today, today), "Today");
        assert_eq!(format_day(date(2026, 12, 6), today), "Yesterday");
        assert_eq!(
            format_day(date(2026, 12, 5), today),
            "Saturday, December 5th"
        );
        assert_eq!(format_day(date(2026, 11, 1), today), "Sunday, November 1st");
        assert_eq!(
            format_day(date(2026, 11, 22), today),
            "Sunday, November 22nd"
        );
        assert_eq!(
            format_day(date(2026, 11, 13), today),
            "Friday, November 13th"
        );
        assert_eq!(
            format_day(date(2025, 12, 23), today),
            "Tuesday, December 23rd, 2025"
        );
    }

    #[test]
    fn wrapped_rows_keep_their_indent_and_hang_under_list_items() {
        let lines = vec![
            Line::raw("one two three four five"),
            Line::raw("- alpha beta gamma delta"),
            Line::raw("abcdefghijklmnop"),
        ];
        assert_eq!(
            text(&wrap_indented(lines, 14, "  ")),
            [
                "  one two",
                "  three four",
                "  five",
                "  - alpha beta",
                "    gamma",
                "    delta",
                "  abcdefghijkl",
                "  mnop",
            ]
        );
    }

    #[test]
    fn headings_use_the_theme_not_a_background() {
        let lines = markdown("# Description\n\nBody", 40);
        let heading = &lines[0];
        assert!(heading.spans.iter().all(|s| s.style.bg.is_none()));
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
