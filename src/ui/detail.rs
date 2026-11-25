use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{mr, theme};
use crate::app::state::DetailState;
use crate::domain::{Issue, MergeRequest, MrState};

/// A ticket's merge request with its review detail, when loaded.
pub type LinkedMr<'a> = (&'a MergeRequest, Option<&'a DetailState>);

pub fn render(
    frame: &mut Frame,
    area: Rect,
    issue: &Issue,
    mrs: &[LinkedMr],
    scroll: u16,
    focused: bool,
) {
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
        block = block.title_bottom(
            Line::styled(
                " esc back · j/k scroll · c claude · w worktree · o browser ",
                theme::muted(),
            )
            .right_aligned(),
        );
    }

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

    if !mrs.is_empty() {
        lines.extend(merge_request_lines(mrs, focused));
        lines.push(Line::default());
    }

    let mut text = Text::from(lines);
    if issue.description_md.trim().is_empty() {
        text.push_line(Line::styled("No description.", theme::muted()));
    } else {
        text.extend(tui_markdown::from_str(&issue.description_md).lines);
    }

    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(block),
        area,
    );
}

/// Threads and failed jobs are only listed in the full detail view; the
/// preview pane keeps to one status line per merge request.
fn merge_request_lines(mrs: &[LinkedMr], full: bool) -> Vec<Line<'static>> {
    let current = theme::current();
    let mut lines = vec![Line::styled(
        "Merge requests",
        theme::bold().fg(current.accent),
    )];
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
                    let first_line = thread.body.lines().next().unwrap_or_default();
                    let excerpt: String = first_line.chars().take(120).collect();
                    let location = thread
                        .location
                        .as_ref()
                        .map(|l| format!("{l}  "))
                        .unwrap_or_default();
                    lines.push(Line::from(vec![
                        Span::styled("    ✎ ", Style::new().fg(current.accent)),
                        Span::styled(format!("{} ", thread.author), theme::bold()),
                        Span::styled(location, theme::muted()),
                        Span::raw(excerpt),
                    ]));
                }
                for job in &detail.failed_jobs {
                    lines.push(Line::from(vec![
                        Span::styled("    ✗ ", Style::new().fg(current.red)),
                        Span::raw(format!("{} ({}) failed", job.name, job.stage)),
                    ]));
                }
            }
            None => {}
        }
    }
    lines
}

pub fn render_empty(frame: &mut Frame, area: Rect) {
    frame.render_widget(
        Paragraph::new(Line::styled("No ticket selected", theme::muted())).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme::border()),
        ),
        area,
    );
}
