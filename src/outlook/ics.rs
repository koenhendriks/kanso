//! Parsing an Outlook-published iCalendar feed into calendar events, with
//! recurrence expanded only within the week being shown.
//!
//! A published feed carries no attendees, organizer or response status, so the
//! events here are what the feed does give: subject, time, location,
//! busy/free, the description and any online meeting link. Recurring series
//! come as an RRULE on a master event, with EXDATEs removing occurrences and
//! separate RECURRENCE-ID events overriding single ones; all three are honored.
//!
//! Date math is done over a day-number (days since 1970-01-01) so it does not
//! lean on any one calendar-crate API; only the final local-to-instant
//! resolution goes through `jiff` so DST is correct.

use std::collections::HashSet;

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, date, datetime};
use jiff::tz::TimeZone;

use crate::domain::outlook::{CalendarEvent, ShowAs};

/// The half-open day range `[start, end)` to expand into, as local dates.
#[derive(Debug, Clone, Copy)]
pub struct Window {
    pub start: Date,
    pub end: Date,
}

/// `date` moved by `days` (negative moves back), over the same day-number math
/// the expander uses, so it needs no calendar-crate arithmetic API.
pub fn shift_days(date: Date, days: i64) -> Date {
    date_from_day_number(day_number(date) + days)
}

impl Window {
    /// The Monday-to-Sunday week containing `day`.
    pub fn week_of(day: Date) -> Window {
        let start = week_start(day, 0);
        Window {
            start,
            end: date_from_day_number(day_number(start) + 7),
        }
    }
}

/// Parses the feed and returns every occurrence that starts within `window`,
/// as local `Zoned` times in `display_tz`.
pub fn events_in_window(text: &str, window: Window, display_tz: &TimeZone) -> Vec<CalendarEvent> {
    let raw: Vec<RawEvent> = unfold(text)
        .split(|line| line == "BEGIN:VEVENT")
        .skip(1)
        .filter_map(RawEvent::parse)
        .collect();

    // Overrides (a single occurrence moved or changed) are keyed by their
    // series UID and the instant of the occurrence they replace.
    let mut overridden: HashSet<(String, i64)> = HashSet::new();
    for ev in &raw {
        if let (Some(uid), Some(recur)) = (&ev.uid, &ev.recurrence_id) {
            overridden.insert((uid.clone(), recur.to_instant_secs(&ev.tz(display_tz))));
        }
    }

    let ws = day_number(window.start);
    let we = day_number(window.end);
    let mut out = Vec::new();
    for ev in &raw {
        let tz = ev.tz(display_tz);
        match &ev.rrule {
            // A master series: expand within the window.
            Some(rule) if ev.recurrence_id.is_none() => {
                ev.expand(rule, &tz, ws, we, &overridden, &mut out);
            }
            // A single event or an override: include if it lands in the window.
            _ => {
                if let Some(event) = ev.occurrence(&tz, None) {
                    let dn = day_number(event.start.date());
                    if dn >= ws && dn < we {
                        out.push(event);
                    }
                }
            }
        }
    }
    out
}

/// Joins continuation lines (a line starting with a space or tab is a wrap of
/// the previous one) and drops the leading fold character.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        match line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            Some(rest) if !lines.is_empty() => lines.last_mut().unwrap().push_str(rest),
            _ => lines.push(line.to_owned()),
        }
    }
    lines
}

/// A property line split into name, parameters and value.
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

fn parse_prop(line: &str) -> Option<Prop> {
    let colon = line.find(':')?;
    let (left, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = left.split(';');
    let name = parts.next()?.to_ascii_uppercase();
    let params = parts
        .filter_map(|p| {
            let eq = p.find('=')?;
            Some((
                p[..eq].to_ascii_uppercase(),
                p[eq + 1..].trim_matches('"').to_owned(),
            ))
        })
        .collect();
    Some(Prop {
        name,
        params,
        value: value.to_owned(),
    })
}

impl Prop {
    fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

fn unescape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A date-time value from the feed, before it is pinned to a zone.
#[derive(Debug, Clone)]
enum When {
    /// A UTC instant (`...Z`).
    Utc(Timestamp),
    /// A wall-clock time in the event's own zone (`TZID=` or floating).
    Local(DateTime),
    /// An all-day date.
    AllDay(Date),
}

impl When {
    fn parse(prop: &Prop) -> Option<When> {
        let value = prop.value.split(',').next()?.trim();
        if prop.param("VALUE") == Some("DATE") || value.len() == 8 {
            return Some(When::AllDay(parse_date(value)?));
        }
        let dt = parse_datetime(value.trim_end_matches('Z'))?;
        if value.ends_with('Z') {
            Some(When::Utc(
                dt.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp(),
            ))
        } else {
            Some(When::Local(dt))
        }
    }

    fn to_instant_secs(&self, tz: &TimeZone) -> i64 {
        match self {
            When::Utc(ts) => ts.as_second(),
            When::Local(dt) => dt
                .to_zoned_datetime(tz.clone())
                .map(|z| z.timestamp().as_second())
                .unwrap_or(0),
            When::AllDay(d) => d
                .to_zoned_datetime(tz.clone())
                .map(|z| z.timestamp().as_second())
                .unwrap_or(0),
        }
    }

    /// The wall-clock time of day, for carrying onto a recurrence occurrence.
    fn time_of_day(&self, tz: &TimeZone) -> (i8, i8, i8) {
        match self {
            When::Local(dt) => (dt.hour(), dt.minute(), dt.second()),
            When::Utc(ts) => {
                let z = ts.to_zoned_datetime(tz.clone());
                (z.hour(), z.minute(), z.second())
            }
            When::AllDay(_) => (0, 0, 0),
        }
    }

    fn date_in(&self, tz: &TimeZone) -> Date {
        match self {
            When::Local(dt) => dt.date(),
            When::AllDay(d) => *d,
            When::Utc(ts) => ts.to_zoned_datetime(tz.clone()).date(),
        }
    }
}

fn parse_date(v: &str) -> Option<Date> {
    if v.len() < 8 {
        return None;
    }
    let y: i16 = v.get(0..4)?.parse().ok()?;
    let m: i8 = v.get(4..6)?.parse().ok()?;
    let d: i8 = v.get(6..8)?.parse().ok()?;
    Some(date(y, m, d))
}

fn parse_datetime(v: &str) -> Option<DateTime> {
    let d = parse_date(v)?;
    let time = v.get(9..)?; // after 'YYYYMMDDT'
    let h: i8 = time.get(0..2)?.parse().ok()?;
    let mi: i8 = time.get(2..4)?.parse().ok()?;
    let s: i8 = time.get(4..6).unwrap_or("00").parse().ok()?;
    Some(datetime(d.year(), d.month(), d.day(), h, mi, s, 0))
}

struct RawEvent {
    uid: Option<String>,
    summary: String,
    start: Option<When>,
    end: Option<When>,
    tzid: Option<String>,
    rrule: Option<Rrule>,
    exdates: Vec<When>,
    recurrence_id: Option<When>,
    location: Option<String>,
    description: String,
    status: ShowAs,
    all_day: bool,
    cancelled: bool,
}

impl RawEvent {
    fn parse(block: &[String]) -> Option<RawEvent> {
        let mut ev = RawEvent {
            uid: None,
            summary: String::new(),
            start: None,
            end: None,
            tzid: None,
            rrule: None,
            exdates: Vec::new(),
            recurrence_id: None,
            location: None,
            description: String::new(),
            status: ShowAs::Busy,
            all_day: false,
            cancelled: false,
        };
        for line in block {
            if line == "END:VEVENT" {
                break;
            }
            let Some(prop) = parse_prop(line) else {
                continue;
            };
            match prop.name.as_str() {
                "UID" => ev.uid = Some(prop.value.clone()),
                "SUMMARY" => ev.summary = unescape_text(&prop.value),
                "LOCATION" => {
                    let loc = unescape_text(&prop.value);
                    ev.location = (!loc.trim().is_empty()).then_some(loc);
                }
                "DESCRIPTION" => ev.description = unescape_text(&prop.value),
                "DTSTART" => {
                    if let Some(tz) = prop.param("TZID") {
                        ev.tzid = Some(tz.to_owned());
                    }
                    ev.all_day = prop.param("VALUE") == Some("DATE");
                    ev.start = When::parse(&prop);
                }
                "DTEND" => ev.end = When::parse(&prop),
                "RRULE" => ev.rrule = Rrule::parse(&prop.value),
                "EXDATE" => ev.exdates.extend(exdates(&prop)),
                "RECURRENCE-ID" => ev.recurrence_id = When::parse(&prop),
                "STATUS" => {
                    if prop.value.eq_ignore_ascii_case("CANCELLED") {
                        ev.cancelled = true;
                    }
                }
                "X-MICROSOFT-CDO-BUSYSTATUS" => ev.status = busy(&prop.value),
                _ => {}
            }
        }
        ev.start.as_ref()?;
        Some(ev)
    }

    /// The event's zone, from its `TZID` mapped to IANA, else the display zone.
    fn tz(&self, display_tz: &TimeZone) -> TimeZone {
        self.tzid
            .as_deref()
            .and_then(iana_for)
            .and_then(|iana| TimeZone::get(iana).ok())
            .unwrap_or_else(|| display_tz.clone())
    }

    /// Builds the occurrence; `on` overrides the date (for recurrence), else the
    /// event's own start date is used.
    fn occurrence(&self, tz: &TimeZone, on: Option<Date>) -> Option<CalendarEvent> {
        let start_when = self.start.as_ref()?;
        let (hh, mm, ss) = start_when.time_of_day(tz);
        let start_date = on.unwrap_or_else(|| start_when.date_in(tz));
        let start = if self.all_day {
            start_date.to_zoned_datetime(tz.clone()).ok()?
        } else {
            datetime(
                start_date.year(),
                start_date.month(),
                start_date.day(),
                hh,
                mm,
                ss,
                0,
            )
            .to_zoned_datetime(tz.clone())
            .ok()?
        };
        let duration_secs = self.duration_secs(tz);
        let end = start
            .checked_add(jiff::SignedDuration::from_secs(duration_secs))
            .unwrap_or_else(|_| start.clone());
        let online_join_url = teams_url(&self.description);
        let id = match (&self.uid, on) {
            (Some(uid), _) => format!("{uid}@{}", start.timestamp().as_second()),
            (None, _) => format!("{}@{}", self.summary, start.timestamp().as_second()),
        };
        Some(CalendarEvent {
            id,
            subject: self.summary.clone(),
            start: start.clone(),
            end,
            all_day: self.all_day,
            location: self.location.clone(),
            status: self.status,
            cancelled: self.cancelled,
            online_join_url,
            body: description_markdown(&self.description),
            web_link: None,
            meeting: Default::default(),
        })
    }

    fn duration_secs(&self, tz: &TimeZone) -> i64 {
        match (&self.start, &self.end) {
            (Some(s), Some(e)) => (e.to_instant_secs(tz) - s.to_instant_secs(tz)).max(0),
            // No end: default to a half-hour, or a full day for all-day.
            _ if self.all_day => 24 * 3600,
            _ => 30 * 60,
        }
    }

    fn expand(
        &self,
        rule: &Rrule,
        tz: &TimeZone,
        ws: i64,
        we: i64,
        overridden: &HashSet<(String, i64)>,
        out: &mut Vec<CalendarEvent>,
    ) {
        let Some(start_when) = &self.start else {
            return;
        };
        let dtstart = start_when.date_in(tz);
        let start_dn = day_number(dtstart);
        let exdate_secs: HashSet<i64> =
            self.exdates.iter().map(|w| w.to_instant_secs(tz)).collect();
        for dn in ws.max(start_dn)..we {
            let d = date_from_day_number(dn);
            if !rule.matches(dtstart, d) {
                continue;
            }
            let Some(event) = self.occurrence(tz, Some(d)) else {
                continue;
            };
            let instant = event.start.timestamp().as_second();
            if let Some(until) = rule.until
                && instant > until
            {
                continue;
            }
            if exdate_secs.contains(&instant) {
                continue;
            }
            if let Some(uid) = &self.uid
                && overridden.contains(&(uid.clone(), instant))
            {
                continue;
            }
            out.push(event);
        }
    }
}

fn busy(value: &str) -> ShowAs {
    match value.to_ascii_uppercase().as_str() {
        "FREE" => ShowAs::Free,
        "TENTATIVE" => ShowAs::Tentative,
        "OOF" => ShowAs::OutOfOffice,
        _ => ShowAs::Busy,
    }
}

fn exdates(prop: &Prop) -> Vec<When> {
    prop.value
        .split(',')
        .filter_map(|v| {
            let single = Prop {
                name: "EXDATE".into(),
                params: prop.params.clone(),
                value: v.trim().to_owned(),
            };
            When::parse(&single)
        })
        .collect()
}

/// The first Teams meeting link in the description, if any.
/// The feed's plain-text description as Markdown for the shared renderer:
/// each line kept as its own (a hard break), characters Markdown would read
/// as emphasis or headings escaped, and Outlook's Teams block (between its
/// rules of underscores) dropped, since the detail offers the join link on
/// its own and the block is mostly long URLs.
pub fn description_markdown(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let rule = |line: &&str| line.len() >= 10 && line.chars().all(|c| c == '_');
    let teams = match (lines.iter().position(rule), lines.iter().rposition(rule)) {
        (Some(first), Some(last))
            if first < last
                && lines[first..last]
                    .iter()
                    .any(|l| l.contains("teams.microsoft.com")) =>
        {
            Some(first..=last)
        }
        _ => None,
    };
    // Paragraphs of lines: a line break inside one, a blank line between.
    let mut paragraphs: Vec<Vec<String>> = vec![vec![]];
    for (i, line) in lines.iter().enumerate() {
        if teams.as_ref().is_some_and(|range| range.contains(&i)) {
            continue;
        }
        if line.trim().is_empty() {
            if paragraphs.last().is_some_and(|p| !p.is_empty()) {
                paragraphs.push(vec![]);
            }
        } else if let Some(paragraph) = paragraphs.last_mut() {
            paragraph.push(escape_line(line));
        }
    }
    paragraphs
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| p.join("\\\n"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Escapes what Markdown would read as markup, leaving `<https://…>`
/// autolinks whole (escapes are not undone inside them) and giving one a
/// space when it is glued to the text before it (`Need help?<https://…>`).
fn escape_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        if rest.starts_with("<http")
            && let Some(end) = rest.find('>')
        {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(&rest[..=end]);
            rest = &rest[end + 1..];
            continue;
        }
        let c = rest.chars().next().unwrap_or_default();
        let at_start = out.trim().is_empty();
        if matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '<')
            || (at_start && matches!(c, '#' | '>' | '-' | '+' | '|'))
        {
            out.push('\\');
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

pub(crate) fn teams_url(description: &str) -> Option<String> {
    let at = description.find("https://teams.microsoft.com/l/meetup-join/")?;
    let rest = &description[at..];
    let end = rest.find(['>', ' ', '\n', '"', '\r']).unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

/// The subset of RRULE the feed uses: FREQ with INTERVAL, BYDAY, UNTIL and WKST.
struct Rrule {
    freq: Freq,
    interval: i64,
    until: Option<i64>,
    /// Weekly: the weekdays (0 = Monday). Monthly: the nth-weekday rules.
    weekdays: Vec<i8>,
    nth_weekdays: Vec<(i8, i8)>,
    monthdays: Vec<i8>,
    wkst: i8,
}

#[derive(PartialEq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Other,
}

impl Rrule {
    fn parse(value: &str) -> Option<Rrule> {
        let mut rule = Rrule {
            freq: Freq::Other,
            interval: 1,
            until: None,
            weekdays: Vec::new(),
            nth_weekdays: Vec::new(),
            monthdays: Vec::new(),
            wkst: 0,
        };
        for part in value.split(';') {
            let (key, val) = part.split_once('=')?;
            match key.to_ascii_uppercase().as_str() {
                "FREQ" => {
                    rule.freq = match val.to_ascii_uppercase().as_str() {
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        _ => Freq::Other,
                    }
                }
                "INTERVAL" => rule.interval = val.parse().unwrap_or(1).max(1),
                "UNTIL" => {
                    rule.until = When::parse(&Prop {
                        name: "UNTIL".into(),
                        params: Vec::new(),
                        value: val.to_owned(),
                    })
                    .map(|w| w.to_instant_secs(&TimeZone::UTC));
                }
                "BYDAY" => {
                    for token in val.split(',') {
                        if let Some((nth, wd)) = parse_byday(token) {
                            match nth {
                                Some(n) => rule.nth_weekdays.push((n, wd)),
                                None => rule.weekdays.push(wd),
                            }
                        }
                    }
                }
                "BYMONTHDAY" => {
                    rule.monthdays
                        .extend(val.split(',').filter_map(|v| v.parse::<i8>().ok()));
                }
                "WKST" => rule.wkst = weekday_code(val).unwrap_or(0),
                _ => {}
            }
        }
        (rule.freq != Freq::Other).then_some(rule)
    }

    fn matches(&self, dtstart: Date, d: Date) -> bool {
        match self.freq {
            Freq::Daily => diff_days(dtstart, d) % self.interval == 0,
            Freq::Weekly => {
                let wd = weekday0(d);
                let days = if self.weekdays.is_empty() {
                    &[weekday0(dtstart)][..]
                } else {
                    &self.weekdays[..]
                };
                days.contains(&wd) && week_index(dtstart, d, self.wkst) % self.interval == 0
            }
            Freq::Monthly => {
                if month_diff(dtstart, d) % self.interval != 0 {
                    return false;
                }
                let by_nth = self
                    .nth_weekdays
                    .iter()
                    .any(|&(n, wd)| weekday0(d) == wd && nth_matches(d, n));
                let by_day = !self.monthdays.is_empty() && self.monthdays.contains(&d.day());
                if self.nth_weekdays.is_empty() && self.monthdays.is_empty() {
                    d.day() == dtstart.day()
                } else {
                    by_nth || by_day
                }
            }
            Freq::Other => false,
        }
    }
}

/// Parses a BYDAY token like `MO`, `2TH`, `-1SU` into (nth, weekday0).
fn parse_byday(token: &str) -> Option<(Option<i8>, i8)> {
    let token = token.trim();
    let split = token.len().saturating_sub(2);
    let (prefix, day) = token.split_at(split);
    let wd = weekday_code(day)?;
    let nth = if prefix.is_empty() {
        None
    } else {
        Some(prefix.parse().ok()?)
    };
    Some((nth, wd))
}

fn weekday_code(code: &str) -> Option<i8> {
    Some(match code.to_ascii_uppercase().as_str() {
        "MO" => 0,
        "TU" => 1,
        "WE" => 2,
        "TH" => 3,
        "FR" => 4,
        "SA" => 5,
        "SU" => 6,
        _ => return None,
    })
}

/// True when `d` is the nth occurrence of its weekday in its month (n>0 from
/// the start, n<0 from the end).
fn nth_matches(d: Date, n: i8) -> bool {
    if n > 0 {
        ((d.day() - 1) / 7) + 1 == n
    } else if n < 0 {
        let dim = days_in_month(d.year(), d.month());
        let from_end = ((dim - d.day()) / 7) + 1;
        from_end == -n
    } else {
        false
    }
}

fn days_in_month(year: i16, month: i8) -> i8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        _ => 28,
    }
}

fn is_leap(y: i16) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_diff(a: Date, b: Date) -> i64 {
    (b.year() as i64 - a.year() as i64) * 12 + (b.month() as i64 - a.month() as i64)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm), so date arithmetic does
/// not depend on a calendar-crate API.
fn day_number(d: Date) -> i64 {
    let (y, m, day) = (d.year() as i64, d.month() as i64, d.day() as i64);
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn date_from_day_number(z: i64) -> Date {
    let z = z + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    date(year as i16, month as i8, day as i8)
}

fn diff_days(a: Date, b: Date) -> i64 {
    day_number(b) - day_number(a)
}

/// 0 = Monday .. 6 = Sunday. 1970-01-01 was a Thursday.
fn weekday0(d: Date) -> i8 {
    (((day_number(d) % 7) + 3).rem_euclid(7)) as i8
}

/// The index of `d`'s week relative to `dtstart`'s, counting weeks that start
/// on `wkst`, so a weekly INTERVAL is honored.
fn week_index(dtstart: Date, d: Date, wkst: i8) -> i64 {
    let start = week_start(dtstart, wkst);
    let here = week_start(d, wkst);
    (day_number(here) - day_number(start)) / 7
}

fn week_start(d: Date, wkst: i8) -> Date {
    let back = ((weekday0(d) - wkst).rem_euclid(7)) as i64;
    date_from_day_number(day_number(d) - back)
}

/// Maps a Windows time-zone name (what Outlook publishes) to its IANA name.
/// Only the ones likely to appear are listed; an unknown name falls back to
/// the display zone.
fn iana_for(windows: &str) -> Option<&'static str> {
    Some(match windows {
        "W. Europe Standard Time" => "Europe/Berlin",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "Romance Standard Time" => "Europe/Paris",
        "GMT Standard Time" => "Europe/London",
        "Greenwich Standard Time" => "Atlantic/Reykjavik",
        "UTC" => "UTC",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "Pacific Standard Time" => "America/Los_Angeles",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn window(start: (i16, i8, i8), end: (i16, i8, i8)) -> Window {
        Window {
            start: date(start.0, start.1, start.2),
            end: date(end.0, end.1, end.2),
        }
    }

    const SINGLE: &str = "\
BEGIN:VCALENDAR\r
BEGIN:VEVENT\r
UID:single-1\r
SUMMARY:Lunch\r
DTSTART;TZID=W. Europe Standard Time:20261208T120000\r
DTEND;TZID=W. Europe Standard Time:20261208T130000\r
LOCATION:Canteen\r
X-MICROSOFT-CDO-BUSYSTATUS:BUSY\r
END:VEVENT\r
END:VCALENDAR\r
";

    #[test]
    fn parses_a_single_event_in_window() {
        let events = events_in_window(SINGLE, window((2026, 12, 8), (2026, 12, 13)), &tz());
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.subject, "Lunch");
        assert_eq!(e.location.as_deref(), Some("Canteen"));
        assert_eq!(e.time_range(), "12:00 - 13:00");
        assert_eq!(e.start.date(), date(2026, 12, 8));
    }

    #[test]
    fn single_event_outside_window_is_dropped() {
        let events = events_in_window(SINGLE, window((2026, 12, 15), (2026, 12, 22)), &tz());
        assert!(events.is_empty());
    }

    const WEEKLY: &str = "\
BEGIN:VEVENT\r
UID:daily-standup\r
SUMMARY:Daily\r
DTSTART;TZID=W. Europe Standard Time:20260105T091500\r
DTEND;TZID=W. Europe Standard Time:20260105T094500\r
RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,TU,WE,TH,FR;WKST=MO\r
END:VEVENT\r
";

    #[test]
    fn weekly_rule_expands_to_the_weekdays_in_the_window() {
        // Window Mon 2026-01-12 .. Sun 2026-01-18: five weekday standups.
        let events = events_in_window(WEEKLY, window((2026, 1, 12), (2026, 1, 19)), &tz());
        assert_eq!(events.len(), 5);
        assert_eq!(events[0].start.date(), date(2026, 1, 12));
        assert!(events.iter().all(|e| e.time_range() == "9:15 - 9:45"));
        // Each occurrence has a distinct, stable id.
        let ids: HashSet<_> = events.iter().map(|e| &e.id).collect();
        assert_eq!(ids.len(), 5);
    }

    #[test]
    fn weekly_interval_skips_off_weeks() {
        let feed = WEEKLY
            .replace("INTERVAL=1", "INTERVAL=2")
            .replace("BYDAY=MO,TU,WE,TH,FR", "BYDAY=MO");
        // DTSTART week is 2026-01-05; interval 2 → on weeks of 01-05, 01-19, ...
        // Window of 2026-01-12 (an off week) has no occurrence.
        let off = events_in_window(&feed, window((2026, 1, 12), (2026, 1, 19)), &tz());
        assert!(off.is_empty(), "off week should be empty");
        // The next week (01-19) is on.
        let on = events_in_window(&feed, window((2026, 1, 19), (2026, 1, 26)), &tz());
        assert_eq!(on.len(), 1);
        assert_eq!(on[0].start.date(), date(2026, 1, 19));
    }

    #[test]
    fn until_stops_the_series() {
        let feed = WEEKLY.replace("WKST=MO", "WKST=MO;UNTIL=20260114T235959Z");
        // Only Mon-Wed 12-14 fall before the UNTIL.
        let events = events_in_window(&feed, window((2026, 1, 12), (2026, 1, 19)), &tz());
        assert_eq!(events.len(), 3);
        assert_eq!(events.last().unwrap().start.date(), date(2026, 1, 14));
    }

    #[test]
    fn exdate_removes_one_occurrence() {
        let feed = WEEKLY.replace(
            "RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,TU,WE,TH,FR;WKST=MO\r\n",
            "RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,TU,WE,TH,FR;WKST=MO\r\nEXDATE;TZID=W. Europe Standard Time:20260114T091500\r\n",
        );
        let events = events_in_window(&feed, window((2026, 1, 12), (2026, 1, 19)), &tz());
        assert_eq!(events.len(), 4, "Wednesday is excluded");
        assert!(events.iter().all(|e| e.start.date() != date(2026, 1, 14)));
    }

    #[test]
    fn recurrence_id_override_replaces_the_occurrence() {
        // The master generates a Wednesday standup at 9:15; an override moves
        // that one to 11:00. The 9:15 instance must be gone and the 11:00 kept.
        let feed = format!(
            "{WEEKLY}BEGIN:VEVENT\r\nUID:daily-standup\r\nSUMMARY:Daily (moved)\r\nRECURRENCE-ID;TZID=W. Europe Standard Time:20260114T091500\r\nDTSTART;TZID=W. Europe Standard Time:20260114T110000\r\nDTEND;TZID=W. Europe Standard Time:20260114T113000\r\nEND:VEVENT\r\n"
        );
        let events = events_in_window(&feed, window((2026, 1, 14), (2026, 1, 15)), &tz());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].subject, "Daily (moved)");
        assert_eq!(events[0].time_range(), "11:00 - 11:30");
    }

    #[test]
    fn monthly_nth_weekday() {
        let feed = "\
BEGIN:VEVENT\r
UID:monthly\r
SUMMARY:Second Thursday\r
DTSTART;TZID=W. Europe Standard Time:20260108T080000\r
DTEND;TZID=W. Europe Standard Time:20260108T090000\r
RRULE:FREQ=MONTHLY;INTERVAL=1;BYDAY=2TH\r
END:VEVENT\r
";
        // Second Thursday of Feb 2026 is the 12th.
        let events = events_in_window(feed, window((2026, 2, 1), (2026, 3, 1)), &tz());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].start.date(), date(2026, 2, 12));
    }

    #[test]
    fn a_description_keeps_its_lines_and_drops_the_teams_block() {
        let text = "Agenda:\n* demo\n_draft_ notes\n\n\nSee <https://x.test/a_b>\n\
                    ________________________________________\n\
                    Microsoft Teams meeting\n\
                    Join<https://teams.microsoft.com/l/meetup-join/1>\n\
                    ________________________________________";
        assert_eq!(
            description_markdown(text),
            "Agenda:\\\n\\* demo\\\n\\_draft\\_ notes\n\nSee <https://x.test/a_b>"
        );
    }

    #[test]
    fn a_rule_without_a_teams_link_stays() {
        let text = "Before\n____________\nAfter";
        assert!(description_markdown(text).contains("\\_\\_"));
    }

    #[test]
    fn teams_url_is_pulled_from_the_description() {
        let desc = "Join the meeting now<https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0?context=x>\\nMeeting ID: 123";
        let url = teams_url(&unescape_text(desc)).unwrap();
        assert!(url.starts_with("https://teams.microsoft.com/l/meetup-join/"));
        assert!(!url.contains('>'));
    }

    #[test]
    fn folded_lines_are_joined() {
        let feed = "BEGIN:VEVENT\r\nUID:x\r\nSUMMARY:A very long title that \r\n continues here\r\nDTSTART;TZID=W. Europe Standard Time:20260112T100000\r\nEND:VEVENT\r\n";
        let events = events_in_window(feed, window((2026, 1, 12), (2026, 1, 13)), &tz());
        assert_eq!(events[0].subject, "A very long title that continues here");
    }

    #[test]
    fn all_day_event() {
        let feed = "BEGIN:VEVENT\r\nUID:oof\r\nSUMMARY:Day off\r\nDTSTART;VALUE=DATE:20260112\r\nDTEND;VALUE=DATE:20260113\r\nX-MICROSOFT-CDO-BUSYSTATUS:OOF\r\nEND:VEVENT\r\n";
        let events = events_in_window(feed, window((2026, 1, 12), (2026, 1, 13)), &tz());
        assert_eq!(events.len(), 1);
        assert!(events[0].all_day);
        assert_eq!(events[0].status, ShowAs::OutOfOffice);
        assert_eq!(events[0].time_range(), "all day");
    }
}
