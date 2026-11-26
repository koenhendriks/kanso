use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{SPINNER, mr, theme, thread};
use crate::app::state::{DetailState, MERGED_PAGE, MrPane, State};
use crate::domain::{MergeRequest, MrState};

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
        let message = if gitlab.sync.in_flight {
            "Loading merge requests…"
        } else {
            "No open merge requests of yours or waiting for your review."
        };
        render_message(frame, area, message);
        return;
    }

    let [list_area, detail_area] = if area.width >= 120 {
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area)
    } else {
        Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(area)
    };
    render_list(frame, list_area, state);
    if let Some(mr) = gitlab.selected() {
        render_detail(frame, detail_area, state, mr);
    }
}

fn render_list(frame: &mut Frame, area: Rect, state: &State) {
    let gitlab = &state.gitlab;
    let mut lines: Vec<Line> = Vec::new();
    let mut selected_line = 0;
    let mut index = 0;
    // Every project in the view, sorted: its position picks its color, so a
    // project has one color across sections and neighbouring groups differ.
    let mut projects: Vec<String> = gitlab.rows().iter().map(|mr| mr.project.clone()).collect();
    projects.sort();
    projects.dedup();
    let palette = project_palette();
    for (title, list) in gitlab.sections() {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(vec![
            Span::styled(format!(" {title} "), theme::bold().fg(theme::accent())),
            Span::styled(list.len().to_string(), theme::muted()),
        ]));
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
            let selected = index == gitlab.cursor;
            if selected {
                selected_line = lines.len();
            }
            lines.push(row(state, mr, selected));
            index += 1;
        }
    }

    // The row after the merged ones; the cursor can land on it.
    if gitlab.merged_more {
        let selected = gitlab.on_load_more();
        if selected {
            selected_line = lines.len();
        }
        let text = if gitlab.merged_loading {
            format!(
                "   {} loading more…",
                SPINNER[state.spinner % SPINNER.len()]
            )
        } else {
            format!(
                "{}↓ load {MERGED_PAGE} more",
                if selected { " ▸ " } else { "   " }
            )
        };
        let style = if selected {
            theme::bold().fg(theme::accent())
        } else {
            theme::muted()
        };
        lines.push(Line::styled(text, style));
    }

    let height = usize::from(area.height);
    let offset = selected_line.saturating_sub(height.saturating_sub(2));
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);
}

/// Everything about the selected merge request: status, who approved and
/// reviews it, its ticket, and the open review threads and failed jobs.
fn render_detail(frame: &mut Frame, area: Rect, state: &State, mr: &MergeRequest) {
    let current = theme::current();
    let picking = match state.gitlab.pane {
        MrPane::Threads { cursor } => Some(cursor),
        _ => None,
    };
    let mut selected_line = None;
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
                if let MrPane::Thread { index, scroll } = state.gitlab.pane
                    && let Some(open) = detail.threads.get(index)
                {
                    let title = format!(
                        " {} · thread {}/{} ",
                        mr.reference(),
                        index + 1,
                        detail.threads.len()
                    );
                    thread::render(frame, area, title, open, scroll);
                    return;
                }
                // Jobs come after the threads in the list of items.
                if let MrPane::Job { index, from_bottom } = state.gitlab.pane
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
                let description = detail.description.trim();
                if !description.is_empty() {
                    lines.push(Line::styled(
                        "Description",
                        theme::bold().fg(current.accent),
                    ));
                    lines.extend(thread::markdown(description, area.width.saturating_sub(2)));
                    lines.push(Line::default());
                }
                // Merged and closed merge requests have nothing left to discuss.
                let open = mr.state == MrState::Opened;
                if open {
                    let heading = format!("Open threads ({})", detail.threads.len());
                    lines.push(Line::styled(heading, theme::bold().fg(current.accent)));
                }
                for (i, thread) in detail.threads.iter().enumerate().filter(|_| open) {
                    let selected = picking == Some(i);
                    let start = lines.len();
                    let (marker, author_style) = if selected {
                        (
                            "▸ ",
                            Style::new()
                                .fg(current.on_accent)
                                .bg(current.accent)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        ("✎ ", theme::bold())
                    };
                    let mut head = vec![
                        Span::styled(marker, Style::new().fg(current.accent)),
                        Span::styled(thread.author.clone(), author_style),
                    ];
                    if let Some(location) = &thread.location {
                        head.push(Span::styled(format!("  {location}"), theme::muted()));
                    }
                    match thread.replies.len() {
                        0 => {}
                        1 => head.push(Span::styled("  · 1 reply", theme::muted())),
                        n => head.push(Span::styled(format!("  · {n} replies"), theme::muted())),
                    }
                    lines.push(Line::from(head));
                    for body_line in thread.body.lines().take(6) {
                        lines.push(Line::raw(format!("  {body_line}")));
                    }
                    if selected {
                        selected_line = Some(start..lines.len());
                    }
                }
                if open && !detail.failed_jobs.is_empty() {
                    lines.push(Line::default());
                    lines.push(Line::styled("Failed jobs", theme::bold().fg(current.red)));
                    for (j, job) in detail.failed_jobs.iter().enumerate() {
                        let selected = picking == Some(detail.threads.len() + j);
                        if selected {
                            selected_line = Some(lines.len()..lines.len() + 1);
                        }
                        let (marker, name_style) = if selected {
                            (
                                "▸ ",
                                Style::new()
                                    .fg(current.on_accent)
                                    .bg(current.red)
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            ("✗ ", Style::new())
                        };
                        let mut spans = vec![
                            Span::styled(marker, Style::new().fg(current.red)),
                            Span::styled(format!("{} ({})", job.name, job.stage), name_style),
                        ];
                        if selected {
                            spans.push(Span::styled("  ⏎ show the log", theme::muted()));
                        }
                        lines.push(Line::from(spans));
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
    let hints = match state.gitlab.pane {
        MrPane::Threads { .. } => Some(" j/k thread · ⏎ open · h back "),
        MrPane::Panel { .. } => Some(" j/k scroll · ⏎ threads · t ticket · h back "),
        _ => None,
    };
    if let Some(hints) = hints {
        block = block
            .border_style(Style::new().fg(current.accent))
            .title_bottom(Line::styled(hints, theme::muted()).right_aligned());
    }
    let inner = block.inner(area);
    let scroll = match (selected_line, state.gitlab.pane) {
        (Some(picked), _) => thread::scroll_to(&lines, picked, inner),
        (None, MrPane::Panel { scroll }) => scroll,
        _ => 0,
    };
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(block),
        area,
    );
}

/// `▍ riverfront  acmecorp/ 3`: the project name in its own color, the
/// group dimmed.
fn project_header(project: &str, count: usize, color: Color) -> Line<'static> {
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
fn project_palette() -> Vec<Color> {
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
