//! Calendar events, as shown in the Outlook view. Pure types and the
//! grouping and formatting the view needs; fetching and parsing the ICS feed
//! is in `crate::outlook`.

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use serde::{Deserialize, Serialize};

use super::notify::{EventKind, Notification};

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
    /// Who is invited and how they answered; empty from a feed.
    #[serde(default)]
    pub meeting: Meeting,
}

/// What Exchange knows of a meeting and a feed does not.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Meeting {
    pub organizer: Option<super::mail::Address>,
    pub attendees: Vec<Attendee>,
    /// My own answer.
    pub response: Response,
    /// An occurrence of a series, which an answer can be for as a whole.
    pub recurring: bool,
    /// Where an answer goes; `None` for an event read from a feed or from a
    /// colleague's calendar, whose item is theirs to answer.
    pub item: Option<ItemRef>,
    /// The same in the calendar of everyone invited (and for every
    /// occurrence of a series); `None` when its details are not shared.
    #[serde(default)]
    pub uid: Option<String>,
}

impl Meeting {
    /// Can be answered: an invitation from someone else that is not
    /// cancelled, read over Exchange.
    pub fn answerable(&self) -> bool {
        self.item.is_some() && !matches!(self.response, Response::Organizer | Response::Unknown)
    }
}

/// Someone in the organization whose calendar can be looked at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Colleague {
    pub person: super::mail::Address,
    /// Their job title and department, as far as the directory has them.
    pub about: String,
}

/// How much of a colleague's calendar I may see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sharing {
    Full,
    /// When they are busy, perhaps with a subject and place: what Outlook's
    /// scheduling assistant shows everyone in the organization.
    FreeBusy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attendee {
    pub person: super::mail::Address,
    pub required: bool,
    pub response: Response,
}

/// An Exchange item: its id, and the change key that says which version an
/// answer is to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRef {
    pub id: String,
    pub change_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Response {
    /// Not known: a feed carries no answers.
    #[default]
    Unknown,
    Organizer,
    Accepted,
    Tentative,
    Declined,
    NotResponded,
}

impl Response {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Organizer => "organizer",
            Self::Accepted => "accepted",
            Self::Tentative => "tentative",
            Self::Declined => "declined",
            Self::NotResponded => "not answered",
        }
    }
}

/// An answer to an invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rsvp {
    Accept,
    Tentative,
    Decline,
}

impl Rsvp {
    pub const ALL: [Self; 3] = [Self::Accept, Self::Tentative, Self::Decline];

    pub fn key(self) -> char {
        match self {
            Self::Accept => 'a',
            Self::Tentative => 't',
            Self::Decline => 'd',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Accept => "Accept",
            Self::Tentative => "Tentative",
            Self::Decline => "Decline",
        }
    }

    pub fn doing(self) -> &'static str {
        match self {
            Self::Accept => "Accepting",
            Self::Tentative => "Answering tentative to",
            Self::Decline => "Declining",
        }
    }

    pub fn done(self) -> &'static str {
        match self {
            Self::Accept => "Accepted",
            Self::Tentative => "Answered tentative to",
            Self::Decline => "Declined",
        }
    }

    pub fn response(self) -> Response {
        match self {
            Self::Accept => Response::Accepted,
            Self::Tentative => Response::Tentative,
            Self::Decline => Response::Declined,
        }
    }

    /// The EWS element that sends it.
    pub fn ews_element(self) -> &'static str {
        match self {
            Self::Accept => "AcceptItem",
            Self::Tentative => "TentativelyAcceptItem",
            Self::Decline => "DeclineItem",
        }
    }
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
    pub fn is_on_at(&self, now: Timestamp) -> bool {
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
    pub at: Timestamp,
}

fn hhmm(z: &ZonedDateTime) -> String {
    let t = z.datetime().time();
    format!("{}:{:02}", t.hour(), t.minute())
}

/// What the Dashboard shows of today's calendar: the meeting under way, else
/// the next one today.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Upcoming<'a> {
    Now(&'a CalendarEvent),
    Next(&'a CalendarEvent),
}

impl<'a> Upcoming<'a> {
    pub fn event(self) -> &'a CalendarEvent {
        match self {
            Self::Now(event) | Self::Next(event) => event,
        }
    }
}

/// A meeting worth pointing at or reminding of: timed, not cancelled, and not
/// an out-of-office block (being away is not a meeting to go to).
fn is_meeting(event: &CalendarEvent) -> bool {
    !event.all_day
        && !event.cancelled
        && event.status != ShowAs::OutOfOffice
        && event.meeting.response != Response::Declined
}

/// The meeting under way at `now` (the one that started last, when they
/// overlap), else the next one starting later on `today`.
pub fn upcoming(events: &[CalendarEvent], now: Timestamp, today: Date) -> Option<Upcoming<'_>> {
    let meetings = || events.iter().filter(|e| is_meeting(e) && e.day() == today);
    meetings()
        .filter(|e| e.is_on_at(now))
        .max_by_key(|e| e.start.timestamp())
        .map(Upcoming::Now)
        .or_else(|| {
            meetings()
                .filter(|e| e.start.timestamp() > now)
                .min_by_key(|e| e.start.timestamp())
                .map(Upcoming::Next)
        })
}

/// Meetings starting within `lead` of `now`, to remind of. Each has its own
/// notification id, so showing it is remembered across restarts.
pub fn reminders(
    events: &[CalendarEvent],
    now: Timestamp,
    lead: SignedDuration,
) -> Vec<Notification> {
    if lead.is_zero() {
        return vec![];
    }
    events
        .iter()
        .filter(|e| is_meeting(e))
        .filter(|e| {
            let start = e.start.timestamp();
            start > now && start.duration_since(now) <= lead
        })
        .map(|e| {
            let mins = (e.start.timestamp().duration_since(now).as_secs() + 59) / 60;
            let mut body = format!("in {mins} min, {}", e.time_range());
            if let Some(location) = &e.location {
                body.push_str(&format!(", {location}"));
            }
            Notification {
                id: format!("meeting:{}", e.id),
                subject: e.id.clone(),
                opens: super::notify::Opens::Meeting(e.id.clone()),
                kind: EventKind::Meeting,
                title: if e.subject.is_empty() {
                    "Meeting".to_owned()
                } else {
                    e.subject.clone()
                },
                body,
                urgent: false,
            }
        })
        .collect()
}

/// The link for the Teams desktop app (`msteams://teams.microsoft.com/l/…`),
/// for a Teams web link; the app turns it back into the same https link.
pub fn teams_app_link(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    [
        "teams.microsoft.com/",
        "teams.live.com/",
        "teams.cloud.microsoft/",
    ]
    .iter()
    .any(|host| rest.starts_with(host))
    .then(|| format!("msteams://{rest}"))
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
            meeting: Default::default(),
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
    fn upcoming_is_the_meeting_under_way_else_the_next_today() {
        let mut away = event("Away", at(2026, 12, 9, 12, 0), at(2026, 12, 9, 18, 0));
        away.status = ShowAs::OutOfOffice;
        let events = vec![
            event("Standup", at(2026, 12, 9, 9, 15), at(2026, 12, 9, 9, 45)),
            event(
                "AI workgroup",
                at(2026, 12, 9, 11, 0),
                at(2026, 12, 9, 12, 0),
            ),
            away,
            event("Review", at(2026, 12, 9, 15, 0), at(2026, 12, 9, 16, 0)),
            event("Tomorrow", at(2026, 12, 10, 9, 0), at(2026, 12, 10, 10, 0)),
        ];
        let today = date(2026, 12, 9);
        let subject = |now: ZonedDateTime| {
            upcoming(&events, now.timestamp(), today).map(|u| match u {
                Upcoming::Now(e) => format!("now {}", e.subject),
                Upcoming::Next(e) => format!("next {}", e.subject),
            })
        };
        assert_eq!(
            subject(at(2026, 12, 9, 11, 31)).as_deref(),
            Some("now AI workgroup")
        );
        assert_eq!(
            subject(at(2026, 12, 9, 12, 5)).as_deref(),
            Some("next Review"),
            "an out-of-office block is not a meeting"
        );
        assert_eq!(subject(at(2026, 12, 9, 16, 30)), None, "nothing left today");
    }

    #[test]
    fn reminders_come_within_the_lead_and_name_the_meeting() {
        let events = vec![
            event(
                "AI workgroup",
                at(2026, 12, 9, 11, 0),
                at(2026, 12, 9, 12, 0),
            ),
            event("Later", at(2026, 12, 9, 13, 0), at(2026, 12, 9, 14, 0)),
        ];
        let lead = SignedDuration::from_mins(5);
        let due = reminders(&events, at(2026, 12, 9, 10, 56).timestamp(), lead);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].title, "AI workgroup");
        assert_eq!(due[0].body, "in 4 min, 11:00 - 12:00");
        assert_eq!(due[0].id, "meeting:AI workgroup");
        assert!(reminders(&events, at(2026, 12, 9, 10, 54).timestamp(), lead).is_empty());
        assert!(reminders(&events, at(2026, 12, 9, 11, 0).timestamp(), lead).is_empty());
        assert!(
            reminders(
                &events,
                at(2026, 12, 9, 10, 56).timestamp(),
                SignedDuration::ZERO
            )
            .is_empty()
        );
    }

    #[test]
    fn teams_web_links_become_app_links() {
        assert_eq!(
            teams_app_link("https://teams.microsoft.com/l/meetup-join/19%3a/0?context=x")
                .as_deref(),
            Some("msteams://teams.microsoft.com/l/meetup-join/19%3a/0?context=x")
        );
        assert_eq!(teams_app_link("https://zoom.us/j/1"), None);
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
