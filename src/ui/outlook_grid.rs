//! The Outlook week as a grid, the way Outlook on the web shows it: a column
//! per day, the hours down the side and each meeting a block over its time.
//! Meetings that overlap share their column side by side; all-day events sit
//! in a row over the hours.

use jiff::ZonedDateTime;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::theme;
use crate::app::outlook_view;
use crate::domain::outlook::{CalendarEvent, ShowAs};

/// Width of the hour labels, `09:00 `.
const GUTTER: u16 = 6;
/// The hours always shown, widened by meetings outside them.
const WORKDAY: (i32, i32) = (8, 18);
/// All-day events listed per day before the rest is counted.
const ALL_DAY_ROWS: usize = 2;

/// A timed meeting placed in its day's column: rows `top..bottom` counted
/// from the first hour shown, and its lane among those it overlaps.
struct Block<'a> {
    event: &'a CalendarEvent,
    column: usize,
    top: i32,
    bottom: i32,
    lane: u16,
    lanes: u16,
}

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    state: &crate::app::state::State,
    now: jiff::Timestamp,
) {
    let Some(on) = state.outlook.on() else {
        return;
    };
    let events = outlook_view::shown_events(state);
    // The events' own zone, so blocks and the present line agree (tests pin
    // the week to a named zone).
    let tz = events
        .first()
        .map(|e| e.start.time_zone().clone())
        .unwrap_or_else(TimeZone::system);
    let now = now.to_zoned_datetime(tz);
    let days = days(on.week_start, &events, now.date());
    if area.width <= GUTTER + days.len() as u16 || area.height < 4 {
        return;
    }
    let selected = state.outlook_view.selected.as_deref();

    let all_day: Vec<Vec<&CalendarEvent>> = days
        .iter()
        .map(|day| {
            events
                .iter()
                .copied()
                .filter(|e| e.all_day && covers(e, *day))
                .collect()
        })
        .collect();
    let all_day_rows = all_day
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .min(ALL_DAY_ROWS) as u16;

    // Header, all-day rows, a rule, then the hours.
    let body_top = area.y + 1 + all_day_rows + 1;
    let body = Rect {
        y: body_top,
        height: (area.y + area.height).saturating_sub(body_top),
        ..area
    };
    if body.height == 0 {
        return;
    }

    let (first, last) = hours(&days, &events);
    let span = last - first;
    let per_hour = (i32::from(body.height) / span).clamp(1, 4);
    let slot = 60 / per_hour;
    let total = span * per_hour;
    let blocks = place(&days, &events, first, slot);

    // Scrolled to the working day, then far enough to show the selection.
    let height = i32::from(body.height);
    let mut offset = 0;
    if total > height {
        offset = (WORKDAY.0 - first) * per_hour;
        if let Some(block) = blocks
            .iter()
            .find(|b| Some(b.event.id.as_str()) == selected)
        {
            if block.top < offset {
                offset = block.top;
            } else if block.bottom > offset + height {
                offset = (block.bottom - height).min(block.top);
            }
        }
        offset = offset.clamp(0, total - height);
    }

    let columns = columns(area, days.len());
    let theme = theme::current();
    let dim = Style::new().fg(theme.dim);
    let buf = frame.buffer_mut();

    // Hour labels, and a faint line on the hour when an hour has rows to spare.
    for row in 0..height {
        let at = offset + row;
        if at >= total {
            break;
        }
        let y = body.y + row as u16;
        if at % per_hour == 0 {
            let hour = first + at / per_hour;
            buf.set_stringn(area.x, y, format!("{hour:02}:00"), 5, dim);
            if per_hour > 1 && at > 0 {
                for &(x, width) in &columns {
                    for dx in 1..width {
                        set(buf, x + dx, y, "┈", Style::new().fg(theme.border));
                    }
                }
            }
        }
    }

    // The present: a red line across today's column, its time in the gutter.
    let minute = i32::from(now.hour()) * 60 + i32::from(now.minute());
    let today = days.iter().position(|d| *d == now.date());
    if let Some(column) = today
        && (first * 60..last * 60).contains(&minute)
    {
        let row = (minute - first * 60) / slot - offset;
        if (0..height).contains(&row) {
            let y = body.y + row as u16;
            let red = Style::new().fg(theme.red);
            buf.set_stringn(
                area.x,
                y,
                format!("{:02}:{:02}", now.hour(), now.minute()),
                5,
                red.add_modifier(Modifier::BOLD),
            );
            let (x, width) = columns[column];
            set(buf, x, y, "●", red);
            for dx in 1..width {
                set(buf, x + dx, y, "─", red);
            }
        }
    }

    for block in &blocks {
        let (x, width) = columns[block.column];
        let inner = width.saturating_sub(1);
        let left = x + 1 + inner * block.lane / block.lanes;
        let right = x + 1 + inner * (block.lane + 1) / block.lanes;
        let top = (block.top - offset).max(0);
        let bottom = (block.bottom - offset).min(height);
        if top >= bottom || right <= left {
            continue;
        }
        let rows: Vec<u16> = (top..bottom).map(|r| body.y + r as u16).collect();
        let is_selected = selected == Some(block.event.id.as_str());
        if is_selected && let Some(&first) = rows.first() {
            super::outlook::set_anchor(Rect::new(left, first, right - left, rows.len() as u16));
        }
        draw_block(
            buf,
            (left, right - left),
            &rows,
            block.event,
            is_selected,
            block.event.is_on_at(now.timestamp()),
        );
    }

    // Day names over the columns, today's in the accent.
    for (i, day) in days.iter().enumerate() {
        let (x, width) = columns[i];
        let inner = width.saturating_sub(1);
        let name = if inner >= 14 {
            format!("{} {}", long_weekday(*day), day.day())
        } else {
            format!("{} {}", &long_weekday(*day)[..3], day.day())
        };
        let style = if Some(i) == today {
            theme::bold().fg(theme::accent())
        } else {
            theme::bold()
        };
        buf.set_stringn(x + 1, area.y, name, usize::from(inner), style);
    }

    for (i, list) in all_day.iter().enumerate() {
        let (x, width) = columns[i];
        let inner = width.saturating_sub(1);
        for row in 0..all_day_rows {
            let y = area.y + 1 + row;
            let shown = usize::from(row);
            let more =
                list.len() > usize::from(all_day_rows) && shown + 1 == usize::from(all_day_rows);
            if more {
                let text = format!("+{} more", list.len() - shown);
                buf.set_stringn(x + 1, y, text, usize::from(inner), dim);
            } else if let Some(event) = list.get(shown) {
                let is_selected = selected == Some(event.id.as_str());
                if is_selected {
                    super::outlook::set_anchor(Rect::new(x + 1, y, inner, 1));
                }
                draw_block(buf, (x + 1, inner), &[y], event, is_selected, false);
            }
        }
    }

    // The rule under the header, and the lines between the days.
    let rule = body.y - 1;
    for dx in 0..area.width {
        set(buf, area.x + dx, rule, "─", Style::new().fg(theme.border));
    }
    for &(x, _) in &columns {
        for y in area.y..area.y + area.height {
            let symbol = if y == rule { "┼" } else { "│" };
            // The present's dot stays on the line.
            if buf.cell((x, y)).is_some_and(|c| c.symbol() == "●") {
                continue;
            }
            set(buf, x, y, symbol, Style::new().fg(theme.border));
        }
    }
}

/// Monday to Friday, and the weekend days that have a meeting or are today.
fn days(week_start: Date, events: &[&CalendarEvent], today: Date) -> Vec<Date> {
    (0..7)
        .map(|n| crate::outlook::shift_days(week_start, n))
        .filter(|day| {
            n_weekday(*day) < 5 || *day == today || events.iter().any(|e| covers(e, *day))
        })
        .collect()
}

fn n_weekday(day: Date) -> i8 {
    day.weekday().to_monday_zero_offset()
}

/// Whether `event` falls on `day`: its start day, or for an all-day event
/// every day up to its (exclusive) end.
fn covers(event: &CalendarEvent, day: Date) -> bool {
    let start = event.start.date();
    if event.all_day {
        let end = event.end.date();
        day == start || (start..end).contains(&day)
    } else {
        day == start
    }
}

/// The hours shown: the working day, widened to the meetings outside it.
fn hours(days: &[Date], events: &[&CalendarEvent]) -> (i32, i32) {
    let mut first = WORKDAY.0;
    let mut last = WORKDAY.1;
    for event in events
        .iter()
        .filter(|e| !e.all_day && days.contains(&e.day()))
    {
        first = first.min(i32::from(event.start.hour()));
        let end = end_minute(event);
        last = last.max((end + 59) / 60);
    }
    (first, last.min(24))
}

/// Minutes into its start day at which `event` ends; midnight or later
/// counts as the end of that day.
fn end_minute(event: &CalendarEvent) -> i32 {
    if event.end.date() > event.start.date() {
        24 * 60
    } else {
        minute_of(&event.end)
    }
}

fn minute_of(at: &ZonedDateTime) -> i32 {
    i32::from(at.hour()) * 60 + i32::from(at.minute())
}

/// The timed meetings as blocks, with lanes for those that overlap: each
/// group of overlapping blocks splits its column into as many lanes as it
/// needs at most.
fn place<'a>(days: &[Date], events: &[&'a CalendarEvent], first: i32, slot: i32) -> Vec<Block<'a>> {
    let mut blocks = Vec::new();
    for (column, day) in days.iter().enumerate() {
        let mut day_blocks: Vec<Block<'a>> = events
            .iter()
            .filter(|e| !e.all_day && e.day() == *day)
            .map(|e| {
                let top = (minute_of(&e.start) - first * 60).div_euclid(slot);
                let end = end_minute(e) - first * 60;
                let bottom = ((end + slot - 1).div_euclid(slot)).max(top + 1);
                Block {
                    event: e,
                    column,
                    top,
                    bottom,
                    lane: 0,
                    lanes: 1,
                }
            })
            .collect();
        day_blocks.sort_by_key(|b| (b.top, minute_of(&b.event.start), -b.bottom));
        let mut group_start = 0;
        let mut group_end = i32::MIN;
        let mut lane_ends: Vec<i32> = Vec::new();
        for i in 0..day_blocks.len() {
            let (top, bottom) = (day_blocks[i].top, day_blocks[i].bottom);
            if top >= group_end {
                finish_group(&mut day_blocks[group_start..i], lane_ends.len());
                group_start = i;
                lane_ends.clear();
            }
            group_end = group_end.max(bottom);
            let lane = match lane_ends.iter().position(|end| *end <= top) {
                Some(lane) => {
                    lane_ends[lane] = bottom;
                    lane
                }
                None => {
                    lane_ends.push(bottom);
                    lane_ends.len() - 1
                }
            };
            day_blocks[i].lane = lane as u16;
        }
        let len = day_blocks.len();
        finish_group(&mut day_blocks[group_start..len], lane_ends.len());
        blocks.extend(day_blocks);
    }
    blocks
}

fn finish_group(group: &mut [Block], lanes: usize) {
    for block in group {
        block.lanes = lanes.max(1) as u16;
    }
}

/// Where each day's column starts and how wide it is, its first cell the
/// line that separates it from the day before.
fn columns(area: Rect, count: usize) -> Vec<(u16, u16)> {
    let start = area.x + GUTTER - 1;
    let room = area.width - (GUTTER - 1);
    let count = count as u16;
    (0..count)
        .map(|i| {
            let x = start + room * i / count;
            let next = start + room * (i + 1) / count;
            (x, next - x)
        })
        .collect()
}

/// A meeting's block: a colored edge, then its subject, time and place on
/// as many rows as it has.
fn draw_block(
    buf: &mut Buffer,
    (x, width): (u16, u16),
    rows: &[u16],
    event: &CalendarEvent,
    selected: bool,
    under_way: bool,
) {
    if width == 0 {
        return;
    }
    let theme = theme::current();
    let edge = if under_way {
        theme.red
    } else {
        edge_color(event)
    };
    let (fill, text, quiet) = if selected {
        (theme.accent, theme.on_accent, theme.on_accent)
    } else {
        (theme.surface, theme.text, theme.dim)
    };
    let base = Style::new().bg(fill);
    let mut subject_style = base.fg(text).add_modifier(Modifier::BOLD);
    if event.cancelled {
        subject_style = subject_style.add_modifier(Modifier::CROSSED_OUT);
    }
    let room = usize::from(width.saturating_sub(1));
    let subject = if event.subject.is_empty() {
        "(no subject)"
    } else {
        &event.subject
    };
    let start = format!("{:02}:{:02}", event.start.hour(), event.start.minute());
    let mut lines: Vec<(String, Style)> = Vec::new();
    if rows.len() == 1 && !event.all_day {
        lines.push((format!("{start} {subject}"), subject_style));
    } else {
        lines.push((subject.to_owned(), subject_style));
        if !event.all_day {
            lines.push((event.time_range(), base.fg(quiet)));
        }
        if let Some(location) = &event.location {
            lines.push((location.clone(), base.fg(quiet)));
        }
    }
    for (i, &y) in rows.iter().enumerate() {
        for dx in 0..width {
            set(buf, x + dx, y, " ", base);
        }
        set(buf, x, y, "▎", base.fg(edge));
        if let Some((line, style)) = lines.get(i) {
            buf.set_stringn(x + 1, y, line, room, *style);
        }
    }
}

fn edge_color(event: &CalendarEvent) -> Color {
    let theme = theme::current();
    if event.cancelled {
        return theme.dim;
    }
    match event.status {
        ShowAs::Busy => theme.accent,
        ShowAs::Tentative => theme.blue,
        ShowAs::Free => theme.dim,
        ShowAs::OutOfOffice => theme.magenta,
    }
}

fn set(buf: &mut Buffer, x: u16, y: u16, symbol: &str, style: Style) {
    if let Some(cell) = buf.cell_mut((x, y)) {
        cell.set_symbol(symbol).set_style(style);
    }
}

fn long_weekday(day: Date) -> &'static str {
    use jiff::civil::Weekday::*;
    match day.weekday() {
        Monday => "Monday",
        Tuesday => "Tuesday",
        Wednesday => "Wednesday",
        Thursday => "Thursday",
        Friday => "Friday",
        Saturday => "Saturday",
        Sunday => "Sunday",
    }
}
