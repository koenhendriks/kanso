//! The daily summary on the Dashboard: when it is written, what Claude is
//! shown to write it, and its answer coming back. `Cmd::GenerateSummary`
//! runs `claude -p` (see `Executor`), after fetching the unread Slack
//! messages the snapshot names.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Instant;

use jiff::ZonedDateTime as Zoned;
use jiff::civil::Date;

use super::cmd::Cmd;
use super::dashboard::Subject;
use super::keymap::Action;
use super::state::{DashboardPane, Notice, State, Summary, SummaryRun};
use crate::domain::StatusCategory;
use crate::domain::summary::{DailySummary, Focus};

/// Not before this hour on its own, so a Kanso left running overnight does
/// not write the day's summary at midnight from yesterday's state.
const EARLIEST_HOUR: i8 = 5;
/// Ticks (`SummaryEvent::Tick`, every 30 s) after the start before it is
/// written on its own: the other services have loaded by then.
const SETTLED_TICKS: u32 = 2;
const MAX_LISTED: usize = 20;
/// Slack conversations whose unread messages are fetched for it.
pub const MAX_SLACK: usize = 8;
/// Unread messages kept per Slack conversation.
pub const MAX_SLACK_MESSAGES: usize = 8;
/// Inbox conversations shown to it: read ones too, since a mail asking
/// for something stays a task after it is opened, until it is archived.
const MAX_MAIL: usize = 40;
/// How far back read mail in the inbox still counts.
const MAIL_DAYS: i64 = 14;
/// A message this large carries attachments: its text is not fetched.
const MAX_MAIL_BYTES: u32 = 1 << 20;
/// Characters kept of a mail's text.
const MAIL_EXCERPT: usize = 500;

/// A Slack conversation with unread direct messages or mentions, whose
/// messages after `last_read` the summary reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackAsk {
    pub id: String,
    pub label: String,
    pub last_read: Option<String>,
    pub mentions: u32,
}

/// An inbox conversation the summary lists, and the message whose text it
/// fetches (`None` when too large to fetch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailAsk {
    pub line: String,
    pub uid: Option<u32>,
}

/// What `Cmd::GenerateSummary` needs: the prompt's variables, the snapshot
/// of everything but Slack and mail, and what to fetch to finish it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub day: Date,
    pub vars: Vec<(String, String)>,
    pub snapshot: String,
    /// `None` while Slack is off.
    pub slack: Option<Vec<SlackAsk>>,
    /// Slack user ids to names, for the messages' authors.
    pub names: HashMap<String, String>,
    /// `None` while mail is off.
    pub mail: Option<Vec<MailAsk>>,
}

/// Every 30 seconds: writes today's summary once the day has one due.
pub fn tick(state: &mut State, now: &Zoned) -> Vec<Cmd> {
    let Summary::On(on) = &mut state.summary else {
        return vec![];
    };
    on.ticks = on.ticks.saturating_add(1);
    if !due(state, now) {
        return vec![];
    }
    tracing::info!("writing today's summary");
    start(state, now, false)
}

/// Today has no summary yet, none was tried today, Jira has synced and the
/// rest had time to load.
fn due(state: &State, now: &Zoned) -> bool {
    let Summary::On(on) = &state.summary else {
        return false;
    };
    let today = now.date();
    !matches!(on.run, SummaryRun::Generating { .. })
        && on.shown.as_ref().is_none_or(|s| s.day != today)
        && on.tried != Some(today)
        && now.hour() >= EARLIEST_HOUR
        && on.ticks >= SETTLED_TICKS
        && state.sync.last_ok.is_some()
}

/// `S` on the Dashboard, and the palette: today's summary written again.
pub fn regenerate(state: &mut State) -> Vec<Cmd> {
    let message = match &state.summary {
        Summary::Off => "The daily summary is off: turn it on in Settings",
        Summary::On(on) if matches!(on.run, SummaryRun::Generating { .. }) => {
            "Today's summary is being written"
        }
        Summary::On(_) => {
            tracing::info!("writing today's summary again");
            return start(state, &Zoned::now(), true);
        }
    };
    state.notice = Some(Notice::info(message));
    vec![]
}

fn start(state: &mut State, now: &Zoned, asked: bool) -> Vec<Cmd> {
    let job = job(state, now);
    let Summary::On(on) = &mut state.summary else {
        return vec![];
    };
    on.run = SummaryRun::Generating {
        since: Instant::now(),
        asked,
    };
    on.tried = Some(now.date());
    state.dirty = true;
    vec![Cmd::GenerateSummary(Box::new(job))]
}

/// Claude's answer, or why there is none.
pub fn done(state: &mut State, result: Result<Box<DailySummary>, String>) -> Vec<Cmd> {
    let Summary::On(on) = &mut state.summary else {
        tracing::debug!("a summary came back while it is off");
        return vec![];
    };
    let asked = matches!(on.run, SummaryRun::Generating { asked: true, .. });
    match result {
        Ok(summary) => {
            tracing::info!(model = %summary.model, items = summary.focus.len(), "today's summary written");
            on.shown = Some((*summary).clone());
            on.run = SummaryRun::Idle;
            if asked {
                state.notice = Some(Notice::info("Today's summary is written"));
            }
            vec![Cmd::SaveSummary(summary)]
        }
        Err(error) => {
            on.run = SummaryRun::Failed(error.clone());
            if asked {
                state.notice = Some(Notice::error(format!(
                    "Could not write today's summary: {error}"
                )));
            }
            vec![]
        }
    }
}

/// `z` on the Dashboard: the summary down to its headline, or back.
pub fn fold(state: &mut State) -> Vec<Cmd> {
    let Summary::On(on) = &mut state.summary else {
        state.notice = Some(Notice::info(
            "The daily summary is off: turn it on in Settings",
        ));
        return vec![];
    };
    on.folded = !on.folded;
    state.lane_prefs.summary_folded = on.folded;
    if on.folded {
        state.dashboard.pane = DashboardPane::List;
    }
    vec![Cmd::SaveLanePrefs(state.lane_prefs.clone())]
}

/// What a reference in the summary opens: a ticket key, or a merge request
/// Kanso knows. People, channels and times open nothing.
pub fn subject_of(state: &State, reference: &str) -> Option<Subject> {
    let reference = reference.trim();
    if reference.contains('!') {
        return state.gitlab.find(reference).map(Subject::Mr);
    }
    match crate::domain::link::keys_in(reference).as_slice() {
        [key] if key.0 == reference => Some(Subject::Ticket(key.clone())),
        _ => None,
    }
}

/// What a reference opens: a ticket or merge request, as on the list, or a
/// conversation in the inbox, by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Item(Subject),
    Mail(String),
}

fn pick_of(state: &State, focus: &Focus, reference: &str) -> Option<Pick> {
    subject_of(state, reference)
        .map(Pick::Item)
        .or_else(|| mail_of(state, focus, reference).map(Pick::Mail))
}

/// The inbox conversation a mail sender in the summary stands for: one
/// from that sender (by name, address, or both as the snapshot writes
/// them), the one whose subject shares most words with the focus item when
/// the sender has several, the newest of those.
fn mail_of(state: &State, focus: &Focus, reference: &str) -> Option<String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return None;
    }
    let is = |a: &crate::domain::mail::Address| {
        reference.eq_ignore_ascii_case(a.label())
            || reference.eq_ignore_ascii_case(&a.email)
            || reference.eq_ignore_ascii_case(&format!("{} <{}>", a.label(), a.email))
    };
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 4)
            .map(str::to_lowercase)
            .collect()
    };
    let about = words(&format!("{} {}", focus.title, focus.why));
    let mut best: Option<(usize, &str)> = None;
    // Newest first, so a tie keeps the newest.
    for c in super::mail_view::rows_unfiltered(state) {
        if !c.messages.iter().any(|m| is(&m.from)) {
            continue;
        }
        let subject = words(&c.latest().subject);
        let shared = about.iter().filter(|w| subject.contains(w)).count();
        if best.is_none_or(|(most, _)| shared > most) {
            best = Some((shared, c.id));
        }
    }
    best.map(|(_, id)| id.to_owned())
}

/// The summary's references that open something, in reading order:
/// `(item, reference, pick)`. None while it is folded.
pub fn picks(state: &State) -> Vec<(usize, usize, Pick)> {
    let Some(summary) = state
        .summary
        .on()
        .filter(|on| !on.folded)
        .and_then(|on| on.shown.as_ref())
    else {
        return Vec::new();
    };
    summary
        .focus
        .iter()
        .enumerate()
        .flat_map(|(item, focus)| {
            focus
                .refs
                .iter()
                .enumerate()
                .filter_map(move |(at, text)| pick_of(state, focus, text).map(|p| (item, at, p)))
        })
        .collect()
}

/// The pick at `(item, reference)`, else the next one, else the last.
fn nearest(picks: &[(usize, usize, Pick)], item: usize, reference: usize) -> Option<usize> {
    if picks.is_empty() {
        return None;
    }
    let at = picks
        .iter()
        .position(|(i, r, _)| (*i, *r) >= (item, reference));
    Some(at.unwrap_or(picks.len() - 1))
}

/// The selected reference, `(item, reference)`, while the summary has the keys.
pub fn cursor(state: &State) -> Option<(usize, usize)> {
    let DashboardPane::Summary { item, reference } = state.dashboard.pane else {
        return None;
    };
    let picks = picks(state);
    nearest(&picks, item, reference).map(|at| (picks[at].0, picks[at].1))
}

/// What the selected reference opens, while the summary has the keys.
pub fn picked(state: &State) -> Option<Pick> {
    let DashboardPane::Summary { item, reference } = state.dashboard.pane else {
        return None;
    };
    let mut picks = picks(state);
    nearest(&picks, item, reference).map(|at| picks.swap_remove(at).2)
}

/// `Tab`: the keys to the summary's references, or back to the list.
pub fn focus(state: &mut State) -> Vec<Cmd> {
    if matches!(state.dashboard.pane, DashboardPane::Summary { .. }) {
        state.dashboard.pane = DashboardPane::List;
        return vec![];
    }
    match picks(state).first() {
        Some((item, reference, _)) => {
            state.dashboard.pane = DashboardPane::Summary {
                item: *item,
                reference: *reference,
            };
        }
        None => {
            let why = match state.summary.on() {
                None => "The daily summary is off: turn it on in Settings",
                Some(on) if on.folded => "The summary is folded: z unfolds it",
                Some(_) => "Nothing in the summary to open",
            };
            state.notice = Some(Notice::info(why));
        }
    }
    vec![]
}

/// Moving between the summary's references (up and down between its focus
/// items, left and right along one's references), and `esc` back to the list,
/// while it has the keys; `None` for the rest, which act on the selected
/// reference as they do on the list's entry (`dashboard::selected`).
pub fn key(state: &mut State, action: Action) -> Option<Vec<Cmd>> {
    let DashboardPane::Summary { item, reference } = state.dashboard.pane else {
        return None;
    };
    let picks = picks(state);
    let Some(at) = nearest(&picks, item, reference) else {
        state.dashboard.pane = DashboardPane::List;
        return None;
    };
    let last = picks.len() - 1;
    let item = picks[at].0;
    // Each focus item is a row and its references the columns: up and down
    // go to the nearest item with something to open, in the same column
    // as far as it has one.
    let column = picks[..at].iter().filter(|(i, _, _)| *i == item).count();
    let in_item = |item: usize| {
        let row: Vec<usize> = (0..picks.len()).filter(|&p| picks[p].0 == item).collect();
        row[column.min(row.len() - 1)]
    };
    let to = match action {
        Action::Down | Action::HalfPageDown => picks[at..]
            .iter()
            .find(|(i, _, _)| *i > item)
            .map_or(at, |(i, _, _)| in_item(*i)),
        Action::Up | Action::HalfPageUp => picks[..at]
            .iter()
            .rev()
            .find(|(i, _, _)| *i < item)
            .map_or(at, |(i, _, _)| in_item(*i)),
        Action::Right if at < last && picks[at + 1].0 == item => at + 1,
        Action::Left if at > 0 && picks[at - 1].0 == item => at - 1,
        Action::Right | Action::Left => at,
        Action::Top => in_item(picks[0].0),
        Action::Bottom => in_item(picks[last].0),
        Action::Back => {
            state.dashboard.pane = DashboardPane::List;
            return Some(vec![]);
        }
        Action::Open => match &picks[at].2 {
            Pick::Mail(id) => {
                return Some(super::mail_view::from_palette(
                    state,
                    id,
                    super::palette::Do::Open,
                ));
            }
            Pick::Item(_) => return None,
        },
        _ => return None,
    };
    state.dashboard.pane = DashboardPane::Summary {
        item: picks[to].0,
        reference: picks[to].1,
    };
    Some(vec![])
}

fn job(state: &State, now: &Zoned) -> Job {
    let user = state
        .me
        .as_ref()
        .map(|me| me.display_name.clone())
        .unwrap_or_else(|| "a developer".to_owned());
    let vars = vec![
        ("user".to_owned(), user),
        ("today".to_owned(), now.strftime("%A %-d %B %Y").to_string()),
        ("now".to_owned(), now.strftime("%H:%M").to_string()),
    ];
    let (slack, names) = match state.slack.on() {
        Some(_) => {
            let (asks, names) = slack_asks(state);
            (Some(asks), names)
        }
        None => (None, HashMap::new()),
    };
    Job {
        day: now.date(),
        vars,
        snapshot: snapshot(state, now),
        slack,
        names,
        mail: state.mail.on().map(|_| mail_asks(state, now)),
    }
}

/// What Kanso knows right now, as Markdown for Claude: what the Dashboard
/// lists and why, my tickets, my merge requests and reviews, and the
/// calendar. Slack and mail follow from `slack_section` and `mail_section`,
/// once fetched.
pub fn snapshot(state: &State, now: &Zoned) -> String {
    let mut out = String::new();

    let _ = writeln!(out, "## Needs me now (the Dashboard, with why)");
    let entries = super::dashboard::entries(state);
    if entries.is_empty() {
        let _ = writeln!(out, "Nothing.");
    }
    for entry in entries.iter().take(MAX_LISTED * 2) {
        let what = match &entry.subject {
            super::dashboard::Subject::Ticket(key) => match state.issue(key) {
                Some(issue) => format!("{key} \"{}\"", issue.summary),
                None => key.0.clone(),
            },
            super::dashboard::Subject::Mr(id) => match state.gitlab.get(id) {
                Some(mr) => format!("{id} \"{}\" by {}", mr.title, mr.author.name),
                None => id.0.clone(),
            },
        };
        let why: Vec<String> = entry.reasons.iter().map(|r| r.text()).collect();
        let _ = writeln!(
            out,
            "- {}: {what}: {}",
            entry.section.title(),
            why.join(", ")
        );
    }

    let _ = writeln!(out, "\n## My tickets (assigned to me, not done)");
    let mut mine: Vec<&crate::domain::Issue> = state
        .issues
        .values()
        .filter(|issue| {
            issue.status.category != StatusCategory::Done
                && issue
                    .assignee
                    .as_ref()
                    .zip(state.me.as_ref())
                    .is_some_and(|(a, me)| a.account_id == me.account_id)
        })
        .collect();
    mine.sort_by_key(|issue| {
        (
            issue.status.category != StatusCategory::InProgress,
            issue.rank,
        )
    });
    if mine.is_empty() {
        let _ = writeln!(out, "None.");
    }
    for issue in mine.iter().take(MAX_LISTED) {
        let mut tags = vec![issue.issue_type.clone()];
        tags.extend(issue.priority.clone());
        tags.push(issue.status.name.clone());
        let sprint = issue
            .sprint
            .as_ref()
            .map(|s| format!(" (sprint {})", s.name))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "- {} [{}] {}{sprint}",
            issue.key,
            tags.join(", "),
            issue.summary
        );
    }

    if state.gitlab.enabled {
        let [authored, waiting, ..] = state.gitlab.my_lists();
        let _ = writeln!(out, "\n## My open merge requests");
        if authored.is_empty() {
            let _ = writeln!(out, "None.");
        }
        for mr in authored.iter().take(MAX_LISTED) {
            let _ = writeln!(out, "- {} \"{}\" [{}]", mr.id, mr.title, mr_state(mr));
        }
        let _ = writeln!(out, "\n## Merge requests waiting for my review");
        if waiting.is_empty() {
            let _ = writeln!(out, "None.");
        }
        for mr in waiting.iter().take(MAX_LISTED) {
            let _ = writeln!(
                out,
                "- {} \"{}\" by {} [{}]",
                mr.id,
                mr.title,
                mr.author.name,
                mr_state(mr)
            );
        }
    }

    if let Some(events) = super::outlook_view::this_weeks_events(state) {
        let _ = writeln!(
            out,
            "\n## Calendar today (it is {} now)",
            now.strftime("%H:%M")
        );
        let today: Vec<_> = events.iter().filter(|e| e.day() == now.date()).collect();
        if today.is_empty() {
            let _ = writeln!(out, "No meetings.");
        }
        for e in today {
            let mut about = Vec::new();
            if e.cancelled {
                about.push("cancelled".to_owned());
            }
            about.extend(e.location.clone().filter(|l| !l.is_empty()));
            if e.online_join_url.is_some() {
                about.push("online".to_owned());
            }
            if let Some(organizer) = &e.meeting.organizer {
                about.push(format!("organizer {}", organizer.label()));
            }
            let answer = e.meeting.response.label();
            if !answer.is_empty() {
                about.push(format!("my answer: {answer}"));
            }
            let _ = writeln!(
                out,
                "- {} {} ({})",
                e.time_range(),
                e.subject,
                about.join("; ")
            );
        }
    }
    out
}

fn mr_state(mr: &crate::domain::MergeRequest) -> String {
    let mut tags = Vec::new();
    if mr.draft {
        tags.push("draft".to_owned());
    }
    if let Some(pipeline) = &mr.pipeline {
        tags.push(format!(
            "pipeline {}",
            format!("{pipeline:?}").to_lowercase()
        ));
    }
    if mr.conflicts {
        tags.push("conflicts".to_owned());
    }
    if mr.unresolved_threads > 0 {
        tags.push(format!("{} unresolved threads", mr.unresolved_threads));
    }
    if mr.approved {
        tags.push("approved".to_owned());
    } else if mr.approvals_left > 0 {
        tags.push(format!("{} approvals left", mr.approvals_left));
    }
    tags.join(", ")
}

/// The inbox's conversations, newest first: the unread and flagged ones,
/// and the rest of the last `MAIL_DAYS` days.
pub fn mail_asks(state: &State, now: &Zoned) -> Vec<MailAsk> {
    let Some(on) = state.mail.on() else {
        return vec![];
    };
    let since = now.timestamp() - jiff::SignedDuration::from_hours(24 * MAIL_DAYS);
    let mine = |a: &crate::domain::mail::Address| a.email.eq_ignore_ascii_case(&on.user);
    super::mail_view::rows_unfiltered(state)
        .iter()
        .filter(|c| c.unread() > 0 || c.flagged() || c.latest().date.is_some_and(|d| d >= since))
        .take(MAX_MAIL)
        .map(|c| {
            let m = c.latest();
            let when = m
                .date
                .map(|at| {
                    at.to_zoned_datetime(now.time_zone().clone())
                        .strftime("%a %-d %b %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            let mut marks = Vec::new();
            match c.unread() {
                0 => marks.push("read".to_owned()),
                n => marks.push(format!("{n} unread")),
            }
            if c.flagged() {
                marks.push("flagged".to_owned());
            }
            if mine(&m.from) {
                marks.push("last message is mine".to_owned());
            } else if c.messages.iter().any(|m| m.answered) {
                marks.push("I replied".to_owned());
            }
            if c.messages.len() > 1 {
                marks.push(format!("{} messages", c.messages.len()));
            }
            MailAsk {
                line: format!(
                    "{when} · {} <{}> · {} ({})",
                    m.from.label(),
                    m.from.email,
                    m.subject,
                    marks.join(", ")
                ),
                uid: (m.size <= MAX_MAIL_BYTES).then_some(m.uid),
            }
        })
        .collect()
}

/// The mail part of the snapshot: each conversation with the start of its
/// latest message's text, as fetched by uid.
pub fn mail_section(asks: &[MailAsk], texts: &HashMap<u32, String>) -> String {
    let mut out = format!(
        "\n## Mail in the inbox (unread, flagged, or from the last {MAIL_DAYS} days; newest first)\n"
    );
    if asks.is_empty() {
        out.push_str("Nothing.\n");
    }
    for ask in asks {
        let _ = writeln!(out, "- {}", ask.line);
        let Some(text) = ask.uid.and_then(|uid| texts.get(&uid)) else {
            continue;
        };
        // Newsletters pad their preview line with invisible characters.
        let text: String = crate::domain::mail::strip_quoted(text)
            .chars()
            .filter(|c| {
                !matches!(
                    c,
                    '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{034f}' | '\u{00ad}'
                )
            })
            .collect();
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        let mut excerpt: String = text.chars().take(MAIL_EXCERPT).collect();
        if excerpt.len() < text.len() {
            excerpt.push('…');
        }
        let _ = writeln!(out, "  > {excerpt}");
    }
    out
}

/// Conversations with unread direct messages or mentions, most first, and
/// the names of Slack's users.
fn slack_asks(state: &State) -> (Vec<SlackAsk>, HashMap<String, String>) {
    let Some(on) = state.slack.on() else {
        return (vec![], HashMap::new());
    };
    let super::state::Loadable::Ready(directory) = &on.directory else {
        return (vec![], HashMap::new());
    };
    let mut asks: Vec<SlackAsk> = on
        .activity
        .iter()
        .filter(|(_, activity)| activity.mentions > 0)
        .filter_map(|(id, activity)| {
            let conversation = directory.conversations.iter().find(|c| c.id == *id)?;
            Some(SlackAsk {
                id: id.clone(),
                label: directory.label(conversation),
                last_read: activity.last_read.clone(),
                mentions: activity.mentions,
            })
        })
        .collect();
    asks.sort_by(|a, b| b.mentions.cmp(&a.mentions).then(a.label.cmp(&b.label)));
    asks.truncate(MAX_SLACK);
    let names = directory
        .users
        .iter()
        .map(|u| (u.id.clone(), u.label().to_owned()))
        .collect();
    (asks, names)
}

/// The Slack part of the snapshot: each conversation's unread messages,
/// oldest first, as fetched (`None` when that failed).
pub fn slack_section(
    asks: &[SlackAsk],
    fetched: &[Option<Vec<crate::domain::slack::Message>>],
    names: &HashMap<String, String>,
) -> String {
    use crate::domain::slack::{Author, time_of};

    let mut out = String::from("\n## Slack: unread direct messages and mentions\n");
    if asks.is_empty() {
        out.push_str("Nothing.\n");
    }
    for (ask, messages) in asks.iter().zip(fetched) {
        let _ = writeln!(out, "### {} ({} for me)", ask.label, ask.mentions);
        let Some(messages) = messages else {
            out.push_str("(could not be read)\n");
            continue;
        };
        let mut unread: Vec<_> = messages
            .iter()
            .filter(|m| {
                ask.last_read
                    .as_deref()
                    .is_none_or(|read| time_of(&m.ts) > time_of(read))
            })
            .collect();
        unread.sort_by_key(|m| time_of(&m.ts));
        let skip = unread.len().saturating_sub(MAX_SLACK_MESSAGES);
        for m in unread.into_iter().skip(skip) {
            let who = match &m.author {
                Author::User(id) => names.get(id).cloned().unwrap_or_else(|| id.clone()),
                Author::Bot(name) => name.clone(),
            };
            let text: String = m.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let text: String = text.chars().take(400).collect();
            let _ = writeln!(out, "- {who}: {text}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::SummaryOn;
    use crate::domain::slack::{Author, Message};
    use crate::domain::summary::{Answer, Focus, Priority};
    use jiff::tz::TimeZone;

    fn at(hour: i8) -> Zoned {
        jiff::civil::date(2026, 6, 3)
            .at(hour, 0, 0, 0)
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap()
    }

    fn written(day: Date) -> Box<DailySummary> {
        let answer = Answer {
            headline: "A quiet day.".into(),
            focus: vec![Focus {
                priority: Priority::High,
                kind: None,
                title: "Review the export".into(),
                why: String::new(),
                refs: vec!["storefront!482".into()],
            }],
            meetings: vec![],
            later: vec![],
        };
        Box::new(DailySummary::new(
            day,
            jiff::Timestamp::UNIX_EPOCH,
            "claude-opus-5-5".into(),
            answer,
        ))
    }

    #[test]
    fn the_snapshot_holds_what_needs_me_my_work_mail_and_the_calendar() {
        let now = jiff::Timestamp::now();
        let state = crate::demo::state(now);
        let text = snapshot(&state, &now.to_zoned_datetime(TimeZone::system()));
        for heading in [
            "## Needs me now",
            "## My tickets",
            "## My open merge requests",
            "## Merge requests waiting for my review",
            "## Calendar today",
        ] {
            assert!(text.contains(heading), "{heading} in:\n{text}");
        }
        assert!(text.contains("SHOP-150"), "{text}");
        assert!(text.contains("storefront!"), "{text}");
        let mail = mail_section(
            &mail_asks(&state, &now.to_zoned_datetime(TimeZone::system())),
            &HashMap::new(),
        );
        assert!(mail.contains("## Mail in the inbox"), "{mail}");
    }

    #[test]
    fn mail_asking_for_something_counts_after_it_is_read() {
        use crate::app::state::{Loadable, Mail, MailOn};
        use crate::domain::mail::tests::message;

        let now = at(9);
        let day = 24 * 3600;
        let t = now.timestamp().as_second();
        let hr = |uid: u32, subject: &str, days_ago: i64| {
            let mut m = message(uid, &format!("{uid}"), &[], subject, t - days_ago * day);
            m.from.name = "HR Acme".into();
            m.from.email = "hr@acme.example".into();
            m.seen = true;
            m
        };
        let read = hr(1, "Create your account", 5);
        let old = hr(2, "Last month's newsletter", 20);
        let mut unread_old = hr(3, "Still open", 30);
        unread_old.seen = false;
        unread_old.answered = true;
        let mut large = hr(4, "Scans attached", 1);
        large.size = 5 << 20;
        let mut messages = vec![read, old, unread_old, large];
        crate::domain::mail::group(&mut messages);
        let mut on = MailOn::new("robin@acme.example".into());
        on.messages = Loadable::Ready(messages);
        let mut state = crate::demo::state(now.timestamp());
        state.mail = Mail::On(Box::new(on));

        let asks = mail_asks(&state, &now);
        let subjects: Vec<&str> = asks
            .iter()
            .map(|a| a.line.split(" · ").nth(2).unwrap_or_default())
            .collect();
        assert_eq!(
            subjects,
            [
                "Scans attached (read)",
                "Create your account (read)",
                "Still open (1 unread, I replied)"
            ]
        );
        assert_eq!(asks[0].uid, None, "too large to fetch");

        let long = format!(
            "\u{200c} \u{200c}\nPlease make your account before Friday.\n{}\n\nOn Monday someone wrote:\n> the old text",
            "word ".repeat(200)
        );
        let texts = HashMap::from([(1, long)]);
        let text = mail_section(&asks, &texts);
        assert!(
            text.contains("  > Please make your account before Friday. word"),
            "{text}"
        );
        assert!(text.contains('…'), "{text}");
        assert!(!text.contains("the old text"), "{text}");
    }

    #[test]
    fn written_once_a_day_after_the_first_sync_and_again_on_s() {
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.summary = Summary::On(Box::default());

        // Not settled yet just after the start, then too early in the
        // morning.
        assert!(tick(&mut state, &at(9)).is_empty());
        assert!(tick(&mut state, &at(3)).is_empty());
        let cmds = tick(&mut state, &at(9));
        let [Cmd::GenerateSummary(job)] = cmds.as_slice() else {
            panic!("{cmds:?}");
        };
        assert_eq!(job.day, at(9).date());
        assert!(job.vars.iter().any(|(name, _)| name == "user"));
        assert!(job.slack.is_some());
        // Not twice at once.
        assert!(tick(&mut state, &at(9)).is_empty());

        let cmds = done(&mut state, Ok(written(at(9).date())));
        assert!(matches!(cmds.as_slice(), [Cmd::SaveSummary(_)]));
        assert!(state.notice.is_none(), "written on its own: no notice");
        assert!(tick(&mut state, &at(10)).is_empty(), "today has one");

        // S writes it again, and says how that went.
        assert!(matches!(
            regenerate(&mut state).as_slice(),
            [Cmd::GenerateSummary(_)]
        ));
        done(&mut state, Err("Not logged in".into()));
        assert!(
            state
                .notice
                .as_ref()
                .unwrap()
                .text
                .contains("Not logged in")
        );
        let Summary::On(on) = &state.summary else {
            panic!()
        };
        assert!(matches!(on.run, SummaryRun::Failed(_)));
        assert_eq!(on.shown.as_ref().unwrap().headline, "A quiet day.");
        // A failure is not retried on its own the same day.
        assert!(tick(&mut state, &at(11)).is_empty());
    }

    #[test]
    fn a_failure_today_waits_for_tomorrow_or_s() {
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.summary = Summary::On(Box::new(SummaryOn {
            ticks: SETTLED_TICKS,
            tried: Some(at(9).date()),
            ..Default::default()
        }));
        assert!(tick(&mut state, &at(12)).is_empty());
        let tomorrow = jiff::civil::date(2026, 6, 4)
            .at(8, 0, 0, 0)
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap();
        assert_eq!(tick(&mut state, &tomorrow).len(), 1);
    }

    #[test]
    fn off_it_does_nothing_and_s_says_so() {
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.summary = Summary::Off;
        assert!(tick(&mut state, &at(9)).is_empty());
        assert!(regenerate(&mut state).is_empty());
        assert!(state.notice.as_ref().unwrap().text.contains("off"));
    }

    #[test]
    fn slack_gets_the_unread_messages_with_their_authors() {
        let message = |ts: &str, who: &str, text: &str| Message {
            ts: ts.into(),
            author: Author::User(who.into()),
            text: text.into(),
            thread_ts: None,
            replies: 0,
            latest_reply: None,
            files: vec![],
            edited: false,
        };
        let asks = [SlackAsk {
            id: "D1".into(),
            label: "Mila Peters".into(),
            last_read: Some("1700000100.000000".into()),
            mentions: 1,
        }];
        let fetched = [Some(vec![
            message("1700000000.000000", "U1", "read already"),
            message("1700000200.000000", "U1", "Can you look at\nthe filters?"),
        ])];
        let names = HashMap::from([("U1".to_owned(), "Mila Peters".to_owned())]);
        let text = slack_section(&asks, &fetched, &names);
        assert!(text.contains("### Mila Peters (1 for me)"), "{text}");
        assert!(
            text.contains("- Mila Peters: Can you look at the filters?"),
            "{text}"
        );
        assert!(!text.contains("read already"), "{text}");
    }

    #[test]
    fn references_open_what_kanso_knows() {
        let state = crate::demo::state(jiff::Timestamp::now());
        let mr = |r: &str| match subject_of(&state, r) {
            Some(Subject::Mr(id)) => Some(id.0),
            _ => None,
        };
        assert_eq!(
            mr("shop/storefront!482").as_deref(),
            Some("shop/storefront!482")
        );
        assert_eq!(mr("storefront!482").as_deref(), Some("shop/storefront!482"));
        assert_eq!(mr("storefront!99999"), None, "not one Kanso knows");
        assert_eq!(
            subject_of(&state, "SHOP-142"),
            Some(Subject::Ticket("SHOP-142".into()))
        );
        assert_eq!(subject_of(&state, "#storefront"), None);
        assert_eq!(subject_of(&state, "13:00"), None);
        assert_eq!(subject_of(&state, "Mila (SHOP-142)"), None);
    }

    #[test]
    fn a_mail_sender_opens_their_conversation_in_the_mail_view() {
        use crate::app::msg::Msg;
        use crate::app::state::View;
        use crate::app::update::update;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let press = |code| Msg::Key(KeyEvent::new(code, KeyModifiers::NONE));
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.view = View::Dashboard;
        update(&mut state, press(KeyCode::Tab));
        update(&mut state, press(KeyCode::Char('G')));
        assert_eq!(picked(&state), Some(Pick::Mail("c-invoice".into())));
        assert!(
            super::super::dashboard::selected(&state).is_none(),
            "the list's actions do not act on a mail"
        );
        let task = super::super::claude_task::current(&state).expect("a task");
        assert_eq!(
            task.label, "mail Invoice export for November",
            "c works on it"
        );

        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.view, View::Mail);
        assert_eq!(state.mail_view.selected.as_deref(), Some("c-invoice"));
    }

    #[test]
    fn a_sender_with_several_mails_picks_the_one_the_item_is_about() {
        use crate::app::state::{Loadable, Mail, MailOn};
        use crate::domain::mail::tests::message;

        let mut messages = vec![
            message(1, "1", &[], "Your expense report", 300),
            message(2, "2", &[], "Create your account", 200),
            message(3, "3", &[], "Lunch on Friday", 100),
        ];
        crate::domain::mail::group(&mut messages);
        let ids: Vec<String> = messages.iter().map(|m| m.conversation.clone()).collect();
        let mut on = MailOn::new("someone@acme.example".into());
        on.messages = Loadable::Ready(messages);
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.mail = Mail::On(Box::new(on));
        let item = |title: &str| Focus {
            priority: crate::domain::summary::Priority::Low,
            kind: None,
            title: title.into(),
            why: String::new(),
            refs: vec![],
        };

        let about = |title, reference| mail_of(&state, &item(title), reference);
        assert_eq!(
            about("Create the HR account", "Robin Vos"),
            Some(ids[1].clone())
        );
        assert_eq!(
            about("Something else", "Robin Vos <robin@acme.example>"),
            Some(ids[0].clone()),
            "the newest when no subject fits"
        );
        assert_eq!(
            about("Create the HR account", "robin@acme.example"),
            Some(ids[1].clone())
        );
        assert_eq!(about("Create the HR account", "Mila Peters"), None);
    }

    #[test]
    fn tab_picks_a_reference_that_the_dashboards_keys_then_act_on() {
        use crate::app::msg::Msg;
        use crate::app::state::{Focus, MrPane, View};
        use crate::app::update::update;
        use crate::domain::MrId;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let press = |code| Msg::Key(KeyEvent::new(code, KeyModifiers::NONE));
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.view = View::Dashboard;
        let listed = super::super::dashboard::selected(&state).map(|e| e.subject);

        update(&mut state, press(KeyCode::Tab));
        assert_eq!(
            super::super::dashboard::selected(&state).map(|e| e.subject),
            Some(Subject::Mr(MrId::new("shop/storefront", 482)))
        );
        let task = super::super::claude_task::current(&state).expect("a task");
        assert!(task.label.contains("!482"), "c works on it: {}", task.label);

        let picked = |state: &State| super::super::dashboard::selected(state).map(|e| e.subject);
        update(&mut state, press(KeyCode::Right));
        assert_eq!(
            picked(&state),
            Some(Subject::Ticket("SHOP-142".into())),
            "right: the item's next reference"
        );
        update(&mut state, press(KeyCode::Right));
        assert_eq!(picked(&state), Some(Subject::Ticket("SHOP-142".into())));
        update(&mut state, press(KeyCode::Down));
        assert_eq!(
            picked(&state),
            Some(Subject::Ticket("SHOP-150".into())),
            "down: the next item, in the same column"
        );
        update(&mut state, press(KeyCode::Left));
        assert_eq!(
            picked(&state),
            Some(Subject::Mr(MrId::new("shop/storefront", 476)))
        );
        update(&mut state, press(KeyCode::Down));
        assert_eq!(
            picked(&state),
            Some(Subject::Ticket("SHOP-131".into())),
            "the channel and the time open nothing, so their item is passed over"
        );
        update(&mut state, press(KeyCode::Up));
        assert_eq!(
            picked(&state),
            Some(Subject::Mr(MrId::new("shop/storefront", 476)))
        );
        update(&mut state, press(KeyCode::Char('g')));
        assert_eq!(
            picked(&state),
            Some(Subject::Mr(MrId::new("shop/storefront", 482)))
        );
        update(&mut state, press(KeyCode::Tab));
        assert_eq!(
            super::super::dashboard::selected(&state).map(|e| e.subject),
            listed,
            "tab gives the keys back to the list, where it was"
        );

        update(&mut state, press(KeyCode::Tab));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(
            state.focus(),
            Focus::Mr(MrPane::Panel {
                cursor: 0,
                scroll: 0
            })
        );
        assert_eq!(
            state.gitlab.selected().map(|mr| mr.id.clone()),
            Some(MrId::new("shop/storefront", 482)),
            "a merge request opens beside the list"
        );
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.focus(), Focus::Dashboard);
        update(&mut state, press(KeyCode::Char('l')));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.view, View::Board, "a ticket opens in its detail");
        assert_eq!(state.selected_key(), Some(&"SHOP-142".into()));
    }

    #[test]
    fn folded_or_off_tab_says_why() {
        use crate::app::state::View;
        let mut state = crate::demo::state(jiff::Timestamp::now());
        state.view = View::Dashboard;
        fold(&mut state);
        focus(&mut state);
        assert_eq!(state.dashboard.pane, DashboardPane::List);
        assert!(state.notice.is_some());
        state.summary = Summary::Off;
        focus(&mut state);
        assert_eq!(state.dashboard.pane, DashboardPane::List);
    }
}
