use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use super::{input, sections, theme};
use crate::app::create::{CreateForm, Field, Status};
use crate::app::palette::{self, Entry, Palette, Purpose, Stage};
use crate::app::state::State;

/// Width of the title column: keys and references line up.
const TITLE: usize = 22;

/// The palette in the upper part of the screen, over whatever is shown.
pub fn render(frame: &mut Frame, state: &State, palette: &Palette) {
    let screen = frame.area();
    let width = screen.width.saturating_sub(4).min(110);
    let height = screen.height.saturating_sub(4).min(28);
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 4,
        width,
        height,
    );
    frame.render_widget(Clear, area);
    let linking = palette.purpose == Purpose::LinkChat;
    let footer = match palette.stage {
        Stage::Results if linking => " ⏎ start the chat · ↑/↓ move · esc close ",
        Stage::Results => " ⏎ open · tab actions · ↑/↓ move · esc close ",
        Stage::Actions { .. } => " ⏎ do · its key does it too · esc back ",
        Stage::Create(_) => " ctrl-s create · tab next field · esc back ",
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::selected_border())
        .title(Span::styled(
            if linking {
                " New chat about "
            } else {
                " Search "
            },
            theme::bold(),
        ))
        .title_bottom(Line::styled(footer, theme::muted()).right_aligned());
    let inner = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);
    let [search, rule, list] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);

    let [prompt, field] =
        Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(search);
    frame.render_widget(
        Paragraph::new(Span::styled("›", theme::bold().fg(theme::accent()))),
        prompt,
    );
    input::render(
        frame,
        field,
        &palette.query.0,
        palette.stage == Stage::Results,
        false,
        if linking {
            "a ticket or merge request; # tickets, ! merge requests"
        } else {
            "tickets, merge requests, sessions, threads, jobs, settings; > commands, # tickets, ! merge requests, @ sessions, ? threads"
        },
    );
    frame.render_widget(
        Paragraph::new(Line::styled(
            "─".repeat(usize::from(rule.width)),
            theme::border(),
        )),
        rule,
    );

    match &palette.stage {
        Stage::Results => {
            let entries = palette::results(state, palette.query.0.value());
            render_results(frame, list, &entries, palette);
        }
        Stage::Actions { entry, cursor } => {
            render_actions(frame, list, state, entry, *cursor);
        }
        Stage::Create(form) => render_form(frame, list, form),
    }
}

/// Width of the form's label column.
const LABEL: u16 = 15;

fn render_form(frame: &mut Frame, area: Rect, form: &CreateForm) {
    let [
        heading,
        summary,
        description,
        labels,
        assign,
        sprint,
        status,
    ] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(2),
        Constraint::Min(5),
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(2),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(Line::styled(
            format!("New {} in {}", form.type_name.to_lowercase(), form.project),
            theme::bold().fg(theme::accent()),
        )),
        heading,
    );
    let label = |frame: &mut Frame, area: Rect, text: &str, field: Field| {
        let style = if form.field == field {
            theme::bold().fg(theme::accent())
        } else {
            theme::muted()
        };
        let [label, value] =
            Layout::horizontal([Constraint::Length(LABEL), Constraint::Min(1)]).areas(area);
        frame.render_widget(Paragraph::new(Span::styled(text.to_owned(), style)), label);
        Rect { height: 1, ..value }
    };
    let at = label(frame, summary, "Summary", Field::Summary);
    input::render(
        frame,
        at,
        &form.summary.0,
        form.field == Field::Summary,
        false,
        "what the ticket is about",
    );
    let at = label(frame, labels, "Labels", Field::Labels);
    input::render(
        frame,
        at,
        &form.labels.0,
        form.field == Field::Labels,
        false,
        "comma separated",
    );

    let [description_label, description_box] =
        Layout::horizontal([Constraint::Length(LABEL), Constraint::Min(1)]).areas(description);
    let style = if form.field == Field::Description {
        theme::bold().fg(theme::accent())
    } else {
        theme::muted()
    };
    frame.render_widget(
        Paragraph::new(Span::styled("Description", style)),
        description_label,
    );
    let description_box = Rect {
        height: description_box.height.saturating_sub(1),
        ..description_box
    };
    if form.field == Field::Description {
        super::modal::render_editor(frame, description_box, "Markdown", "", &form.description);
    } else {
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme::border());
        let inner = block.inner(description_box).inner(Margin::new(1, 0));
        frame.render_widget(block, description_box);
        let text = form.description.text();
        let shown = if text.trim().is_empty() {
            Line::styled("optional, Markdown", theme::muted())
        } else {
            Line::raw(text)
        };
        frame.render_widget(
            Paragraph::new(shown).wrap(ratatui::widgets::Wrap { trim: false }),
            inner,
        );
    }

    let at = label(frame, assign, "Assign to me", Field::AssignMe);
    let mark = if form.assign_me { "yes" } else { "no" };
    frame.render_widget(Paragraph::new(Line::raw(mark)), at);
    let at = label(frame, sprint, "Sprint", Field::Sprint);
    let name = form
        .sprints
        .get(form.sprint)
        .map_or("no sprint", |(name, _)| name.as_str());
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("‹ ", theme::muted()),
            Span::raw(name.to_owned()),
            Span::styled(" ›", theme::muted()),
        ])),
        at,
    );

    let line = match &form.status {
        Status::Editing => Line::default(),
        Status::Sending => Line::styled("Creating the ticket in Jira…", theme::muted()),
        Status::NeedsJira(fields) => Line::styled(
            format!(
                "Jira also needs {}, which Kanso has no form for: ctrl-o opens Jira's create screen",
                fields.join(", ")
            ),
            Style::new().fg(theme::error()),
        ),
        Status::Failed(error) => Line::styled(error.clone(), Style::new().fg(theme::error())),
    };
    frame.render_widget(
        Paragraph::new(line).wrap(ratatui::widgets::Wrap { trim: false }),
        status,
    );
}

fn render_results(frame: &mut Frame, area: Rect, entries: &[Entry], palette: &Palette) {
    let cursor = palette.cursor;
    // How the search of all of Jira and GitLab is going, last.
    let remote = palette.found.as_ref().and_then(|found| {
        if found.searching {
            Some("Searching all of Jira and GitLab…".to_owned())
        } else {
            found.error.as_ref().map(|e| format!("Not searched: {e}"))
        }
    });
    if entries.is_empty() {
        let text = remote.unwrap_or_else(|| "Nothing matches.".to_owned());
        frame.render_widget(Paragraph::new(Line::styled(text, theme::muted())), area);
        return;
    }
    let width = usize::from(area.width);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut kind = None;
    let mut selected_line = 0;
    for (index, entry) in entries.iter().enumerate() {
        if kind != Some(entry.kind) {
            kind = Some(entry.kind);
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.push(Line::styled(entry.kind.title(), theme::muted()));
        }
        let selected = index == cursor;
        if selected {
            selected_line = lines.len();
        }
        lines.push(row(entry, selected, width));
    }
    if let Some(remote) = remote {
        lines.push(Line::default());
        lines.push(sections::fit(Line::styled(remote, theme::muted()), width));
    }
    let height = usize::from(area.height);
    let offset = (selected_line + 2).saturating_sub(height);
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);
}

fn row(entry: &Entry, selected: bool, width: usize) -> Line<'static> {
    let (marker, title_style, text_style) = if selected {
        let on = theme::bold().fg(theme::on_accent()).bg(theme::accent());
        ("▸ ", on, on)
    } else {
        ("  ", theme::bold(), Style::new())
    };
    let title = if entry.text.is_empty() {
        entry.title.clone()
    } else {
        format!("{:<TITLE$}", entry.title)
    };
    let mut spans = vec![
        Span::styled(marker, title_style),
        Span::styled(title, title_style),
    ];
    if !entry.text.is_empty() {
        spans.push(Span::styled(format!(" {}", entry.text), text_style));
    }
    if !entry.detail.is_empty() {
        let style = if selected { text_style } else { theme::muted() };
        spans.push(Span::styled(format!("  {}", entry.detail), style));
    }
    let line = sections::fit(Line::from(spans), width);
    if !selected {
        return line;
    }
    // The selected row is a bar across the list.
    let used: usize = line.spans.iter().map(|s| s.width()).sum();
    let mut spans = line.spans;
    spans.push(Span::styled(
        " ".repeat(width.saturating_sub(used)),
        text_style,
    ));
    Line::from(spans)
}

fn render_actions(frame: &mut Frame, area: Rect, state: &State, entry: &Entry, cursor: usize) {
    let width = usize::from(area.width);
    let mut lines = vec![
        sections::fit(
            Line::from(vec![
                Span::styled(
                    format!("{} ", entry.title),
                    theme::bold().fg(theme::accent()),
                ),
                Span::raw(entry.text.clone()),
            ]),
            width,
        ),
        Line::default(),
    ];
    for (index, (_, label, key)) in palette::actions(state, &entry.target)
        .into_iter()
        .enumerate()
    {
        let selected = index == cursor;
        let style = if selected {
            theme::bold().fg(theme::on_accent()).bg(theme::accent())
        } else {
            Style::new()
        };
        let text = format!("{}{label}", if selected { "▸ " } else { "  " });
        let pad = width.saturating_sub(text.chars().count() + key.chars().count() + 1);
        lines.push(Line::from(vec![
            Span::styled(text, style),
            Span::styled(" ".repeat(pad), style),
            Span::styled(
                format!("{key} "),
                if selected { style } else { theme::muted() },
            ),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), area);
}
