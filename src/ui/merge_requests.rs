use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect, Size};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{SPINNER, images, mr, sections, theme, thread};
use crate::app::state::{
    DetailState, ImageData, ItemView, Loadable, MERGED_PAGE, MrPane, PanelSection, State,
};
use crate::domain::mr::{FailedJob, ReviewThread};
use crate::domain::{MergeRequest, MrState};

thread_local! {
    /// Measured while drawing the focused panel, handed to `update` by
    /// `ui::view`: only the drawn panel knows how its rows wrap.
    static PANEL_ROOMS: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn take_panel_rooms() -> Vec<u16> {
    PANEL_ROOMS.take()
}

/// For each panel row, how many lines j can scroll past where the cursor
/// alone puts it, before the row's content (up to the next row) is all
/// in view.
fn rooms(lines: &[Line], rows: &[std::ops::Range<usize>], area: Rect) -> Vec<u16> {
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            let end = rows.get(i + 1).map_or(lines.len(), |next| next.start);
            let bottom = thread::wrapped_rows(&lines[..end], area.width);
            let follow = thread::scroll_to(lines, row.clone(), area);
            bottom.saturating_sub(area.height).saturating_sub(follow)
        })
        .collect()
}

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let gitlab = &state.gitlab;
    if !gitlab.enabled {
        let message = gitlab.sync.error.clone().unwrap_or_else(|| {
            "GitLab is not set up: fill in host and token under [gitlab] in config.toml".into()
        });
        render_message(frame, area, &message);
        return;
    }
    if gitlab.rows().is_empty() {
        if let Some(message) = super::no_match(&gitlab.filter) {
            render_message(frame, area, &message);
            return;
        }
        let message = if gitlab.sync.in_flight {
            "Loading merge requests…"
        } else {
            "No open merge requests of yours or waiting for your review."
        };
        render_message(frame, area, message);
        return;
    }

    if let MrPane::Image { index } = gitlab.pane {
        render_image(frame, area, state, index);
        return;
    }

    let [list_area, detail_area] = if area.width >= 120 {
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area)
    } else {
        Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(area)
    };
    render_list(frame, list_area, state);
    render_panel(frame, detail_area, state);
}

/// The side panel of the selected merge request, or its chat.
pub fn render_panel(frame: &mut Frame, area: Rect, state: &State) {
    let gitlab = &state.gitlab;
    match gitlab.selected() {
        Some(mr) if gitlab.pane == MrPane::Chat => {
            let key = crate::domain::IssueKey(mr.id.0.clone());
            super::chat::render(frame, area, state.chats.get(&key), state.spinner);
        }
        Some(mr) => render_detail(frame, area, state, mr),
        None => {}
    }
}

fn render_list(frame: &mut Frame, area: Rect, state: &State) {
    let gitlab = &state.gitlab;
    // A column between the boxes and the side panel next to them.
    let area = Rect {
        width: area.width.saturating_sub(1),
        ..area
    };
    let mut boxes: Vec<sections::Section> = Vec::new();
    // The section holding the cursor, and its line there.
    let mut selected: Option<(usize, usize)> = None;
    let mut index = 0;
    // Every project in the view, sorted: its position picks its color, so a
    // project has one color across sections and neighbouring groups differ.
    let mut projects: Vec<String> = gitlab.rows().iter().map(|mr| mr.project.clone()).collect();
    projects.sort();
    projects.dedup();
    let palette = project_palette();
    for (title, list) in gitlab.sections() {
        let mut lines = Vec::new();
        let merged_section = title == "Recently merged";
        if list.is_empty() {
            let text = if merged_section && gitlab.merged_loading {
                "   loading…"
            } else {
                "   none"
            };
            lines.push(Line::styled(text, theme::muted()));
        }
        let mut project: Option<&str> = None;
        for mr in &list {
            if gitlab.by_project && project != Some(mr.project.as_str()) {
                project = Some(mr.project.as_str());
                let count = list.iter().filter(|m| m.project == mr.project).count();
                let position = projects.iter().position(|p| *p == mr.project).unwrap_or(0);
                let color = palette[position % palette.len()];
                lines.push(project_header(&mr.project, count, color));
            }
            let is_selected = index == gitlab.cursor;
            if is_selected {
                selected = Some((boxes.len(), lines.len()));
            }
            lines.push(row(state, mr, is_selected));
            index += 1;
        }
        // The row after the merged ones; the cursor can land on it.
        if merged_section && gitlab.merged_more {
            let is_selected = gitlab.on_load_more();
            if is_selected {
                selected = Some((boxes.len(), lines.len()));
            }
            let text = if gitlab.merged_loading {
                format!(
                    "   {} loading more…",
                    SPINNER[state.spinner % SPINNER.len()]
                )
            } else {
                format!(
                    "{}↓ load {MERGED_PAGE} more",
                    if is_selected { " ▸ " } else { "   " }
                )
            };
            let style = if is_selected {
                theme::bold().fg(theme::accent())
            } else {
                theme::muted()
            };
            lines.push(Line::styled(text, style));
        }
        boxes.push(sections::Section {
            title,
            count: Some(list.len()),
            lines,
            active: false,
        });
    }
    if let Some((at, _)) = selected {
        boxes[at].active = true;
    }
    let (lines, starts) = sections::boxed(boxes, area.width);
    let selected_line = selected.map_or(0, |(at, line)| starts[at] + line);
    let height = usize::from(area.height);
    // Keep the box's bottom edge in view under the selected row.
    let offset = (selected_line + 2).saturating_sub(height);
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);
}

/// Everything about the selected merge request: status, who approved and
/// reviews it, its ticket, and the open review threads and failed jobs.
fn render_detail(frame: &mut Frame, area: Rect, state: &State, mr: &MergeRequest) {
    let current = theme::current();
    // The panel's cursor row (see GitlabState::panel_rows), while focused.
    let cursor = match state.gitlab.pane {
        MrPane::Panel { cursor, .. } => Some(cursor),
        _ => None,
    };
    let mut selected_line = None;
    // Where each panel row starts and ends, in `lines`.
    let mut rows: Vec<std::ops::Range<usize>> = Vec::new();
    // Images go on top of blank lines reserved for them, once the text is drawn.
    let mut placed: Vec<Placed> = Vec::new();
    let mut lines = vec![Line::styled(mr.title.clone(), theme::bold())];
    let mut badge = vec![Span::raw("")];
    badge.extend(mr::badge(mr));
    lines.push(Line::from(badge));
    lines.push(Line::default());

    let fact = |label: &str, value: String| {
        Line::from(vec![
            Span::styled(format!("{label:<11}"), theme::muted()),
            Span::raw(value),
        ])
    };
    lines.push(fact("Branch", mr.source_branch.clone()));
    if let Some(at) = mr.merged_at {
        lines.push(fact("Merged", thread::format_time(at)));
    }
    if !mr.partial {
        lines.push(fact("Author", mr.author.name.clone()));
        if !mr.assignees.is_empty() {
            let names: Vec<&str> = mr.assignees.iter().map(|a| a.name.as_str()).collect();
            lines.push(fact("Assigned", names.join(", ")));
        }
        if !mr.reviewers.is_empty() {
            let names: Vec<&str> = mr.reviewers.iter().map(|r| r.name.as_str()).collect();
            lines.push(fact("Reviewers", names.join(", ")));
        }
    }
    if mr.state == MrState::Opened && !mr.partial {
        if let Some(pipeline) = mr.pipeline {
            lines.push(fact("Pipeline", pipeline.label().to_owned()));
        }
        if let Some((given, required)) = mr.approvals() {
            let by = if mr.approved_by.is_empty() {
                String::new()
            } else {
                format!(" by {}", mr.approved_by.join(", "))
            };
            lines.push(fact("Approvals", format!("{given}/{required}{by}")));
        }
        if !mr.merge_status.is_empty() {
            lines.push(fact("Status", mr.merge_status.replace('_', " ")));
        }
    }
    if let Some(key) = state.ticket_of(&mr.id) {
        let summary = state
            .issues
            .get(key)
            .map(|i| format!("{key}  {}", i.summary))
            .unwrap_or_else(|| key.to_string());
        lines.push(fact("Ticket", summary));
    }
    lines.push(Line::styled(mr.web_url.clone(), theme::muted()));

    if mr.partial {
        lines.push(Line::default());
        lines.push(Line::styled(
            "Only known from Jira's development panel; GitLab has not provided its details.",
            theme::muted(),
        ));
    } else {
        lines.push(Line::default());
        match state.gitlab.detail(&mr.id) {
            None | Some(DetailState::Loading) => {
                lines.push(Line::styled(
                    "Loading the description and review threads…",
                    theme::muted(),
                ));
            }
            Some(DetailState::Failed(error)) => lines.push(Line::styled(
                format!("Could not load the merge request's details: {error}"),
                Style::new().fg(current.red),
            )),
            Some(DetailState::Ready(detail)) => {
                if let MrPane::Item(ItemView::Thread { index, scroll }) = state.gitlab.pane
                    && let Some(open) = detail.threads.get(index)
                {
                    let title = format!(
                        " {} · thread {}/{} ",
                        mr.reference(),
                        index + 1,
                        detail.threads.len()
                    );
                    thread::render(
                        frame,
                        area,
                        (title, open, scroll),
                        (&state.gitlab.images, state.spinner),
                    );
                    return;
                }
                // Jobs come after the threads in the list of items.
                if let MrPane::Item(ItemView::Job { index, from_bottom }) = state.gitlab.pane
                    && let Some(job) = index
                        .checked_sub(detail.threads.len())
                        .and_then(|i| detail.failed_jobs.get(i))
                {
                    let title =
                        format!(" {} · {} ({}) failed ", mr.reference(), job.name, job.stage);
                    let log = job.id.and_then(|id| state.gitlab.job_logs.get(&id));
                    thread::render_job(frame, area, title, log, (from_bottom, state.spinner));
                    return;
                }
                // Rows are counted in the order of GitlabState::panel_rows.
                let mut is_cursor = |line: usize, lines_after: usize| {
                    let here = cursor == Some(rows.len());
                    if here {
                        selected_line = Some(line..lines_after);
                    }
                    rows.push(line..lines_after);
                    here
                };
                let folds = state.gitlab.folds;
                // Inside the borders; rows are wrapped here so they keep their indent.
                let inner_width = area.width.saturating_sub(2);
                let width = inner_width.saturating_sub(2);

                let description = detail.description.trim();
                if !description.is_empty() {
                    let folded = folds.folded(PanelSection::Description);
                    let start = lines.len();
                    let selected = is_cursor(start, start + 1);
                    lines.push(section_header(
                        "Description",
                        None,
                        folded,
                        selected,
                        current.accent,
                    ));
                    for part in thread::markdown_parts(description, width)
                        .into_iter()
                        .filter(|_| !folded)
                    {
                        match part {
                            thread::Part::Lines(text) => {
                                lines.extend(thread::wrap_indented(text, inner_width, "  "));
                            }
                            thread::Part::Image(image) => {
                                let loaded = state.gitlab.images.get(&image.src);
                                let size = match loaded {
                                    Some(Loadable::Ready(data)) => images::inline_size(
                                        &data.0,
                                        Size::new(width, INLINE_IMAGE_ROWS),
                                    ),
                                    _ => None,
                                };
                                let rows = size.map_or(0, |s| usize::from(s.height));
                                let start = lines.len();
                                let selected = is_cursor(start, start + 1 + rows);
                                lines.push(image_line(
                                    &image.label(),
                                    loaded,
                                    selected,
                                    state.spinner,
                                ));
                                if let (Some(size), Some(Loadable::Ready(data))) = (size, loaded) {
                                    placed.push(Placed {
                                        line: lines.len(),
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
                    lines.push(Line::default());
                }

                // Merged and closed merge requests have nothing left to discuss.
                if mr.state == MrState::Opened {
                    if detail.threads.is_empty() {
                        lines.push(Line::styled("No open review threads", theme::muted()));
                    } else {
                        let folded = folds.folded(PanelSection::Threads);
                        let start = lines.len();
                        let selected = is_cursor(start, start + 1);
                        let count = Some(detail.threads.len());
                        lines.push(section_header(
                            "Open threads",
                            count,
                            folded,
                            selected,
                            current.accent,
                        ));
                        for thread in detail.threads.iter().filter(|_| !folded) {
                            let body: Vec<Line<'static>> = thread
                                .body
                                .lines()
                                .take(6)
                                .map(|l| Line::raw(crate::domain::markdown::name_images(l)))
                                .collect();
                            let body = thread::wrap_indented(body, inner_width, "    ");
                            // Selecting only restyles the head, so it wraps the same.
                            let head = |selected| {
                                thread::wrap_indented(
                                    vec![thread_line(thread, selected)],
                                    inner_width,
                                    "",
                                )
                            };
                            let replies = reply_lines(thread, inner_width);
                            let start = lines.len();
                            let end = start + head(false).len() + body.len() + replies.len();
                            let selected = is_cursor(start, end);
                            lines.extend(head(selected));
                            lines.extend(body);
                            lines.extend(replies);
                        }
                    }

                    if !detail.failed_jobs.is_empty() {
                        lines.push(Line::default());
                        let folded = folds.folded(PanelSection::Jobs);
                        let start = lines.len();
                        let selected = is_cursor(start, start + 1);
                        let count = Some(detail.failed_jobs.len());
                        lines.push(section_header(
                            "Failed jobs",
                            count,
                            folded,
                            selected,
                            current.red,
                        ));
                        for job in detail.failed_jobs.iter().filter(|_| !folded) {
                            let start = lines.len();
                            let selected = is_cursor(start, start + 1);
                            lines.push(job_line(job, selected));
                        }
                    }
                }
            }
        }
    }

    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::border())
        .title(Line::styled(
            format!(" {} {} ", mr.project, mr.reference()),
            theme::bold(),
        ));
    if matches!(state.gitlab.pane, MrPane::Panel { .. }) {
        block = block
            .border_style(Style::new().fg(current.accent))
            .title_bottom(
                Line::styled(
                    " ⏎ fold/open · d desc · t threads · \\ ticket · h back ",
                    theme::muted(),
                )
                .right_aligned(),
            );
    }
    let inner = block.inner(area);
    // Follow the cursor; Ctrl-d/u add scrolling on top, for long sections.
    let extra = match state.gitlab.pane {
        MrPane::Panel { scroll, .. } => scroll,
        _ => 0,
    };
    let follow = selected_line.map_or(0, |picked| thread::scroll_to(&lines, picked, inner));
    let most = thread::wrapped_rows(&lines, inner.width).saturating_sub(inner.height);
    let scroll = follow.saturating_add(extra).min(most.max(follow));
    if cursor.is_some() {
        PANEL_ROOMS.set(rooms(&lines, &rows, inner));
    }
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

/// One of the description's images over the whole view.
pub fn render_image(frame: &mut Frame, area: Rect, state: &State, index: usize) {
    let images_list = state.gitlab.selected_images();
    let Some(image) = images_list.get(index) else {
        return;
    };
    let count = images_list.len();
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
        .border_style(Style::new().fg(theme::accent()))
        .title(Line::styled(
            format!(" {}{position} ", image.label()),
            theme::bold(),
        ))
        .title_bottom(Line::styled(hints, theme::muted()).right_aligned());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let message = match state.gitlab.images.get(&image.src) {
        Some(Loadable::Ready(data)) if images::enabled() => {
            images::render_full(frame, inner, &image.src, &data.0);
            return;
        }
        Some(Loadable::Ready(data)) => {
            format!("{}x{} pixels", data.0.width(), data.0.height())
        }
        Some(Loadable::Failed(error)) => format!("Could not load the image: {error}"),
        None | Some(Loadable::Loading) => format!(
            "{} Loading the image",
            SPINNER[state.spinner % SPINNER.len()]
        ),
    };
    frame.render_widget(
        Paragraph::new(Line::styled(message, theme::muted())).alignment(Alignment::Center),
        Rect {
            y: inner.y + inner.height / 2,
            height: 1.min(inner.height),
            ..inner
        },
    );
}

/// Rows a description image takes in the side panel at most.
pub(super) const INLINE_IMAGE_ROWS: u16 = 14;

/// An image waiting to be drawn over the blank lines from `line` on.
struct Placed {
    line: usize,
    key: String,
    image: ImageData,
    size: Size,
}

/// The selectable caption above an image: its name, or how loading went.
pub(super) fn image_line(
    label: &str,
    loaded: Option<&Loadable<ImageData>>,
    selected: bool,
    spinner: usize,
) -> Line<'static> {
    let current = theme::current();
    let (marker, style) = if selected {
        (
            "  ▸ ",
            Style::new()
                .fg(current.on_accent)
                .bg(current.accent)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        ("  ▣ ", theme::muted())
    };
    let mut spans = vec![
        Span::styled(marker, Style::new().fg(current.accent)),
        Span::styled(label.to_owned(), style),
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

/// `▾ Open threads 3`: folded sections point right, unfolded ones down.
pub(super) fn section_header(
    title: &str,
    count: Option<usize>,
    folded: bool,
    selected: bool,
    color: Color,
) -> Line<'static> {
    let current = theme::current();
    let arrow = if folded { "▸ " } else { "▾ " };
    let style = if selected {
        Style::new()
            .fg(current.on_accent)
            .bg(color)
            .add_modifier(Modifier::BOLD)
    } else {
        theme::bold().fg(color)
    };
    let mut spans = vec![Span::styled(format!("{arrow}{title}"), style)];
    if let Some(count) = count {
        spans.push(Span::styled(format!(" {count}"), theme::muted()));
    }
    if selected {
        let hint = if folded { "  ⏎ unfold" } else { "  ⏎ fold" };
        spans.push(Span::styled(hint, theme::muted()));
    }
    Line::from(spans)
}

fn thread_line(thread: &ReviewThread, selected: bool) -> Line<'static> {
    let current = theme::current();
    let (marker, author_style) = if selected {
        (
            "  ▸ ",
            Style::new()
                .fg(current.on_accent)
                .bg(current.accent)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        ("  ✎ ", theme::bold())
    };
    let mut spans = vec![
        Span::styled(marker, Style::new().fg(current.accent)),
        Span::styled(thread.author.clone(), author_style),
    ];
    if let Some(location) = &thread.location {
        spans.push(Span::styled(format!("  {location}"), theme::muted()));
    }
    let count = thread.replies.len();
    if count > 0 {
        let word = if count == 1 { "reply" } else { "replies" };
        let names = reply_names(thread);
        let text = if names.is_empty() {
            format!("  · {count} {word}")
        } else {
            format!("  · {count} {word}; {names}")
        };
        spans.push(Span::styled(text, theme::muted()));
    }
    Line::from(spans)
}

/// Who replied, by first name, the first three without repeats; a fourth
/// becomes an ellipsis.
fn reply_names(thread: &ReviewThread) -> String {
    let mut names: Vec<&str> = Vec::new();
    for note in &thread.replies {
        let first = note
            .author
            .split_whitespace()
            .next()
            .unwrap_or(&note.author);
        if !first.is_empty() && !names.contains(&first) {
            names.push(first);
        }
    }
    let mut shown = names.iter().take(3).copied().collect::<Vec<_>>().join(", ");
    if names.len() > 3 {
        shown.push_str(", …");
    }
    shown
}

/// Each reply under a thread's first message, indented behind a line.
fn reply_lines(thread: &ReviewThread, width: u16) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for note in &thread.replies {
        let mut block = vec![Line::styled(note.author.clone(), theme::bold())];
        block.extend(
            note.body
                .lines()
                .take(6)
                .map(|l| Line::raw(crate::domain::markdown::name_images(l))),
        );
        let mut wrapped = thread::wrap_indented(block, width, "    │ ");
        // The line down the left that marks the reply is dimmed; the text is not.
        for line in &mut wrapped {
            if let Some(bar) = line.spans.first_mut() {
                bar.style = theme::muted();
            }
        }
        out.append(&mut wrapped);
    }
    out
}

fn job_line(job: &FailedJob, selected: bool) -> Line<'static> {
    let current = theme::current();
    let (marker, name_style) = if selected {
        (
            "  ▸ ",
            Style::new()
                .fg(current.on_accent)
                .bg(current.red)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        ("  ✗ ", Style::new())
    };
    let mut spans = vec![
        Span::styled(marker, Style::new().fg(current.red)),
        Span::styled(format!("{} ({})", job.name, job.stage), name_style),
    ];
    if selected {
        spans.push(Span::styled("  ⏎ show the log", theme::muted()));
    }
    Line::from(spans)
}

/// `▍ riverfront  acmecorp/ 3`: the project name in its own color, the
/// group dimmed.
pub(super) fn project_header(project: &str, count: usize, color: Color) -> Line<'static> {
    let (group, name) = match project.rsplit_once('/') {
        Some((group, name)) => (format!("{group}/"), name),
        None => (String::new(), project),
    };
    Line::from(vec![
        Span::styled("  ▍", Style::new().fg(color)),
        Span::styled(name.to_owned(), theme::bold().fg(color)),
        Span::styled(format!("  {group}"), theme::muted()),
        Span::styled(format!(" {count}"), theme::muted()),
    ])
}

/// The theme's distinct colors for project headers. Themes often reuse a
/// color (matte-black's blue is its accent), so duplicates are dropped. Red
/// is left out: it means "failed" elsewhere.
pub(super) fn project_palette() -> Vec<Color> {
    let current = theme::current();
    let mut palette = Vec::new();
    for color in [
        current.accent,
        current.blue,
        current.magenta,
        current.green,
        current.cyan,
    ] {
        if !palette.contains(&color) {
            palette.push(color);
        }
    }
    palette
}

fn row(state: &State, mr: &MergeRequest, selected: bool) -> Line<'static> {
    let marker = if selected { " ▸ " } else { "   " };
    let title_style = if selected {
        theme::bold().fg(theme::accent())
    } else {
        Style::new()
    };
    let mut spans = vec![Span::styled(marker, title_style)];
    spans.extend(mr::badge(mr));
    spans.push(Span::styled(format!("  {}", mr.title), title_style));
    // Grouped by project, the header above already names it.
    if !state.gitlab.by_project {
        spans.push(Span::styled(format!("  {}", mr.project), theme::muted()));
    }
    if !mr.authored_by_me {
        spans.push(Span::styled(
            format!("  by {}", mr.author.name),
            theme::muted(),
        ));
    }
    if let Some(key) = state.ticket_of(&mr.id) {
        spans.push(Span::styled(format!("  {key}"), theme::bold()));
    }
    if let Some(at) = mr.merged_at {
        spans.push(Span::styled(
            format!("  {}", thread::format_time(at)),
            theme::muted(),
        ));
    }
    Line::from(spans)
}

fn render_message(frame: &mut Frame, area: Rect, message: &str) {
    let lines = vec![
        Line::styled("Merge requests", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(message.to_owned(), theme::muted()),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
