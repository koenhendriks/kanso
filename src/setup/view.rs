use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use super::gitlab::{self, GitlabField};
use super::slack::{SLACK_FIELDS, SlackField};
use super::{Field, Step, Storage, Wizard};
use crate::ui::{SPINNER, input, theme};

const LABEL_WIDTH: u16 = 13;
const BOARD_ROWS: usize = 10;

pub fn render(frame: &mut Frame, wizard: &Wizard) {
    let area = frame.area();
    let width = area.width.saturating_sub(4).min(78);
    let height = area.height.saturating_sub(2).min(22);
    let [row] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    let [panel] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(row);

    let (step, total) = wizard.step_number();
    let footer = match wizard.step {
        Step::Connect => " tab next · ←/→ option · ⏎ continue · esc quit ",
        Step::Board => " type to filter · ↑/↓ choose · ⏎ select · esc back ",
        Step::Team => " ⏎ continue (empty shows all sprints) · esc back ",
        Step::Backlog => " ↑/↓ choose · ⏎ select · esc back ",
        Step::Gitlab => " tab next · ←/→ option · ⏎ continue (empty site skips) · esc back ",
        Step::Repo => " tab complete path · ⏎ add (empty skips) · esc back ",
        Step::Slack => " tab next · ⏎ continue (both empty skips) · esc back ",
    };
    // Esc on the first step leaves the setup.
    let footer = if step == 1 {
        footer.replace("esc back", "esc quit")
    } else {
        footer.to_owned()
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::accent()))
        .title(Line::from(Span::styled(" Kanso setup ", theme::bold())))
        .title(Line::styled(format!(" step {step} of {total} "), theme::muted()).right_aligned())
        .title_bottom(Line::styled(footer, theme::muted()).right_aligned());
    let inner = block.inner(panel).inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(Clear, panel);
    frame.render_widget(block, panel);

    match wizard.step {
        Step::Connect => connect(frame, inner, wizard),
        Step::Board => board(frame, inner, wizard),
        Step::Team => team(frame, inner, wizard),
        Step::Backlog => backlog(frame, inner, wizard),
        Step::Gitlab => gitlab(frame, inner, wizard),
        Step::Repo => repo(frame, inner, wizard),
        Step::Slack => slack(frame, inner, wizard),
    }
}

fn heading(title: &str, lines: &[&str]) -> Vec<Line<'static>> {
    let mut out = vec![
        Line::default(),
        Line::styled(title.to_owned(), theme::bold().fg(theme::accent())),
        Line::default(),
    ];
    out.extend(lines.iter().map(|l| Line::from((*l).to_owned())));
    out.push(Line::default());
    out
}

/// Rows the lines take once a wrapping `Paragraph` lays them out at `width`.
fn wrapped_height(lines: &[Line], width: u16) -> u16 {
    let width = usize::from(width.max(1));
    lines
        .iter()
        .map(|line| line.width().max(1).div_ceil(width) as u16)
        .sum()
}

fn status_line(wizard: &Wizard, error: Option<&String>) -> Line<'static> {
    if let Some(busy) = wizard.busy {
        let spin = SPINNER[wizard.spinner % SPINNER.len()];
        return Line::styled(format!("{spin} {busy}"), Style::new().fg(theme::accent()));
    }
    match error {
        Some(error) => Line::styled(format!("⚠ {error}"), Style::new().fg(theme::error())),
        None => Line::default(),
    }
}

fn connect(frame: &mut Frame, area: Rect, wizard: &Wizard) {
    let intro = heading(
        "Connect to Jira",
        &[
            "Kanso reads your board with your Jira login and an API token.",
            "Create a token at:",
            "https://id.atlassian.com/manage-profile/security/api-tokens",
        ],
    );
    let intro_height = wrapped_height(&intro, area.width);
    let [intro_area, fields_area, status_area] = Layout::vertical([
        Constraint::Length(intro_height),
        Constraint::Length(8),
        Constraint::Min(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(intro).wrap(Wrap { trim: false }), intro_area);

    let form = &wizard.connect;
    let secret_label = match form.storage {
        Storage::Config | Storage::Keyring => "API token",
        Storage::Command => "Command",
        Storage::Env => "Variable",
    };
    let secret_placeholder = match form.storage {
        Storage::Config | Storage::Keyring => "paste your API token",
        Storage::Command => "e.g. pass show jira/token",
        Storage::Env => "e.g. KANSO_JIRA_TOKEN",
    };
    let rows = Layout::vertical([Constraint::Length(2); 4]).split(fields_area);
    for (field, row) in super::FIELDS.iter().zip(rows.iter()) {
        let focused = form.focus == *field;
        let label = match field {
            Field::Host => "Jira site",
            Field::Email => "Email",
            Field::Storage => "Token from",
            Field::Secret => secret_label,
        };
        let [label_area, value_area] =
            Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)])
                .areas(Rect { height: 1, ..*row });
        let label_style = if focused {
            theme::bold().fg(theme::accent())
        } else {
            Style::new()
        };
        let marker = if focused { "▸ " } else { "  " };
        frame.render_widget(
            Line::styled(format!("{marker}{label}"), label_style),
            label_area,
        );
        match field {
            Field::Host => input::render(
                frame,
                value_area,
                &form.host,
                focused,
                false,
                "yourcompany.atlassian.net",
            ),
            Field::Email => input::render(
                frame,
                value_area,
                &form.email,
                focused,
                false,
                "you@company.com",
            ),
            Field::Secret => input::render(
                frame,
                value_area,
                &form.secret,
                focused,
                form.storage.holds_the_token(),
                secret_placeholder,
            ),
            Field::Storage => {
                let text = match form.storage {
                    Storage::Config => "this config file (readable only by you)",
                    Storage::Keyring => "the system keyring",
                    Storage::Command => "the output of a command",
                    Storage::Env => "an environment variable",
                };
                let style = if focused {
                    theme::bold()
                } else {
                    theme::muted()
                };
                frame.render_widget(
                    Line::from(vec![
                        Span::styled("‹ ", theme::muted()),
                        Span::styled(text, style),
                        Span::styled(" ›", theme::muted()),
                    ]),
                    value_area,
                );
            }
        }
    }
    frame.render_widget(
        Paragraph::new(status_line(wizard, form.error.as_ref())).wrap(Wrap { trim: true }),
        status_area,
    );
}

fn board(frame: &mut Frame, area: Rect, wizard: &Wizard) {
    let picker = &wizard.boards;
    let greeting = wizard
        .signed_in_as
        .as_ref()
        .map(|name| format!("Signed in as {name}. Which board do you work from?"))
        .unwrap_or_else(|| "Which board do you work from?".into());
    let intro = heading("Pick your board", &[greeting.as_str()]);
    let [intro_area, filter_area, _, list_area, status_area] = Layout::vertical([
        Constraint::Length(wrapped_height(&intro, area.width)),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(BOARD_ROWS as u16),
        Constraint::Min(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(intro).wrap(Wrap { trim: false }), intro_area);

    let [label_area, value_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)])
            .areas(filter_area);
    frame.render_widget(
        Line::styled("▸ Filter", theme::bold().fg(theme::accent())),
        label_area,
    );
    input::render(
        frame,
        value_area,
        &picker.filter,
        true,
        false,
        "name, project key or id",
    );

    let boards = picker.filtered();
    let offset = picker.cursor.saturating_sub(BOARD_ROWS - 1);
    let lines: Vec<Line> = boards
        .iter()
        .enumerate()
        .skip(offset)
        .take(BOARD_ROWS)
        .map(|(i, board)| {
            let selected = i == picker.cursor;
            let project = board
                .location
                .as_ref()
                .and_then(|l| l.project_key.clone())
                .unwrap_or_default();
            let name_style = if selected {
                theme::bold().fg(theme::accent())
            } else {
                Style::new()
            };
            Line::from(vec![
                Span::styled(if selected { "▸ " } else { "  " }, name_style),
                Span::styled(board.name.clone(), name_style),
                Span::styled(
                    format!("  {}  {project}  #{}", board.kind, board.id),
                    theme::muted(),
                ),
            ])
        })
        .collect();
    let list = if picker.loading {
        vec![Line::styled(
            format!(
                "{} Loading boards…",
                SPINNER[wizard.spinner % SPINNER.len()]
            ),
            Style::new().fg(theme::accent()),
        )]
    } else if lines.is_empty() && picker.error.is_none() {
        vec![Line::styled("No boards match the filter", theme::muted())]
    } else {
        lines
    };
    frame.render_widget(Paragraph::new(list), list_area);
    frame.render_widget(
        Paragraph::new(status_line(wizard, picker.error.as_ref())).wrap(Wrap { trim: true }),
        status_area,
    );
}

fn team(frame: &mut Frame, area: Rect, wizard: &Wizard) {
    let form = &wizard.team;
    let intro = heading(
        "Your team (optional)",
        &[
            "Sprint names on this board include the team. Kanso shows the active",
            "sprints whose name contains your team by default; press S on the board",
            "to switch to all sprints. Leave empty to always show every sprint.",
        ],
    );
    let [intro_area, input_area, _, sprints_area] = Layout::vertical([
        Constraint::Length(wrapped_height(&intro, area.width)),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(intro).wrap(Wrap { trim: false }), intro_area);
    let [label_area, value_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)]).areas(input_area);
    frame.render_widget(
        Line::styled("▸ Team", theme::bold().fg(theme::accent())),
        label_area,
    );
    input::render(frame, value_area, &form.input, true, false, "e.g. otter");

    let mut lines = Vec::new();
    if form.loading {
        lines.push(Line::styled(
            format!(
                "{} Loading active sprints…",
                SPINNER[wizard.spinner % SPINNER.len()]
            ),
            Style::new().fg(theme::accent()),
        ));
    } else if let Some(error) = &form.error {
        lines.push(Line::styled(
            format!("⚠ {error}"),
            Style::new().fg(theme::error()),
        ));
    } else if form.sprints.is_empty() {
        lines.push(Line::styled(
            "This board has no active sprint right now.",
            theme::muted(),
        ));
    } else {
        let matches = form.matches();
        let typed = !form.input.value().trim().is_empty();
        lines.push(Line::styled("Active sprints:", theme::muted()));
        for sprint in &form.sprints {
            let hit = matches.contains(&sprint.as_str());
            let (marker, style) = if hit {
                ("✓ ", theme::bold().fg(theme::accent()))
            } else {
                ("  ", theme::muted())
            };
            lines.push(Line::styled(format!("{marker}{sprint}"), style));
        }
        if typed && matches.is_empty() {
            lines.push(Line::default());
            lines.push(Line::styled(
                "No active sprint matches yet; all sprints will be shown until one does.",
                Style::new().fg(theme::error()),
            ));
        }
    }
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }),
        sprints_area,
    );
}

fn backlog(frame: &mut Frame, area: Rect, wizard: &Wizard) {
    let picker = &wizard.backlog;
    let intro = heading(
        "Team backlog (optional)",
        &[
            "Teams keep their backlog in an inactive sprint. Its tickets are shown in a lane at the bottom of the board, below the unassigned ones; press b on the board to fold it away.",
        ],
    );
    let [intro_area, list_area] = Layout::vertical([
        Constraint::Length(wrapped_height(&intro, area.width)),
        Constraint::Min(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(intro).wrap(Wrap { trim: false }), intro_area);

    let mut lines = Vec::new();
    if picker.loading {
        lines.push(Line::styled(
            format!(
                "{} Loading inactive sprints…",
                SPINNER[wizard.spinner % SPINNER.len()]
            ),
            Style::new().fg(theme::accent()),
        ));
    } else {
        let options =
            std::iter::once("No backlog lane").chain(picker.sprints.iter().map(String::as_str));
        let visible_rows = usize::from(list_area.height.saturating_sub(2)).max(1);
        let offset = picker.cursor.saturating_sub(visible_rows - 1);
        for (i, option) in options.enumerate().skip(offset).take(visible_rows) {
            let selected = i == picker.cursor;
            let style = if selected {
                theme::bold().fg(theme::accent())
            } else if i == 0 {
                theme::muted()
            } else {
                Style::new()
            };
            lines.push(Line::styled(
                format!("{}{option}", if selected { "▸ " } else { "  " }),
                style,
            ));
        }
        if picker.sprints.is_empty() && picker.error.is_none() {
            lines.push(Line::styled(
                "This board has no inactive sprints.",
                theme::muted(),
            ));
        }
        if let Some(error) = &picker.error {
            lines.push(Line::default());
            lines.push(Line::styled(
                format!("⚠ {error}"),
                Style::new().fg(theme::error()),
            ));
        }
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), list_area);
}

fn gitlab(frame: &mut Frame, area: Rect, wizard: &Wizard) {
    let form = &wizard.gitlab;
    let intro = heading(
        "Connect to GitLab (optional)",
        &[
            "Kanso shows merge requests on the cards and in the Merge requests view (Alt+2), and hands review feedback to Claude. It needs a token with the read_api scope. Leave the site empty to skip; GitLab then stays off.",
        ],
    );
    let [intro_area, fields_area, status_area] = Layout::vertical([
        Constraint::Length(wrapped_height(&intro, area.width)),
        Constraint::Length(6),
        Constraint::Min(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(intro).wrap(Wrap { trim: false }), intro_area);

    let default_command = form.default_command();
    let (secret_label, secret_placeholder) = match form.storage {
        Storage::Config | Storage::Keyring => ("API token", "paste a token (glpat-...)".to_owned()),
        Storage::Command => (
            "Command",
            default_command.unwrap_or_else(|| "e.g. pass show gitlab/token".into()),
        ),
        Storage::Env => ("Variable", "e.g. KANSO_GITLAB_TOKEN".to_owned()),
    };
    let rows = Layout::vertical([Constraint::Length(2); 3]).split(fields_area);
    for (field, row) in gitlab::GITLAB_FIELDS.iter().zip(rows.iter()) {
        let focused = form.focus == *field;
        let label = match field {
            GitlabField::Host => "Site",
            GitlabField::Storage => "Token from",
            GitlabField::Secret => secret_label,
        };
        let [label_area, value_area] =
            Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)])
                .areas(Rect { height: 1, ..*row });
        let label_style = if focused {
            theme::bold().fg(theme::accent())
        } else {
            Style::new()
        };
        frame.render_widget(
            Line::styled(
                format!("{}{label}", if focused { "▸ " } else { "  " }),
                label_style,
            ),
            label_area,
        );
        match field {
            GitlabField::Host => input::render(
                frame,
                value_area,
                &form.host,
                focused,
                false,
                "git.example.com",
            ),
            GitlabField::Secret => input::render(
                frame,
                value_area,
                &form.secret,
                focused,
                form.storage.holds_the_token(),
                &secret_placeholder,
            ),
            GitlabField::Storage => {
                let text = match form.storage {
                    Storage::Config => "this config file (readable only by you)",
                    Storage::Keyring => "the system keyring",
                    Storage::Command => "the output of a command",
                    Storage::Env => "an environment variable",
                };
                let style = if focused {
                    theme::bold()
                } else {
                    theme::muted()
                };
                frame.render_widget(
                    Line::from(vec![
                        Span::styled("‹ ", theme::muted()),
                        Span::styled(text, style),
                        Span::styled(" ›", theme::muted()),
                    ]),
                    value_area,
                );
            }
        }
    }
    frame.render_widget(
        Paragraph::new(status_line(wizard, form.error.as_ref())).wrap(Wrap { trim: true }),
        status_area,
    );
}

fn repo(frame: &mut Frame, area: Rect, wizard: &Wizard) {
    let intro = heading(
        "Add a repository (optional)",
        &[
            "When you press c on a ticket, Kanso creates a git worktree for it in this",
            "repo and starts Claude Code there. You can add more repos later.",
        ],
    );
    let [intro_area, path_area, _, status_area] = Layout::vertical([
        Constraint::Length(wrapped_height(&intro, area.width)),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(intro).wrap(Wrap { trim: false }), intro_area);
    let [label_area, value_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)]).areas(path_area);
    frame.render_widget(
        Line::styled("▸ Path", theme::bold().fg(theme::accent())),
        label_area,
    );
    input::render(
        frame,
        value_area,
        &wizard.repo.path,
        true,
        false,
        "~/Code/my-project",
    );
    frame.render_widget(
        Paragraph::new(status_line(wizard, wizard.repo.error.as_ref())).wrap(Wrap { trim: true }),
        status_area,
    );
}

fn slack(frame: &mut Frame, area: Rect, wizard: &Wizard) {
    let form = &wizard.slack;
    let intro = heading(
        "Log in to Slack (optional)",
        &[
            "Kanso sends tickets and merge requests to people and channels as you, with the session of your Slack login in the browser. Open your workspace in the browser, then the developer tools (F12):",
            "Token: Network tab, any request to /api/, its token form value (xoxc-...).",
            "Cookie: Application (Chrome) or Storage (Firefox) tab, Cookies, the value of d.",
            "Both go into the system keyring. Leave them empty to skip; kanso slack login asks again later.",
        ],
    );
    let [intro_area, fields_area, status_area] = Layout::vertical([
        Constraint::Length(wrapped_height(&intro, area.width)),
        Constraint::Length(4),
        Constraint::Min(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(intro).wrap(Wrap { trim: false }), intro_area);

    let rows = Layout::vertical([Constraint::Length(2); 2]).split(fields_area);
    for (field, row) in SLACK_FIELDS.iter().zip(rows.iter()) {
        let focused = form.focus == *field;
        let (label, value, placeholder) = match field {
            SlackField::Token => ("Token", &form.token, "xoxc-..."),
            SlackField::Cookie => ("Cookie d", &form.cookie, "xoxd-..."),
        };
        let [label_area, value_area] =
            Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)])
                .areas(Rect { height: 1, ..*row });
        let label_style = if focused {
            theme::bold().fg(theme::accent())
        } else {
            Style::new()
        };
        frame.render_widget(
            Line::styled(
                format!("{}{label}", if focused { "▸ " } else { "  " }),
                label_style,
            ),
            label_area,
        );
        input::render(frame, value_area, value, focused, true, placeholder);
    }
    frame.render_widget(
        Paragraph::new(status_line(wizard, form.error.as_ref())).wrap(Wrap { trim: true }),
        status_area,
    );
}
