//! The calendar over Exchange Web Services, signed in as mail is (the
//! token's `EWS.AccessAsUser.All`): the week's meetings with who is invited
//! and how they answered, and answering an invitation. Microsoft ends EWS
//! in Exchange Online in April 2027; the feed takes over then (see
//! `docs/OUTLOOK.md`).

use jiff::Timestamp;
use jiff::tz::TimeZone;
use secrecy::ExposeSecret;

use super::ics::{Window, description_markdown, teams_url};
use crate::domain::mail::Address;
use crate::domain::outlook::{
    Attendee, CalendarEvent, Colleague, ItemRef, Meeting, Response, Rsvp, Sharing, ShowAs,
};
use crate::mail::MailClient;

const URL: &str = "https://outlook.office365.com/EWS/Exchange.asmx";
const TYPES: &str = "http://schemas.microsoft.com/exchange/services/2006/types";

#[derive(Clone)]
pub struct Ews {
    mail: MailClient,
    http: reqwest::Client,
}

impl Ews {
    pub fn new(mail: MailClient, http: reqwest::Client) -> Self {
        Self { mail, http }
    }

    pub fn user(&self) -> &str {
        self.mail.user()
    }

    async fn call(&self, body: &str) -> Result<String, String> {
        let token = self.mail.token().await.map_err(|e| e.to_string())?;
        let envelope = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<soap:Envelope xmlns:soap="http://schemas.xmlsoap.org/soap/envelope/" xmlns:t="{TYPES}" xmlns:m="http://schemas.microsoft.com/exchange/services/2006/messages">
<soap:Header><t:RequestServerVersion Version="Exchange2016"/></soap:Header>
<soap:Body>{body}</soap:Body></soap:Envelope>"#
        );
        let response = self
            .http
            .post(URL)
            .bearer_auth(token.expose_secret())
            .header("Content-Type", "text/xml; charset=utf-8")
            .body(envelope)
            .send()
            .await
            .map_err(|e| format!("cannot reach Exchange: {e}"))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| format!("reading Exchange's answer: {e}"))?;
        tracing::trace!(%status, "EWS");
        if !status.is_success() {
            tracing::debug!(%status, "EWS answered with an error");
            return Err(match status.as_u16() {
                401 | 403 => format!(
                    "Exchange refused the calendar ({status}); EWS may be turned off for your organization"
                ),
                _ => fault(&text).unwrap_or_else(|| format!("Exchange answered {status}")),
            });
        }
        Ok(text)
    }

    /// The occurrences starting within `window`, in `tz`.
    pub async fn events(
        &self,
        window: Window,
        tz: &TimeZone,
    ) -> Result<Vec<CalendarEvent>, String> {
        self.folder_events("", window, tz).await
    }

    /// The people in the organization's directory `query` names. When the
    /// whole of it finds nobody, each of its words is looked up, so one
    /// misspelled name of two still finds them.
    pub async fn colleagues(&self, query: &str) -> Result<Vec<Colleague>, String> {
        let found = self.resolve(query).await?;
        let words: Vec<&str> = query
            .split_whitespace()
            .filter(|w| w.chars().count() > 2)
            .collect();
        if !found.is_empty() || query.split_whitespace().count() < 2 {
            return Ok(found);
        }
        let mut all: Vec<Colleague> = Vec::new();
        for found in futures::future::join_all(words.into_iter().map(|w| self.resolve(w))).await {
            for colleague in found? {
                if !all.iter().any(|c| c.person.email == colleague.person.email) {
                    all.push(colleague);
                }
            }
        }
        Ok(all)
    }

    async fn resolve(&self, name: &str) -> Result<Vec<Colleague>, String> {
        let answer = self
            .call(&format!(
                r#"<m:ResolveNames ReturnFullContactData="true" SearchScope="ActiveDirectory" ContactDataShape="Default"><m:UnresolvedEntry>{}</m:UnresolvedEntry></m:ResolveNames>"#,
                escape(name)
            ))
            .await?;
        resolutions(&answer)
    }

    /// A colleague's occurrences within `window`: their calendar when it is
    /// shared with me, else when they are busy.
    pub async fn colleague_events(
        &self,
        email: &str,
        window: Window,
        tz: &TimeZone,
    ) -> Result<(Vec<CalendarEvent>, Sharing), String> {
        let mailbox = format!(
            "<t:Mailbox><t:EmailAddress>{}</t:EmailAddress></t:Mailbox>",
            escape(email)
        );
        match self.folder_events(&mailbox, window, tz).await {
            Ok(mut events) => {
                for event in &mut events {
                    event.meeting.item = None;
                }
                Ok((events, Sharing::Full))
            }
            Err(error) => {
                tracing::debug!(%error, "a colleague's calendar is not shared; asking when they are busy");
                let events = self.busy_times(email, window, tz).await?;
                Ok((events, Sharing::FreeBusy))
            }
        }
    }

    async fn busy_times(
        &self,
        email: &str,
        window: Window,
        tz: &TimeZone,
    ) -> Result<Vec<CalendarEvent>, String> {
        let at = |date: jiff::civil::Date| {
            date.to_zoned_datetime(tz.clone())
                .map(|z| z.timestamp().strftime("%Y-%m-%dT%H:%M:%S").to_string())
                .map_err(|e| e.to_string())
        };
        // Asked for in UTC, so the answer's zoneless times are UTC too.
        // Exchange refuses a zone whose two switches fall on the same date.
        let switch = |month: u8| {
            format!(
                "<t:Bias>0</t:Bias><t:Time>02:00:00</t:Time><t:DayOrder>5</t:DayOrder><t:Month>{month}</t:Month><t:DayOfWeek>Sunday</t:DayOfWeek>"
            )
        };
        let answer = self
            .call(&format!(
                r#"<m:GetUserAvailabilityRequest><t:TimeZone><t:Bias>0</t:Bias><t:StandardTime>{}</t:StandardTime><t:DaylightTime>{}</t:DaylightTime></t:TimeZone><m:MailboxDataArray><t:MailboxData><t:Email><t:Address>{}</t:Address></t:Email><t:AttendeeType>Required</t:AttendeeType></t:MailboxData></m:MailboxDataArray><t:FreeBusyViewOptions><t:TimeWindow><t:StartTime>{}</t:StartTime><t:EndTime>{}</t:EndTime></t:TimeWindow><t:RequestedView>Detailed</t:RequestedView></t:FreeBusyViewOptions></m:GetUserAvailabilityRequest>"#,
                switch(10),
                switch(3),
                escape(email),
                at(window.start)?,
                at(window.end)?
            ))
            .await?;
        busy_events(&answer, tz)
    }

    /// The calendar of `mailbox` (a `Mailbox` element), mine when empty.
    async fn folder_events(
        &self,
        mailbox: &str,
        window: Window,
        tz: &TimeZone,
    ) -> Result<Vec<CalendarEvent>, String> {
        let at = |date: jiff::civil::Date| {
            date.to_zoned_datetime(tz.clone())
                .map(|z| z.timestamp().strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
                .map_err(|e| e.to_string())
        };
        let found = self
            .call(&format!(
                r#"<m:FindItem Traversal="Shallow"><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape></m:ItemShape><m:CalendarView StartDate="{}" EndDate="{}" MaxEntriesReturned="500"/><m:ParentFolderIds><t:DistinguishedFolderId Id="calendar">{mailbox}</t:DistinguishedFolderId></m:ParentFolderIds></m:FindItem>"#,
                at(window.start)?,
                at(window.end)?
            ))
            .await?;
        let ids = item_ids(&found)?;
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let ids: String = ids
            .iter()
            .map(|r| {
                format!(
                    r#"<t:ItemId Id="{}" ChangeKey="{}"/>"#,
                    escape(&r.id),
                    escape(&r.change_key)
                )
            })
            .collect();
        let items = self
            .call(&format!(
                r#"<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:BodyType>Text</t:BodyType><t:AdditionalProperties>{}</t:AdditionalProperties></m:ItemShape><m:ItemIds>{ids}</m:ItemIds></m:GetItem>"#,
                PROPERTIES
                    .iter()
                    .map(|p| format!(r#"<t:FieldURI FieldURI="{p}"/>"#))
                    .collect::<String>()
            ))
            .await?;
        calendar_items(&items, tz)
    }

    /// The item `id` as it is now: its change key moves with every update.
    pub async fn current(&self, id: &str) -> Result<ItemRef, String> {
        let found = self
            .call(&format!(
                r#"<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape></m:ItemShape><m:ItemIds><t:ItemId Id="{}"/></m:ItemIds></m:GetItem>"#,
                escape(id)
            ))
            .await?;
        item_ids(&found)?
            .into_iter()
            .next()
            .ok_or_else(|| "Exchange did not find that meeting".to_owned())
    }

    /// Answers the invitation `item`; with `series`, the whole series it is
    /// an occurrence of. The organizer gets the answer by mail, with `note`.
    pub async fn respond(
        &self,
        item: &ItemRef,
        rsvp: Rsvp,
        note: &str,
        series: bool,
    ) -> Result<(), String> {
        let target = if series {
            let found = self
                .call(&format!(
                    r#"<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape></m:ItemShape><m:ItemIds><t:RecurringMasterItemId OccurrenceId="{}" ChangeKey="{}"/></m:ItemIds></m:GetItem>"#,
                    escape(&item.id),
                    escape(&item.change_key)
                ))
                .await?;
            item_ids(&found)?
                .into_iter()
                .next()
                .ok_or("Exchange did not find the series")?
        } else {
            item.clone()
        };
        let body = if note.trim().is_empty() {
            String::new()
        } else {
            format!(r#"<t:Body BodyType="Text">{}</t:Body>"#, escape(note))
        };
        let element = rsvp.ews_element();
        let answer = self
            .call(&format!(
                r#"<m:CreateItem MessageDisposition="SendAndSaveCopy"><m:Items><t:{element}>{body}<t:ReferenceItemId Id="{}" ChangeKey="{}"/></t:{element}></m:Items></m:CreateItem>"#,
                escape(&target.id),
                escape(&target.change_key)
            ))
            .await?;
        check(&roxmltree::Document::parse(&answer).map_err(|e| e.to_string())?)
    }
}

const PROPERTIES: &[&str] = &[
    "item:Subject",
    "item:Body",
    "item:WebClientReadFormQueryString",
    "calendar:Start",
    "calendar:End",
    "calendar:IsAllDayEvent",
    "calendar:Location",
    "calendar:LegacyFreeBusyStatus",
    "calendar:IsCancelled",
    "calendar:MyResponseType",
    "calendar:Organizer",
    "calendar:RequiredAttendees",
    "calendar:OptionalAttendees",
    "calendar:CalendarItemType",
    "calendar:JoinOnlineMeetingUrl",
    "calendar:UID",
];

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn child<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

fn text_of(node: roxmltree::Node, name: &str) -> String {
    child(node, name)
        .and_then(|n| n.text())
        .unwrap_or_default()
        .to_owned()
}

/// A SOAP fault's message, when the answer is one.
fn fault(text: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(text).ok()?;
    doc.descendants()
        .find(|n| n.tag_name().name() == "faultstring")
        .and_then(|n| n.text())
        .map(|t| format!("Exchange: {t}"))
}

/// The first error among the response messages.
fn check(doc: &roxmltree::Document) -> Result<(), String> {
    for message in doc
        .descendants()
        .filter(|n| n.attribute("ResponseClass").is_some())
    {
        if message.attribute("ResponseClass") == Some("Error") {
            let text = text_of(message, "MessageText");
            let code = text_of(message, "ResponseCode");
            return Err(format!(
                "Exchange: {}",
                if text.is_empty() { code } else { text }
            ));
        }
    }
    Ok(())
}

fn item_ids(xml: &str) -> Result<Vec<ItemRef>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    check(&doc)?;
    Ok(doc
        .descendants()
        .filter(|n| n.tag_name().name() == "ItemId" && n.tag_name().namespace() == Some(TYPES))
        .filter_map(|n| {
            Some(ItemRef {
                id: n.attribute("Id")?.to_owned(),
                change_key: n.attribute("ChangeKey").unwrap_or_default().to_owned(),
            })
        })
        .collect())
}

/// Who a name search found, without the distribution lists. The mailbox's
/// own name can be an id, so the directory's display name goes first.
fn resolutions(xml: &str) -> Result<Vec<Colleague>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    if doc.descendants().any(|n| {
        n.tag_name().name() == "ResponseCode" && n.text() == Some("ErrorNameResolutionNoResults")
    }) {
        return Ok(vec![]);
    }
    check(&doc)?;
    Ok(doc
        .descendants()
        .filter(|n| n.tag_name().name() == "Resolution")
        .filter_map(|n| {
            let mailbox = child(n, "Mailbox")?;
            if text_of(mailbox, "MailboxType") != "Mailbox"
                || text_of(mailbox, "RoutingType") != "SMTP"
            {
                return None;
            }
            let contact = |name| child(n, "Contact").map_or_else(String::new, |c| text_of(c, name));
            let name = Some(contact("DisplayName"))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| text_of(mailbox, "Name"));
            let about: Vec<String> = [contact("JobTitle"), contact("Department")]
                .into_iter()
                .filter(|t| !t.trim().is_empty())
                .collect();
            Some(Colleague {
                person: Address {
                    name,
                    email: text_of(mailbox, "EmailAddress"),
                },
                about: about.join(", "),
            })
        })
        .collect())
}

/// The blocks of an availability answer whose times are in UTC.
fn busy_events(xml: &str, tz: &TimeZone) -> Result<Vec<CalendarEvent>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    check(&doc)?;
    let view = doc
        .descendants()
        .find(|n| n.tag_name().name() == "FreeBusyViewType")
        .and_then(|n| n.text());
    if matches!(view, None | Some("None")) {
        return Err("This calendar is not shared with you".to_owned());
    }
    let mut events = Vec::new();
    for (i, block) in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "CalendarEvent")
        .enumerate()
    {
        let time = |name: &str| {
            text_of(block, name)
                .parse::<jiff::civil::DateTime>()
                .ok()
                .and_then(|t| t.to_zoned_datetime(TimeZone::UTC).ok())
                .map(|t| t.with_time_zone(tz.clone()))
        };
        let (Some(start), Some(end)) = (time("StartTime"), time("EndTime")) else {
            tracing::debug!("a busy block without a start or end");
            continue;
        };
        let (status, label) = match text_of(block, "BusyType").as_str() {
            "Free" => (ShowAs::Free, "Free"),
            "Tentative" => (ShowAs::Tentative, "Tentative"),
            "OOF" => (ShowAs::OutOfOffice, "Out of office"),
            "WorkingElsewhere" => (ShowAs::Free, "Working elsewhere"),
            _ => (ShowAs::Busy, "Busy"),
        };
        let details = child(block, "CalendarEventDetails");
        let detail = |name| {
            details
                .map(|d| text_of(d, name))
                .filter(|t| !t.trim().is_empty())
        };
        let midnight = |t: &jiff::ZonedDateTime| t.time() == jiff::civil::Time::midnight();
        events.push(CalendarEvent {
            id: format!("busy:{}:{i}", start.timestamp()),
            subject: detail("Subject").unwrap_or_else(|| label.to_owned()),
            all_day: midnight(&start) && midnight(&end) && start < end,
            start,
            end,
            location: detail("Location"),
            status,
            cancelled: false,
            online_join_url: None,
            body: String::new(),
            web_link: None,
            meeting: Meeting::default(),
        });
    }
    Ok(events)
}

fn response(text: &str) -> Response {
    match text {
        "Organizer" => Response::Organizer,
        "Accept" => Response::Accepted,
        "Tentative" => Response::Tentative,
        "Decline" => Response::Declined,
        "NoResponseReceived" => Response::NotResponded,
        _ => Response::Unknown,
    }
}

/// A mailbox; one inside the organization may come with an Exchange address
/// instead of an email address, which is left out.
fn mailbox(node: roxmltree::Node) -> Option<Address> {
    let mailbox = child(node, "Mailbox")?;
    let email = if text_of(mailbox, "RoutingType") == "EX" {
        String::new()
    } else {
        text_of(mailbox, "EmailAddress")
    };
    Some(Address {
        name: text_of(mailbox, "Name"),
        email,
    })
}

fn attendees(item: roxmltree::Node, list: &str, required: bool) -> Vec<Attendee> {
    child(item, list)
        .map(|l| {
            l.children()
                .filter(|n| n.tag_name().name() == "Attendee")
                .filter_map(|a| {
                    Some(Attendee {
                        person: mailbox(a)?,
                        required,
                        response: response(&text_of(a, "ResponseType")),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn calendar_items(xml: &str, tz: &TimeZone) -> Result<Vec<CalendarEvent>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    check(&doc)?;
    let mut events = Vec::new();
    for item in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "CalendarItem")
    {
        let Some(id) = child(item, "ItemId") else {
            continue;
        };
        let time = |name: &str| {
            text_of(item, name)
                .parse::<Timestamp>()
                .ok()
                .map(|t| t.to_zoned_datetime(tz.clone()))
        };
        let (Some(start), Some(end)) = (time("Start"), time("End")) else {
            tracing::debug!("a calendar item without a start or end");
            continue;
        };
        let text = text_of(item, "Body");
        let join = Some(text_of(item, "JoinOnlineMeetingUrl"))
            .filter(|u| !u.is_empty())
            .or_else(|| teams_url(&text));
        let web_link = Some(text_of(item, "WebClientReadFormQueryString"))
            .filter(|l| l.starts_with("https://"));
        let organizer = child(item, "Organizer").and_then(mailbox);
        let mut attendees_all = attendees(item, "RequiredAttendees", true);
        attendees_all.extend(attendees(item, "OptionalAttendees", false));
        // Exchange lists the organizer among the attendees without an answer.
        if let Some(organizer) = &organizer {
            for attendee in &mut attendees_all {
                let same = if organizer.email.is_empty() || attendee.person.email.is_empty() {
                    attendee.person.name == organizer.name
                } else {
                    attendee.person.email.eq_ignore_ascii_case(&organizer.email)
                };
                if same {
                    attendee.response = Response::Organizer;
                }
            }
        }
        let item_ref = ItemRef {
            id: id.attribute("Id").unwrap_or_default().to_owned(),
            change_key: id.attribute("ChangeKey").unwrap_or_default().to_owned(),
        };
        let location = Some(text_of(item, "Location")).filter(|l| !l.trim().is_empty());
        events.push(CalendarEvent {
            id: item_ref.id.clone(),
            subject: text_of(item, "Subject"),
            start,
            end,
            all_day: text_of(item, "IsAllDayEvent") == "true",
            location,
            status: match text_of(item, "LegacyFreeBusyStatus").as_str() {
                "Free" => ShowAs::Free,
                "Tentative" => ShowAs::Tentative,
                "OOF" => ShowAs::OutOfOffice,
                _ => ShowAs::Busy,
            },
            cancelled: text_of(item, "IsCancelled") == "true",
            online_join_url: join,
            body: description_markdown(&text),
            web_link,
            meeting: Meeting {
                organizer,
                attendees: attendees_all,
                response: response(&text_of(item, "MyResponseType")),
                recurring: matches!(
                    text_of(item, "CalendarItemType").as_str(),
                    "Occurrence" | "Exception"
                ),
                item: Some(item_ref),
                uid: Some(text_of(item, "UID")).filter(|u| !u.is_empty()),
            },
        });
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body>
<m:GetItemResponse xmlns:m="http://schemas.microsoft.com/exchange/services/2006/messages" xmlns:t="http://schemas.microsoft.com/exchange/services/2006/types">
<m:ResponseMessages><m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items>
<t:CalendarItem><t:ItemId Id="AAMk1" ChangeKey="DwAA1"/><t:Subject>Sprint review</t:Subject>
<t:Body BodyType="Text">Demo of SHOP-142.
________________________________________________________________________________
Microsoft Teams meeting
Join: https://teams.microsoft.com/l/meetup-join/19%3a1
________________________________________________________________________________</t:Body>
<t:WebClientReadFormQueryString>https://outlook.office365.com/owa/?ItemID=AAMk1</t:WebClientReadFormQueryString>
<t:Start>2026-12-17T09:00:00Z</t:Start><t:End>2026-12-17T10:00:00Z</t:End><t:IsAllDayEvent>false</t:IsAllDayEvent>
<t:LegacyFreeBusyStatus>Tentative</t:LegacyFreeBusyStatus><t:Location>Room 2</t:Location><t:IsCancelled>false</t:IsCancelled>
<t:CalendarItemType>Occurrence</t:CalendarItemType><t:MyResponseType>NoResponseReceived</t:MyResponseType>
<t:Organizer><t:Mailbox><t:Name>Mila Peters</t:Name><t:EmailAddress>mila@acme.example</t:EmailAddress><t:RoutingType>SMTP</t:RoutingType></t:Mailbox></t:Organizer>
<t:RequiredAttendees><t:Attendee><t:Mailbox><t:Name>Mila Peters</t:Name><t:EmailAddress>MILA@acme.example</t:EmailAddress><t:RoutingType>SMTP</t:RoutingType></t:Mailbox><t:ResponseType>Unknown</t:ResponseType></t:Attendee>
<t:Attendee><t:Mailbox><t:Name>Robin Vos</t:Name><t:EmailAddress>robin@acme.example</t:EmailAddress><t:RoutingType>SMTP</t:RoutingType></t:Mailbox><t:ResponseType>NoResponseReceived</t:ResponseType></t:Attendee>
<t:Attendee><t:Mailbox><t:Name>Lars Smit</t:Name><t:EmailAddress>/O=ACME/OU=EXCHANGE/CN=LARS</t:EmailAddress><t:RoutingType>EX</t:RoutingType></t:Mailbox><t:ResponseType>Accept</t:ResponseType></t:Attendee></t:RequiredAttendees>
<t:OptionalAttendees><t:Attendee><t:Mailbox><t:Name>Sam de Wit</t:Name><t:EmailAddress>sam@acme.example</t:EmailAddress><t:RoutingType>SMTP</t:RoutingType></t:Mailbox><t:ResponseType>Decline</t:ResponseType></t:Attendee></t:OptionalAttendees>
</t:CalendarItem></m:Items></m:GetItemResponseMessage></m:ResponseMessages></m:GetItemResponse></s:Body></s:Envelope>"#;

    #[test]
    fn a_calendar_item_becomes_a_meeting_with_its_attendees_and_my_answer() {
        let events = calendar_items(ITEMS, &TimeZone::UTC).unwrap();
        let [event] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!(event.subject, "Sprint review");
        assert_eq!(event.start.hour(), 9);
        assert_eq!(event.location.as_deref(), Some("Room 2"));
        assert_eq!(event.status, ShowAs::Tentative);
        assert_eq!(
            event.online_join_url.as_deref(),
            Some("https://teams.microsoft.com/l/meetup-join/19%3a1")
        );
        assert!(
            !event.body.contains("teams.microsoft.com"),
            "{}",
            event.body
        );
        let meeting = &event.meeting;
        assert_eq!(meeting.response, Response::NotResponded);
        assert!(meeting.recurring);
        assert!(meeting.answerable());
        assert_eq!(meeting.organizer.as_ref().unwrap().name, "Mila Peters");
        let people: Vec<(&str, &str, bool, Response)> = meeting
            .attendees
            .iter()
            .map(|a| {
                (
                    a.person.name.as_str(),
                    a.person.email.as_str(),
                    a.required,
                    a.response,
                )
            })
            .collect();
        assert_eq!(
            people,
            [
                (
                    "Mila Peters",
                    "MILA@acme.example",
                    true,
                    Response::Organizer
                ),
                (
                    "Robin Vos",
                    "robin@acme.example",
                    true,
                    Response::NotResponded
                ),
                ("Lars Smit", "", true, Response::Accepted),
                ("Sam de Wit", "sam@acme.example", false, Response::Declined),
            ]
        );
        assert_eq!(meeting.item.as_ref().unwrap().change_key, "DwAA1");
    }

    #[test]
    fn a_name_search_gives_people_and_not_lists() {
        let entry = |name: &str, kind: &str, contact: &str| {
            format!(
                r#"<t:Resolution><t:Mailbox><t:Name>{name}</t:Name><t:EmailAddress>{name}@acme.example</t:EmailAddress><t:RoutingType>SMTP</t:RoutingType><t:MailboxType>{kind}</t:MailboxType></t:Mailbox>{contact}</t:Resolution>"#
            )
        };
        let xml = |class: &str, code: &str, entries: &str| {
            format!(
                r#"<r xmlns:m="m" xmlns:t="{TYPES}"><m:Message ResponseClass="{class}"><m:MessageText>x</m:MessageText><m:ResponseCode>{code}</m:ResponseCode>{entries}</m:Message></r>"#
            )
        };
        let entries = entry(
            "4da8",
            "Mailbox",
            "<t:Contact><t:DisplayName>Mila Peters</t:DisplayName><t:Department>Shop</t:Department><t:JobTitle>Engineer</t:JobTitle></t:Contact>",
        ) + &entry("all", "PublicDL", "");
        let found = resolutions(&xml(
            "Warning",
            "ErrorNameResolutionMultipleResults",
            &entries,
        ))
        .unwrap();
        let [mila] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert_eq!(mila.person.full(), "Mila Peters <4da8@acme.example>");
        assert_eq!(mila.about, "Engineer, Shop");

        let none = xml("Error", "ErrorNameResolutionNoResults", "");
        assert_eq!(resolutions(&none), Ok(vec![]));
        assert!(resolutions(&xml("Error", "ErrorAccessDenied", "")).is_err());
    }

    #[test]
    fn busy_times_become_events_in_the_local_zone() {
        let xml = r#"<r xmlns:m="m" xmlns:t="t"><m:ResponseMessage ResponseClass="Success"/><m:FreeBusyView><t:FreeBusyViewType>Detailed</t:FreeBusyViewType><t:CalendarEventArray>
<t:CalendarEvent><t:StartTime>2026-12-07T08:30:00</t:StartTime><t:EndTime>2026-12-07T09:00:00</t:EndTime><t:BusyType>Busy</t:BusyType></t:CalendarEvent>
<t:CalendarEvent><t:StartTime>2026-12-08T10:00:00</t:StartTime><t:EndTime>2026-12-08T11:00:00</t:EndTime><t:BusyType>Tentative</t:BusyType><t:CalendarEventDetails><t:Subject>Refinement</t:Subject><t:Location>Room 2</t:Location></t:CalendarEventDetails></t:CalendarEvent>
<t:CalendarEvent><t:StartTime>2026-12-08T23:00:00</t:StartTime><t:EndTime>2026-12-09T23:00:00</t:EndTime><t:BusyType>OOF</t:BusyType></t:CalendarEvent>
</t:CalendarEventArray></m:FreeBusyView></r>"#;
        let tz = TimeZone::get("Europe/Amsterdam").unwrap();
        let events = busy_events(xml, &tz).unwrap();
        let rows: Vec<(&str, String, ShowAs)> = events
            .iter()
            .map(|e| (e.subject.as_str(), e.time_range(), e.status))
            .collect();
        assert_eq!(
            rows,
            [
                ("Busy", "9:30 - 10:00".to_owned(), ShowAs::Busy),
                ("Refinement", "11:00 - 12:00".to_owned(), ShowAs::Tentative),
                ("Out of office", "all day".to_owned(), ShowAs::OutOfOffice),
            ]
        );
        assert_eq!(events[1].location.as_deref(), Some("Room 2"));

        let hidden = xml.replace(">Detailed<", ">None<");
        assert!(busy_events(&hidden, &tz).is_err());
    }

    #[test]
    fn an_error_message_is_the_error() {
        let xml = r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><m:CreateItemResponse xmlns:m="http://schemas.microsoft.com/exchange/services/2006/messages"><m:ResponseMessages><m:CreateItemResponseMessage ResponseClass="Error"><m:MessageText>The meeting request is out of date.</m:MessageText><m:ResponseCode>ErrorIrresolvableConflict</m:ResponseCode></m:CreateItemResponseMessage></m:ResponseMessages></m:CreateItemResponse></s:Body></s:Envelope>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        assert_eq!(
            check(&doc),
            Err("Exchange: The meeting request is out of date.".to_owned())
        );
        assert_eq!(escape(r#"a<b & "c""#), "a&lt;b &amp; &quot;c&quot;");
    }
}
