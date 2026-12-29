use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{sections, theme, thread};
use crate::app::dashboard::{self, Entry, Reason, Section, Subject};
use crate::app::state::{MrPane, State};
use crate::app::{claude_view, outlook_view};
use crate::domain::ClaudeSession;
use crate::domain::outlook::Upcoming;

/// Width of the ticket key or merge request reference column.
const LABEL: usize = 11;
/// The marker in front of the label.
const MARKER: usize = 3;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let area = match meeting_line(state, jiff::Timestamp::now()) {
        Some(line) => {
            let [top, rest] =
                Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
            frame.render_widget(
                Paragraph::new(line),
                top.inner(ratatui::layout::Margin::new(1, 0)),
            );
            rest
        }
        None => area,
    };
    let area = super::summary::render(frame, area, state, jiff::Timestamp::now());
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
        if let Some(text) = super::no_match(&state.dashboard.filter) {
            return message(frame, area, &text);
        }
        let waiting = !state.armed.jira && state.sync.last_ok.is_none();
        let text = if waiting {
            "Loading what needs you…"
        } else {
            "Nothing needs you right now."
        };
        return message(frame, area, text);
    }
    let cursor = dashboard::cursor(state, &entries);
    // With the summary's references having the keys, the list keeps its
    // place but shows no cursor.
    let listing = crate::app::summary::cursor(state).is_none();
    // The titles start in one column, after the longest reason.
    let width = entries
        .iter()
        .flat_map(|entry| &entry.reasons)
        .map(|reason| text(reason).chars().count())
        .max()
        .unwrap_or(0);
    let area = area.inner(ratatui::layout::Margin::new(1, 0));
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

    let mut boxes: Vec<sections::Section> = Vec::new();
    // The section holding the cursor, and its line there.
    let mut selected: Option<(usize, usize)> = None;
    let mut group: Option<String> = None;
    for (index, entry) in entries.iter().enumerate() {
        if boxes
            .last()
            .is_none_or(|b| b.title != entry.section.title())
        {
            group = None;
            boxes.push(sections::Section {
                title: entry.section.title().to_owned(),
                count: Some(
                    entries
                        .iter()
                        .filter(|e| e.section == entry.section)
                        .count(),
                ),
                lines: Vec::new(),
                active: false,
            });
        }
        let at = boxes.len() - 1;
        let lines = &mut boxes[at].lines;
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
        if cursor == Some(index) {
            selected = Some((at, lines.len()));
        }
        lines.extend(rows(state, entry, listing && cursor == Some(index), width));
        // Space after one with several reasons, so they read as its own;
        // the end of the box already shows where the last one stops.
        let next_in_section = entries
            .get(index + 1)
            .is_some_and(|next| next.section == entry.section);
        if entry.reasons.len() > 1 && next_in_section {
            lines.push(Line::default());
        }
    }
    if let Some((at, _)) = selected.filter(|_| listing) {
        boxes[at].active = true;
    }
    let (lines, starts) = sections::boxed(boxes, area.width);
    let selected_line = selected.map_or(0, |(at, line)| starts[at] + line);
    let height = usize::from(area.height);
    // Keep the box's bottom edge in view under the selected row.
    let offset = (selected_line + 2).saturating_sub(height);
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);
}

/// Today's meeting under way, else the next one, over the Dashboard's
/// sections: `● now  11:00 - 12:00  AI workgroup  J joins`.
pub(super) fn meeting_line(state: &State, now: jiff::Timestamp) -> Option<Line<'static>> {
    let upcoming = outlook_view::upcoming(state, now)?;
    let event = upcoming.event();
    let current = theme::current();
    let mut spans = match upcoming {
        Upcoming::Now(_) => vec![Span::styled("● now   ", theme::bold().fg(current.red))],
        Upcoming::Next(_) => vec![Span::styled("○ next  ", theme::bold().fg(theme::accent()))],
    };
    spans.push(Span::styled(
        format!("{}  ", event.time_range()),
        theme::muted(),
    ));
    spans.push(Span::styled(
        if event.subject.is_empty() {
            "(no subject)".to_owned()
        } else {
            event.subject.clone()
        },
        theme::bold(),
    ));
    if let Upcoming::Next(_) = upcoming {
        let mins = (event.start.timestamp().duration_since(now).as_secs() + 59) / 60;
        spans.push(Span::styled(
            format!("  {}", starts_in(mins)),
            theme::muted(),
        ));
    }
    if let Some(location) = &event.location {
        spans.push(Span::styled(format!("  @ {location}"), theme::muted()));
    }
    if event.online_join_url.is_some() {
        spans.push(Span::styled("  J joins", Style::new().fg(theme::accent())));
    }
    Some(Line::from(spans))
}

/// `in 25 min`, `in 2 h`, `in 1 h 5 min`.
fn starts_in(mins: i64) -> String {
    match (mins / 60, mins % 60) {
        (0, m) => format!("in {m} min"),
        (h, 0) => format!("in {h} h"),
        (h, m) => format!("in {h} h {m} min"),
    }
}

/// The reason, with the time a Claude session finished.
fn text(reason: &Reason) -> String {
    match reason {
        Reason::ClaudeDone {
            since: Some(at), ..
        } => {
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
        // A status, not something for me to act on.
        Reason::ClaudeWorking { .. } => theme::muted(),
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
    let session = entry.done_session().and_then(|id| state.sessions.get(id));
    let (label, title, place) = match &entry.subject {
        _ if let Some(session) = session => session_columns(state, session),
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

/// The item a finished session is about, the session's name without
/// repeating that item, and what the name leaves out.
fn session_columns(state: &State, session: &ClaudeSession) -> (String, String, Option<String>) {
    let key = session.key.0.as_str();
    let (project, label) = match key.rfind('!') {
        Some(at) => (Some(&key[..at]), &key[at..]),
        None => (None, key),
    };
    let name = session.name().trim();
    let name = if name == key {
        ""
    } else if project.is_some() {
        name.strip_suffix(&format!(" {label}")).unwrap_or(name)
    } else if session.key.is_chat() {
        name
    } else {
        name.strip_prefix(&format!("{key} ")).unwrap_or(name)
    };
    let title = claude_view::item_title(state, &session.key).unwrap_or_default();
    if name.is_empty() {
        return (label.to_owned(), title, project.map(str::to_owned));
    }
    let rest: Vec<&str> = [title.trim(), project.unwrap_or_default()]
        .into_iter()
        .filter(|part| !part.is_empty() && !name.contains(part))
        .collect();
    (
        label.to_owned(),
        name.to_owned(),
        (!rest.is_empty()).then(|| rest.join("  ")),
    )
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
