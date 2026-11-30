use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{SPINNER, input, sections, theme};
use crate::app::state::{Loadable, SettingsPane, SettingsRow, SettingsView, State};
use crate::claude::prompt::PromptKind;
use crate::config::settings::{Applies, FIELDS, HIDDEN, Kind};
use crate::doctor::{Check, Verdict};

/// Width of the label column, cursor marker included.
const LABEL: usize = 26;

/// From this width on, the list has a panel beside it rather than below.
const SIDE_BY_SIDE: u16 = 100;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let settings = match &state.settings {
        Loadable::Ready(settings) => settings,
        Loadable::Loading => return message(frame, area, "Reading the config…"),
        Loadable::Failed(error) => {
            return message(frame, area, &format!("Could not read the config: {error}"));
        }
    };
    let wide = area.width >= SIDE_BY_SIDE;
    if let SettingsPane::Prompt { kind, editor } = &settings.pane {
        // Beside the list when it fits, with more room than the side panel
        // since a prompt is long text; over the whole screen otherwise.
        let editor_area = if wide {
            let [list, side] =
                Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
                    .areas(area);
            render_list(frame, list, settings, state.ignored().len());
            side
        } else {
            area
        };
        super::modal::render_editor(
            frame,
            editor_area,
            &format!("prompts/{}", kind.file_name()),
            "ctrl-s save · ctrl-r Kanso's own · esc cancel",
            editor,
        );
        return;
    }
    let [list, side] = if wide {
        Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)]).areas(area)
    } else {
        Layout::vertical([Constraint::Min(0), Constraint::Length(12)]).areas(area)
    };
    render_list(frame, list, settings, state.ignored().len());
    if settings.shown().is_empty() {
        return;
    }
    match (&settings.pane, settings.row()) {
        (SettingsPane::Boards { boards, cursor }, _) => {
            render_boards(frame, side, boards, *cursor, state.spinner);
        }
        (_, SettingsRow::Ignored) => render_ignored(frame, side, state, &settings.pane),
        (_, SettingsRow::Prompt(kind)) => render_prompt_side(frame, side, kind),
        (_, SettingsRow::Field(index)) => render_side(frame, side, settings, index, state.spinner),
    }
}

fn render_list(frame: &mut Frame, area: Rect, settings: &SettingsView, ignored: usize) {
    let area = area.inner(ratatui::layout::Margin::new(1, 0));
    let mut boxes: Vec<sections::Section> = Vec::new();
    // The section holding the cursor, and its line there.
    let mut cursor_at: Option<(usize, usize)> = None;
    let shown = settings.shown();
    if shown.is_empty() {
        let message = super::no_match(&settings.filter).unwrap_or_default();
        frame.render_widget(Line::styled(message, theme::muted()), area);
        return;
    }
    for (index, field) in FIELDS.iter().enumerate() {
        if !shown.contains(&index) {
            continue;
        }
        if boxes.last().is_none_or(|b| b.title != field.section) {
            boxes.push(sections::Section {
                title: field.section.to_owned(),
                count: None,
                lines: Vec::new(),
                active: false,
            });
        }
        let at = boxes.len() - 1;
        let lines = &mut boxes[at].lines;
        let selected = index == settings.cursor;
        if selected {
            cursor_at = Some((at, lines.len()));
        }
        let changed = settings.changes.contains_key(&index);
        let marker = if selected { " ▸ " } else { "   " };
        let label_style = if selected {
            theme::bold().fg(theme::accent())
        } else {
            Style::new()
        };
        let mut spans = vec![
            Span::styled(marker, theme::bold().fg(theme::accent())),
            Span::styled(
                format!("{:<width$}", field.label, width = LABEL - 3),
                label_style,
            ),
        ];
        spans.extend(value(settings, index));
        if changed {
            spans.push(Span::styled("  •", theme::bold().fg(theme::accent())));
        }
        lines.push(Line::from(spans));
    }
    let mut prompts = Vec::new();
    for (offset, kind) in PromptKind::ALL.into_iter().enumerate() {
        if !shown.contains(&(FIELDS.len() + offset)) {
            continue;
        }
        let selected = FIELDS.len() + offset == settings.cursor;
        if selected {
            cursor_at = Some((boxes.len(), prompts.len()));
        }
        let (marker, label_style) = if selected {
            (" ▸ ", theme::bold().fg(theme::accent()))
        } else {
            ("   ", Style::new())
        };
        prompts.push(Line::from(vec![
            Span::styled(marker, theme::bold().fg(theme::accent())),
            Span::styled(
                format!("{:<width$}", kind.title(), width = LABEL - 3),
                label_style,
            ),
            Span::styled(format!("prompts/{}", kind.file_name()), theme::muted()),
        ]));
    }
    if !prompts.is_empty() {
        boxes.push(sections::Section {
            title: "Prompts".to_owned(),
            count: None,
            lines: prompts,
            active: false,
        });
    }
    if shown.contains(&(SettingsRow::COUNT - 1)) {
        let selected = settings.row() == SettingsRow::Ignored;
        if selected {
            cursor_at = Some((boxes.len(), 0));
        }
        let (marker, label_style) = if selected {
            (" ▸ ", theme::bold().fg(theme::accent()))
        } else {
            ("   ", Style::new())
        };
        let count = match ignored {
            0 => Span::styled("none", theme::muted()),
            1 => Span::raw("1 item"),
            n => Span::raw(format!("{n} items")),
        };
        boxes.push(sections::Section {
            title: "Ignored".to_owned(),
            count: None,
            lines: vec![Line::from(vec![
                Span::styled(marker, theme::bold().fg(theme::accent())),
                Span::styled(
                    format!("{:<width$}", "Ignored items", width = LABEL - 3),
                    label_style,
                ),
                count,
            ])],
            active: false,
        });
    }
    if let Some((at, _)) = cursor_at {
        boxes[at].active = true;
    }
    let (lines, starts) = sections::boxed(boxes, area.width);
    let selected_line = cursor_at.map_or(0, |(at, line)| starts[at] + line);

    let height = usize::from(area.height);
    // Keep the box's bottom edge in view under the selected row.
    let offset = (selected_line + 2).saturating_sub(height);
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), area);

    if let SettingsPane::Editing(field) = &settings.pane {
        let row = (selected_line - offset) as u16;
        // Inside the box: past its left edge, short of its right one.
        let x = LABEL as u16 + 1;
        if row < area.height && x + 1 < area.width {
            let at = Rect::new(area.x + x, area.y + row, area.width - x - 1, 1);
            frame.render_widget(ratatui::widgets::Clear, at);
            let text = field.0.value();
            let masked = FIELDS[settings.cursor].kind == Kind::Secret
                && !["env:", "cmd:", "keyring:"]
                    .iter()
                    .any(|prefix| text.starts_with(prefix));
            input::render(frame, at, &field.0, true, masked, "");
        }
    }
}

/// How a field's value shows: what is set, or its default, dimmed.
fn value(settings: &SettingsView, index: usize) -> Vec<Span<'static>> {
    let field = &FIELDS[index];
    let text = settings.value(index);
    let shown = match (field.kind, text) {
        (Kind::Toggle, Some(text)) => if text == "true" { "on" } else { "off" }.to_owned(),
        (Kind::Secret, Some(text))
            if !["env:", "cmd:", "keyring:"]
                .iter()
                .any(|prefix| text.starts_with(prefix)) =>
        {
            HIDDEN.to_owned()
        }
        (_, Some("")) => "(empty)".to_owned(),
        (_, Some(text)) => text.to_owned(),
        (_, None) => {
            let default = match (field.kind, field.default) {
                (Kind::Toggle, "true") => "on",
                (Kind::Toggle, _) => "off",
                (_, "") => "not set",
                (_, default) => default,
            };
            return vec![Span::styled(default.to_owned(), theme::muted())];
        }
    };
    let style = match (field.kind, shown.as_str()) {
        (Kind::Event(_) | Kind::Toggle, "off") => theme::muted(),
        _ => Style::new(),
    };
    vec![Span::styled(shown, style)]
}

fn render_prompt_side(frame: &mut Frame, area: Rect, kind: PromptKind) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::border())
        .title(Span::styled(
            format!(" {} prompt ", kind.title()),
            theme::bold(),
        ));
    let inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 1));
    frame.render_widget(block, area);
    let fact = |label: &str, value: String| {
        Line::from(vec![
            Span::styled(format!("{label:<10}"), theme::muted()),
            Span::raw(value),
        ])
    };
    let enter = if super::glyphs::ascii() {
        "enter"
    } else {
        "⏎"
    };
    let lines = vec![
        Line::raw(kind.used_for()),
        Line::default(),
        fact("File", format!("prompts/{}", kind.file_name())),
        fact("Applies", "right away".to_owned()),
        Line::default(),
        Line::styled(
            format!(
                "{enter} edits it here, x starts from Kanso's own. The comment at its top lists the {{names}} filled in."
            ),
            theme::muted(),
        ),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

/// The ignored items beside the list: a preview while the cursor is on
/// their row, searched and brought back once `⏎` opened them.
fn render_ignored(frame: &mut Frame, area: Rect, state: &State, pane: &SettingsPane) {
    let open = match pane {
        SettingsPane::Ignored { query, cursor } => Some((&query.0, *cursor)),
        _ => None,
    };
    let border = if open.is_some() {
        theme::selected_border()
    } else {
        theme::border()
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Span::styled(" Ignored ", theme::bold()));
    let mut inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 1));
    frame.render_widget(block, area);

    let query = open.map_or("", |(query, _)| query.value());
    let matching = state.ignored_matching(query);
    let mut lines: Vec<Line> = Vec::new();
    match open {
        Some((field, _)) => {
            let [search, rest] =
                Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(inner);
            input::render(
                frame,
                Rect {
                    height: 1,
                    ..search
                },
                field,
                true,
                false,
                "type to search",
            );
            inner = rest;
        }
        None => {
            let enter = if super::glyphs::ascii() {
                "enter"
            } else {
                "⏎"
            };
            lines.push(Line::styled(
                format!(
                    "Set aside with i: kept off the dashboard, the board and the merge requests. {enter} searches them and brings one back."
                ),
                theme::muted(),
            ));
            lines.push(Line::default());
        }
    }
    if matching.is_empty() {
        let text = if state.ignored().is_empty() {
            "Nothing is ignored."
        } else {
            "Nothing matches."
        };
        lines.push(Line::styled(text, theme::muted()));
    }
    // The selected item's lines, to keep them in view.
    let mut selected_lines = 0..0;
    for (row, ignored) in matching.iter().enumerate() {
        let selected = open.is_some_and(|(_, cursor)| cursor == row);
        if selected {
            selected_lines = lines.len()..lines.len() + 2;
        }
        let style = if selected {
            theme::bold().fg(theme::accent())
        } else {
            theme::bold()
        };
        lines.push(Line::from(vec![
            Span::styled(if selected { "▸ " } else { "  " }, style),
            Span::styled(ignored.label.clone(), style),
            Span::raw(format!("  {}", ignored.title)),
        ]));
        lines.push(Line::styled(
            format!(
                "  {}, ignored {}",
                ignored.target.kind(),
                super::thread::format_time(ignored.at)
            ),
            theme::muted(),
        ));
    }
    let offset = super::thread::scroll_to(&lines, selected_lines, inner);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((offset, 0)),
        inner,
    );
}

fn render_side(
    frame: &mut Frame,
    area: Rect,
    settings: &SettingsView,
    index: usize,
    spinner: usize,
) {
    let field = &FIELDS[index];
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::border())
        .title(Span::styled(format!(" {} ", field.label), theme::bold()));
    let inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(block, area);

    let default = match (field.kind, field.default) {
        (_, "") => "none, it must be set".to_owned(),
        (Kind::Toggle, "true") => "on".to_owned(),
        (Kind::Toggle, _) => "off".to_owned(),
        (_, default) => default.to_owned(),
    };
    let applies = match field.applies {
        Applies::Now => "right away",
        Applies::Restart => "after a restart",
    };
    let fact = |label: &str, value: String| {
        Line::from(vec![
            Span::styled(format!("{label:<10}"), theme::muted()),
            Span::raw(value),
        ])
    };
    let key = format!("[{}] {}", field.table, field.key);
    let mut lines = vec![
        Line::raw(field.help),
        Line::default(),
        fact("Default", default),
        fact("Applies", applies.to_owned()),
        fact("In file", key),
    ];

    let unsaved = settings.changes.len();
    if unsaved > 0 {
        lines.push(Line::default());
        let noun = if unsaved == 1 { "change" } else { "changes" };
        lines.push(Line::styled(
            format!("{unsaved} unsaved {noun}: s saves, u discards"),
            theme::bold().fg(theme::accent()),
        ));
    }

    match &settings.test {
        None => {}
        Some(Loadable::Loading) => {
            lines.push(Line::default());
            lines.push(Line::styled(
                format!(
                    "{} Signing in to Jira and GitLab…",
                    SPINNER[spinner % SPINNER.len()]
                ),
                theme::muted(),
            ));
        }
        Some(Loadable::Failed(error)) => {
            lines.push(Line::default());
            lines.push(Line::styled(
                format!("✗ {error}"),
                Style::new().fg(theme::error()),
            ));
        }
        Some(Loadable::Ready(checks)) => {
            lines.push(Line::default());
            lines.extend(checks.iter().map(check));
        }
    }
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }),
        inner.inner(ratatui::layout::Margin::new(0, 1)),
    );
}

fn check(check: &Check) -> Line<'static> {
    let current = theme::current();
    let (mark, color) = match check.verdict {
        Verdict::Ok => ("✓", current.green),
        Verdict::Warn => ("!", current.accent),
        Verdict::Fail => ("✗", current.red),
    };
    Line::from(vec![
        Span::styled(format!("{mark} "), Style::new().fg(color)),
        Span::styled(format!("{:<8}", check.name), theme::bold()),
        Span::raw(check.detail.clone()),
    ])
}

fn render_boards(
    frame: &mut Frame,
    area: Rect,
    boards: &Loadable<Vec<(u64, String)>>,
    cursor: usize,
    spinner: usize,
) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::selected_border())
        .title(Span::styled(" Boards ", theme::bold()));
    let inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 1));
    frame.render_widget(block, area);
    let lines: Vec<Line> = match boards {
        Loadable::Loading => vec![Line::styled(
            format!(
                "{} Asking Jira for your boards…",
                SPINNER[spinner % SPINNER.len()]
            ),
            theme::muted(),
        )],
        Loadable::Failed(error) => vec![
            Line::styled(format!("✗ {error}"), Style::new().fg(theme::error())),
            Line::default(),
            Line::styled("e types the board id instead", theme::muted()),
        ],
        Loadable::Ready(list) if list.is_empty() => vec![
            Line::styled("This account sees no boards.", theme::muted()),
            Line::default(),
            Line::styled("e types the board id instead", theme::muted()),
        ],
        Loadable::Ready(list) => list
            .iter()
            .enumerate()
            .map(|(index, (id, name))| {
                let selected = index == cursor;
                let style = if selected {
                    theme::bold().fg(theme::accent())
                } else {
                    Style::new()
                };
                Line::from(vec![
                    Span::styled(if selected { "▸ " } else { "  " }, style),
                    Span::styled(name.clone(), style),
                    Span::styled(format!("  {id}"), theme::muted()),
                ])
            })
            .collect(),
    };
    let height = usize::from(inner.height);
    let offset = cursor.saturating_sub(height.saturating_sub(1));
    frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), inner);
}

fn message(frame: &mut Frame, area: Rect, text: &str) {
    let lines = vec![
        Line::styled("Settings", theme::bold().fg(theme::accent())),
        Line::default(),
        Line::styled(text.to_owned(), theme::muted()),
    ];
    let [middle] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}
