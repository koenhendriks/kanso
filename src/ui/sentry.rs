use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{SPINNER, theme, thread};
use crate::app::sentry_view;
use crate::app::state::{Loadable, Sentry, SentryOn, SentryPane, State};
use crate::domain::sentry::{SentryDetail, SentryIssue};

/// From this width on, the details show beside the list.
const SIDE_BY_SIDE: u16 = 110;

thread_local! {
    /// How far the details are scrolled, clamped to their length, for
    /// `Msg::Drawn`.
    static SCROLL: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

pub fn take_scroll() -> Option<u16> {
    SCROLL.take()
}

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    render_at(frame, area, state, jiff::Timestamp::now());
}

pub(super) fn render_at(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) {
    let on = match &state.sentry {
        Sentry::Off => {
            return note(
                frame,
                area,
                "Sentry is turned off. Turn it on in the settings.",
                theme::muted(),
            );
        }
        Sentry::Broken(error) => {
            return note(
                frame,
                area,
                &format!("⚠ Sentry: {error}"),
                Style::new().fg(theme::error()),
            );
        }
        Sentry::On(on) => on,
    };
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
    frame.render_widget(
        Paragraph::new(header_line(state, on, now)),
        head.inner(Margin::new(1, 0)),
    );
    let spin = SPINNER[state.spinner % SPINNER.len()];
    match &on.issues {
        Loadable::Ready(_) => {}
        Loadable::Failed(error) if !on.fetching => {
            return note(
                frame,
                body,
                &format!("⚠ {error}"),
                Style::new().fg(theme::error()),
            );
        }
        _ => {
            return note(
                frame,
                body,
                &format!("{spin} Listing the issues…"),
                Style::new().fg(theme::accent()),
            );
        }
    }
    let selected = sentry_view::selected(state);
    let scroll = match state.sentry_view.pane {
        SentryPane::Detail { scroll } => Some(scroll),
        SentryPane::List => None,
    };
    if body.width >= SIDE_BY_SIDE {
        let [list_area, panel] =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .areas(body);
        list(frame, list_area, state, now);
        if let Some(issue) = selected {
            detail(frame, panel, state, issue, scroll, now);
        }
    } else {
        match (selected, scroll) {
            (Some(issue), Some(_)) => detail(frame, body, state, issue, scroll, now),
            _ => list(frame, body, state, now),
        }
    }
}

fn header_line(state: &State, on: &SentryOn, now: jiff::Timestamp) -> Line<'static> {
    let count = on.issues().len();
    let mut spans = vec![
        Span::styled("Sentry  ", theme::bold().fg(theme::accent())),
        Span::styled(
            format!("{count} issue{}", if count == 1 { "" } else { "s" }),
            theme::bold(),
        ),
    ];
    if on.fetching {
        let spin = SPINNER[state.spinner % SPINNER.len()];
        spans.push(Span::styled(
            format!("  {spin} updating"),
            Style::new().fg(theme::accent()),
        ));
    } else if let Some(at) = on.at {
        spans.push(Span::styled(
            format!("  updated {} ago", ago(at, now)),
            theme::muted(),
        ));
    }
    if let Some(error) = &on.error {
        spans.push(Span::styled(
            format!("  ⚠ {error}"),
            Style::new().fg(theme::error()),
        ));
    }
    Line::from(spans)
}

fn list(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) {
    let rows = sentry_view::rows(state);
    let area = area.inner(Margin::new(1, 0));
    if rows.is_empty() {
        let text = super::no_match(&state.sentry_view.filter)
            .unwrap_or_else(|| "No issues. Nothing is on fire.".to_owned());
        return note(frame, area, &text, theme::muted());
    }
    let selected = state.sentry_view.selected.as_deref();
    let focused = state.sentry_view.pane == SentryPane::List;
    let width = usize::from(area.width);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut selected_line = 0;
    for issue in rows {
        let is_selected = selected == Some(issue.short_id.as_str());
        if is_selected {
            selected_line = lines.len() + 1;
        }
        let bar = if is_selected {
            let color = if focused {
                theme::accent()
            } else {
                theme::current().selected_border
            };
            Span::styled("▌", Style::new().fg(color))
        } else {
            Span::raw(" ")
        };
        let stats = format!(
            "{} {}",
            count(issue.count),
            issue.last_seen.map(|at| ago(at, now)).unwrap_or_default()
        );
        let room = width.saturating_sub(3 + stats.chars().count() + 1);
        let title_style = if is_selected {
            theme::bold()
        } else {
            Style::new()
        };
        let title = clip(&issue.title, room);
        let pad = room.saturating_sub(title.chars().count());
        lines.push(Line::from(vec![
            bar.clone(),
            Span::styled("● ", Style::new().fg(level_color(&issue.level))),
            Span::styled(title, title_style),
            Span::raw(" ".repeat(pad + 1)),
            Span::styled(stats, theme::muted()),
        ]));
        let mut second = format!("{}  {}", issue.short_id, issue.culprit);
        if let Some(link) = link_label(state, issue) {
            second = format!("{}  {link}  {}", issue.short_id, issue.culprit);
        }
        lines.push(Line::from(vec![
            bar,
            Span::raw("  "),
            Span::styled(clip(&second, width.saturating_sub(3)), theme::muted()),
        ]));
    }
    let height = usize::from(area.height);
    let offset = (selected_line + 1).saturating_sub(height) as u16;
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), area);
}

/// The ticket or merge request that mentions an issue, for its row.
fn link_label(state: &State, issue: &SentryIssue) -> Option<String> {
    if let Some(ticket) = state.sentry_tickets(issue).first() {
        return Some(ticket.key.0.clone());
    }
    let mr = state.sentry_mrs(issue).into_iter().next()?;
    let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
    Some(format!("{project}{}", mr.reference()))
}

fn detail(
    frame: &mut Frame,
    area: Rect,
    state: &State,
    issue: &SentryIssue,
    scroll: Option<u16>,
    now: jiff::Timestamp,
) {
    let focused = scroll.is_some();
    let border = if focused {
        Style::new().fg(theme::accent())
    } else {
        theme::border()
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Span::styled(
            format!(" {} ", issue.short_id),
            theme::bold().fg(theme::accent()),
        ));
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);

    let on = state.sentry.on();
    let loaded = on.and_then(|on| on.details.get(&issue.short_id));
    let event = match loaded {
        Some(Loadable::Ready(detail)) => Some(detail),
        _ => None,
    };
    let mut lines = vec![
        Line::styled(issue.title.clone(), theme::bold()),
        Line::default(),
    ];
    let field = |name: &str, value: Vec<Span<'static>>| {
        let mut spans = vec![Span::styled(format!("{name:<12}"), theme::muted())];
        spans.extend(value);
        Line::from(spans)
    };
    let plain = |text: String| vec![Span::raw(text)];
    lines.push(field("Project", plain(issue.project.clone())));
    let mut level = vec![Span::styled(
        issue.level.clone(),
        Style::new().fg(level_color(&issue.level)),
    )];
    if issue.unhandled {
        level.push(Span::styled("  unhandled", Style::new().fg(theme::error())));
    }
    lines.push(field("Level", level));
    let status = match &issue.substatus {
        Some(sub) if !sub.is_empty() => format!("{}, {}", issue.status, sub.replace('_', " ")),
        _ => issue.status.clone(),
    };
    lines.push(field("Status", plain(status)));
    if let Some(priority) = &issue.priority {
        lines.push(field("Priority", plain(priority.clone())));
    }
    lines.push(field(
        "Events",
        plain(format!("{} events, {} users", issue.count, issue.users)),
    ));
    if let Some(at) = issue.last_seen {
        lines.push(field("Last seen", plain(seen(at, now))));
    }
    if let Some(at) = issue.first_seen {
        lines.push(field("First seen", plain(seen(at, now))));
    }
    if let Some(assignee) = &issue.assignee {
        lines.push(field("Assigned", plain(assignee.clone())));
    }
    if !issue.culprit.is_empty() {
        lines.push(field("Culprit", plain(issue.culprit.clone())));
    }
    if let Some(detail) = event {
        if let Some(release) = &detail.release {
            lines.push(field("Release", plain(release.clone())));
        }
        if let Some(environment) = &detail.environment {
            lines.push(field("Environment", plain(environment.clone())));
        }
        if let Some(request) = &detail.request {
            lines.push(field("Request", plain(request.clone())));
        }
    }

    links(&mut lines, state, issue);

    lines.push(Line::default());
    match loaded {
        Some(Loadable::Ready(detail)) => event_lines(&mut lines, detail),
        Some(Loadable::Failed(error)) => lines.push(Line::styled(
            format!("⚠ {error}"),
            Style::new().fg(theme::error()),
        )),
        _ => {
            let spin = SPINNER[state.spinner % SPINNER.len()];
            lines.push(Line::styled(
                format!("{spin} Loading the latest event…"),
                Style::new().fg(theme::accent()),
            ));
        }
    }

    let rows = thread::wrapped_rows(&lines, inner.width);
    let scroll = scroll.unwrap_or(0).min(rows.saturating_sub(inner.height));
    if focused {
        SCROLL.set(Some(scroll));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        inner,
    );
}

/// The tickets and merge requests that mention the issue.
fn links(lines: &mut Vec<Line<'static>>, state: &State, issue: &SentryIssue) {
    let tickets = state.sentry_tickets(issue);
    let mrs = state.sentry_mrs(issue);
    lines.push(Line::default());
    if tickets.is_empty() && mrs.is_empty() && issue.annotations.is_empty() {
        lines.push(Line::styled(
            format!(
                "No ticket or merge request mentions {}. Name it in one (\"Fixes {}\") to link it.",
                issue.short_id, issue.short_id
            ),
            theme::muted(),
        ));
        return;
    }
    for ticket in tickets.iter().take(3) {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<12}", "Ticket"), theme::muted()),
            Span::styled(format!("{} ", ticket.key), theme::bold()),
            Span::raw(ticket.summary.clone()),
        ]));
    }
    for mr in mrs.iter().take(3) {
        let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
        lines.push(Line::from(vec![
            Span::styled(format!("{:<12}", "Merge req."), theme::muted()),
            Span::styled(format!("{project}{} ", mr.reference()), theme::bold()),
            Span::raw(mr.title.clone()),
        ]));
    }
    for (name, _) in &issue.annotations {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<12}", "Linked"), theme::muted()),
            Span::raw(name.clone()),
        ]));
    }
}

/// The latest event: its exceptions with their frames (the application's
/// own in full, a run of library frames folded into one line), then tags.
fn event_lines(lines: &mut Vec<Line<'static>>, detail: &SentryDetail) {
    if detail.exceptions.is_empty() && !detail.message.is_empty() {
        lines.push(Line::raw(detail.message.clone()));
    }
    for (index, exception) in detail.exceptions.iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        let mut head = vec![Span::styled(
            exception.kind.clone(),
            theme::bold().fg(theme::error()),
        )];
        if !exception.value.is_empty() {
            head.push(Span::raw(format!(": {}", exception.value)));
        }
        lines.push(Line::from(head));
        let mut library = 0;
        let flush = |lines: &mut Vec<Line<'static>>, library: &mut usize| {
            if *library > 0 {
                lines.push(Line::styled(
                    format!(
                        "    … {library} library frame{}",
                        if *library == 1 { "" } else { "s" }
                    ),
                    theme::muted(),
                ));
                *library = 0;
            }
        };
        for frame in &exception.frames {
            if !frame.in_app {
                library += 1;
                continue;
            }
            flush(lines, &mut library);
            let line = frame.line.map(|l| format!(":{l}")).unwrap_or_default();
            lines.push(Line::styled(
                format!("  {}", frame.function),
                Style::new().fg(theme::accent()),
            ));
            lines.push(Line::styled(
                format!("    {}{line}", frame.file),
                theme::muted(),
            ));
            if let Some(code) = &frame.code {
                lines.push(Line::styled(
                    format!("      {}", code.trim()),
                    Style::new().bg(theme::current().surface),
                ));
            }
        }
        flush(lines, &mut library);
    }
    if !detail.tags.is_empty() {
        lines.push(Line::default());
        lines.push(Line::styled("Tags", theme::bold()));
        for (key, value) in &detail.tags {
            lines.push(Line::from(vec![
                Span::styled(format!("{key}: "), theme::muted()),
                Span::raw(value.clone()),
            ]));
        }
    }
}

/// The Sentry issues a ticket or merge request is linked to, a row each
/// under a `Sentry` label, for their detail views.
pub fn linked_lines(
    issues: &[&SentryIssue],
    label_width: usize,
    now: jiff::Timestamp,
) -> Vec<Line<'static>> {
    const SHOWN: usize = 3;
    let mut lines: Vec<Line<'static>> = issues
        .iter()
        .take(SHOWN)
        .enumerate()
        .map(|(i, issue)| {
            let label = if i == 0 { "Sentry" } else { "" };
            let mut about = vec![format!("{} events", count(issue.count))];
            if let Some(at) = issue.last_seen {
                about.push(format!("{} ago", ago(at, now)));
            }
            if issue.status != "unresolved" {
                about.push(issue.status.clone());
            }
            Line::from(vec![
                Span::styled(format!("{label:<label_width$}"), theme::muted()),
                Span::styled("● ", Style::new().fg(level_color(&issue.level))),
                Span::styled(format!("{} ", issue.short_id), theme::bold()),
                Span::raw(issue.title.clone()),
                Span::styled(format!("  {}", about.join(", ")), theme::muted()),
            ])
        })
        .collect();
    if issues.len() > SHOWN {
        lines.push(Line::styled(
            format!(
                "{:<label_width$}and {} more; E opens them",
                "",
                issues.len() - SHOWN
            ),
            theme::muted(),
        ));
    }
    lines
}

fn level_color(level: &str) -> Color {
    let theme = theme::current();
    match level {
        "fatal" => theme.magenta,
        "error" => theme.red,
        "warning" => Color::Yellow,
        "info" => theme.blue,
        _ => theme.dim,
    }
}

/// `12`, `1.2k`, `36k`, `1.4M`.
fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}k", n as f64 / 1_000.0),
        10_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// `40s`, `5m`, `3h`, `12d`.
pub(super) fn ago(at: jiff::Timestamp, now: jiff::Timestamp) -> String {
    let secs = now.duration_since(at).as_secs().max(0);
    match secs {
        0..60 => format!("{secs}s"),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn seen(at: jiff::Timestamp, now: jiff::Timestamp) -> String {
    let local = at.to_zoned_datetime(jiff::tz::TimeZone::system());
    format!("{} ago, {}", ago(at, now), local.strftime("%-d %b %Y"))
}

fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn note(frame: &mut Frame, area: Rect, text: &str, style: Style) {
    let lines = vec![
        Line::styled("Sentry", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(text.to_owned(), style),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: false }),
        middle,
    );
}
