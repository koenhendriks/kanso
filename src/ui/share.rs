//! The Send to Slack modal (`f` / `F`).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use super::{SPINNER, input, theme};
use crate::app::share::{PickRow, rows};
use crate::app::state::{Loadable, SendModal, SendStage, State};
use crate::domain::slack::plain;

pub fn render(frame: &mut Frame, state: &State, send: &SendModal) {
    let screen = frame.area();
    match &send.stage {
        SendStage::Pick { query, cursor } => {
            pick(frame, state, send, query.0.value(), *cursor, &query.0)
        }
        SendStage::Edit { to, editor } => {
            let width = (screen.width * 3 / 5).clamp(40.min(screen.width), screen.width);
            let height = (screen.height * 2 / 5).clamp(8.min(screen.height), screen.height);
            super::modal::render_editor(
                frame,
                super::modal::centered(screen, width, height),
                &format!("Send {} to {}", send.item.name(), to.label),
                "Slack mrkdwn · ctrl-s send · esc back",
                editor,
            );
        }
        SendStage::Sending { to, .. } => {
            let spin = SPINNER[state.spinner % SPINNER.len()];
            super::modal::popup(
                frame,
                "Slack",
                vec![
                    Line::default(),
                    Line::styled(
                        format!(" {spin} Sending {} to {}…", send.item.name(), to.label),
                        Style::new().fg(theme::accent()),
                    ),
                    Line::default(),
                ],
                " esc hide ",
                false,
            );
        }
        SendStage::Failed { to, error, .. } => {
            super::modal::popup(
                frame,
                "Slack",
                vec![
                    Line::default(),
                    Line::from(format!(
                        " Could not send {} to {}:",
                        send.item.name(),
                        to.label
                    )),
                    Line::styled(format!(" {error}"), Style::new().fg(theme::error())),
                    Line::default(),
                ],
                " ⏎ try again · esc close ",
                true,
            );
        }
    }
}

fn pick(
    frame: &mut Frame,
    state: &State,
    send: &SendModal,
    query: &str,
    cursor: usize,
    field: &tui_input::Input,
) {
    let screen = frame.area();
    let width = (screen.width * 7 / 10).clamp(60.min(screen.width), 90.min(screen.width));
    let height = 20.min(screen.height.saturating_sub(2));
    let rect = super::modal::centered(screen, width, height);
    let action = if send.edit { "⏎ write" } else { "⏎ send" };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::accent()))
        .title(Line::styled(
            format!(" Send {} to ", send.item.name()),
            theme::bold(),
        ))
        .title_bottom(
            Line::styled(
                format!(" type to search · ↑/↓ pick · {action} · esc cancel "),
                theme::muted(),
            )
            .right_aligned(),
        );
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    let inner = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    let preview = Line::styled(plain(&send.item.message()), theme::muted());
    let [search_area, _, list_area, _, preview_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(2),
    ])
    .areas(inner);
    let [prompt_area, input_area] =
        Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(search_area);
    frame.render_widget(
        Span::styled("> ", theme::bold().fg(theme::accent())),
        prompt_area,
    );
    input::render(frame, input_area, field, true, false, "a person or channel");
    frame.render_widget(
        Paragraph::new(preview).wrap(Wrap { trim: true }),
        preview_area,
    );

    let directory = state.slack.on().map(|on| &on.directory);
    let status = match directory {
        Some(Loadable::Loading) => Some(Line::styled(
            format!(
                "{} Loading people and channels from Slack…",
                SPINNER[state.spinner % SPINNER.len()]
            ),
            Style::new().fg(theme::accent()),
        )),
        Some(Loadable::Failed(error)) => Some(Line::styled(
            format!("⚠ {error}"),
            Style::new().fg(theme::error()),
        )),
        _ => None,
    };
    if let Some(status) = status {
        frame.render_widget(Paragraph::new(status).wrap(Wrap { trim: true }), list_area);
        return;
    }
    let rows = rows(state, send, query);
    if rows.is_empty() {
        frame.render_widget(Line::styled("Nobody found", theme::muted()), list_area);
        return;
    }
    // The row of the chosen recipient, kept in view.
    let mut choice = 0;
    let mut at = 0;
    for (i, row) in rows.iter().enumerate() {
        if let PickRow::Choice(_) = row {
            if choice == cursor {
                at = i;
            }
            choice += 1;
        }
    }
    let height = usize::from(list_area.height);
    let skip = (at + 1).saturating_sub(height);
    let label_width = usize::from(list_area.width).saturating_sub(4) / 2;
    let detail_width = usize::from(list_area.width).saturating_sub(label_width + 4);
    let mut choice = rows[..skip]
        .iter()
        .filter(|row| matches!(row, PickRow::Choice(_)))
        .count();
    let lines: Vec<Line> = rows
        .iter()
        .skip(skip)
        .take(height)
        .map(|row| match row {
            PickRow::Heading(title) => Line::styled(
                format!("  {title}"),
                theme::muted().add_modifier(Modifier::BOLD),
            ),
            PickRow::Choice(recipient) => {
                let selected = choice == cursor;
                choice += 1;
                let label = fit(&recipient.label, label_width);
                let pad = " ".repeat(label_width.saturating_sub(label.width()) + 2);
                let style = if selected {
                    theme::bold().fg(theme::accent())
                } else {
                    Style::new()
                };
                Line::from(vec![
                    Span::styled(if selected { "▸ " } else { "  " }, style),
                    Span::styled(label, style),
                    Span::raw(pad),
                    Span::styled(fit(&recipient.detail, detail_width), theme::muted()),
                ])
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), list_area);
}

pub(super) fn fit(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    for c in text.chars() {
        if out.width() + 2 > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// Where `item` (`ORB-1`, `kestrel!812`) was sent, latest first: a row
/// each, its link Ctrl-clickable.
pub fn shared_lines(state: &State, item: &str, label_width: usize) -> Vec<Line<'static>> {
    const SHOWN: usize = 3;
    state
        .slack
        .shares_of(item)
        .take(SHOWN)
        .enumerate()
        .map(|(i, share)| {
            let label = if i == 0 { "Slack" } else { "" };
            let mut spans = vec![
                Span::styled(format!("{label:<label_width$}"), theme::muted()),
                Span::raw(format!(
                    "{}, {}",
                    share.to,
                    super::thread::format_time(share.at)
                )),
            ];
            if !share.permalink.is_empty() {
                spans.push(Span::styled(
                    format!("  {}", share.permalink),
                    theme::muted(),
                ));
            }
            Line::from(spans)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::app::state::Modal;

    #[test]
    fn the_send_modal_lists_recipients_and_previews_the_message() {
        let mut state = crate::demo::state(jiff::Timestamp::from_second(1_764_000_000).unwrap());
        let key = state.selected_key().cloned().unwrap();
        let (item, people) = crate::app::share::of_ticket(&state, &key).unwrap();
        crate::app::share::open_for(&mut state, item, people, false);
        let Some(Modal::Send(send)) = &state.modal else {
            panic!("opened");
        };
        let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
        terminal.draw(|frame| render(frame, &state, send)).unwrap();
        insta::assert_snapshot!(terminal.backend().to_string());
    }
}
