use std::collections::HashMap;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};

use super::thread::{self, BodyLayout};
use super::{SPINNER, theme};
use crate::app::slack_view::{self, GroupChoice, ListRow};
use crate::app::state::{
    GroupPicker, ImageData, KeysIn, Loadable, Slack, SlackFocus, SlackKey, SlackPane, SlackSection,
    Spot, State,
};
use crate::domain::slack::{Message, time_of, ts_after};

/// The most rows the message box grows to.
const WRITING_ROWS: u16 = 8;

pub fn render(frame: &mut Frame, area: Rect, state: &State) {
    let on = match &state.slack {
        Slack::Off => {
            return note(
                frame,
                area,
                "Slack is not set up. Run kanso slack login, or set it up in Settings.",
                theme::muted(),
            );
        }
        Slack::Broken(error) => {
            return note(
                frame,
                area,
                &format!("⚠ Slack: {error}"),
                Style::new().fg(theme::error()),
            );
        }
        Slack::On(on) => on,
    };
    match &on.directory {
        Loadable::Loading if on.directory().is_none() => {
            let spin = SPINNER[state.spinner % SPINNER.len()];
            return note(
                frame,
                area,
                &format!("{spin} Loading people and channels from Slack…"),
                Style::new().fg(theme::accent()),
            );
        }
        Loadable::Failed(error) => {
            return note(
                frame,
                area,
                &format!("⚠ Slack: {error}"),
                Style::new().fg(theme::error()),
            );
        }
        _ => {}
    }
    // Full size over the whole view, as a merge request's images are.
    if let SlackPane::Image { index, .. } = &state.slack_view.pane {
        let images = slack_view::images(state);
        if let Some((_, file)) = images.get(*index) {
            thread::render_full_image(
                frame,
                area,
                (&file.name, file.url.as_deref().unwrap_or_default()),
                (*index, images.len()),
                (&on.images, state.spinner),
            );
        }
        return;
    }
    let width = (area.width / 4).clamp(24, 36).min(area.width / 2);
    let [list, rule, pane] = Layout::horizontal([
        Constraint::Length(width),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(area);
    let on_list = matches!(state.slack_view.pane, SlackPane::List);
    render_list(frame, list, state, on_list);
    let style = if on_list {
        theme::border()
    } else {
        Style::new().fg(theme::accent())
    };
    frame.render_widget(
        Paragraph::new(vec![Line::styled("│", style); usize::from(rule.height)]),
        rule,
    );
    render_pane(frame, pane.inner(Margin::new(1, 0)), state);
}

fn note(frame: &mut Frame, area: Rect, text: &str, style: Style) {
    frame.render_widget(
        Paragraph::new(Line::styled(text.to_owned(), style)).wrap(Wrap { trim: true }),
        area.inner(Margin::new(2, 1)),
    );
}

/// Your groups, direct messages and channels, each under a title that
/// folds; what is unread in bold with its count of mentions. A folded
/// section sums up what is in it. The cursor shows while the list has the
/// keys.
fn render_list(frame: &mut Frame, area: Rect, state: &State, focused: bool) {
    let area = area.inner(Margin::new(1, 0));
    let rows = slack_view::rows(state);
    if rows.is_empty() {
        let text = if !state.slack_view.filter.query().is_empty() {
            "Nothing matches"
        } else {
            "No conversations"
        };
        frame.render_widget(Line::styled(text, theme::muted()), area);
        return;
    }
    let selected = state.slack_view.selected.as_ref();
    let width = usize::from(area.width);
    let mut lines = Vec::new();
    let mut keep = 0;
    for row in &rows {
        let is_selected = selected == Some(&row.key());
        if let ListRow::Section(_) = row
            && !lines.is_empty()
        {
            lines.push(Line::default());
        }
        if is_selected {
            keep = lines.len();
        }
        let cursor = Span::styled(
            if is_selected && focused { "▸ " } else { "  " },
            theme::bold().fg(theme::accent()),
        );
        let (label, mut style, count) = match row {
            ListRow::Section(section) => {
                let marker = if section.folded { "▸" } else { "▾" };
                let style = if section.folded && section.unread {
                    theme::bold()
                } else {
                    theme::muted().add_modifier(Modifier::BOLD)
                };
                let count = if section.folded && section.mentions > 0 {
                    format!(" {}", section.mentions)
                } else if section.folded && section.count > 0 {
                    format!(" {}", section.count)
                } else {
                    String::new()
                };
                (format!("{marker} {}", section.title), style, count)
            }
            ListRow::Conversation(row) => {
                let style = if row.unread {
                    theme::bold()
                } else {
                    Style::new()
                };
                let count = if row.mentions > 0 {
                    format!(" {}", row.mentions)
                } else {
                    String::new()
                };
                (format!("  {}", row.label), style, count)
            }
        };
        if is_selected {
            style = style.fg(theme::accent());
            if focused {
                style = style.add_modifier(Modifier::BOLD);
            }
        }
        let count_style = match row {
            ListRow::Section(section) if section.mentions == 0 => theme::muted(),
            _ => theme::bold().fg(theme::accent()),
        };
        let room = width.saturating_sub(2 + count.chars().count());
        let label = fit(&label, room);
        let pad = " ".repeat(room.saturating_sub(label.chars().count()));
        lines.push(Line::from(vec![
            cursor,
            Span::styled(label, style),
            Span::raw(pad),
            Span::styled(count, count_style),
        ]));
    }
    let height = usize::from(area.height);
    let skip = (keep + 1).saturating_sub(height);
    frame.render_widget(Paragraph::new(lines).scroll((skip as u16, 0)), area);
}

fn fit(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The open conversation or thread, newest at the bottom, with the message
/// box under it while writing. From the list, what the selected
/// conversation showed when last open.
fn render_pane(frame: &mut Frame, area: Rect, state: &State) {
    let Some(on) = state.slack.on() else {
        return;
    };
    let pane = &state.slack_view.pane;
    let (id, thread) = match pane.open() {
        Some(open) => open,
        None => match &state.slack_view.selected {
            Some(SlackKey::Conversation(id)) => (id.as_str(), None),
            Some(SlackKey::Section(section)) => {
                let text = match section {
                    SlackSection::Group(_) => {
                        "⏎ folds this group, x removes it. a on a conversation puts it in a group."
                    }
                    SlackSection::Unread
                    | SlackSection::Recent
                    | SlackSection::Direct
                    | SlackSection::Groups
                    | SlackSection::Channels => {
                        "⏎ folds this section. a on a conversation puts it in a group of your own."
                    }
                };
                return note(frame, area, text, theme::muted());
            }
            None => return,
        },
    };
    let title = slack_view::title(state, id);
    let heading = match thread {
        Some(_) => format!(" Thread in {title} "),
        None => format!(" {title} "),
    };
    // Under an open conversation or thread, not under the list's preview.
    let reading = pane.reading();
    let typing = reading.is_some_and(|r| r.keys == KeysIn::Box);
    let writing = reading.map(|reading| &reading.writing);
    let writing_rows = writing.map_or(0, |writing| {
        (writing.editor.lines().len() as u16 + 2).min(WRITING_ROWS)
    });
    let [messages_area, writing_area] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(writing_rows)]).areas(area);

    let focused = matches!(
        state.focus(),
        crate::app::state::Focus::Slack(SlackFocus::Conversation | SlackFocus::Thread)
    );
    let on_image = pane
        .reading()
        .and_then(|r| r.selected.as_ref())
        .is_some_and(|spot| spot.image.is_some());
    let footer = match pane {
        _ if on_image && focused => " ⏎ full size · esc back ",
        SlackPane::List => " ⏎ open · m write ",
        SlackPane::Conversation { .. } => " ⏎ actions · l thread · r reply · m write · esc back ",
        SlackPane::Thread { .. } => " ⏎ actions · r reply · esc back ",
        SlackPane::Image { .. } => "",
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if focused {
            Style::new().fg(theme::accent())
        } else {
            theme::border()
        })
        .title(Line::styled(heading, theme::bold()))
        .title_bottom(Line::styled(footer, theme::muted()).right_aligned());
    let inner = block.inner(messages_area);
    frame.render_widget(block, messages_area);

    let loaded = match thread {
        Some(thread) => on.threads.get(&(id.to_owned(), thread.to_owned())),
        None => on.history.get(id),
    };
    match loaded {
        Some(Loadable::Ready(messages)) => {
            let selected = pane.reading().and_then(|reading| reading.selected.as_ref());
            render_messages(
                frame,
                inner,
                state,
                messages,
                (
                    selected,
                    focused || writing.is_some_and(|w| w.edits.is_some()) && typing,
                ),
                (
                    thread.is_none(),
                    pane.reading().and_then(|r| r.new_from.as_deref()),
                    pane.reading().and_then(|r| r.scroll),
                ),
                (&on.images, state.spinner),
            );
        }
        Some(Loadable::Failed(error)) => frame.render_widget(
            Paragraph::new(Line::styled(
                format!("⚠ {error}"),
                Style::new().fg(theme::error()),
            ))
            .wrap(Wrap { trim: true }),
            inner,
        ),
        Some(Loadable::Loading) => frame.render_widget(
            Line::styled(
                format!(
                    "{} Loading messages…",
                    SPINNER[state.spinner % SPINNER.len()]
                ),
                Style::new().fg(theme::accent()),
            ),
            inner,
        ),
        None => frame.render_widget(Line::styled("⏎ opens it", theme::muted()), inner),
    }

    let Some(writing) = writing else {
        return;
    };
    let posting = on.posting.is_some();
    let what = match (thread, posting, &writing.edits) {
        (_, true, _) => format!("{} sending…", SPINNER[state.spinner % SPINNER.len()]),
        (_, false, Some(_)) => "Edit your message".to_owned(),
        (Some(_), false, None) => "Reply in the thread".to_owned(),
        (None, false, None) => format!("Message {title}"),
    };
    if typing {
        super::modal::render_editor(
            frame,
            writing_area,
            &what,
            match writing.edits {
                Some(_) => "⏎ save · shift-⏎ new line · esc keep it as it was",
                None => "⏎ send · shift-⏎ new line · esc leave",
            },
            &writing.editor,
        );
        return;
    }
    // Waiting for the keys: what was written so far, or what it is for.
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::border());
    let inner = block.inner(writing_area).inner(Margin::new(1, 0));
    frame.render_widget(block, writing_area);
    let text = writing.editor.text();
    let lines: Vec<Line> = if text.trim().is_empty() {
        vec![Line::styled(what, theme::muted())]
    } else {
        writing
            .editor
            .lines()
            .iter()
            .map(|l| Line::raw(l.clone()))
            .collect()
    };
    frame.render_widget(Paragraph::new(lines), inner);
}

thread_local! {
    /// What only the render knows, for `Msg::Drawn`: how far the open
    /// conversation or thread is scrolled.
    static SCROLL: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
    /// Where the selected message's box was drawn, for its menu to drop
    /// down from.
    static ANCHOR: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
}

pub fn take_scroll() -> Option<u16> {
    SCROLL.take()
}

pub fn take_anchor() -> Option<Rect> {
    ANCHOR.take()
}

/// Every message with its author and time, its body as Markdown with the
/// images in it, and a line for a thread's replies. The selected one gets
/// a box. The view moves only when the selection would leave it, from
/// where it was last drawn (`scrolled`); without a selection it shows the
/// newest.
fn render_messages(
    frame: &mut Frame,
    area: Rect,
    state: &State,
    messages: &[Message],
    (selected, focused): (Option<&Spot>, bool),
    (threads, new_from, scrolled): (bool, Option<&str>, Option<u16>),
    images: (&HashMap<String, Loadable<ImageData>>, usize),
) {
    if messages.is_empty() {
        frame.render_widget(Line::styled("No messages yet", theme::muted()), area);
        return;
    }
    // A column each side for the selected message's box.
    let content = area.inner(Margin::new(1, 0));
    let directory = state.slack.on().and_then(|on| on.directory());
    let names = slack_view::name_of(directory);
    let picked = selected
        .and_then(|spot| messages.iter().position(|m| m.ts == spot.ts))
        .unwrap_or(messages.len() - 1);
    // On one of the picked message's images rather than the message.
    let picked_image = selected.and_then(|spot| spot.image);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut placed = Vec::new();
    // Lines of the picked message's box, its border rows included, and
    // where its day or New line starts, to show with it.
    let mut boxed = 0..0;
    let mut heading = 0;
    let mut image_rows = None;
    let today = thread::day_of(jiff::Timestamp::now());
    let first_new = new_from.and_then(|read| messages.iter().position(|m| ts_after(&m.ts, read)));
    let mut last_day = None;
    for (index, message) in messages.iter().enumerate() {
        let day = time_of(&message.ts).map(thread::day_of);
        let new_day = (day.is_some() && day != last_day).then_some(day).flatten();
        last_day = day.or(last_day);
        let new = first_new == Some(index);
        let above = lines.len();
        // The blank row above a message is where its box's top goes; the
        // one under it is shared with the next message.
        if new_day.is_some() || new {
            lines.push(separator(
                content.width,
                new_day.map(|day| thread::format_day(day, today)),
                new,
            ));
            lines.push(Line::default());
        } else if lines.is_empty() {
            lines.push(Line::default());
        }
        let start = lines.len();
        let mut image = 0;
        let is_picked = focused && index == picked;
        let mut head = vec![
            Span::raw("  "),
            Span::styled(
                slack_view::author(directory, &message.author),
                if is_picked {
                    theme::bold().fg(theme::accent())
                } else {
                    theme::bold()
                },
            ),
        ];
        if let Some(at) = time_of(&message.ts) {
            head.push(Span::styled(
                format!("  {}", thread::format_clock(at)),
                theme::muted(),
            ));
        }
        if message.edited {
            head.push(Span::styled("  (edited)", theme::muted()));
        }
        lines.push(Line::from(head));
        thread::markdown_body(
            &message.markdown(&names),
            BodyLayout {
                inner_width: content.width,
                max_rows: thread::IMAGE_ROWS,
                indent: "  ",
            },
            images,
            |at, rows| {
                let this = image;
                image += 1;
                let on_it = is_picked && picked_image == Some(this);
                if on_it {
                    image_rows = Some(at..at + rows + 1);
                }
                on_it
            },
            &mut lines,
            &mut placed,
        );
        if threads && message.is_thread() {
            let latest = message
                .latest_reply
                .as_deref()
                .and_then(time_of)
                .map(|at| format!(", last {}", thread::format_time(at)))
                .unwrap_or_default();
            let replies = if message.replies == 1 {
                "1 reply".to_owned()
            } else {
                format!("{} replies", message.replies)
            };
            lines.push(Line::styled(
                format!("  ↳ {replies}{latest}"),
                Style::new().fg(theme::accent()),
            ));
        }
        if index == picked {
            boxed = start - 1..lines.len() + 1;
            heading = above.min(boxed.start);
        }
        lines.push(Line::default());
    }
    let rows_of = |lines: &[Line]| thread::wrapped_rows(lines, content.width);
    let total = rows_of(&lines);
    let most = total.saturating_sub(content.height);
    let top = rows_of(&lines[..boxed.start]);
    let bottom = rows_of(&lines[..boxed.end.min(lines.len())]);
    let scroll = match selected {
        None => most,
        Some(_) => {
            // An image shows whole where it can; else the message's box.
            let (want_top, want_bottom) = match &image_rows {
                Some(rows) => (
                    rows_of(&lines[..rows.start]),
                    rows_of(&lines[..rows.end.min(lines.len())]),
                ),
                None => (rows_of(&lines[..heading]), bottom),
            };
            let was = scrolled.unwrap_or(most).min(most);
            if want_top < was {
                want_top
            } else if want_bottom > was + content.height {
                want_bottom.saturating_sub(content.height).min(want_top)
            } else {
                was
            }
        }
    };
    SCROLL.set(Some(scroll));
    let rows_above = thread::rows_above(&lines, &placed, content.width);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        content,
    );
    thread::draw_images(frame, content, &placed, &rows_above, scroll);

    if !focused {
        return;
    }
    let shown_top = top.max(scroll);
    let shown_bottom = bottom.min(scroll + content.height);
    if shown_bottom <= shown_top {
        return;
    }
    let mut borders = Borders::LEFT | Borders::RIGHT;
    if top >= scroll {
        borders |= Borders::TOP;
    }
    if bottom <= scroll + content.height {
        borders |= Borders::BOTTOM;
    }
    let rect = Rect {
        x: area.x,
        y: area.y + (shown_top - scroll),
        width: area.width,
        height: shown_bottom - shown_top,
    };
    frame.render_widget(
        Block::new()
            .borders(borders)
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(theme::accent())),
        rect,
    );
    ANCHOR.set(Some(rect));
}

/// A rule across the messages with the day centered on it, `New` at its
/// end where the unread messages start, or both, as Slack draws them.
fn separator(width: u16, day: Option<String>, new: bool) -> Line<'static> {
    let width = usize::from(width);
    let new_label = if new { " New" } else { "" };
    let rule = |n: usize| "─".repeat(n);
    let line_style = if new && day.is_none() {
        Style::new().fg(theme::error())
    } else {
        theme::muted()
    };
    let mut spans = Vec::new();
    let room = width.saturating_sub(new_label.len());
    match day {
        Some(day) => {
            let label = format!(" {day} ");
            let left = room.saturating_sub(label.chars().count()) / 2;
            let right = room.saturating_sub(left + label.chars().count());
            spans.push(Span::styled(rule(left), line_style));
            spans.push(Span::styled(label, theme::bold()));
            spans.push(Span::styled(rule(right), line_style));
        }
        None => spans.push(Span::styled(rule(room), line_style)),
    }
    if new {
        spans.push(Span::styled(new_label, theme::bold().fg(theme::error())));
    }
    Line::from(spans)
}

/// `a`: the groups to put the conversation in, a new one by what is typed.
pub(super) fn render_group_picker(frame: &mut Frame, state: &State, picker: &GroupPicker) {
    let choices = slack_view::group_choices(state, picker);
    let mut lines = vec![Line::default(), Line::default()];
    if choices.is_empty() {
        lines.push(Line::styled(
            "  Type a name for a new group",
            theme::muted(),
        ));
    }
    let cursor = picker.cursor.min(choices.len().saturating_sub(1));
    for (index, choice) in choices.iter().enumerate() {
        let selected = index == cursor;
        let style = if selected {
            theme::bold().fg(theme::accent())
        } else {
            Style::new()
        };
        let text = match choice {
            GroupChoice::Existing(name) => name.clone(),
            GroupChoice::New(name) => format!("New group \u{201c}{name}\u{201d}"),
        };
        lines.push(Line::from(vec![
            Span::styled(if selected { "▸ " } else { "  " }, style),
            Span::styled(text, style),
        ]));
    }
    let inner = super::modal::popup(
        frame,
        &format!("Put {} in a group", picker.label),
        lines,
        " ⏎ put it there · esc cancel ",
        false,
    );
    let field = Rect {
        height: 1,
        x: inner.x + 2,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    super::input::render(frame, field, &picker.input.0, true, false, "Group name");
}
