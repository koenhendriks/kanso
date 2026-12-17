//! `kanso outlook`: store the feed, list the week's meetings and answer
//! invitations, for people and (with `--json`) for Claude.

use color_eyre::Result;
use color_eyre::eyre::eyre;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use super::{OutlookClient, Window, shift_days};
use crate::cli::{OutlookCommand, RsvpArg};
use crate::config;
use crate::domain::outlook::{CalendarEvent, Rsvp, group_by_day};
use crate::paths::Paths;

fn client(paths: &Paths) -> Result<OutlookClient> {
    let config = config::load(&paths.config)?;
    match super::client(&config.outlook, &config.mail) {
        Ok(Some(client)) => Ok(client),
        Ok(None) => Err(eyre!(
            "Outlook is off, or has neither a mail sign-in (kanso mail login) nor a feed (kanso outlook login)"
        )),
        Err(err) => Err(eyre!(err)),
    }
}

pub async fn run(paths: &Paths, command: OutlookCommand) -> Result<()> {
    match command {
        OutlookCommand::Login { .. } => unreachable!("handled in main"),
        OutlookCommand::Events {
            week,
            weeks,
            full,
            json,
        } => {
            let client = client(paths)?;
            let tz = TimeZone::system();
            let day = match week {
                Some(text) => text
                    .parse::<jiff::civil::Date>()
                    .map_err(|e| eyre!("--week {text}: {e}"))?,
                None => jiff::Timestamp::now().to_zoned_datetime(tz.clone()).date(),
            };
            let mut events = Vec::new();
            let mut window = Window::week_of(day);
            for _ in 0..weeks.max(1) {
                events.extend(
                    client
                        .fetch_events(window, &tz)
                        .await
                        .map_err(|e| eyre!(e.to_string()))?,
                );
                window = Window::week_of(shift_days(window.start, 7));
            }
            events.sort_by(|a, b| a.start.cmp(&b.start));
            if json {
                let list: Vec<Value> = events.iter().map(|e| to_json(e, full)).collect();
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                print(&client, &events, full);
            }
            Ok(())
        }
        OutlookCommand::Respond {
            id,
            answer,
            note,
            series,
        } => {
            let rsvp = match answer {
                RsvpArg::Accept => Rsvp::Accept,
                RsvpArg::Tentative => Rsvp::Tentative,
                RsvpArg::Decline => Rsvp::Decline,
            };
            client(paths)?
                .respond_to(&id, rsvp, note.as_deref().unwrap_or_default(), series)
                .await
                .map_err(|e| eyre!(e.to_string()))?;
            tracing::info!(answer = rsvp.label(), series, "meeting answered");
            println!(
                "{}{}.",
                rsvp.done(),
                if series { " the series" } else { "" }
            );
            Ok(())
        }
    }
}

fn to_json(e: &CalendarEvent, full: bool) -> Value {
    let person = |a: &crate::domain::mail::Address| json!({"name": a.name, "email": a.email});
    let mut value = json!({
        "id": e.meeting.item.as_ref().map(|i| i.id.clone()),
        "subject": e.subject,
        "start": e.start.to_string(),
        "end": e.end.to_string(),
        "all_day": e.all_day,
        "location": e.location,
        "show_as": e.status.label(),
        "cancelled": e.cancelled,
        "online": e.online_join_url.is_some(),
        "organizer": e.meeting.organizer.as_ref().map(person),
        "my_response": e.meeting.response.label(),
        "can_respond": e.meeting.answerable(),
        "recurring": e.meeting.recurring,
        "attendees": e.meeting.attendees.iter().map(|a| json!({
            "name": a.person.name,
            "email": a.person.email,
            "required": a.required,
            "response": a.response.label(),
        })).collect::<Vec<_>>(),
    });
    if full {
        value["description"] = json!(e.body);
    }
    value
}

fn print(client: &OutlookClient, events: &[CalendarEvent], full: bool) {
    match client.exchange_user() {
        Some(user) => println!(
            "Calendar of {user}, over Exchange ({} events)",
            events.len()
        ),
        None => println!("Calendar feed ({} events)", events.len()),
    }
    for (day, items) in group_by_day(events) {
        println!("\n{}", day.strftime("%a %b %d"));
        for e in items {
            let status = match e.status {
                crate::domain::outlook::ShowAs::Busy => String::new(),
                other => format!(" [{}]", other.label()),
            };
            let online = if e.online_join_url.is_some() {
                " (online)"
            } else {
                ""
            };
            let answer = match e.meeting.response.label() {
                "" => String::new(),
                label => format!(", {label}"),
            };
            let people = match e.meeting.attendees.len() {
                0 => String::new(),
                n => format!(", {n} invited"),
            };
            println!(
                "  {:>13}  {}{status}{online}{answer}{people}",
                e.time_range(),
                e.subject
            );
            if full && !e.body.trim().is_empty() {
                for line in e.body.lines() {
                    println!("                 {line}");
                }
            }
        }
    }
}
