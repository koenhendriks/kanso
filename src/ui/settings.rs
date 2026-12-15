use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::{SPINNER, input, sections, theme};
use crate::app::settings::{own_sound, own_volume, plays, sound_for_all, volume_for_all};
use crate::app::state::{
    EventField, Loadable, SettingsPane, SettingsRow, SettingsView, SoundPicker, State,
};
use crate::claude::prompt::PromptKind;
use crate::config::settings::{Applies, FIELDS, HIDDEN, Kind, RepoField, index_of};
use crate::doctor::{Check, Verdict};
use crate::domain::notify::EventKind;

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
            render_list(frame, list, settings, state);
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
    render_list(frame, list, settings, state);
    if settings.shown(&state.repos).is_empty() {
        return;
    }
    match (&settings.pane, settings.cursor) {
        (SettingsPane::Boards { boards, cursor }, _) => {
            render_boards(frame, side, boards, *cursor, state.spinner);
        }
        (SettingsPane::Sound(picker), _) => render_sounds(frame, side, settings, picker),
        (pane, SettingsRow::Field(index)) if matches!(FIELDS[index].kind, Kind::Event(_)) => {
            if let Kind::Event(kind) = FIELDS[index].kind {
                render_event(frame, side, settings, kind, pane);
            }
        }
        (_, SettingsRow::Ignored) => render_ignored(frame, side, state, &settings.pane),
        (_, SettingsRow::TestNotification) => {
            let inner = side_block(frame, side, "Test notification", false);
            let text = format!(
                "Shows a notification as Kanso does, with the sound for all ({}) at {}%, as the settings stand before they are saved. p on a notification's own settings tries that one.",
                sound_for_all(settings),
                volume_for_all(settings)
            );
            frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner);
        }
        (pane, SettingsRow::Repo(index)) => render_repo(frame, side, state, index, pane),
        (pane, SettingsRow::AddRepo) => render_add_repo(frame, side, pane),
        (_, SettingsRow::Prompt(kind)) => render_prompt_side(frame, side, kind),
        (_, SettingsRow::Field(index)) => render_side(frame, side, settings, index, state.spinner),
    }
}

fn render_list(frame: &mut Frame, area: Rect, settings: &SettingsView, state: &State) {
    let area = area.inner(ratatui::layout::Margin::new(1, 0));
    let mut boxes: Vec<sections::Section> = Vec::new();
    // The section holding the cursor, and its line there.
    let mut cursor_at: Option<(usize, usize)> = None;
    let shown = settings.shown(&state.repos);
    if shown.is_empty() {
        let message = super::no_match(&settings.filter).unwrap_or_default();
        frame.render_widget(Line::styled(message, theme::muted()), area);
        return;
    }
    for row in shown {
        let section = row.section();
        if boxes.last().is_none_or(|b| b.title != section) {
            boxes.push(sections::Section {
                title: section.to_owned(),
                count: None,
                lines: Vec::new(),
                active: false,
            });
        }
        let at = boxes.len() - 1;
        let lines = &mut boxes[at].lines;
        let selected = row == settings.cursor;
        if selected {
            cursor_at = Some((at, lines.len()));
        }
        let (marker, label_style) = if selected {
            (" ▸ ", theme::bold().fg(theme::accent()))
        } else {
            ("   ", Style::new())
        };
        let label = |text: &str| {
            [
                Span::styled(marker, theme::bold().fg(theme::accent())),
                Span::styled(format!("{text:<width$}", width = LABEL - 3), label_style),
            ]
        };
        let mut spans = Vec::new();
        match row {
            SettingsRow::Field(index) => {
                spans.extend(label(FIELDS[index].label));
                spans.extend(value(settings, index));
                if settings.changes.contains_key(&index) {
                    spans.push(Span::styled("  •", theme::bold().fg(theme::accent())));
                }
            }
            SettingsRow::Repo(index) => {
                let repo = &state.repos[index];
                spans.extend(label(&repo.name));
                spans.push(Span::raw(repo.path.clone()));
                if !repo.aliases.is_empty() {
                    spans.push(Span::styled(
                        format!("  {}", repo.aliases.join(", ")),
                        theme::muted(),
                    ));
                }
            }
            SettingsRow::AddRepo => {
                spans.extend(label("Add a repository"));
                let enter = if super::glyphs::ascii() {
                    "enter"
                } else {
                    "⏎"
                };
                spans.push(Span::styled(
                    format!("{enter} types its path"),
                    theme::muted(),
                ));
            }
            SettingsRow::Prompt(kind) => {
                spans.extend(label(kind.title()));
                spans.push(Span::styled(
                    format!("prompts/{}", kind.file_name()),
                    theme::muted(),
                ));
            }
            SettingsRow::TestNotification => {
                spans.extend(label("Test notification"));
                let enter = if super::glyphs::ascii() {
                    "enter"
                } else {
                    "⏎"
                };
                spans.push(Span::styled(
                    format!("{enter} shows one and plays its sound"),
                    theme::muted(),
                ));
            }
            SettingsRow::Ignored => {
                spans.extend(label("Ignored items"));
                spans.push(match state.ignored().len() {
                    0 => Span::styled("none", theme::muted()),
                    1 => Span::raw("1 item"),
                    n => Span::raw(format!("{n} items")),
                });
            }
        }
        lines.push(Line::from(spans));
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

    let (field, masked, placeholder) = match (&settings.pane, settings.cursor) {
        (SettingsPane::Editing(field), SettingsRow::Field(index)) => {
            let text = field.0.value();
            let masked = FIELDS[index].kind == Kind::Secret
                && !["env:", "cmd:", "keyring:"]
                    .iter()
                    .any(|prefix| text.starts_with(prefix));
            (field, masked, "")
        }
        (SettingsPane::AddRepo { input, .. }, SettingsRow::AddRepo) => (input, false, "~/Code/…"),
        _ => return,
    };
    let row = (selected_line - offset) as u16;
    // Inside the box: past its left edge, short of its right one.
    let x = LABEL as u16 + 1;
    if row < area.height && x + 1 < area.width {
        let at = Rect::new(area.x + x, area.y + row, area.width - x - 1, 1);
        frame.render_widget(ratatui::widgets::Clear, at);
        input::render(frame, at, &field.0, true, masked, placeholder);
    }
}

/// How a field's value shows: what is set, or its default, dimmed.
fn value(settings: &SettingsView, index: usize) -> Vec<Span<'static>> {
    let field = &FIELDS[index];
    let text = settings.value(index);
    if let Kind::Event(kind) = field.kind {
        let mut spans = vec![match text {
            Some("off") => Span::styled("off", theme::muted()),
            Some(text) => Span::raw(text.to_owned()),
            None => Span::styled("on", theme::muted()),
        }];
        // Its own sound or volume, when it has them.
        let own = if plays(settings, kind) {
            vec![
                own_sound(settings, kind).map(str::to_owned),
                own_volume(settings, kind).map(|v| format!("{v}%")),
            ]
        } else {
            vec![Some("off".to_owned())]
        };
        let own: Vec<String> = own.into_iter().flatten().collect();
        if !own.is_empty() {
            spans.push(Span::styled(
                format!("  ♪ {}", own.join(" ")),
                theme::muted(),
            ));
        }
        return spans;
    }
    let shown = match (field.kind, text) {
        (Kind::Toggle, Some(text)) => if text == "true" { "on" } else { "off" }.to_owned(),
        (Kind::Volume, Some(text)) => format!("{}%", text.trim_end_matches('%')),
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
                (Kind::Toggle, "true") => "on".to_owned(),
                (Kind::Toggle, _) => "off".to_owned(),
                (Kind::Volume, default) => format!("{default}%"),
                (_, "") => "not set".to_owned(),
                (_, default) => default.to_owned(),
            };
            return vec![Span::styled(default, theme::muted())];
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

fn side_block(frame: &mut Frame, area: Rect, title: &str, focused: bool) -> Rect {
    let border = if focused {
        theme::selected_border()
    } else {
        theme::border()
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Span::styled(format!(" {title} "), theme::bold()));
    let inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 1));
    frame.render_widget(block, area);
    inner
}

/// One notification: whether it shows, and its sound and volume, its own or
/// the ones for all; with a cursor once `⏎` moved into them.
fn render_event(
    frame: &mut Frame,
    area: Rect,
    settings: &SettingsView,
    kind: EventKind,
    pane: &SettingsPane,
) {
    let field = &FIELDS[index_of(Kind::Event(kind))];
    let selected = match pane {
        SettingsPane::Event { kind: open, field } if *open == kind => Some(*field),
        _ => None,
    };
    let inner = side_block(frame, area, field.label, selected.is_some());
    let shows = settings.value(index_of(Kind::Event(kind))).unwrap_or("on") == "on";
    let own_or = |own: Option<String>, all: String| match own {
        Some(own) => Span::raw(own),
        None => Span::styled(format!("as for all ({all})"), theme::muted()),
    };
    let rows = [
        (
            EventField::Show,
            "Show",
            if shows {
                Span::raw("on")
            } else {
                Span::styled("off", theme::muted())
            },
        ),
        (
            EventField::Play,
            "Play",
            if plays(settings, kind) {
                Span::raw("on")
            } else {
                Span::styled("off", theme::muted())
            },
        ),
        (
            EventField::Sound,
            "Sound",
            own_or(
                own_sound(settings, kind).map(str::to_owned),
                sound_for_all(settings),
            ),
        ),
        (
            EventField::Volume,
            "Volume",
            own_or(
                own_volume(settings, kind).map(|v| format!("{v}%")),
                format!("{}%", volume_for_all(settings)),
            ),
        ),
    ];
    let mut lines = vec![Line::raw(field.help), Line::default()];
    for (row, label, value) in rows {
        let on = selected == Some(row);
        let (marker, style) = if on {
            ("▸ ", theme::bold().fg(theme::accent()))
        } else {
            ("  ", theme::muted())
        };
        lines.push(Line::from(vec![
            Span::styled(marker, theme::bold().fg(theme::accent())),
            Span::styled(format!("{label:<8}"), style),
            value,
        ]));
    }
    lines.push(Line::default());
    let enter = if super::glyphs::ascii() {
        "enter"
    } else {
        "⏎"
    };
    lines.push(Line::styled(
        match selected {
            None => format!("{enter} changes these."),
            Some(EventField::Show) => format!("{enter} turns it on or off."),
            Some(EventField::Play) => {
                format!("{enter} turns its sound on or off, keeping the sound picked.")
            }
            Some(EventField::Sound) => {
                format!("{enter} picks its sound, x uses the one for all, p tries it.")
            }
            Some(EventField::Volume) => {
                "←/→ change it by 10, x uses the one for all, p tries it.".to_owned()
            }
        },
        theme::muted(),
    ));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

/// The sounds to pick from, the one under the cursor played; the last row
/// takes the path of a file.
fn render_sounds(frame: &mut Frame, area: Rect, settings: &SettingsView, picker: &SoundPicker) {
    const FILE: &str = "A file  ";
    let title = match FIELDS[picker.field].kind {
        Kind::EventSound(kind) => {
            format!("Sound for {}", FIELDS[index_of(Kind::Event(kind))].label)
        }
        _ => "Sound for every notification".to_owned(),
    };
    let inner = side_block(frame, area, &title, true);
    let mut lines = Vec::new();
    let marked = |on: bool| {
        if on {
            ("▸ ", theme::bold().fg(theme::accent()))
        } else {
            ("  ", Style::new())
        }
    };
    for (i, option) in picker.options.iter().enumerate() {
        let (marker, style) = marked(i == picker.cursor);
        let (name, whose) = match option.as_str() {
            "" => ("as for all".to_owned(), sound_for_all(settings)),
            crate::sound::OFF => ("off".to_owned(), "no sound".to_owned()),
            name if settings.user_sounds.iter().any(|s| s == name) => {
                (name.to_owned(), "yours".to_owned())
            }
            name => (name.to_owned(), "Kanso's".to_owned()),
        };
        lines.push(Line::from(vec![
            Span::styled(marker, theme::bold().fg(theme::accent())),
            Span::styled(format!("{name:<12}"), style),
            Span::styled(whose, theme::muted()),
        ]));
    }
    let typing = picker.cursor == picker.options.len();
    let file_row = lines.len() as u16;
    let (marker, style) = marked(typing);
    lines.push(Line::from(vec![
        Span::styled(marker, theme::bold().fg(theme::accent())),
        Span::styled(FILE, style),
    ]));
    if let Some(error) = &picker.error {
        lines.push(Line::styled(
            format!("  ⚠ {error}"),
            Style::new().fg(theme::error()),
        ));
    }
    lines.push(Line::default());
    lines.push(Line::styled(
        "Your own: audio files in sounds/ beside config.toml, listed by name.",
        theme::muted(),
    ));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    let x = (2 + FILE.len()) as u16;
    if file_row < inner.height && x + 1 < inner.width {
        let at = Rect::new(inner.x + x, inner.y + file_row, inner.width - x, 1);
        input::render(frame, at, &picker.path.0, typing, false, "~/Music/ding.ogg");
    }
}

/// Width of the repo panel's label column.
const REPO_LABEL: usize = 17;

/// A configured repo: where it is and every setting it has, with a cursor
/// once `⏎` moved into them, and the question whether to remove it once
/// `x` was pressed.
fn render_repo(frame: &mut Frame, area: Rect, state: &State, index: usize, pane: &SettingsPane) {
    let Some(repo) = state.repos.get(index) else {
        return;
    };
    let (selected, input) = match pane {
        SettingsPane::Repo { name, field } if *name == repo.name => (Some(*field), None),
        SettingsPane::RepoEdit {
            name, field, input, ..
        } if *name == repo.name => (Some(*field), Some(input)),
        _ => (None, None),
    };
    let removing = matches!(pane, SettingsPane::RemoveRepo { .. });
    let inner = side_block(frame, area, &repo.name, removing || selected.is_some());
    let fact = |label: &str, value: Span<'static>| {
        Line::from(vec![
            Span::styled(
                format!("  {label:<width$}", width = REPO_LABEL - 2),
                theme::muted(),
            ),
            value,
        ])
    };
    let mut top = vec![fact("Path", Span::raw(repo.path.clone()))];
    let project = state
        .repo_projects
        .iter()
        .find(|(_, name)| **name == repo.name)
        .map(|(project, _)| project.clone());
    if let Some(project) = project {
        top.push(fact("GitLab", Span::raw(project)));
    }
    top.push(Line::default());
    let first_field = top.len();
    for field in RepoField::ALL {
        let text = field.text(repo);
        let value = match (field, text.as_str()) {
            (RepoField::Strategy, "") => Span::styled("as under Worktree", theme::muted()),
            (RepoField::Default, "off") | (_, "") => {
                Span::styled(if text.is_empty() { "none" } else { "off" }, theme::muted())
            }
            _ => Span::raw(text),
        };
        let on = selected == Some(field);
        let (marker, style) = if on {
            ("▸ ", theme::bold().fg(theme::accent()))
        } else {
            ("  ", theme::muted())
        };
        top.push(Line::from(vec![
            Span::styled(marker, theme::bold().fg(theme::accent())),
            Span::styled(
                format!("{:<width$}", field.label(), width = REPO_LABEL - 2),
                style,
            ),
            value,
        ]));
    }
    let [top_area, rest] =
        Layout::vertical([Constraint::Length(top.len() as u16 + 1), Constraint::Min(0)])
            .areas(inner);
    frame.render_widget(Paragraph::new(top), top_area);

    if let (Some(field), Some(input)) = (selected, input) {
        let row = first_field + RepoField::ALL.iter().position(|f| *f == field).unwrap_or(0);
        let x = REPO_LABEL as u16;
        if (row as u16) < top_area.height && x + 1 < top_area.width {
            let at = Rect::new(
                top_area.x + x,
                top_area.y + row as u16,
                top_area.width - x,
                1,
            );
            frame.render_widget(ratatui::widgets::Clear, at);
            let placeholder = if field == RepoField::Setup {
                "command; command"
            } else {
                "comma, separated"
            };
            input::render(frame, at, &input.0, true, false, placeholder);
        }
    }

    let enter = if super::glyphs::ascii() {
        "enter"
    } else {
        "⏎"
    };
    if let (Some(field), Some(input), SettingsPane::RepoEdit { pick, .. }) = (selected, input, pane)
        && let Some(found) = crate::app::settings::suggestions(state)
    {
        let count = match &found {
            Loadable::Ready(list) => list.len(),
            _ => 0,
        };
        let on = crate::app::settings::highlighted(*pick, input.0.value(), count);
        render_suggestions(frame, rest, field, found, on, state.spinner);
        return;
    }
    let lines = if removing {
        vec![
            Line::styled(
                format!("Remove {} from the config?", repo.name),
                theme::bold().fg(theme::accent()),
            ),
            Line::styled(
                "The checkout itself stays. y removes, esc keeps it.",
                theme::muted(),
            ),
        ]
    } else if let Some(field) = selected {
        let how = match (field.typed(), input.is_some()) {
            (_, true) => format!("{enter} keeps it, esc cancels."),
            (true, false) => format!("{enter} types it, x clears it. Saved right away."),
            (false, false) => format!("{enter} changes it, x clears it. Saved right away."),
        };
        vec![Line::raw(field.help()), Line::styled(how, theme::muted())]
    } else {
        vec![
            Line::raw(
                "A git checkout Claude works in. Without match rules a ticket comes here when its merge request, a component, a label or its summary names the repo or an alias.",
            ),
            Line::default(),
            Line::styled(
                format!("{enter} changes these, x removes the repo."),
                theme::muted(),
            ),
        ]
    };
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), rest);
}

/// What Jira lists for the field being typed, matching the word typed,
/// below the repo's settings.
fn render_suggestions(
    frame: &mut Frame,
    area: Rect,
    field: RepoField,
    found: Loadable<Vec<&crate::app::state::MatchValue>>,
    pick: Option<usize>,
    spinner: usize,
) {
    let what = field.label().to_lowercase();
    let lines: Vec<Line> = match found {
        Loadable::Loading => vec![Line::styled(
            format!(
                "{} Asking Jira for its {what}…",
                SPINNER[spinner % SPINNER.len()]
            ),
            theme::muted(),
        )],
        Loadable::Failed(error) => vec![
            Line::styled(format!("✗ {error}"), Style::new().fg(theme::error())),
            Line::styled("Type them instead.", theme::muted()),
        ],
        Loadable::Ready(list) if list.is_empty() => {
            vec![Line::styled(format!("No {what} match."), theme::muted())]
        }
        Loadable::Ready(list) => {
            let height = usize::from(area.height.max(1));
            let offset = pick.unwrap_or(0).saturating_sub(height.saturating_sub(1));
            list.iter()
                .enumerate()
                .skip(offset)
                .take(height)
                .map(|(row, value)| {
                    let on = Some(row) == pick;
                    let style = if on {
                        theme::bold().fg(theme::accent())
                    } else {
                        Style::new()
                    };
                    let mut spans = vec![
                        Span::styled(if on { "▸ " } else { "  " }, style),
                        Span::styled(value.value.clone(), style),
                    ];
                    if !value.detail.is_empty() {
                        spans.push(Span::styled(format!("  {}", value.detail), theme::muted()));
                    }
                    if value.on_board > 0 {
                        spans.push(Span::styled(
                            format!("  {} on the board", value.on_board),
                            theme::muted(),
                        ));
                    }
                    Line::from(spans)
                })
                .collect()
        }
    };
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_add_repo(frame: &mut Frame, area: Rect, pane: &SettingsPane) {
    let (typing, error) = match pane {
        SettingsPane::AddRepo { error, .. } => (true, error.as_deref()),
        _ => (false, None),
    };
    let inner = side_block(frame, area, "Add a repository", typing);
    let enter = if super::glyphs::ascii() {
        "enter"
    } else {
        "⏎"
    };
    let mut lines = vec![
        Line::raw("A git checkout for Claude to work in, named after its directory."),
        Line::default(),
        Line::styled(
            if typing {
                format!("tab completes the path, {enter} adds it.")
            } else {
                format!("{enter} types its path.")
            },
            theme::muted(),
        ),
        Line::styled(
            "Claude can start in it right away; merge requests from its origin show after a restart.",
            theme::muted(),
        ),
    ];
    if let Some(error) = error {
        lines.push(Line::default());
        lines.push(Line::styled(
            format!("✗ {error}"),
            Style::new().fg(theme::error()),
        ));
    }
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
