use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{theme, thread};
use crate::app::dashboard::{self, Item, Reason, Section, Subject};
use crate::app::state::State;

/// Width of the ticket key or merge request reference column.
const LABEL: usize = 11;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let items = dashboard::items(state);
    if items.is_empty() {
        let waiting = !state.armed.jira && state.sync.last_ok.is_none();
        let text = if waiting {
            "Loading what needs you…"
        } else {
            "Nothing needs you right now."
        };
        return message(frame, area, text);
    }
    let cursor = dashboard::cursor(state, &items);
    // The titles start in one column, after the longest reason.
    let width = items
        .iter()
        .map(|item| reason(item).chars().count())
        .max()
        .unwrap_or(0);
    let area = area.inner(ratatui::layout::Margin::new(1, 0));
    let mut lines: Vec<Line> = Vec::new();
    let mut selected_line = 0;
    let mut section: Option<Section> = None;
    for (index, item) in items.iter().enumerate() {
        let this = item.reason.section();
        if section != Some(this) {
            section = Some(this);
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            let count = items.iter().filter(|i| i.reason.section() == this).count();
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {} ", this.title()),
                    theme::bold().fg(theme::accent()),
                ),
                Span::styled(count.to_string(), theme::muted()),
            ]));
        }
        let selected = cursor == Some(index);
        if selected {
            selected_line = lines.len();
        }
        lines.push(row(state, item, selected, width));
    }
    let height = usize::from(area.height);
    let offset = selected_line.saturating_sub(height.saturating_sub(2));
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);
}

/// The reason, with the time a Claude session finished.
fn reason(item: &Item) -> String {
    match &item.reason {
        Reason::ClaudeDone { since: Some(at) } => {
            format!("{} at {}", item.reason.text(), thread::format_time(*at))
        }
        _ => item.reason.text(),
    }
}

fn row(state: &State, item: &Item, selected: bool, width: usize) -> Line<'static> {
    let current = theme::current();
    let marker = if selected { " ▸ " } else { "   " };
    let strong = if selected {
        theme::bold().fg(theme::accent())
    } else {
        theme::bold()
    };
    let (label, title, place) = match &item.subject {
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
                Some(match &item.reason {
                    Reason::ReviewAsked | Reason::TeamReview => {
                        format!("{}  by {}", mr.project, mr.author.name)
                    }
                    _ => mr.project.clone(),
                }),
            ),
            None => (id.0.clone(), String::new(), None),
        },
    };
    let reason_style = match &item.reason {
        Reason::PipelineFailed | Reason::Conflicts => Style::new().fg(current.red),
        Reason::ReadyToMerge | Reason::DraftReady | Reason::ClaudeDone { .. } => {
            Style::new().fg(current.green)
        }
        _ => Style::new().fg(theme::accent()),
    };
    let mut spans = vec![
        Span::styled(marker, strong),
        Span::styled(format!("{label:<LABEL$}"), strong),
        Span::styled(format!("{:<width$}", reason(item)), reason_style),
    ];
    if !title.is_empty() {
        spans.push(Span::raw(format!("  {title}")));
    }
    if let Some(place) = place {
        spans.push(Span::styled(format!("  {place}"), theme::muted()));
    }
    Line::from(spans)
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
