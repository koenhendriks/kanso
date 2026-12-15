//! Slack as Kanso sees it: the people and conversations to send to, the
//! message for a ticket or merge request, and where something was sent.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{Issue, MergeRequest};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackUser {
    pub id: String,
    /// The handle, `ada`.
    pub name: String,
    pub real_name: String,
    pub display_name: String,
    pub email: Option<String>,
}

impl SlackUser {
    pub fn label(&self) -> &str {
        [&self.real_name, &self.display_name, &self.name]
            .into_iter()
            .find(|n| !n.trim().is_empty())
            .map_or(self.id.as_str(), String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversationKind {
    Channel {
        private: bool,
    },
    /// A direct message with one person.
    Direct {
        user: String,
    },
    /// A direct message with several people.
    Group,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub kind: ConversationKind,
    pub name: String,
    pub members: Option<u32>,
}

/// Everyone and every conversation that can be sent to, cached between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Directory {
    pub team_url: String,
    /// `T…`, which the desktop app's `slack://` links need; empty in a
    /// directory cached before Kanso kept it.
    #[serde(default)]
    pub team_id: String,
    pub me: String,
    pub users: Vec<SlackUser>,
    pub conversations: Vec<Conversation>,
    pub fetched: Option<Timestamp>,
}

/// Who or where a message goes. A person is sent to by opening (or
/// finding) the direct message with them when sending.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Target {
    Conversation(String),
    Person(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    pub target: Target,
    pub label: String,
    pub detail: String,
}

impl Directory {
    /// `#otter-dev`, the person, or the others in a group message by name.
    pub fn label(&self, conversation: &Conversation) -> String {
        match &conversation.kind {
            ConversationKind::Channel { .. } => format!("#{}", conversation.name),
            ConversationKind::Direct { user } => self
                .users
                .iter()
                .find(|u| u.id == *user)
                .map_or_else(|| user.clone(), |u| u.label().to_owned()),
            // Named by handles (see `slack::conversation`).
            ConversationKind::Group => {
                let me = self.users.iter().find(|u| u.id == self.me);
                conversation
                    .name
                    .split(", ")
                    .filter(|handle| me.is_none_or(|me| me.name != *handle))
                    .map(|handle| {
                        self.users
                            .iter()
                            .find(|u| u.name == handle)
                            .map_or(handle, |u| u.label())
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
    }

    /// The conversation a group in the config names: `#channel`, `@handle`
    /// (the direct message with that person) or its id.
    pub fn find(&self, reference: &str) -> Option<&Conversation> {
        if let Some(name) = reference.strip_prefix('#') {
            return self
                .conversations
                .iter()
                .find(|c| matches!(c.kind, ConversationKind::Channel { .. }) && c.name == name);
        }
        if let Some(handle) = reference.strip_prefix('@') {
            let user = self.users.iter().find(|u| u.name == handle)?;
            return self.conversations.iter().find(
                |c| matches!(&c.kind, ConversationKind::Direct { user: id } if *id == user.id),
            );
        }
        self.conversations.iter().find(|c| c.id == reference)
    }

    /// How a group in the config names `conversation`: readable where
    /// [`Directory::find`] can read it back, else its id.
    pub fn reference(&self, conversation: &Conversation) -> String {
        match &conversation.kind {
            ConversationKind::Channel { .. } => format!("#{}", conversation.name),
            ConversationKind::Direct { user } => self
                .users
                .iter()
                .find(|u| u.id == *user && !u.name.is_empty())
                .map_or_else(|| conversation.id.clone(), |u| format!("@{}", u.name)),
            ConversationKind::Group => conversation.id.clone(),
        }
    }

    /// Channels and group messages first, then people, both by name.
    pub fn recipients(&self) -> Vec<Recipient> {
        let mut channels: Vec<Recipient> = self
            .conversations
            .iter()
            .filter_map(|c| {
                let detail = match &c.kind {
                    ConversationKind::Direct { .. } => return None,
                    ConversationKind::Channel { private } => {
                        let members = c.members.map(|n| format!("{n} members"));
                        match (private, members) {
                            (true, Some(members)) => format!("private, {members}"),
                            (true, None) => "private".to_owned(),
                            (false, members) => members.unwrap_or_default(),
                        }
                    }
                    ConversationKind::Group => "group".to_owned(),
                };
                Some(Recipient {
                    target: Target::Conversation(c.id.clone()),
                    label: self.label(c),
                    detail,
                })
            })
            .collect();
        channels.sort_by_key(|r| r.label.to_lowercase());
        let mut people: Vec<Recipient> = self
            .users
            .iter()
            .filter(|u| u.id != self.me)
            .map(|u| self.person(u))
            .collect();
        people.sort_by_key(|r| r.label.to_lowercase());
        channels.extend(people);
        channels
    }

    pub fn recipient(&self, target: &Target) -> Option<Recipient> {
        match target {
            Target::Person(id) => self
                .users
                .iter()
                .find(|u| u.id == *id)
                .map(|u| self.person(u)),
            Target::Conversation(id) => self
                .recipients()
                .into_iter()
                .find(|r| r.target == *target)
                .or_else(|| {
                    // A direct message stands for its person.
                    let user = self.conversations.iter().find_map(|c| match &c.kind {
                        ConversationKind::Direct { user } if c.id == *id => Some(user),
                        _ => None,
                    })?;
                    self.recipient(&Target::Person(user.clone()))
                }),
        }
    }

    fn person(&self, user: &SlackUser) -> Recipient {
        let detail = if user.name.is_empty() || user.name == user.label() {
            String::new()
        } else {
            format!("@{}", user.name)
        };
        Recipient {
            target: Target::Person(user.id.clone()),
            label: user.label().to_owned(),
            detail,
        }
    }

    /// The Slack users behind the people on a ticket or merge request, in
    /// the order given: matched by GitLab username to the Slack handle or
    /// email, else by full name.
    pub fn people_for(&self, people: &[ItemPerson]) -> Vec<Recipient> {
        let mut found: Vec<Recipient> = Vec::new();
        for person in people {
            let Some(user) = self.users.iter().find(|u| person.matches(u)) else {
                continue;
            };
            if user.id == self.me
                || found
                    .iter()
                    .any(|r| r.target == Target::Person(user.id.clone()))
            {
                continue;
            }
            let mut recipient = self.person(user);
            recipient.detail = person.role.to_owned();
            found.push(recipient);
        }
        found
    }
}

/// Someone on a ticket or merge request, to find on Slack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemPerson {
    pub name: String,
    pub username: Option<String>,
    pub role: &'static str,
}

impl ItemPerson {
    fn matches(&self, user: &SlackUser) -> bool {
        let same =
            |a: &str, b: &str| !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim());
        if let Some(username) = &self.username {
            let local = user
                .email
                .as_deref()
                .and_then(|e| e.split_once('@'))
                .map(|(local, _)| local);
            if same(username, &user.name) || local.is_some_and(|l| same(username, l)) {
                return true;
            }
        }
        same(&self.name, &user.real_name) || same(&self.name, &user.display_name)
    }
}

pub fn issue_people(issue: &Issue, mrs: &[&MergeRequest]) -> Vec<ItemPerson> {
    let mut people: Vec<ItemPerson> =
        [(&issue.assignee, "assignee"), (&issue.reporter, "reporter")]
            .into_iter()
            .filter_map(|(person, role)| {
                person.as_ref().map(|p| ItemPerson {
                    name: p.display_name.clone(),
                    username: None,
                    role,
                })
            })
            .collect();
    for mr in mrs {
        people.extend(mr_people(mr));
    }
    people
}

pub fn mr_people(mr: &MergeRequest) -> Vec<ItemPerson> {
    let author = (!mr.author.username.is_empty()).then_some((&mr.author, "author"));
    author
        .into_iter()
        .chain(mr.reviewers.iter().map(|u| (u, "reviewer")))
        .chain(mr.assignees.iter().map(|u| (u, "assignee")))
        .map(|(user, role)| ItemPerson {
            name: user.name.clone(),
            username: Some(user.username.clone()),
            role,
        })
        .collect()
}

/// What can be sent, with what its one-liner needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Ticket {
        key: String,
        summary: String,
        url: String,
        status: String,
        assignee: Option<String>,
    },
    MergeRequest {
        reference: String,
        title: String,
        url: String,
        state: Vec<String>,
    },
    Sentry {
        short_id: String,
        title: String,
        url: String,
        /// Level, events, users.
        about: Vec<String>,
    },
}

impl Item {
    pub fn sentry(issue: &crate::domain::sentry::SentryIssue) -> Self {
        let mut about = vec![issue.level.clone()];
        about.push(match issue.count {
            1 => "1 event".to_owned(),
            n => format!("{n} events"),
        });
        if issue.users > 0 {
            about.push(match issue.users {
                1 => "1 user".to_owned(),
                n => format!("{n} users"),
            });
        }
        Self::Sentry {
            short_id: issue.short_id.clone(),
            title: issue.title.clone(),
            url: issue.permalink.clone(),
            about,
        }
    }

    pub fn ticket(issue: &Issue) -> Self {
        Self::Ticket {
            key: issue.key.0.clone(),
            summary: issue.summary.clone(),
            url: issue.url.clone(),
            status: issue.status.name.clone(),
            assignee: issue.assignee.as_ref().map(|p| p.display_name.clone()),
        }
    }

    pub fn merge_request(mr: &MergeRequest) -> Self {
        let mut state = Vec::new();
        match mr.state {
            super::MrState::Merged => state.push("merged".to_owned()),
            super::MrState::Closed => state.push("closed".to_owned()),
            super::MrState::Opened => {
                if mr.draft {
                    state.push("draft".to_owned());
                }
                if let Some(pipeline) = mr.pipeline {
                    state.push(format!("pipeline {}", pipeline.label()));
                }
                match mr.approvals_left {
                    0 if mr.approved => state.push("approved".to_owned()),
                    0 => {}
                    1 => state.push("1 approval left".to_owned()),
                    n => state.push(format!("{n} approvals left")),
                }
            }
        }
        Self::MergeRequest {
            reference: mr_reference(mr),
            title: mr.title.clone(),
            url: mr.web_url.clone(),
            state,
        }
    }

    /// `ORB-18513` or `kestrel!812`: what the item is called in notices and
    /// the share log.
    pub fn name(&self) -> &str {
        match self {
            Self::Ticket { key, .. } => key,
            Self::MergeRequest { reference, .. } => reference,
            Self::Sentry { short_id, .. } => short_id,
        }
    }

    /// The one-liner in Slack's mrkdwn. Slack unfurls the link where the
    /// workspace has the Jira or GitLab app, so it stays short.
    pub fn message(&self) -> String {
        match self {
            Self::Ticket {
                key,
                summary,
                url,
                status,
                assignee,
            } => {
                let mut about = vec![status.clone()];
                about.extend(assignee.clone());
                format!(
                    "<{}|{}> {} ({})",
                    escape(url),
                    escape(key),
                    escape(summary),
                    escape(&about.join(", "))
                )
            }
            Self::MergeRequest {
                reference,
                title,
                url,
                state,
            } => {
                let line = format!("<{}|{}> {}", escape(url), escape(reference), escape(title));
                if state.is_empty() {
                    line
                } else {
                    format!("{line} ({})", escape(&state.join(", ")))
                }
            }
            Self::Sentry {
                short_id,
                title,
                url,
                about,
            } => format!(
                "<{}|{}> {} ({})",
                escape(url),
                escape(short_id),
                escape(title),
                escape(&about.join(", "))
            ),
        }
    }
}

/// `kestrel!812`, after the last part of the project's path.
pub fn mr_reference(mr: &MergeRequest) -> String {
    let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
    format!("{project}{}", mr.reference())
}

/// Slack's mrkdwn treats these three as control characters; everything
/// else is literal.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Mrkdwn as it reads: links as their text, the escapes undone. For the
/// preview of what will be sent.
pub fn plain(mrkdwn: &str) -> String {
    let mut out = String::with_capacity(mrkdwn.len());
    let mut rest = mrkdwn;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('>') {
            Some(end) => {
                let link = &after[..end];
                out.push_str(link.split_once('|').map_or(link, |(_, text)| text));
                rest = &after[end + 1..];
            }
            None => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Something Kanso sent to Slack, remembered for the "Shared on Slack" line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub item: String,
    pub to: String,
    pub permalink: String,
    pub at: Timestamp,
}

/// A message in a conversation or thread, as shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub ts: String,
    /// Who wrote it: a user id, or a bot's name.
    pub author: Author,
    /// Slack's mrkdwn.
    pub text: String,
    /// Set on a thread's parent and its replies.
    pub thread_ts: Option<String>,
    pub replies: u32,
    pub latest_reply: Option<String>,
    pub files: Vec<File>,
    pub edited: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Author {
    User(String),
    Bot(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub name: String,
    /// Where Kanso fetches it (with the session), an image's thumbnail.
    pub url: Option<String>,
    pub image: bool,
    pub permalink: Option<String>,
}

impl Message {
    /// Starts a thread others replied to.
    pub fn is_thread(&self) -> bool {
        self.replies > 0 && self.thread_ts.as_deref() == Some(self.ts.as_str())
    }

    /// The thread it belongs to or starts, for replying.
    pub fn thread(&self) -> &str {
        self.thread_ts.as_deref().unwrap_or(&self.ts)
    }

    /// The images [`Message::markdown`] shows, in its order.
    pub fn images(&self) -> impl Iterator<Item = &File> {
        self.files.iter().filter(|f| f.image && f.url.is_some())
    }

    /// The text as Markdown, its files after it: images inline, the rest
    /// as links.
    pub fn markdown(&self, name_of: &dyn Fn(&str) -> Option<String>) -> String {
        let mut out = to_markdown(&self.text, name_of);
        for file in &self.files {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            match (&file.url, file.image, &file.permalink) {
                (Some(url), true, _) => out.push_str(&format!("![{}]({url})", file.name)),
                (_, _, Some(link)) => out.push_str(&format!("📎 [{}]({link})", file.name)),
                _ => out.push_str(&format!("📎 {}", file.name)),
            }
        }
        out
    }
}

/// Where a conversation stands, from what the Slack app's sidebar shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Activity {
    pub last_read: Option<String>,
    pub latest: Option<String>,
    /// Direct messages and mentions not read yet.
    pub mentions: u32,
    pub unread: bool,
}

/// A message's `ts` (`1700000000.000100`) as a time.
pub fn time_of(ts: &str) -> Option<Timestamp> {
    let (seconds, micros) = ts.split_once('.').unwrap_or((ts, "0"));
    let micros: i64 = format!("{micros:0<6}")[..6].parse().ok()?;
    Timestamp::new(seconds.parse().ok()?, (micros * 1000) as i32).ok()
}

/// Just before `ts`: read up to there, `ts` and what follows are unread.
pub fn ts_before(ts: &str) -> String {
    let (seconds, micros) = ts.split_once('.').unwrap_or((ts, "0"));
    let micros: i64 = format!("{micros:0<6}")[..6].parse().unwrap_or(0);
    let total = seconds.parse::<i64>().unwrap_or(0) * 1_000_000 + micros - 1;
    format!(
        "{}.{:06}",
        total.div_euclid(1_000_000),
        total.rem_euclid(1_000_000)
    )
}

/// Slack's timestamps compare as numbers, not as text.
pub fn ts_after(a: &str, b: &str) -> bool {
    let number = |ts: &str| ts.parse::<f64>().unwrap_or(0.0);
    number(a) > number(b)
}

/// The conversation in the Slack desktop app, at the message when given.
/// Only `team` and `id` are documented; the app is known to read `message`
/// and `thread_ts` too, and opens the conversation when it does not.
pub fn app_link(team: &str, channel: &str, message: Option<(&str, Option<&str>)>) -> String {
    let mut link = format!("slack://channel?team={team}&id={channel}");
    if let Some((ts, thread)) = message {
        link.push_str(&format!("&message={ts}"));
        if let Some(thread) = thread.filter(|thread| *thread != ts) {
            link.push_str(&format!("&thread_ts={thread}"));
        }
    }
    link
}

/// The message in Slack's web app, which hands over to the desktop app.
pub fn permalink(team_url: &str, channel: &str, ts: &str, thread: Option<&str>) -> String {
    let base = team_url.trim_end_matches('/');
    let mut link = format!("{base}/archives/{channel}/p{}", ts.replace('.', ""));
    if let Some(thread) = thread.filter(|thread| *thread != ts) {
        link.push_str(&format!("?thread_ts={thread}&cid={channel}"));
    }
    link
}

/// A ticket or merge request a message names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    Ticket(String),
    /// The project as written (`kestrel`, or `group/kestrel` from a link)
    /// and the number.
    MergeRequest {
        project: String,
        iid: u64,
    },
}

static TICKET: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"\b([A-Z][A-Z0-9]+-[0-9]+)\b").expect("valid regex")
});
static MR_URL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"https?://[^/\s|>]+/([\w./-]+?)/-/merge_requests/([0-9]+)")
        .expect("valid regex")
});
static MR_REF: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?:^|[\s(\[|])([\w.-]+(?:/[\w.-]+)*)!([0-9]+)\b").expect("valid regex")
});

/// Tickets and merge requests named in `text`, in order, each once.
pub fn references(text: &str) -> Vec<Reference> {
    let mut found: Vec<(usize, Reference)> = Vec::new();
    for m in TICKET.captures_iter(text) {
        let at = m.get(1).map_or(0, |g| g.start());
        found.push((at, Reference::Ticket(m[1].to_owned())));
    }
    for m in MR_URL.captures_iter(text) {
        let at = m.get(0).map_or(0, |g| g.start());
        if let Ok(iid) = m[2].parse() {
            found.push((
                at,
                Reference::MergeRequest {
                    project: m[1].to_owned(),
                    iid,
                },
            ));
        }
    }
    for m in MR_REF.captures_iter(text) {
        let at = m.get(1).map_or(0, |g| g.start());
        if let Ok(iid) = m[2].parse() {
            found.push((
                at,
                Reference::MergeRequest {
                    project: m[1].to_owned(),
                    iid,
                },
            ));
        }
    }
    found.sort_by_key(|(at, _)| *at);
    let mut out: Vec<Reference> = Vec::new();
    for (_, reference) in found {
        if !out.contains(&reference) {
            out.push(reference);
        }
    }
    out
}

static BOLD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(^|[^\w*])\*([^*\n]+?)\*($|[^\w*])").expect("valid regex")
});
static ITALIC: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(^|[^\w_])_([^_\n]+?)_($|[^\w_])").expect("valid regex")
});
static STRIKE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(^|[^\w~])~([^~\n]+?)~($|[^\w~])").expect("valid regex")
});
static EMOJI: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r":([a-z0-9_+-]+):").expect("valid regex"));

/// Slack's mrkdwn as Markdown, for the renderer every other body goes
/// through. `name_of` names a user or channel id (`U…`, `C…`).
pub fn to_markdown(text: &str, name_of: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    // Code blocks first: nothing inside them is formatting.
    for (i, part) in text.split("```").enumerate() {
        if i % 2 == 1 {
            let code = part.trim_matches('\n');
            out.push_str("\n```\n");
            out.push_str(&unescape(code));
            out.push_str("\n```\n");
            continue;
        }
        let mut inline = String::new();
        for (j, piece) in part.split('`').enumerate() {
            if j % 2 == 1 {
                inline.push('`');
                inline.push_str(&unescape(piece));
                inline.push('`');
            } else {
                inline.push_str(&prose(piece, name_of));
            }
        }
        out.push_str(&inline);
    }
    out.trim().to_owned()
}

fn prose(text: &str, name_of: &dyn Fn(&str) -> Option<String>) -> String {
    let text = special(text, name_of);
    let text = twice(&BOLD, &text, "$1**$2**$3");
    let text = twice(&ITALIC, &text, "$1*$2*$3");
    let text = twice(&STRIKE, &text, "$1~~$2~~$3");
    let text = EMOJI.replace_all(&text, |c: &regex::Captures| {
        emoji(&c[1]).map_or_else(|| c[0].to_owned(), str::to_owned)
    });
    // Slack keeps every line break; Markdown needs two spaces for one.
    let text = unescape(&text);
    text.replace('\n', "  \n")
}

/// Adjacent matches share the character between them, so one pass misses
/// every second one.
fn twice(re: &regex::Regex, text: &str, with: &str) -> String {
    let once = re.replace_all(text, with);
    re.replace_all(&once, with).into_owned()
}

/// `<…>`: links, people, channels and the `@here` kind.
fn special(text: &str, name_of: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            out.push('<');
            rest = after;
            continue;
        };
        let inner = &after[..end];
        let (target, label) = match inner.split_once('|') {
            Some((target, label)) => (target, Some(label)),
            None => (inner, None),
        };
        let shown = if let Some(id) = target.strip_prefix('@') {
            format!(
                "@{}",
                label
                    .map(str::to_owned)
                    .or_else(|| name_of(id))
                    .unwrap_or_else(|| id.to_owned())
            )
        } else if let Some(id) = target.strip_prefix('#') {
            format!(
                "#{}",
                label
                    .map(str::to_owned)
                    .or_else(|| name_of(id))
                    .unwrap_or_else(|| id.to_owned())
            )
        } else if let Some(command) = target.strip_prefix('!') {
            match label {
                Some(label) => label.to_owned(),
                None => format!("@{}", command.split('^').next().unwrap_or(command)),
            }
        } else {
            match label {
                Some(label) => format!("[{label}]({target})"),
                None => target.to_owned(),
            }
        };
        out.push_str(&shown);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// A message's text for editing: people as `@handle`, channels as
/// `#name`, bare links as typed and `&amp;` as `&`. Links with a label stay
/// as Slack writes them. [`sendable`] turns it back.
pub fn editable(text: &str, directory: &Directory) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            out.push('<');
            rest = after;
            continue;
        };
        let token = &after[..end];
        let (target, label) = match token.split_once('|') {
            Some((target, label)) => (target, Some(label)),
            None => (token, None),
        };
        let readable = if let Some(id) = target.strip_prefix('@') {
            directory
                .users
                .iter()
                .find(|u| u.id == id && !u.name.is_empty())
                .map(|u| format!("@{}", u.name))
        } else if let Some(id) = target.strip_prefix('#') {
            directory
                .conversations
                .iter()
                .find(|c| c.id == id && matches!(c.kind, ConversationKind::Channel { .. }))
                .map(|c| format!("#{}", c.name))
        } else if let Some(command) = target.strip_prefix('!') {
            matches!(command, "here" | "channel" | "everyone").then(|| format!("@{command}"))
        } else if label.is_none() {
            Some(target.to_owned())
        } else {
            None
        };
        out.push_str(&readable.unwrap_or_else(|| format!("<{token}>")));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    unescape(&out)
}

static MENTION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(^|[\s(])([@#])([\w.-]*\w)").expect("valid regex")
});

/// What is typed, as Slack wants it sent: `@handle` and `#name` of people
/// and channels it knows become mentions, `@here` notifies.
pub fn sendable(text: &str, directory: &Directory) -> String {
    MENTION
        .replace_all(text, |c: &regex::Captures| {
            let name = &c[3];
            let found = match &c[2] {
                "@" if matches!(name, "here" | "channel" | "everyone") => {
                    Some(format!("<!{name}>"))
                }
                "@" => directory
                    .users
                    .iter()
                    .find(|u| u.name == name)
                    .map(|u| format!("<@{}>", u.id)),
                _ => directory
                    .conversations
                    .iter()
                    .find(|c| c.name == name && matches!(c.kind, ConversationKind::Channel { .. }))
                    .map(|c| format!("<#{}>", c.id)),
            };
            match found {
                Some(mention) => format!("{}{mention}", &c[1]),
                None => c[0].to_owned(),
            }
        })
        .into_owned()
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The emoji people use most; others stay as `:name:`.
fn emoji(name: &str) -> Option<&'static str> {
    Some(match name {
        "smile" | "slightly_smiling_face" => "🙂",
        "smiley" | "grinning" => "😀",
        "joy" => "😂",
        "laughing" | "satisfied" => "😆",
        "wink" => "😉",
        "thinking_face" => "🤔",
        "sweat_smile" => "😅",
        "sob" | "cry" => "😢",
        "pray" => "🙏",
        "clap" => "👏",
        "+1" | "thumbsup" => "👍",
        "-1" | "thumbsdown" => "👎",
        "ok_hand" => "👌",
        "wave" => "👋",
        "muscle" => "💪",
        "eyes" => "👀",
        "heart" => "❤️",
        "fire" => "🔥",
        "tada" => "🎉",
        "rocket" => "🚀",
        "100" => "💯",
        "white_check_mark" | "heavy_check_mark" => "✅",
        "x" => "❌",
        "warning" => "⚠️",
        "bug" => "🐛",
        "point_up" => "☝️",
        "point_right" => "👉",
        "raised_hands" => "🙌",
        "see_no_evil" => "🙈",
        "coffee" => "☕",
        "beers" | "beer" => "🍻",
        "sunglasses" => "😎",
        "facepalm" | "face_palm" => "🤦",
        "shrug" => "🤷",
        "hourglass" | "hourglass_flowing_sand" => "⏳",
        "construction" => "🚧",
        "memo" => "📝",
        "bulb" => "💡",
        "zap" => "⚡",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_edited_with_readable_mentions_and_sent_back_as_mentions() {
        let directory = Directory {
            users: vec![SlackUser {
                id: "U1".into(),
                name: "mila".into(),
                real_name: "Mila Peters".into(),
                display_name: String::new(),
                email: None,
            }],
            conversations: vec![Conversation {
                id: "C1".into(),
                kind: ConversationKind::Channel { private: false },
                name: "otter-dev".into(),
                members: None,
            }],
            ..Directory::default()
        };
        let slack = "<@U1> see <#C1|otter-dev>, <https://x.nl/a?b=1&amp;c=2> and \
                     <https://x.nl|the MR> &lt;soon&gt; <!here> <@U9>";
        let typed = editable(slack, &directory);
        assert_eq!(
            typed,
            "@mila see #otter-dev, https://x.nl/a?b=1&c=2 and <https://x.nl|the MR> \
             <soon> @here <@U9>"
        );
        assert_eq!(
            sendable(&typed, &directory),
            "<@U1> see <#C1>, https://x.nl/a?b=1&c=2 and <https://x.nl|the MR> \
             <soon> <!here> <@U9>"
        );
        assert_eq!(
            sendable("mail me@mila.nl, ask @mila. or @nobody", &directory),
            "mail me@mila.nl, ask <@U1>. or @nobody"
        );
    }

    fn user(id: &str, name: &str, real: &str, email: Option<&str>) -> SlackUser {
        SlackUser {
            id: id.into(),
            name: name.into(),
            real_name: real.into(),
            display_name: String::new(),
            email: email.map(Into::into),
        }
    }

    fn directory() -> Directory {
        Directory {
            team_url: "https://acme.slack.com/".into(),
            team_id: "T1".into(),
            me: "U0".into(),
            users: vec![
                user("U0", "me", "Me Myself", None),
                user("U1", "marco", "Marco Jansen", Some("mjansen@acme.nl")),
                user("U2", "marieke", "Marieke de Vries", None),
            ],
            conversations: vec![
                Conversation {
                    id: "C1".into(),
                    kind: ConversationKind::Channel { private: false },
                    name: "otter-dev".into(),
                    members: Some(14),
                },
                Conversation {
                    id: "D1".into(),
                    kind: ConversationKind::Direct { user: "U2".into() },
                    name: String::new(),
                    members: None,
                },
            ],
            fetched: None,
        }
    }

    #[test]
    fn unread_starts_just_before_a_message() {
        assert_eq!(ts_before("1700000000.000100"), "1700000000.000099");
        assert_eq!(ts_before("1700000000.000000"), "1699999999.999999");
        assert_eq!(ts_before("1700000000.5"), "1700000000.499999");
        assert!(ts_after(
            "1700000000.000100",
            &ts_before("1700000000.000100")
        ));
    }

    #[test]
    fn app_links_open_the_conversation_at_the_message() {
        assert_eq!(app_link("T1", "C1", None), "slack://channel?team=T1&id=C1");
        assert_eq!(
            app_link("T1", "C1", Some(("1.2", Some("1.2")))),
            "slack://channel?team=T1&id=C1&message=1.2",
            "a thread's first message is a message"
        );
        assert_eq!(
            app_link("T1", "C1", Some(("1.5", Some("1.2")))),
            "slack://channel?team=T1&id=C1&message=1.5&thread_ts=1.2"
        );
    }

    #[test]
    fn groups_name_conversations_readably_and_find_them_back() {
        let directory = directory();
        for (id, written) in [("C1", "#otter-dev"), ("D1", "@marieke")] {
            let conversation = directory.find(id).unwrap();
            assert_eq!(directory.reference(conversation), written);
            assert_eq!(directory.find(written).map(|c| c.id.as_str()), Some(id));
        }
        assert!(directory.find("#gone").is_none());
        assert!(
            directory.find("@marco").is_none(),
            "no direct message with him"
        );
    }

    #[test]
    fn mrkdwn_reads_as_markdown() {
        let names = |id: &str| match id {
            "U1" => Some("Marco Jansen".to_owned()),
            "C1" => Some("otter-dev".to_owned()),
            _ => None,
        };
        assert_eq!(
            to_markdown(
                "*Merged*, _thanks_ <@U1> in <#C1>: ~old~ <https://x.nl/a|the MR> &amp; <https://y.nl> :tada:",
                &names
            ),
            "**Merged**, *thanks* @Marco Jansen in #otter-dev: ~~old~~ [the MR](https://x.nl/a) & https://y.nl 🎉"
        );
        assert_eq!(
            to_markdown("one\ntwo *a* *b*", &names),
            "one  \ntwo **a** **b**"
        );
        assert_eq!(
            to_markdown("see ```let *a* = 1;``` and `*b*`", &names),
            "see \n```\nlet *a* = 1;\n```\n and `*b*`"
        );
        assert_eq!(
            to_markdown("snake_case_name stays", &names),
            "snake_case_name stays"
        );
        assert_eq!(to_markdown("<!here> look", &names), "@here look");
    }

    #[test]
    fn messages_name_tickets_and_merge_requests() {
        assert_eq!(
            references(
                "Can someone look at ORB-18513? kestrel!812 fails, also <https://git.x.nl/shop/storefront/-/merge_requests/9|this> and ORB-18513"
            ),
            [
                Reference::Ticket("ORB-18513".into()),
                Reference::MergeRequest {
                    project: "kestrel".into(),
                    iid: 812
                },
                Reference::MergeRequest {
                    project: "shop/storefront".into(),
                    iid: 9
                },
            ]
        );
    }

    #[test]
    fn timestamps_and_links() {
        let at = time_of("1700000000.000100").unwrap();
        assert_eq!(at.as_microsecond(), 1_700_000_000_000_100);
        assert!(ts_after("1700000000.000100", "1700000000.000099"));
        assert!(!ts_after("999999999.9", "1700000000.0"));
        assert_eq!(
            permalink("https://acme.slack.com/", "C1", "1700000000.000100", None),
            "https://acme.slack.com/archives/C1/p1700000000000100"
        );
        assert_eq!(
            permalink("https://acme.slack.com/", "C1", "2.0", Some("1.0")),
            "https://acme.slack.com/archives/C1/p20?thread_ts=1.0&cid=C1"
        );
    }

    #[test]
    fn escapes_control_characters_in_the_one_liner() {
        let item = Item::Ticket {
            key: "ORB-1".into(),
            summary: "a < b & c > d".into(),
            url: "https://jira/browse/ORB-1".into(),
            status: "In Progress".into(),
            assignee: Some("Marco".into()),
        };
        assert_eq!(
            item.message(),
            "<https://jira/browse/ORB-1|ORB-1> a &lt; b &amp; c &gt; d (In Progress, Marco)"
        );
        assert_eq!(
            plain(&item.message()),
            "ORB-1 a < b & c > d (In Progress, Marco)"
        );
    }

    #[test]
    fn merge_request_line_says_how_it_stands() {
        let item = Item::MergeRequest {
            reference: "kestrel!812".into(),
            title: "Fetch users".into(),
            url: "https://git/mr/812".into(),
            state: vec!["draft".into(), "pipeline passed".into()],
        };
        assert_eq!(
            item.message(),
            "<https://git/mr/812|kestrel!812> Fetch users (draft, pipeline passed)"
        );
    }

    #[test]
    fn recipients_are_channels_then_people_without_me() {
        let labels: Vec<_> = directory()
            .recipients()
            .into_iter()
            .map(|r| r.label)
            .collect();
        assert_eq!(labels, ["#otter-dev", "Marco Jansen", "Marieke de Vries"]);
    }

    #[test]
    fn a_direct_message_stands_for_its_person() {
        let found = directory()
            .recipient(&Target::Conversation("D1".into()))
            .unwrap();
        assert_eq!(found.label, "Marieke de Vries");
        assert_eq!(found.target, Target::Person("U2".into()));
    }

    #[test]
    fn people_are_found_by_username_email_or_name() {
        let people = [
            ItemPerson {
                name: "M. Jansen".into(),
                username: Some("mjansen".into()),
                role: "author",
            },
            ItemPerson {
                name: "marieke de vries".into(),
                username: None,
                role: "assignee",
            },
            ItemPerson {
                name: "Me Myself".into(),
                username: None,
                role: "reporter",
            },
            ItemPerson {
                name: "Nobody".into(),
                username: Some("nobody".into()),
                role: "reviewer",
            },
        ];
        let found: Vec<_> = directory()
            .people_for(&people)
            .into_iter()
            .map(|r| (r.label, r.detail))
            .collect();
        assert_eq!(
            found,
            [
                ("Marco Jansen".to_owned(), "author".to_owned()),
                ("Marieke de Vries".to_owned(), "assignee".to_owned())
            ]
        );
    }
}
