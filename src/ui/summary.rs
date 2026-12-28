//! The daily summary's box on the Dashboard: the headline, what to focus
//! on with its priority, today's meetings and what can wait.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::{SPINNER, theme};
use crate::app::keymap::Action;
use crate::app::state::{State, Summary, SummaryOn, SummaryRun};
use crate::domain::summary::{DailySummary, Kind, Priority};

/// Beside the list from this width on, above it below.
const BESIDE_FROM: u16 = 150;
/// The badge's width with the space after it, where wrapped rows hang.
const HANG: usize = 7;
/// The kind's column: its longest label, `meeting`, and a space.
const KIND: usize = 8;

/// Draws the summary into a part of `area` and returns the rest, for the
/// Dashboard's list; `area` whole when the summary is off.
pub fn render(frame: &mut Frame, area: Rect, state: &State, now: jiff::Timestamp) -> Rect {
    let Summary::On(on) = &state.summary else {
        return area;
    };
    if on.folded {
        let [top, rest] = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
        frame.render_widget(
            Paragraph::new(folded(on, state.spinner)),
            top.inner(ratatui::layout::Margin::new(1, 0)),
        );
        return rest;
    }
    let marks = Marks {
        openable: crate::app::summary::openable(state),
        selected: crate::app::summary::cursor(state),
    };
    let beside = area.width >= BESIDE_FROM && !state.dashboard_panel_open();
    let (rect, rest) = if beside {
        let [rest, rect] =
            Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)])
                .areas(area);
        let (lines, _) = lines(on, &marks, rect.width.saturating_sub(4), now);
        let height = (lines.len() as u16 + 2).min(rect.height);
        (Rect { height, ..rect }, rest)
    } else {
        let (lines, _) = lines(on, &marks, area.width.saturating_sub(4), now);
        let most = (area.height * 45 / 100).max(5);
        let height = (lines.len() as u16 + 2).min(most).min(area.height);
        let [rect, rest] =
            Layout::vertical([Constraint::Length(height + 1), Constraint::Min(0)]).areas(area);
        (Rect { height, ..rect }, rest)
    };
    let (lines, at) = lines(on, &marks, rect.width.saturating_sub(4), now);
    // The pick stays marked while what it opened is beside the list.
    let focused = marks.selected.is_some() && state.focus() == crate::app::state::Focus::Dashboard;
    let hint = if focused {
        let across = match marks.selected {
            Some((_, Some(_))) => format!("{} whole item", key(state, Action::Left, "←")),
            _ => format!("{} pick one", key(state, Action::Right, "→")),
        };
        format!(
            " {} open · {} claude · {across} · {} back ",
            key(state, Action::Open, "⏎"),
            key(state, Action::Claude, "c"),
            key(state, Action::FocusSummary, "tab")
        )
    } else {
        format!(
            " {} select · {} write again · {} fold ",
            key(state, Action::FocusSummary, "tab"),
            key(state, Action::RegenerateSummary, "S"),
            key(state, Action::FoldSummary, "z")
        )
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if focused {
            Style::new().fg(theme::accent())
        } else {
            theme::border()
        })
        .title(title(on, now))
        .title(
            Line::from(about(on, state.spinner))
                .alignment(Alignment::Right)
                .style(theme::muted()),
        )
        .title_bottom(Line::styled(hint, theme::muted()));
    let inner = block.inner(rect).inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(block, rect);
    // What is selected in sight, with a row of what follows it.
    let scroll = at
        .map(|at| (at + 2).saturating_sub(usize::from(inner.height)))
        .unwrap_or(0);
    frame.render_widget(
        Paragraph::new(lines).scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0)),
        inner,
    );
    rest
}

/// Which references open something, as `(item, reference)`, and what is
/// selected, without a reference for an item as a whole.
#[derive(Default)]
struct Marks {
    openable: Vec<(usize, usize)>,
    selected: Option<(usize, Option<usize>)>,
}

/// The key that does `action`, moved under `[keys]` or not.
fn key(state: &State, action: Action, default: &str) -> String {
    state
        .keymap
        .moved(action)
        .map(|chord| chord.label(super::glyphs::ascii()))
        .unwrap_or_else(|| default.to_owned())
}

fn title(on: &SummaryOn, now: jiff::Timestamp) -> Line<'static> {
    let today = super::thread::local(now).date();
    let day = match &on.shown {
        Some(summary) if summary.day != today => {
            format!(" Focus · {} ", summary.day.strftime("%A %-d %B"))
        }
        _ => format!(" Today · {} ", today.strftime("%A %-d %B")),
    };
    Line::from(Span::styled(day, theme::bold().fg(theme::accent())))
}

/// Who wrote it and when, or that it is being written.
fn about(on: &SummaryOn, spinner: usize) -> String {
    if let SummaryRun::Generating { since, .. } = on.run {
        return format!(
            " {} writing… {} s ",
            SPINNER[spinner % SPINNER.len()],
            since.elapsed().as_secs()
        );
    }
    match &on.shown {
        Some(summary) => format!(
            " {} · {} ",
            model_name(&summary.model),
            super::thread::local(summary.at).strftime("%H:%M")
        ),
        None => String::new(),
    }
}

/// `claude-opus-5-5` as `opus 5.5`; other names as they are.
fn model_name(model: &str) -> String {
    let Some(rest) = model.strip_prefix("claude-") else {
        return model.to_owned();
    };
    match rest.split_once('-') {
        Some((family, version)) if version.chars().all(|c| c.is_ascii_digit() || c == '-') => {
            format!("{family} {}", version.replace('-', "."))
        }
        _ => rest.to_owned(),
    }
}

fn folded(on: &SummaryOn, spinner: usize) -> Line<'static> {
    let mut spans = vec![Span::styled("Today  ", theme::bold().fg(theme::accent()))];
    match (&on.shown, &on.run) {
        (_, SummaryRun::Generating { .. }) => spans.push(Span::styled(
            format!(
                "{} writing today's summary…",
                SPINNER[spinner % SPINNER.len()]
            ),
            theme::muted(),
        )),
        (Some(summary), _) => {
            if let Some(first) = summary.focus.first() {
                spans.push(badge(first.priority));
                spans.push(Span::raw(" "));
                if first.kind.is_some() {
                    spans.push(kind_tag(first.kind));
                }
                spans.push(Span::raw(first.title.clone()));
            } else {
                spans.push(Span::raw(summary.headline.clone()));
            }
        }
        (None, _) => spans.push(Span::styled("no summary yet", theme::muted())),
    }
    spans.push(Span::styled("   z unfold", theme::muted()));
    Line::from(spans)
}

/// The box's rows at `width`, wrapped, and the row to keep in sight: the
/// selected reference's, or the last of an item selected as a whole.
fn lines(
    on: &SummaryOn,
    marks: &Marks,
    width: u16,
    now: jiff::Timestamp,
) -> (Vec<Line<'static>>, Option<usize>) {
    let width = usize::from(width).max(20);
    let mut out = Vec::new();
    if let SummaryRun::Failed(error) = &on.run {
        out.extend(wrap(
            &format!("Could not write today's summary: {error}. S tries again."),
            width,
            "",
            "",
            Style::new().fg(theme::error()),
        ));
        out.push(Line::default());
    }
    let Some(summary) = &on.shown else {
        let waiting = match on.run {
            SummaryRun::Generating { .. } => {
                "Claude is writing today's summary from your tickets, merge requests, Slack, mail and calendar."
            }
            SummaryRun::Failed(_) => return (out, None),
            SummaryRun::Idle => "Today's summary is written once Jira has synced, or with S.",
        };
        out.extend(wrap(waiting, width, "", "", theme::muted()));
        return (out, None);
    };
    if summary.day != super::thread::local(now).date() {
        let note = if matches!(on.run, SummaryRun::Generating { .. }) {
            "From an earlier day; today's is being written."
        } else {
            "From an earlier day; today's follows once Jira has synced."
        };
        out.push(Line::styled(note, theme::muted()));
    }
    let at = body(summary, marks, width, &mut out);
    (out, at)
}

fn body(
    summary: &DailySummary,
    marks: &Marks,
    width: usize,
    out: &mut Vec<Line<'static>>,
) -> Option<usize> {
    let mut selected_row = None;
    out.extend(wrap(&summary.headline, width, "", "", theme::bold()));
    if !summary.focus.is_empty() {
        out.push(Line::default());
    }
    // A summary written before items had a kind gets no column for it.
    let kinds = summary.focus.iter().any(|item| item.kind.is_some());
    let hang = " ".repeat(HANG + if kinds { KIND } else { 0 });
    for (index, item) in summary.focus.iter().enumerate() {
        let whole = marks.selected == Some((index, None));
        let style = if whole { selected() } else { Style::new() };
        let mut rows = wrap(&item.title, width, &hang, &hang, style);
        if let Some(first) = rows.first_mut() {
            let mut spans = vec![badge(item.priority), Span::raw(" ")];
            if kinds {
                spans.push(kind_tag(item.kind));
            }
            // The lead's spaces, whose place the badge and kind take.
            spans.extend(first.spans.drain(..).skip(1));
            *first = Line::from(spans);
        }
        out.extend(rows);
        if !item.why.trim().is_empty() {
            out.extend(wrap(&item.why, width, &hang, &hang, theme::muted()));
        }
        if !item.refs.is_empty() {
            let refs: Vec<Span<'static>> = item
                .refs
                .iter()
                .enumerate()
                .map(|(at, reference)| {
                    let mark = (index, at);
                    let style = if marks.selected == Some((index, Some(at))) {
                        selected()
                    } else if marks.openable.contains(&mark) {
                        Style::new().fg(theme::accent())
                    } else {
                        theme::muted()
                    };
                    Span::styled(short_ref(reference), style)
                })
                .collect();
            let (rows, row) = wrap_spans(refs, width, &hang);
            if marks
                .selected
                .is_some_and(|(i, at)| i == index && at.is_some())
            {
                selected_row = Some(out.len() + row.unwrap_or(0));
            }
            out.extend(rows);
        }
        if whole {
            selected_row = Some(out.len() - 1);
        }
    }
    if !summary.meetings.is_empty() {
        out.push(Line::default());
        out.push(Line::styled("Meetings", theme::bold()));
        let time_width = summary
            .meetings
            .iter()
            .map(|m| m.time.width())
            .max()
            .unwrap_or(0);
        for meeting in &summary.meetings {
            let lead = format!("  {:<time_width$}  ", meeting.time);
            let hang = " ".repeat(lead.width());
            let mut rows = wrap(&meeting.title, width, &lead, &hang, Style::new());
            if let Some(first) = rows.first_mut()
                && let Some(span) = first.spans.first_mut()
            {
                span.style = theme::muted();
            }
            out.extend(rows);
            if !meeting.note.trim().is_empty() {
                out.extend(wrap(
                    &format!("→ {}", meeting.note),
                    width,
                    &hang,
                    &hang,
                    theme::muted(),
                ));
            }
        }
    }
    if !summary.later.is_empty() {
        out.push(Line::default());
        out.extend(wrap(
            &format!("Can wait: {}", summary.later.join(" · ")),
            width,
            "",
            "",
            theme::muted(),
        ));
    }
    selected_row
}

fn selected() -> Style {
    Style::new()
        .fg(theme::accent())
        .add_modifier(Modifier::REVERSED | Modifier::BOLD)
}

/// `parts` joined by ` · ` and wrapped to `width` after `hang`, a part kept
/// whole on one row; with the row of the part drawn reversed (selected).
fn wrap_spans(
    parts: Vec<Span<'static>>,
    width: usize,
    hang: &str,
) -> (Vec<Line<'static>>, Option<usize>) {
    let room = width.saturating_sub(hang.width()).max(8);
    let mut rows: Vec<Vec<Span<'static>>> = Vec::new();
    let mut used = 0;
    let mut selected = None;
    for part in parts {
        let wide = part.content.width();
        if rows.is_empty() || (used > 0 && used + 3 + wide > room) {
            rows.push(vec![Span::raw(hang.to_owned())]);
            used = 0;
        }
        let row = rows.last_mut().expect("a row was just pushed");
        if used > 0 {
            row.push(Span::styled(" · ", theme::muted()));
            used += 3;
        }
        if part.style.add_modifier.contains(Modifier::REVERSED) {
            selected = Some(rows.len() - 1);
        }
        used += wide;
        rows.last_mut().expect("a row was just pushed").push(part);
    }
    (rows.into_iter().map(Line::from).collect(), selected)
}

fn badge(priority: Priority) -> Span<'static> {
    let color = match priority {
        Priority::High => theme::current().red,
        Priority::Medium => theme::accent(),
        Priority::Low => theme::current().border,
    };
    Span::styled(
        format!(" {:<4} ", priority.label()),
        Style::new()
            .fg(color)
            .add_modifier(Modifier::REVERSED | Modifier::BOLD),
    )
}

/// The kind, padded to its column, colored by where the work is: GitLab,
/// code, Jira, messages to answer, meetings.
fn kind_tag(kind: Option<Kind>) -> Span<'static> {
    let theme = theme::current();
    let color = match kind {
        Some(Kind::Review | Kind::Mr) => theme.magenta,
        Some(Kind::Dev) => theme.green,
        Some(Kind::Jira) => theme.blue,
        Some(Kind::Mail | Kind::Slack) => theme.cyan,
        Some(Kind::Meeting) => theme.accent,
        Some(Kind::Other) | None => theme.dim,
    };
    let label = kind.map_or("", Kind::label);
    Span::styled(format!("{label:<KIND$}"), Style::new().fg(color))
}

/// `shop/storefront!482` as `storefront!482`, as the Dashboard shows it.
fn short_ref(reference: &str) -> String {
    match reference.split_once('!') {
        Some((project, iid)) if project.contains('/') => {
            let name = project.rsplit('/').next().unwrap_or(project);
            format!("{name}!{iid}")
        }
        _ => reference.to_owned(),
    }
}

/// `text` word-wrapped to `width`: the first row after `first`, the others
/// after `rest`, each a line with the lead unstyled and the text in `style`.
fn wrap(text: &str, width: usize, first: &str, rest: &str, style: Style) -> Vec<Line<'static>> {
    let mut rows: Vec<Line<'static>> = Vec::new();
    let mut row = String::new();
    let lead = |rows: &Vec<Line<'static>>| if rows.is_empty() { first } else { rest };
    for word in text.split_whitespace() {
        let room = width.saturating_sub(lead(&rows).width()).max(8);
        if !row.is_empty() && row.width() + 1 + word.width() > room {
            let line = Line::from(vec![
                Span::raw(lead(&rows).to_owned()),
                Span::styled(std::mem::take(&mut row), style),
            ]);
            rows.push(line);
        }
        if !row.is_empty() {
            row.push(' ');
        }
        row.push_str(word);
    }
    if !row.is_empty() || rows.is_empty() {
        let line = Line::from(vec![
            Span::raw(lead(&rows).to_owned()),
            Span::styled(row, style),
        ]);
        rows.push(line);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names_read_short() {
        assert_eq!(model_name("claude-opus-5-5"), "opus 5.5");
        assert_eq!(
            model_name("claude-sonnet-5-5-20260101"),
            "sonnet 5.5.20260101"
        );
        assert_eq!(model_name("opus"), "opus");
    }

    #[test]
    fn references_lose_their_group() {
        assert_eq!(short_ref("shop/storefront!482"), "storefront!482");
        assert_eq!(short_ref("SHOP-142"), "SHOP-142");
    }

    #[test]
    fn a_summary_from_before_kinds_has_no_column_for_them() {
        use crate::domain::summary::{Answer, Focus};
        let item = |kind| Focus {
            priority: Priority::High,
            kind,
            title: "Review the export".into(),
            why: "Robin waits".into(),
            refs: vec![],
        };
        let text = |kind| {
            let answer = Answer {
                headline: "A day.".into(),
                focus: vec![item(kind)],
                meetings: vec![],
                later: vec![],
            };
            let day = jiff::civil::date(2026, 6, 3);
            let summary =
                DailySummary::new(day, jiff::Timestamp::UNIX_EPOCH, "opus".into(), answer);
            let mut out = Vec::new();
            body(&summary, &Marks::default(), 60, &mut out);
            out.iter().map(|l| l.to_string()).collect::<Vec<_>>()[2..].to_vec()
        };
        assert_eq!(
            text(None),
            [" HIGH  Review the export", "       Robin waits"]
        );
        assert_eq!(
            text(Some(Kind::Review)),
            [
                " HIGH  review  Review the export",
                "               Robin waits"
            ]
        );
    }

    #[test]
    fn wrapped_rows_hang_under_the_first() {
        let rows = wrap("one two three four", 12, "> ", "  ", Style::new());
        let text: Vec<String> = rows.iter().map(|l| l.to_string()).collect();
        assert_eq!(text, ["> one two", "  three four"]);
    }
}
