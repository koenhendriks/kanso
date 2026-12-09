//! Calendar events, as shown in the Outlook view. Pure types and the
//! grouping and formatting the view needs; fetching and parsing the ICS feed
//! is in `crate::outlook`.

use jiff::ZonedDateTime;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

/// How the time shows as busy, from the feed's `X-MICROSOFT-CDO-BUSYSTATUS`.
/// A published feed carries no per-event response, so this stands in for it:
/// `Tentative` is a not-yet-accepted meeting, `OutOfOffice` an away block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ShowAs {
    Free,
    #[default]
    Busy,
    Tentative,
    OutOfOffice,
}

impl ShowAs {
    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Busy => "busy",
            Self::Tentative => "tentative",
            Self::OutOfOffice => "out of office",
        }
    }
}

/// One occurrence of a calendar event, already expanded from any recurrence.
/// `id` is unique per occurrence (the series UID plus the occurrence start),
/// so selection survives a refetch and overrides do not collide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub id: String,
    pub subject: String,
    pub start: ZonedDateTime,
    pub end: ZonedDateTime,
    pub all_day: bool,
    pub location: Option<String>,
    pub status: ShowAs,
    pub cancelled: bool,
    /// The Teams/online meeting link, dug out of the description when present.
    pub online_join_url: Option<String>,
    /// The description, as Markdown for the shared renderer.
    pub body: String,
    /// Opens the event in Outlook on the web.
    pub web_link: Option<String>,
}

impl CalendarEvent {
    /// The local day the event starts on, for grouping.
    pub fn day(&self) -> Date {
        self.start.date()
    }

    /// Where `o` goes: the event's own link when the feed has one, else
    /// Outlook on the web at its day (a published feed carries no per-event
    /// link).
    pub fn web_url(&self) -> String {
        self.web_link.clone().unwrap_or_else(|| {
            let day = self.day();
            format!(
                "https://outlook.office.com/calendar/view/day/{}/{}/{}",
                day.year(),
                day.month(),
                day.day()
            )
        })
    }

    /// Under way at `now`; an all-day event never is, so it does not light
    /// up the whole day.
    pub fn is_on_at(&self, now: jiff::Timestamp) -> bool {
        !self.all_day && self.start.timestamp() <= now && now < self.end.timestamp()
    }

    /// `9:15 - 9:45`, or `all day` for an all-day event.
    pub fn time_range(&self) -> String {
        if self.all_day {
            return "all day".to_owned();
        }
        format!("{} - {}", hhmm(&self.start), hhmm(&self.end))
    }
}

/// One week's events as fetched, by its Monday; also what the cache keeps
/// of the current week between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlookWeek {
    pub start: Date,
    pub events: Vec<CalendarEvent>,
    pub at: jiff::Timestamp,
}

fn hhmm(z: &ZonedDateTime) -> String {
    let t = z.datetime().time();
    format!("{}:{:02}", t.hour(), t.minute())
}

/// Events grouped by their local start day, each day's events in start order,
/// the days in date order. Input need not be sorted.
pub fn group_by_day(events: &[CalendarEvent]) -> Vec<(Date, Vec<&CalendarEvent>)> {
    let mut sorted: Vec<&CalendarEvent> = events.iter().collect();
    sorted.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| a.subject.cmp(&b.subject))
    });
    let mut days: Vec<(Date, Vec<&CalendarEvent>)> = Vec::new();
    for event in sorted {
        let day = event.day();
        match days.last_mut() {
            Some((d, list)) if *d == day => list.push(event),
            _ => days.push((day, vec![event])),
        }
    }
    days
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    use super::*;

    fn at(y: i16, m: i8, d: i8, h: i8, min: i8) -> ZonedDateTime {
        date(y, m, d)
            .at(h, min, 0, 0)
            .to_zoned_datetime(TimeZone::get("Europe/Berlin").unwrap())
            .unwrap()
    }

    fn event(subject: &str, start: ZonedDateTime, end: ZonedDateTime) -> CalendarEvent {
        CalendarEvent {
            id: subject.into(),
            subject: subject.into(),
            start,
            end,
            all_day: false,
            location: None,
            status: ShowAs::Busy,
            cancelled: false,
            online_join_url: None,
            body: String::new(),
            web_link: None,
        }
    }

    #[test]
    fn groups_days_in_order_and_events_by_start() {
        let events = vec![
            event("Daily", at(2026, 12, 9, 9, 15), at(2026, 12, 9, 9, 45)),
            event("Lunch", at(2026, 12, 8, 12, 0), at(2026, 12, 8, 13, 0)),
            event("Standup", at(2026, 12, 8, 9, 15), at(2026, 12, 8, 9, 45)),
        ];
        let grouped = group_by_day(&events);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].0, date(2026, 12, 8));
        assert_eq!(
            grouped[0].1.iter().map(|e| &e.subject).collect::<Vec<_>>(),
            ["Standup", "Lunch"]
        );
        assert_eq!(grouped[1].0, date(2026, 12, 9));
    }

    #[test]
    fn under_way_from_its_start_until_its_end_but_never_all_day() {
        let e = event("x", at(2026, 12, 9, 11, 0), at(2026, 12, 9, 11, 30));
        assert!(!e.is_on_at(at(2026, 12, 9, 10, 59).timestamp()));
        assert!(e.is_on_at(at(2026, 12, 9, 11, 17).timestamp()));
        assert!(!e.is_on_at(at(2026, 12, 9, 11, 30).timestamp()));
        let mut all_day = e.clone();
        all_day.all_day = true;
        assert!(!all_day.is_on_at(at(2026, 12, 9, 11, 17).timestamp()));
    }

    #[test]
    fn time_range_formats_without_leading_zero() {
        let e = event("x", at(2026, 12, 8, 9, 15), at(2026, 12, 8, 9, 45));
        assert_eq!(e.time_range(), "9:15 - 9:45");
        let mut all_day = e.clone();
        all_day.all_day = true;
        assert_eq!(all_day.time_range(), "all day");
    }
}
