use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{theme, thread};
use crate::app::dashboard::{self, Entry, Reason, Section, Subject};
use crate::app::state::{MrPane, State};

/// Width of the ticket key or merge request reference column.
const LABEL: usize = 11;
/// The marker in front of the label.
const MARKER: usize = 3;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let entries = dashboard::entries(state);
    let area = if state.dashboard_panel_open() {
        if let MrPane::Image { index } = state.gitlab.pane {
            return super::merge_requests::render_image(frame, area, state, index);
        }
        // Like the Merge requests view: beside the list, or under it.
        let [list, panel] = if area.width >= 120 {
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area)
        } else {
            Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(area)
        };
        super::merge_requests::render_panel(frame, panel, state);
        list
    } else {
        area
    };
    // An open panel stays when its merge request no longer needs me.
    if entries.is_empty() {
        let waiting = !state.armed.jira && state.sync.last_ok.is_none();
        let text = if waiting {
            "Loading what needs you…"
        } else {
            "Nothing needs you right now."
        };
        return message(frame, area, text);
    }
    let cursor = dashboard::cursor(state, &entries);
    // The titles start in one column, after the longest reason.
    let width = entries
        .iter()
        .flat_map(|entry| &entry.reasons)
        .map(|reason| text(reason).chars().count())
        .max()
        .unwrap_or(0);
    let area = area.inner(ratatui::layout::Margin::new(1, 0));
    let mut lines: Vec<Line> = Vec::new();
    let mut selected_line = 0;
    let mut section: Option<Section> = None;
    // Grouped by project: a project keeps one color across sections, and
    // neighbouring groups differ, as in the Merge requests view.
    let grouped = state.gitlab.by_project;
    let mut projects: Vec<String> = entries
        .iter()
        .filter_map(|entry| dashboard::project(state, entry))
        .collect();
    projects.sort();
    projects.dedup();
    let palette = super::merge_requests::project_palette();
    let mut group: Option<String> = None;
    for (index, entry) in entries.iter().enumerate() {
        if section != Some(entry.section) {
            group = None;
            section = Some(entry.section);
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            let count = entries
                .iter()
                .filter(|e| e.section == entry.section)
                .count();
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {} ", entry.section.title()),
                    theme::bold().fg(theme::accent()),
                ),
                Span::styled(count.to_string(), theme::muted()),
            ]));
        }
        let project = dashboard::project(state, entry);
        if grouped && project.is_some() && project != group {
            let name = project.clone().unwrap_or_default();
            let count = entries
                .iter()
                .filter(|e| {
                    e.section == entry.section
                        && dashboard::project(state, e).as_deref() == Some(name.as_str())
                })
                .count();
            let position = projects.iter().position(|p| *p == name).unwrap_or(0);
            lines.push(super::merge_requests::project_header(
                &name,
                count,
                palette[position % palette.len()],
            ));
            group = project;
        }
        let selected = cursor == Some(index);
        if selected {
            selected_line = lines.len();
        }
        lines.extend(rows(state, entry, selected, width));
        // Space after one with several reasons, so they read as its own; a
        // new section brings its own blank line.
        let next_in_section = entries
            .get(index + 1)
            .is_some_and(|next| next.section == entry.section);
        if entry.reasons.len() > 1 && next_in_section {
            lines.push(Line::default());
        }
    }
    let height = usize::from(area.height);
    let offset = selected_line.saturating_sub(height.saturating_sub(2));
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);
}

/// The reason, with the time a Claude session finished.
fn text(reason: &Reason) -> String {
    match reason {
        Reason::ClaudeDone { since: Some(at) } => {
            format!("{} at {}", reason.text(), thread::format_time(*at))
        }
        _ => reason.text(),
    }
}

fn reason_style(reason: &Reason) -> Style {
    let current = theme::current();
    match reason {
        Reason::PipelineFailed | Reason::Conflicts => Style::new().fg(current.red),
        Reason::ReadyToMerge | Reason::DraftReady | Reason::ClaudeDone { .. } => {
            Style::new().fg(current.green)
        }
        _ => Style::new().fg(theme::accent()),
    }
}

/// One line with its only reason; with several, the first line keeps
/// the reason column empty and each reason gets a line under it.
fn rows(state: &State, entry: &Entry, selected: bool, width: usize) -> Vec<Line<'static>> {
    let marker = if selected { " ▸ " } else { "   " };
    let strong = if selected {
        theme::bold().fg(theme::accent())
    } else {
        theme::bold()
    };
    let (label, title, place) = match &entry.subject {
        Subject::Ticket(key) => (
            key.0.clone(),
            state
                .issue(key)
                .map(|i| i.summary.clone())
                .unwrap_or_default(),
            None,
        ),
        Subject::Mr(id) => match state.gitlab.get(id) {
            Some(mr) => (
                mr.reference(),
                mr.title.clone(),
                // Grouped, the header above names the project.
                match (entry.section, state.gitlab.by_project) {
                    (Section::Reviews, true) => Some(format!("by {}", mr.author.name)),
                    (Section::Reviews, false) => {
                        Some(format!("{}  by {}", mr.project, mr.author.name))
                    }
                    (_, true) => None,
                    (_, false) => Some(mr.project.clone()),
                },
            ),
            None => (id.0.clone(), String::new(), None),
        },
    };
    let (first, under) = match entry.reasons.as_slice() {
        [only] => (
            Span::styled(format!("{:<width$}", text(only)), reason_style(only)),
            &[][..],
        ),
        all => (Span::raw(" ".repeat(width)), all),
    };
    let mut spans = vec![
        Span::styled(marker, strong),
        Span::styled(format!("{label:<LABEL$}"), strong),
        first,
    ];
    if !title.is_empty() {
        spans.push(Span::raw(format!("  {title}")));
    }
    if let Some(place) = place {
        spans.push(Span::styled(format!("  {place}"), theme::muted()));
    }
    let mut lines = vec![Line::from(spans)];
    let indent = " ".repeat(MARKER + LABEL);
    lines.extend(under.iter().map(|reason| {
        Line::from(vec![
            Span::raw(indent.clone()),
            Span::styled(text(reason), reason_style(reason)),
        ])
    }));
    lines
}

fn message(frame: &mut Frame, area: Rect, text: &str) {
    let lines = vec![
        Line::styled("Dashboard", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(text.to_owned(), theme::muted()),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
