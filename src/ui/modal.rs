use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use super::{SPINNER, theme};
use crate::app::state::{
    ActionMenu, Choice, ClaudeChoices, LaunchProgress, Loadable, Modal, MrAction, PickField,
    PromptField, State, Submenu, TextField,
};
use crate::app::textarea::TextArea;
use crate::claude::Intent;
use crate::claude::task::Task;
use crate::domain::{MrId, MyReview, Verdict};

/// `anchor` is the focused card, which the action menu drops down from.
pub fn render(frame: &mut Frame, state: &State, anchor: Option<Rect>) {
    let Some(modal) = &state.modal else {
        return;
    };
    match modal {
        Modal::Actions(menu) => render_menu(frame, state, menu, anchor),
        Modal::AddRepo {
            task, input, error, ..
        } => render_add_repo(frame, &task.label, input, error.as_ref()),
        Modal::PickRepo {
            task,
            options,
            cursor,
            intent,
            dir,
            error,
            choices,
            field,
        } => render_pick_repo(
            frame,
            state,
            (task, *intent),
            (options, *cursor, *field),
            (dir, error.as_deref()),
            *choices,
        ),
        Modal::ResumeOrNew { task } => {
            let key = &task.key;
            let mut lines = vec![Line::default()];
            if let Some(session) = state.sessions.resumable(key, task.kind) {
                lines.push(Line::from(format!(
                    " {} already has a Claude session in {}",
                    task.label, session.repo
                )));
                if let Some(branch) = &session.branch {
                    lines.push(Line::styled(format!(" branch {branch}"), theme::muted()));
                }
                if state.session_running(session) {
                    lines.push(Line::styled(
                        " running in tmux now",
                        Style::new().fg(theme::accent()),
                    ));
                }
            }
            lines.push(Line::default());
            lines.push(Line::from(vec![
                Span::styled(" r", theme::bold().fg(theme::accent())),
                Span::raw(" resume   "),
                Span::styled("n", theme::bold().fg(theme::accent())),
                Span::raw(" new session   "),
                Span::styled("esc", theme::bold().fg(theme::accent())),
                Span::raw(" cancel"),
            ]));
            lines.push(Line::default());
            popup(frame, "Claude Code", lines, "", false);
        }
        Modal::Launch(progress) => render_progress(frame, progress, state.spinner),
        Modal::Prompt {
            task,
            editor,
            dir,
            field,
            choices,
            ..
        } => render_prompt(
            frame,
            task,
            editor,
            (dir, *field),
            (&state.claude_models, *choices),
        ),
        Modal::Comment { key, editor } => {
            let screen = frame.area();
            let width = (screen.width * 3 / 5).clamp(40.min(screen.width), screen.width);
            let height = (screen.height * 2 / 5).clamp(8.min(screen.height), screen.height);
            render_editor(
                frame,
                centered(screen, width, height),
                &format!("Comment on {key}"),
                "markdown · ctrl-s send · esc cancel",
                editor,
            );
        }
        Modal::Reply { target, editor } => {
            let screen = frame.area();
            let width = (screen.width * 3 / 5).clamp(40.min(screen.width), screen.width);
            let height = (screen.height * 2 / 5).clamp(8.min(screen.height), screen.height);
            render_editor(
                frame,
                centered(screen, width, height),
                &format!("Reply to {}", target.label),
                "ctrl-s send · esc cancel",
                editor,
            );
        }
        Modal::Verdict { mr, cursor } => render_verdict(frame, state, mr, *cursor),
        Modal::SentryStatus { short_id, cursor } => {
            render_sentry_status(frame, state, short_id, *cursor)
        }
        Modal::Rsvp(menu) => render_rsvp(frame, state, menu),
        Modal::Help => render_help(frame, state),
        Modal::Palette(palette) => super::palette::render(frame, state, palette),
        Modal::Send(send) => super::share::render(frame, state, send),
        Modal::Colleague(picker) => super::colleague::render(frame, state, picker),
        Modal::SlackGroup(picker) => super::slack::render_group_picker(frame, state, picker),
        Modal::SlackMenu(menu) => {
            let rows: Vec<(&str, &str)> = menu
                .items
                .iter()
                .map(|(label, key, _)| (label.as_str(), key.as_str()))
                .collect();
            let at = anchor.map(|message| (message.x + 4, message.y + 2));
            render_item_menu(frame, "Message", &rows, menu.cursor, at);
        }
        Modal::MeetingMenu(menu) => {
            let rows: Vec<(&str, &str)> = menu
                .items
                .iter()
                .map(|(_, label, key)| (*label, *key))
                .collect();
            // Under the meeting's first row, a little in.
            let at = anchor.map(|meeting| (meeting.x + 2, meeting.y + 1));
            render_item_menu(frame, "Meeting", &rows, menu.cursor, at);
        }
        Modal::SlackDelete(ask) => {
            popup(
                frame,
                "Delete this message?",
                vec![
                    Line::default(),
                    Line::styled(format!("  {}", ask.preview), theme::muted()),
                    Line::default(),
                    Line::raw("  It is deleted in Slack for everyone."),
                ],
                " ⏎/d delete · esc keep ",
                true,
            );
        }
    }
}

/// The Slack message menu, dropping down from the message's box as the
/// board's menu does from a card.
/// A drop-down of `(label, key)` rows with its top left at `at`, or
/// centered.
fn render_item_menu(
    frame: &mut Frame,
    title: &str,
    rows: &[(&str, &str)],
    cursor: usize,
    at: Option<(u16, u16)>,
) {
    let screen = frame.area();
    let label_width = rows
        .iter()
        .map(|(label, _)| label.chars().count())
        .max()
        .unwrap_or(10)
        .max(title.chars().count() + 2);
    let key_width = rows
        .iter()
        .map(|(_, key)| key.chars().count())
        .max()
        .unwrap_or(1);
    let width = label_width + key_width + 6;
    let height = rows.len() + 2;
    let (x, y) = at.unwrap_or((
        screen.width.saturating_sub(width as u16) / 2,
        screen.height.saturating_sub(height as u16) / 2,
    ));
    let rect = clamp(Rect::new(x, y, width as u16, height as u16), screen);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .map(|(i, (label, key))| {
            let style = if i == cursor {
                Style::new()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            Line::from(vec![
                Span::styled(format!(" {label:<label_width$}  "), style),
                Span::styled(
                    format!("{key:>key_width$} "),
                    if i == cursor { style } else { theme::muted() },
                ),
            ])
        })
        .collect();
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme::accent()))
                .title(Line::styled(format!(" {title} "), theme::bold())),
        ),
        rect,
    );
}

fn render_verdict(frame: &mut Frame, state: &State, id: &MrId, cursor: usize) {
    let Some(mr) = state.gitlab.get(id) else {
        return;
    };
    let me = state.gitlab.me.as_ref().map(|me| me.username.as_str());
    let now = if me.is_some_and(|me| mr.approved_by.iter().any(|u| u == me)) {
        Some("you approved it")
    } else {
        match mr.my_review {
            MyReview::ChangesRequested => Some("you requested changes, waiting for an update"),
            MyReview::ChangesAnswered => Some("you requested changes, and it was answered"),
            MyReview::Open => None,
        }
    };
    let mut lines = vec![
        Line::styled(format!(" {}", mr.title), theme::bold()),
        Line::styled(format!(" by {}", mr.author.name), theme::muted()),
    ];
    if let Some(now) = now {
        lines.push(Line::styled(format!(" {now}"), theme::muted()));
    }
    lines.push(Line::default());
    for (i, verdict) in Verdict::ALL.into_iter().enumerate() {
        let selected = i == cursor;
        let style = if selected {
            Style::new()
                .fg(theme::on_accent())
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!(" {} ", verdict.key()),
                theme::bold().fg(theme::accent()),
            ),
            Span::styled(format!(" {} ", verdict.label()), style),
        ]));
    }
    lines.push(Line::default());
    let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
    popup(
        frame,
        &format!("Review {project}{}", mr.reference()),
        lines,
        " j/k choose · ⏎ give · esc cancel ",
        false,
    );
}

fn render_sentry_status(frame: &mut Frame, state: &State, short_id: &str, cursor: usize) {
    let Some(issue) = state.sentry.issue(short_id) else {
        return;
    };
    let mut lines = vec![
        Line::styled(format!(" {}", issue.title), theme::bold()),
        Line::styled(
            format!(" {}, {}", issue.status, issue.level),
            theme::muted(),
        ),
        Line::default(),
    ];
    let changes = crate::app::sentry_view::status_changes(state, short_id);
    for (i, change) in changes.iter().enumerate() {
        let style = if i == cursor {
            Style::new()
                .fg(theme::on_accent())
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!(" {} ", change.key()),
                theme::bold().fg(theme::accent()),
            ),
            Span::styled(format!(" {} ", change.label()), style),
        ]));
    }
    lines.push(Line::default());
    popup(
        frame,
        short_id,
        lines,
        " j/k choose · ⏎ apply · esc cancel ",
        false,
    );
}

fn render_rsvp(frame: &mut Frame, state: &State, menu: &crate::app::state::RsvpMenu) {
    let Some(event) = crate::app::outlook_view::find(state, &menu.id) else {
        return;
    };
    let mut lines = vec![Line::styled(
        format!(
            " {}, {}",
            event.start.strftime("%a %-d %b"),
            event.time_range()
        ),
        theme::muted(),
    )];
    if let Some(organizer) = &event.meeting.organizer {
        lines.push(Line::styled(
            format!(" from {}", organizer.label()),
            theme::muted(),
        ));
    }
    lines.push(Line::styled(
        format!(" Your answer: {}", event.meeting.response.label()),
        theme::muted(),
    ));
    lines.push(Line::default());
    let choices = crate::app::outlook_view::rsvp_choices(event);
    for (i, (rsvp, series)) in choices.iter().enumerate() {
        if *series && i > 0 && !choices[i - 1].1 {
            lines.push(Line::default());
        }
        let style = if i == menu.cursor && !menu.typing {
            Style::new()
                .fg(theme::on_accent())
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        let key = if *series {
            rsvp.key().to_ascii_uppercase()
        } else {
            rsvp.key()
        };
        let label = if *series {
            format!("{} the whole series", rsvp.label())
        } else if event.meeting.recurring {
            format!("{} this one", rsvp.label())
        } else {
            rsvp.label().to_owned()
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {key} "), theme::bold().fg(theme::accent())),
            Span::styled(format!(" {label} "), style),
        ]));
    }
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled(" n ", theme::bold().fg(theme::accent())),
        // Room for the note, which also widens the popup to its footer.
        Span::raw(format!(" {:<44}", "Note")),
    ]));
    let note_row = lines.len() as u16 - 1;
    lines.push(Line::default());
    let footer = if menu.typing {
        " ⏎ send · esc done "
    } else {
        " j/k choose · ⏎ send · n note · esc cancel "
    };
    let inner = popup(frame, &event.subject, lines, footer, false);
    let field = Rect {
        x: inner.x + 10,
        y: inner.y + note_row,
        width: inner.width.saturating_sub(11),
        height: 1,
    };
    super::input::render(
        frame,
        field,
        &menu.note.0,
        menu.typing,
        false,
        "to the organizer, with your answer",
    );
}

const MENU_KEY_COLUMN: usize = 3;

fn render_menu(frame: &mut Frame, state: &State, menu: &ActionMenu, anchor: Option<Rect>) {
    let screen = frame.area();
    let labels: Vec<String> = menu
        .items
        .iter()
        .map(|item| format!("{}{}", item.label, if item.submenu { " ▸" } else { "" }))
        .collect();
    let width = labels.iter().map(|l| l.chars().count()).max().unwrap_or(10) + MENU_KEY_COLUMN + 4;
    let height = menu.items.len() + 2;
    // Just under the card's title line, slightly indented, as a dropdown.
    let (x, y) = match anchor {
        Some(card) => (card.x + 2, card.y + 1),
        None => (
            screen.width.saturating_sub(width as u16) / 2,
            screen.height.saturating_sub(height as u16) / 2,
        ),
    };
    let rect = clamp(Rect::new(x, y, width as u16, height as u16), screen);

    let lines: Vec<Line> = menu
        .items
        .iter()
        .zip(&labels)
        .enumerate()
        .map(|(i, (item, label))| {
            let selected = i == menu.cursor;
            let open = selected && menu.submenu.is_some();
            let style = if selected {
                Style::new()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else if open {
                theme::bold()
            } else {
                Style::new()
            };
            let key = item.key.map(|k| k.to_string()).unwrap_or_default();
            let pad = width - 2 - label.chars().count() - 1 - MENU_KEY_COLUMN;
            Line::from(vec![
                Span::styled(format!(" {label}{}", " ".repeat(pad)), style),
                Span::styled(
                    format!("{key:>w$} ", w = MENU_KEY_COLUMN - 1),
                    if selected { style } else { theme::muted() },
                ),
            ])
        })
        .collect();
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme::accent()))
                .title(Line::styled(format!(" {} ", menu.key), theme::bold())),
        ),
        rect,
    );

    let Some(submenu) = menu.submenu else {
        return;
    };
    let lines = match submenu {
        Submenu::Move { cursor } => move_lines(state, &menu.key, cursor),
        Submenu::Mrs { cursor, .. } => state
            .linked_mrs(&menu.key)
            .iter()
            .enumerate()
            .map(|(i, mr)| {
                let mut spans = vec![Span::raw(format!(" {} ", i + 1))];
                spans.extend(super::mr::badge(mr));
                spans.push(Span::styled(format!("  {} ", mr.project), theme::muted()));
                highlight(Line::from(spans), i == cursor)
            })
            .collect(),
    };
    let sub_width = lines.iter().map(Line::width).max().unwrap_or(10).max(16) as u16 + 2;
    let sub_height = lines.len() as u16 + 2;
    let row = rect.y + 1 + menu.cursor as u16;
    let right = rect.right();
    let x = if right + sub_width <= screen.right() {
        right
    } else {
        rect.x.saturating_sub(sub_width)
    };
    let sub = clamp(
        Rect::new(x, row.saturating_sub(1), sub_width, sub_height),
        screen,
    );
    let title = match submenu {
        Submenu::Move { .. } => " Move to ",
        Submenu::Mrs {
            action: MrAction::Open,
            ..
        } => " Merge requests ",
        Submenu::Mrs {
            action: MrAction::CopyLink,
            ..
        } => " Copy link to ",
        Submenu::Mrs {
            action: MrAction::AssignToMe,
            ..
        } => " Assign to me ",
        Submenu::Mrs {
            action: MrAction::ReviewMe,
            ..
        } => " Review ",
    };
    frame.render_widget(Clear, sub);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme::accent()))
                .title(Line::styled(title, theme::bold())),
        ),
        sub,
    );
}

fn move_lines(state: &State, key: &crate::domain::IssueKey, cursor: usize) -> Vec<Line<'static>> {
    match state.move_targets(key) {
        Loadable::Loading => vec![Line::styled(
            format!(" {} loading… ", SPINNER[state.spinner % SPINNER.len()]),
            theme::muted(),
        )],
        Loadable::Failed(error) => vec![Line::styled(
            format!(" ⚠ {error} "),
            Style::new().fg(theme::error()),
        )],
        Loadable::Ready(targets) if targets.is_empty() => {
            vec![Line::styled(" no other status ", theme::muted())]
        }
        Loadable::Ready(targets) => {
            let name_width = targets
                .iter()
                .map(|t| t.transition.to.name.chars().count())
                .max()
                .unwrap_or(0);
            targets
                .iter()
                .enumerate()
                .map(|(i, target)| {
                    let name = &target.transition.to.name;
                    let hint = match &target.column {
                        Some(column) if !column.eq_ignore_ascii_case(name) => format!("  {column}"),
                        Some(_) => String::new(),
                        None => "  off the board".into(),
                    };
                    let browser = if target.transition.needs_input {
                        " ↗"
                    } else {
                        ""
                    };
                    let number = if i < 9 {
                        format!(" {} ", i + 1)
                    } else {
                        "   ".into()
                    };
                    highlight(
                        Line::from(vec![
                            Span::styled(number, theme::muted()),
                            Span::styled(
                                format!("{name:<name_width$}"),
                                theme::status(target.transition.to.category),
                            ),
                            Span::styled(format!("{hint}{browser} "), theme::muted()),
                        ]),
                        i == cursor,
                    )
                })
                .collect()
        }
    }
}

fn highlight(line: Line<'static>, selected: bool) -> Line<'static> {
    if !selected {
        return line;
    }
    let style = Style::new()
        .fg(theme::on_accent())
        .bg(theme::accent())
        .add_modifier(Modifier::BOLD);
    Line::from(
        line.spans
            .into_iter()
            .map(|span| Span::styled(span.content, style))
            .collect::<Vec<_>>(),
    )
}

fn clamp(rect: Rect, screen: Rect) -> Rect {
    let width = rect.width.min(screen.width);
    let height = rect.height.min(screen.height);
    Rect {
        x: rect.x.min(screen.right().saturating_sub(width)),
        y: rect.y.min(screen.bottom().saturating_sub(height)),
        width,
        height,
    }
}

/// The prompt editor: most of the screen, wrapped by character so the
/// cursor position is simple to place.
/// The directory field on top, the prompt under it.
fn render_prompt(
    frame: &mut Frame,
    task: &Task,
    editor: &TextArea,
    (dir, field): (&TextField, PromptField),
    (models, choices): (&[String], ClaudeChoices),
) {
    let screen = frame.area();
    let width = (screen.width * 4 / 5).clamp(40.min(screen.width), screen.width);
    let height = (screen.height * 7 / 10).clamp(17.min(screen.height), screen.height);
    let rect = centered(screen, width, height);
    let [dir_rect, choices_rect, prompt_rect] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(4),
        Constraint::Min(3),
    ])
    .areas(rect);
    render_editor(
        frame,
        prompt_rect,
        &format!("Claude prompt for {}", task.label),
        &format!(
            "prompts/{} · ctrl-d clear · tab next · ctrl-s start · esc cancel",
            task.kind.file_name()
        ),
        editor,
    );
    let active = match field {
        PromptField::Choice(which) => Some(which),
        PromptField::Prompt | PromptField::Directory => None,
    };
    render_choices(
        frame,
        choices_rect,
        active,
        " ←/→ choose · tab next · ⏎ back to the prompt ",
        (models, choices),
    );
    // Drawn after the prompt, so its cursor wins while it has the keys.
    let in_dir = field == PromptField::Directory;
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if in_dir {
            Style::new().fg(theme::accent())
        } else {
            theme::border()
        })
        .title(Line::styled(" Directory ", theme::bold()))
        .title_bottom(
            Line::styled(
                if in_dir {
                    " tab completes · ctrl-d clear · ⏎ back to the prompt "
                } else {
                    ""
                },
                theme::muted(),
            )
            .right_aligned(),
        );
    let inner = block
        .inner(dir_rect)
        .inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(Clear, dir_rect);
    frame.render_widget(block, dir_rect);
    super::input::render(
        frame,
        inner,
        &dir.0,
        in_dir,
        false,
        "Where c starts it: the worktree, or the repository",
    );
}

/// `C`'s model and effort: every option on its line, the picked one
/// highlighted, Claude's own default first.
fn render_choices(
    frame: &mut Frame,
    rect: Rect,
    active: Option<Choice>,
    hint: &str,
    (models, choices): (&[String], ClaudeChoices),
) {
    let focused = active.is_some();
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if focused {
            Style::new().fg(theme::accent())
        } else {
            theme::border()
        })
        .title(Line::styled(" Model and effort ", theme::bold()))
        .title_bottom(
            Line::styled(if focused { hint } else { "" }, theme::muted()).right_aligned(),
        );
    let row = |name: &str, options: Vec<&str>, picked: usize, active: bool| {
        let mut spans = vec![Span::styled(
            format!("{name:<8}"),
            if active {
                theme::bold().fg(theme::accent())
            } else {
                theme::muted()
            },
        )];
        for (i, option) in std::iter::once("default").chain(options).enumerate() {
            let style = match (i == picked, active) {
                (true, true) => Style::new()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD),
                (true, false) => theme::bold().fg(theme::accent()),
                (false, _) => theme::muted(),
            };
            spans.push(Span::styled(format!(" {option} "), style));
            spans.push(Span::raw(" "));
        }
        Line::from(spans)
    };
    let lines = vec![
        row(
            "Model",
            models.iter().map(String::as_str).collect(),
            choices.model,
            active == Some(Choice::Model),
        ),
        row(
            "Effort",
            crate::claude::task::EFFORTS.to_vec(),
            choices.effort,
            active == Some(Choice::Effort),
        ),
    ];
    let inner = block.inner(rect).inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
}

/// A bordered multi-line editor filling `rect`, its lines wrapped and
/// scrolled to keep the cursor in view.
pub(super) fn render_editor(
    frame: &mut Frame,
    rect: Rect,
    title: &str,
    footer: &str,
    editor: &TextArea,
) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::accent()))
        .title(Line::styled(format!(" {title} "), theme::bold()))
        .title_bottom(Line::styled(format!(" {footer} "), theme::muted()).right_aligned());
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    let inner = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let columns = usize::from(inner.width);
    let (cursor_row, cursor_col) = editor.cursor();
    let selection = editor.selection();
    let selected = |at: (usize, usize)| selection.is_some_and(|(from, to)| from <= at && at < to);
    let mut rows: Vec<Line> = Vec::new();
    let mut cursor = (0, 0);
    for (i, line) in editor.lines().iter().enumerate() {
        let mut chars: Vec<char> = line.chars().collect();
        // A selected line break shows as a selected space.
        if selected((i, chars.len())) {
            chars.push(' ');
        }
        let mut chunks: Vec<Line> = chars
            .chunks(columns)
            .enumerate()
            .map(|(chunk, chars)| {
                let start = chunk * columns;
                let end = start + chars.len();
                let (from, to) = match selection {
                    Some((from, to)) if from.0 <= i && i <= to.0 => (
                        if from.0 < i { 0 } else { from.1 },
                        if to.0 > i { usize::MAX } else { to.1 },
                    ),
                    _ => (end, end),
                };
                let from = from.clamp(start, end) - start;
                let to = to.clamp(start, end) - start;
                let text = |chars: &[char]| chars.iter().collect::<String>();
                Line::from(vec![
                    Span::raw(text(&chars[..from])),
                    Span::styled(
                        text(&chars[from..to]),
                        Style::new().fg(theme::on_accent()).bg(theme::accent()),
                    ),
                    Span::raw(text(&chars[to..])),
                ])
            })
            .collect();
        if chunks.is_empty() {
            chunks.push(Line::default());
        }
        if i == cursor_row {
            // A cursor just past a full row sits at the start of the next.
            cursor = (rows.len() + cursor_col / columns, cursor_col % columns);
        }
        rows.extend(chunks);
    }
    if cursor.0 >= rows.len() {
        rows.push(Line::default());
    }
    let height = usize::from(inner.height);
    let skip = (cursor.0 + 1).saturating_sub(height);
    let lines: Vec<Line> = rows.into_iter().skip(skip).take(height).collect();
    frame.render_widget(Paragraph::new(lines), inner);
    frame.set_cursor_position((
        inner.x + cursor.1 as u16,
        inner.y + (cursor.0 - skip) as u16,
    ));
}

/// `?`: the keys of the screen under it, then those that work everywhere.
fn render_help(frame: &mut Frame, state: &State) {
    let section = |title: &str, keys: Vec<(String, &str)>| {
        let width = keys
            .iter()
            .map(|(key, _)| key.chars().count())
            .max()
            .unwrap_or(0);
        let mut lines = vec![
            Line::default(),
            Line::styled(format!(" {title}"), theme::bold().fg(theme::accent())),
        ];
        lines.extend(keys.into_iter().map(|(key, what)| {
            Line::from(vec![
                Span::styled(format!("   {key:<width$}  "), theme::bold()),
                Span::raw(what.to_owned()),
            ])
        }));
        lines
    };
    let focus = state.focus();
    let here = super::keys::here(state);
    let keys = |list| super::keys::shown(focus, list, &state.keymap);
    let mut lines = section("Here", keys(&here));
    lines.extend(section("Everywhere", keys(super::keys::EVERYWHERE)));
    lines.push(Line::default());
    popup(frame, "Keys", lines, " any key closes ", false);
}

fn render_progress(frame: &mut Frame, progress: &LaunchProgress, spinner: usize) {
    const LOG_LINES: usize = 10;
    let mut lines: Vec<Line> = progress
        .lines
        .iter()
        .skip(progress.lines.len().saturating_sub(LOG_LINES))
        .map(|l| Line::styled(format!(" {l}"), theme::muted()))
        .collect();
    let footer = match &progress.error {
        Some(error) => {
            lines.push(Line::default());
            lines.push(Line::styled(
                format!(" {error}"),
                Style::new().fg(theme::error()),
            ));
            " ⏎/esc close "
        }
        None => {
            lines.push(Line::styled(
                format!(" {} working…", SPINNER[spinner % SPINNER.len()]),
                Style::new().fg(theme::accent()),
            ));
            " esc cancel "
        }
    };
    popup(
        frame,
        &progress.title,
        lines,
        footer,
        progress.error.is_some(),
    );
}

fn render_add_repo(frame: &mut Frame, label: &str, input: &TextField, error: Option<&String>) {
    const INPUT_ROW: u16 = 4;
    let mut lines = vec![
        Line::default(),
        Line::from(format!(
            " Which local repository should {label} be worked on in?"
        )),
        Line::styled(" Kanso remembers it in your config.", theme::muted()),
        Line::default(),
        Line::from(" Path "),
        Line::default(),
    ];
    if let Some(error) = error {
        lines.push(Line::styled(
            format!(" ⚠ {error}"),
            Style::new().fg(theme::error()),
        ));
        lines.push(Line::default());
    }
    let inner = popup(
        frame,
        "Add a repository",
        lines,
        " tab complete · ⏎ add · esc cancel ",
        false,
    );
    let field = Rect {
        x: inner.x + 7,
        y: inner.y + INPUT_ROW,
        width: inner.width.saturating_sub(8),
        height: 1,
    };
    super::input::render(frame, field, &input.0, true, false, "~/Code/my-project");
}

/// "Open … in": the likely repos, a directory to type, and (unless only a
/// worktree is made) the model and effort as in `C`'s editor.
fn render_pick_repo(
    frame: &mut Frame,
    state: &State,
    (task, intent): (&Task, Intent),
    (options, cursor, field): (&[usize], usize, PickField),
    (dir, error): (&TextField, Option<&str>),
    choices: ClaudeChoices,
) {
    const DIR_LABEL: &str = "Directory  ";
    const CHOICES_HEIGHT: u16 = 4;
    let place = field == PickField::Place;
    let picks = intent != Intent::WorktreeOnly;
    let marked = |selected: bool| match (selected, place) {
        (true, true) => ("▸ ", theme::bold().fg(theme::accent())),
        (true, false) => ("  ", theme::bold().fg(theme::accent())),
        (false, _) => ("  ", Style::new()),
    };
    let mut lines = vec![Line::default()];
    for (i, &repo_index) in options.iter().enumerate() {
        let repo = &state.repos[repo_index];
        let (marker, style) = marked(i == cursor);
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker}{}", repo.name), style),
            Span::styled(format!("  {}", repo.path), theme::muted()),
        ]));
    }
    let on_dir = cursor == options.len();
    let typing = place && on_dir;
    let dir_row = lines.len() as u16;
    let (marker, style) = marked(on_dir);
    // Room to type a path, however short the repos' rows are.
    lines.push(Line::from(vec![
        Span::styled(format!(" {marker}{DIR_LABEL}"), style),
        Span::raw(" ".repeat(44)),
    ]));
    if let Some(error) = error {
        lines.push(Line::styled(
            format!("   ⚠ {error}"),
            Style::new().fg(theme::error()),
        ));
    }
    lines.push(Line::default());
    let choices_row = lines.len() as u16;
    if picks {
        lines.extend((0..=CHOICES_HEIGHT).map(|_| Line::default()));
    }
    let footer = match (typing, place, picks) {
        (true, _, _) => " tab complete · ⏎ open · ↑ repos · esc cancel ",
        (false, true, true) => " j/k choose · tab model · ⏎ open · esc cancel ",
        (false, true, false) => " j/k choose · ⏎ open · esc cancel ",
        (false, false, _) => " tab next · ⏎ open · esc cancel ",
    };
    let inner = popup(
        frame,
        &format!("Open {} in", task.label),
        lines,
        footer,
        false,
    );
    let x = 3 + DIR_LABEL.len() as u16;
    let input = Rect {
        x: inner.x + x,
        y: inner.y + dir_row,
        width: inner.width.saturating_sub(x + 1),
        height: 1,
    };
    super::input::render(frame, input, &dir.0, typing, false, "type a path");
    if picks {
        let active = match field {
            PickField::Choice(which) => Some(which),
            PickField::Place => None,
        };
        let rect = Rect {
            x: inner.x + 1,
            y: inner.y + choices_row,
            width: inner.width.saturating_sub(2),
            height: CHOICES_HEIGHT.min(inner.height.saturating_sub(choices_row)),
        };
        render_choices(
            frame,
            rect,
            active,
            " ←/→ choose · tab next ",
            (&state.claude_models, choices),
        );
    }
}

/// Returns the popup's inner area, for callers that draw widgets on top.
pub(super) fn popup(
    frame: &mut Frame,
    title: &str,
    lines: Vec<Line>,
    footer: &str,
    error: bool,
) -> Rect {
    let area = frame.area();
    let content_width = lines
        .iter()
        .map(Line::width)
        .max()
        .unwrap_or(0)
        .max(title.len() + 4);
    let width = (content_width as u16 + 4).clamp(40, area.width.saturating_sub(4).max(20));
    let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let rect = centered(area, width, height);

    let border = if error {
        Style::new().fg(theme::error())
    } else {
        Style::new().fg(theme::accent())
    };
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Line::from(Span::styled(
            format!(" {title} "),
            theme::bold(),
        )));
    if !footer.is_empty() {
        block = block.title_bottom(Line::styled(footer.to_owned(), theme::muted()).right_aligned());
    }
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        rect,
    );
    inner
}

pub(super) fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [row] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    let [rect] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(row);
    rect
}
