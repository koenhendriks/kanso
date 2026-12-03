use std::collections::HashMap;
use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::{Rect, Size};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::merge_requests::{INLINE_IMAGE_ROWS, image_line};
use super::{images, mr, theme, thread};
use crate::app::state::{
    DetailState, GitlabState, ImageData, ItemView, Loadable, ReviewItem, TicketFolds, TicketPane,
    TicketRow, TicketSection,
};
use crate::domain::{Comments, Issue, MergeRequest, MrState};

/// A ticket's merge request with its review detail, when loaded.
pub type LinkedMr<'a> = (&'a MergeRequest, Option<&'a DetailState>);

/// A description image waiting to be drawn over the blank rows kept for it,
/// `line` rows into the laid-out detail.
struct Placed {
    line: usize,
    key: String,
    image: ImageData,
    size: Size,
}

/// What the detail shows of one ticket.
pub struct Ticket<'a> {
    pub issue: &'a Issue,
    pub mrs: &'a [LinkedMr<'a>],
    /// `None` where they are not loaded, as in the board's preview.
    pub comments: Option<&'a Loadable<Comments>>,
    pub folds: TicketFolds,
    /// Description images, by their attachment URL (`State::ticket_images`).
    pub images: &'a HashMap<String, Loadable<ImageData>>,
}

/// `focused` is the full detail view (with `pane` for thread navigation);
/// otherwise this is the board's preview pane.
pub fn render(
    frame: &mut Frame,
    area: Rect,
    ticket: Ticket,
    (scroll, pane): (u16, TicketPane),
    focused: bool,
    (gitlab, spinner): (&GitlabState, usize),
) {
    let Ticket {
        issue,
        mrs,
        comments,
        folds,
        images,
    } = ticket;
    let pane = if focused { pane } else { TicketPane::Ticket };
    let items = open_items(mrs);
    match (pane, &items) {
        (TicketPane::Item(ItemView::Thread { index, scroll }), items) => {
            if let Some(ReviewItem::Thread(mr, open)) = items.get(index) {
                let title = format!(
                    " {} · {} · thread {} ",
                    issue.key,
                    mr.reference(),
                    index + 1
                );
                thread::render(
                    frame,
                    area,
                    (title, open, scroll),
                    (&gitlab.images, spinner),
                );
                return;
            }
        }
        (TicketPane::Item(ItemView::Job { index, from_bottom }), items) => {
            if let Some(ReviewItem::Job(mr, job)) = items.get(index) {
                let title = format!(
                    " {} · {} · {} ({}) failed ",
                    issue.key,
                    mr.reference(),
                    job.name,
                    job.stage
                );
                let log = job.id.and_then(|id| gitlab.job_logs.get(&id));
                thread::render_job(frame, area, title, log, (from_bottom, spinner));
                return;
            }
        }
        _ => {}
    }
    // The row the cursor is on, counted as `TicketFolds::rows` does.
    let rows = folds.rows(!mrs.is_empty(), items.len(), comments.is_some());
    let picking = match pane {
        TicketPane::Picking { cursor } => rows.get(cursor).copied(),
        _ => None,
    };
    let on = |section| picking == Some(TicketRow::Section(section));

    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if focused {
            Style::new().fg(theme::accent())
        } else {
            theme::border()
        })
        .title(Line::from(Span::styled(
            format!(" {} ", issue.key),
            theme::bold().fg(theme::accent()),
        )))
        .title(
            Line::from(Span::styled(
                format!(" {} ", issue.issue_type),
                theme::issue_type(&issue.issue_type),
            ))
            .right_aligned(),
        );
    if focused {
        let hints = if picking.is_some() {
            " j/k move · ⏎ fold/open · h back "
        } else {
            " esc back · j/k scroll · l sections · c claude · o browser "
        };
        block = block.title_bottom(Line::styled(hints, theme::muted()).right_aligned());
    }
    let inner = block.inner(area);

    let mut meta = vec![Span::styled(
        issue.status.name.clone(),
        theme::status(issue.status.category),
    )];
    if let Some(priority) = &issue.priority {
        meta.push(Span::styled(" · ", theme::muted()));
        meta.push(Span::raw(format!("{priority} priority")));
    }
    meta.push(Span::styled(" · ", theme::muted()));
    meta.push(Span::raw(
        issue
            .assignee
            .as_ref()
            .map(|a| a.display_name.clone())
            .unwrap_or_else(|| "Unassigned".into()),
    ));

    let mut lines = vec![
        Line::styled(issue.summary.clone(), theme::bold()),
        Line::default(),
        Line::from(meta),
    ];
    let tags: Vec<&str> = issue
        .labels
        .iter()
        .chain(&issue.components)
        .map(String::as_str)
        .collect();
    if !tags.is_empty() {
        lines.push(Line::styled(tags.join(" · "), theme::muted()));
    }
    lines.push(Line::default());

    let accent = theme::current().accent;
    // Lines under a section title keep the same margin as in the Merge
    // requests view; wrapped rows stay inside it.
    let indented = inner.width.saturating_sub(2);
    let mut picked = None;
    let mut placed: Vec<Placed> = Vec::new();
    let header = |lines: &mut Vec<Line<'static>>,
                  picked: &mut Option<Range<usize>>,
                  section,
                  title: &str,
                  count| {
        let selected = on(section);
        if selected {
            *picked = Some(lines.len()..lines.len() + 1);
        }
        let folded = folds.folded(section);
        lines.push(super::merge_requests::section_header(
            title, count, folded, selected, accent,
        ));
        !folded
    };
    if !mrs.is_empty()
        && header(
            &mut lines,
            &mut picked,
            TicketSection::MergeRequests,
            "Merge requests",
            Some(mrs.len()),
        )
    {
        let offset = lines.len();
        let item = match picking {
            Some(TicketRow::Item(index)) => Some(index),
            _ => None,
        };
        let (mr_lines, selected) = merge_request_lines(mrs, focused, item);
        if let Some(range) = selected {
            picked = Some(range.start + offset..range.end + offset);
        }
        lines.extend(mr_lines);
    }
    if !mrs.is_empty() {
        lines.push(Line::default());
    }

    if header(
        &mut lines,
        &mut picked,
        TicketSection::Description,
        "Description",
        None,
    ) {
        if issue.description_md.trim().is_empty() {
            lines.push(Line::styled("  No description.", theme::muted()));
        } else {
            for part in thread::markdown_parts(&issue.description_md, indented) {
                match part {
                    thread::Part::Lines(text) => {
                        lines.extend(thread::wrap_indented(text, inner.width, "  "));
                    }
                    thread::Part::Image(image) => {
                        let loaded = images.get(&image.src);
                        let size = match loaded {
                            Some(Loadable::Ready(data)) => {
                                images::inline_size(&data.0, Size::new(indented, INLINE_IMAGE_ROWS))
                            }
                            _ => None,
                        };
                        lines.push(image_line(&image.label(), loaded, false, spinner));
                        if let (Some(size), Some(Loadable::Ready(data))) = (size, loaded) {
                            placed.push(Placed {
                                line: lines.len(),
                                key: image.src.clone(),
                                image: data.clone(),
                                size,
                            });
                            // Its rows, and one to keep what follows off the image.
                            let rows = usize::from(size.height);
                            lines.extend((0..=rows).map(|_| Line::default()));
                        }
                    }
                }
            }
        }
    }
    if let Some(comments) = comments {
        lines.push(Line::default());
        let count = match comments {
            Loadable::Ready(comments) => Some(comments.total.max(comments.latest.len())),
            _ => None,
        };
        if header(
            &mut lines,
            &mut picked,
            TicketSection::Comments,
            "Comments",
            count,
        ) {
            lines.extend(comment_lines(comments, inner.width));
        }
    }

    // While picking a thread, follow the selection instead of the scroll.
    let scroll = picked.map_or(scroll, |range| thread::scroll_to(&lines, range, inner));
    // Where each image sits once the text is wrapped, read before the lines
    // are handed to the Paragraph.
    let rows_above: Vec<u16> = placed
        .iter()
        .map(|p| thread::wrapped_rows(&lines[..p.line], inner.width))
        .collect();
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(block),
        area,
    );
    for (p, above) in placed.iter().zip(rows_above) {
        let top = i32::from(above) - i32::from(scroll);
        images::render_inline(
            frame,
            inner,
            &p.key,
            &p.image.0,
            p.size,
            (2, top.clamp(i16::MIN.into(), i16::MAX.into()) as i16),
        );
    }
}

/// The ticket's latest comments as a conversation, newest at the bottom,
/// under the Comments title.
fn comment_lines(comments: &Loadable<Comments>, width: u16) -> Vec<Line<'static>> {
    match comments {
        Loadable::Loading => vec![Line::styled("  Loading the comments…", theme::muted())],
        Loadable::Failed(error) => vec![Line::styled(
            format!("  Could not load the comments: {error}"),
            Style::new().fg(theme::error()),
        )],
        Loadable::Ready(comments) if comments.latest.is_empty() => {
            vec![Line::styled("  No comments.", theme::muted())]
        }
        Loadable::Ready(comments) => {
            let mut lines = Vec::new();
            let shown = comments.latest.len();
            if comments.total > shown {
                lines.push(Line::styled(
                    format!("  The latest {shown}"),
                    theme::muted(),
                ));
            }
            for (index, comment) in comments.latest.iter().enumerate() {
                if index > 0 || comments.total > shown {
                    lines.push(Line::default());
                }
                let mut head = vec![
                    Span::raw("  "),
                    Span::styled(comment.author.clone(), theme::bold()),
                ];
                if let Some(at) = comment.created {
                    head.push(Span::styled(
                        format!("  {}", thread::format_time(at)),
                        theme::muted(),
                    ));
                }
                lines.push(Line::from(head));
                lines.extend(thread::wrap_indented(
                    thread::markdown(&comment.body_md, width.saturating_sub(4)),
                    width,
                    "    ",
                ));
            }
            lines
        }
    }
}

/// Loaded review threads, then failed jobs, per open merge request: the
/// order they are listed and `State::ticket_items`, which the keys navigate.
fn open_items<'a>(mrs: &[LinkedMr<'a>]) -> Vec<ReviewItem<'a>> {
    mrs.iter()
        .filter(|(mr, _)| mr.state == MrState::Opened)
        .filter_map(|(mr, detail)| match detail {
            Some(DetailState::Ready(detail)) => Some((*mr, detail)),
            _ => None,
        })
        .flat_map(|(mr, detail)| {
            detail
                .threads
                .iter()
                .map(move |t| ReviewItem::Thread(mr, t))
                .chain(
                    detail
                        .failed_jobs
                        .iter()
                        .map(move |j| ReviewItem::Job(mr, j)),
                )
        })
        .collect()
}

/// Under the Merge requests title. Threads and failed jobs are only listed
/// in the full detail view; the preview pane keeps to one status line per
/// merge request. Returns the lines and, while picking, the range of the
/// selected thread.
fn merge_request_lines(
    mrs: &[LinkedMr],
    full: bool,
    picking: Option<usize>,
) -> (Vec<Line<'static>>, Option<Range<usize>>) {
    let current = theme::current();
    let mut lines = Vec::new();
    let mut picked = None;
    let mut thread_index = 0;
    for (mr, detail) in mrs {
        let mut head = vec![Span::raw("  ")];
        head.extend(mr::badge(mr));
        head.push(Span::raw(format!("  {}", mr.title)));
        head.push(Span::styled(format!("  {}", mr.project), theme::muted()));
        lines.push(Line::from(head));

        let mut facts = vec![format!("branch {}", mr.source_branch)];
        if mr.state == MrState::Opened && !mr.partial {
            if let Some(pipeline) = mr.pipeline {
                facts.push(format!("pipeline {}", pipeline.label()));
            }
            if let Some((given, required)) = mr.approvals() {
                let by = if mr.approved_by.is_empty() {
                    String::new()
                } else {
                    format!(" by {}", mr.approved_by.join(", "))
                };
                facts.push(format!("approvals {given}/{required}{by}"));
            }
            if mr.unresolved_threads > 0 {
                facts.push(format!("{} open threads", mr.unresolved_threads));
            }
            if !mr.merge_status.is_empty() {
                facts.push(mr.merge_status.replace('_', " "));
            }
        }
        lines.push(Line::styled(
            format!("    {}", facts.join(" · ")),
            theme::muted(),
        ));

        if !full || mr.state != MrState::Opened {
            continue;
        }
        match detail {
            Some(DetailState::Loading) => {
                lines.push(Line::styled("    loading review threads…", theme::muted()));
            }
            Some(DetailState::Failed(error)) => lines.push(Line::styled(
                format!("    could not load review threads: {error}"),
                Style::new().fg(current.red),
            )),
            Some(DetailState::Ready(detail)) => {
                for thread in &detail.threads {
                    let selected = picking == Some(thread_index);
                    let start = lines.len();
                    let (marker, author_style) = if selected {
                        (
                            "    ▸ ",
                            Style::new()
                                .fg(current.on_accent)
                                .bg(current.accent)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        ("    ✎ ", theme::bold())
                    };
                    let first_line = thread.body.lines().next().unwrap_or_default();
                    let excerpt: String = crate::domain::markdown::name_images(first_line)
                        .chars()
                        .take(120)
                        .collect();
                    let mut spans = vec![
                        Span::styled(marker, Style::new().fg(current.accent)),
                        Span::styled(thread.author.clone(), author_style),
                    ];
                    if let Some(location) = &thread.location {
                        spans.push(Span::styled(format!("  {location}"), theme::muted()));
                    }
                    match thread.replies.len() {
                        0 => {}
                        1 => spans.push(Span::styled("  · 1 reply", theme::muted())),
                        n => spans.push(Span::styled(format!("  · {n} replies"), theme::muted())),
                    }
                    spans.push(Span::raw(format!("  {excerpt}")));
                    lines.push(Line::from(spans));
                    if selected {
                        picked = Some(start..lines.len());
                    }
                    thread_index += 1;
                }
                for job in &detail.failed_jobs {
                    let selected = picking == Some(thread_index);
                    if selected {
                        picked = Some(lines.len()..lines.len() + 1);
                    }
                    let (marker, style) = if selected {
                        (
                            "    ▸ ",
                            Style::new()
                                .fg(current.on_accent)
                                .bg(current.red)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        ("    ✗ ", Style::new())
                    };
                    let mut spans = vec![
                        Span::styled(marker, Style::new().fg(current.red)),
                        Span::styled(format!("{} ({}) failed", job.name, job.stage), style),
                    ];
                    if selected {
                        spans.push(Span::styled("  ⏎ show the log", theme::muted()));
                    }
                    lines.push(Line::from(spans));
                    thread_index += 1;
                }
            }
            None => {}
        }
    }
    (lines, picked)
}

pub fn render_empty(frame: &mut Frame, area: Rect) {
    render_message(
        frame,
        area,
        None,
        Line::styled("No ticket selected", theme::muted()),
    );
}

/// A ticket that is still being fetched, or could not be.
pub fn render_message(frame: &mut Frame, area: Rect, title: Option<&str>, message: Line) {
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::border());
    if let Some(title) = title {
        block = block.title(Line::styled(format!(" {title} "), theme::bold()));
    }
    frame.render_widget(Paragraph::new(message).block(block), area);
}
