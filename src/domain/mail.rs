//! Mail as Kanso shows it: messages from an IMAP folder, grouped into
//! conversations. Reading and parsing them is in `crate::mail`.

use std::collections::HashMap;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub name: String,
    pub email: String,
}

impl Address {
    /// The name, else the address.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.email
        } else {
            &self.name
        }
    }

    /// `Name <email>`, or the bare address without a name.
    pub fn full(&self) -> String {
        if self.name.trim().is_empty() {
            self.email.clone()
        } else {
            format!("{} <{}>", self.name, self.email)
        }
    }
}

/// One message's headers and flags. `uid` is only unique within `folder`,
/// and changes when the message moves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailMessage {
    pub folder: String,
    pub uid: u32,
    pub message_id: String,
    /// Shared by the messages of one conversation (see `group`).
    pub conversation: String,
    pub subject: String,
    pub from: Address,
    #[serde(default)]
    pub to: Vec<Address>,
    #[serde(default)]
    pub cc: Vec<Address>,
    pub date: Option<Timestamp>,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    /// From the Content-Type alone, so a guess: multipart/mixed usually
    /// means attachments.
    pub attachments: bool,
    #[serde(default)]
    pub size: u32,
    /// What links it to other messages: In-Reply-To and References, and the
    /// conversation part of Outlook's Thread-Index. Only used to group.
    #[serde(default, skip_serializing)]
    pub links: Vec<String>,
}

impl MailMessage {
    /// What `/` and a search look through: subject, sender and recipients.
    pub fn text(&self) -> String {
        let people = |list: &[Address]| {
            list.iter()
                .map(|a| format!("{} {}", a.name, a.email))
                .collect::<Vec<_>>()
                .join(" ")
        };
        format!(
            "{} {} {} {} {}",
            self.subject,
            self.from.name,
            self.from.email,
            people(&self.to),
            people(&self.cc)
        )
    }
}

/// The text of a message, for reading.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailBody {
    pub text: String,
    #[serde(default)]
    pub attachment_names: Vec<String>,
    /// The HTML part, when the message has one: what the view renders.
    #[serde(skip)]
    pub html: Option<String>,
    /// Pictures carried in the message, by Content-ID, for `cid:` sources.
    #[serde(skip)]
    pub inline: Vec<(String, std::sync::Arc<Vec<u8>>)>,
}

/// The inbox as last listed, kept between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailList {
    pub messages: Vec<MailMessage>,
    pub at: Timestamp,
}

/// A conversation's messages with their text, oldest first.
pub type Thread = Vec<(MailMessage, MailBody)>;

/// What `x`, `u` and `!` do to the messages of a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailChange {
    Archive,
    Read,
    Unread,
    Flag,
    Unflag,
}

impl MailChange {
    pub fn doing(self) -> &'static str {
        match self {
            Self::Archive => "Archiving",
            Self::Read => "Marking read",
            Self::Unread => "Marking unread",
            Self::Flag => "Flagging",
            Self::Unflag => "Taking the flag off",
        }
    }

    pub fn done(self) -> &'static str {
        match self {
            Self::Archive => "Archived",
            Self::Read => "Marked read",
            Self::Unread => "Marked unread",
            Self::Flag => "Flagged",
            Self::Unflag => "Took the flag off",
        }
    }

    /// The message as it shows once changed; archived ones leave the list.
    pub fn apply(self, message: &mut MailMessage) {
        match self {
            Self::Archive => {}
            Self::Read => message.seen = true,
            Self::Unread => message.seen = false,
            Self::Flag => message.flagged = true,
            Self::Unflag => message.flagged = false,
        }
    }
}

/// Messages of one conversation, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation<'a> {
    pub id: &'a str,
    pub messages: Vec<&'a MailMessage>,
}

impl Conversation<'_> {
    pub fn latest(&self) -> &MailMessage {
        self.messages[0]
    }

    pub fn unread(&self) -> usize {
        self.messages.iter().filter(|m| !m.seen).count()
    }

    pub fn flagged(&self) -> bool {
        self.messages.iter().any(|m| m.flagged)
    }

    /// The people in it, senders first, each once.
    pub fn people(&self) -> Vec<&Address> {
        let mut seen = Vec::new();
        let mut out: Vec<&Address> = Vec::new();
        for m in &self.messages {
            if !seen.contains(&m.from.email.to_lowercase()) {
                seen.push(m.from.email.to_lowercase());
                out.push(&m.from);
            }
        }
        out
    }
}

/// Sets `conversation` on each message: messages that share a message id
/// through their links end up together. The id is the conversation part of
/// a Thread-Index when one of them has it (Outlook keeps that across the
/// whole conversation), else the oldest link or message id, so it stays the
/// same as messages come and go.
pub fn group(messages: &mut [MailMessage]) {
    let mut parent: Vec<usize> = (0..messages.len()).collect();
    fn find(parent: &mut [usize], i: usize) -> usize {
        let mut root = i;
        while parent[root] != root {
            root = parent[root];
        }
        let mut at = i;
        while parent[at] != root {
            let next = parent[at];
            parent[at] = root;
            at = next;
        }
        root
    }
    let mut owner: HashMap<String, usize> = HashMap::new();
    for (i, m) in messages.iter().enumerate() {
        let keys = std::iter::once(&m.message_id)
            .chain(&m.links)
            .filter(|k| !k.is_empty());
        for key in keys {
            match owner.get(key) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
                None => {
                    owner.insert(key.clone(), i);
                }
            }
        }
    }
    let mut ids: HashMap<usize, String> = HashMap::new();
    for (i, m) in messages.iter().enumerate() {
        let root = find(&mut parent, i);
        let candidate = m
            .links
            .iter()
            .find(|l| l.starts_with("ti:"))
            .cloned()
            .or_else(|| m.links.first().cloned())
            .unwrap_or_else(|| {
                if m.message_id.is_empty() {
                    format!("{}:{}", m.folder, m.uid)
                } else {
                    m.message_id.clone()
                }
            });
        ids.entry(root)
            .and_modify(|id| {
                let better = match (id.starts_with("ti:"), candidate.starts_with("ti:")) {
                    (false, true) => true,
                    (true, false) => false,
                    _ => candidate < *id,
                };
                if better {
                    *id = candidate.clone();
                }
            })
            .or_insert(candidate);
    }
    for (i, m) in messages.iter_mut().enumerate() {
        let root = find(&mut parent, i);
        m.conversation = ids[&root].clone();
    }
}

/// The conversations among `messages`, the one with the newest message first.
pub fn conversations<'a>(messages: &[&'a MailMessage]) -> Vec<Conversation<'a>> {
    let mut order: Vec<&str> = Vec::new();
    let mut by_id: HashMap<&str, Vec<&MailMessage>> = HashMap::new();
    for m in messages {
        let id = m.conversation.as_str();
        if !by_id.contains_key(id) {
            order.push(id);
        }
        by_id.entry(id).or_default().push(m);
    }
    let mut list: Vec<Conversation> = order
        .into_iter()
        .map(|id| {
            let mut messages = by_id.remove(id).unwrap_or_default();
            messages.sort_by_key(|m| std::cmp::Reverse((m.date, m.uid)));
            Conversation { id, messages }
        })
        .collect();
    list.sort_by_key(|c| std::cmp::Reverse((c.latest().date, c.latest().uid)));
    list
}

/// The message without the earlier ones it quotes: cut at the first reply
/// header Outlook, Gmail or Apple Mail put above a quote (in English or
/// Dutch), and without `>` lines.
pub fn strip_quoted(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let end = quote_start(&lines).unwrap_or(lines.len());
    let kept: Vec<&str> = lines[..end]
        .iter()
        .copied()
        .filter(|l| !l.trim_start().starts_with('>'))
        .collect();
    tidy(&kept.join("\n"))
}

/// The line the quoted history starts on, if any.
pub fn quote_start(lines: &[&str]) -> Option<usize> {
    let header = |line: &str| {
        let line = line.trim().trim_start_matches('*');
        ["From:", "Van:", "Von:"]
            .iter()
            .any(|p| line.starts_with(p))
    };
    let sent = |line: &str| {
        let line = line.trim().trim_start_matches('*');
        ["Sent:", "Verzonden:", "Date:", "Datum:", "Gesendet:"]
            .iter()
            .any(|p| line.starts_with(p))
    };
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        let rule = t.len() >= 10 && t.chars().all(|c| c == '_');
        let original = t.starts_with("-----Original Message")
            || t.starts_with("-----Oorspronkelijk bericht")
            || t.starts_with("-------- Forwarded")
            || t.starts_with("---------- Forwarded");
        let wrote = (t.starts_with("On ") && t.ends_with("wrote:"))
            || (t.starts_with("Op ") && t.ends_with("schreef:"))
            || (t.starts_with("Op ") && t.ends_with("het volgende geschreven:"));
        let outlook = header(t) && lines[i + 1..].iter().take(4).any(|l| sent(l));
        if rule || original || wrote || outlook {
            return Some(i);
        }
    }
    None
}

/// The web addresses of the pictures `html` shows, outside its quoted
/// history, each once.
pub fn image_sources(html: &str) -> Vec<String> {
    let html = strip_quoted_html(html);
    let lower = html.to_ascii_lowercase();
    let mut found: Vec<String> = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<img") {
        let start = at + i;
        let end = lower[start..].find('>').map_or(lower.len(), |n| start + n);
        at = end;
        let tag = &lower[start..end];
        if tiny_image(tag) {
            continue;
        }
        let Some(src) = tag.find("src=") else {
            continue;
        };
        let value = &html[start + src + 4..end];
        let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'');
        let value = match quote {
            Some(q) => value[1..].split(q).next().unwrap_or_default(),
            None => value.split([' ', '/', '>']).next().unwrap_or_default(),
        };
        let value = value.replace("&amp;", "&");
        if (value.starts_with("https://") || value.starts_with("http://"))
            && !found.contains(&value)
        {
            found.push(value);
        }
    }
    found
}

/// Whether an `<img ..>` tag (lowercased) is a tracking pixel, spacer or
/// icon: a width or height of 32 pixels at most, in its attributes or
/// style.
pub fn tiny_image(tag: &str) -> bool {
    ["width", "height"].iter().any(|attr| {
        let mut rest = tag;
        while let Some(i) = rest.find(attr) {
            let after = &rest[i + attr.len()..];
            let before = rest[..i].chars().last();
            rest = after;
            if !before.is_some_and(|c| c.is_whitespace() || c == ';' || c == '"') {
                continue;
            }
            let value = after.trim_start_matches([' ', '=', ':', '"', '\'']);
            let digits: String = value.chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() && after.trim_start().starts_with(['=', ':']) {
                return digits.parse::<u32>().is_ok_and(|n| n <= 32);
            }
        }
        false
    })
}

/// `html` without the history a reply quotes, cut where Outlook, Gmail or
/// Apple Mail start it; the rendered text is checked with [`quote_start`]
/// as well, for the replies these markers miss.
pub fn strip_quoted_html(html: &str) -> &str {
    const MARKERS: &[&str] = &[
        "id=\"appendonsend\"",
        "id=\"divrplyfwdmsg\"",
        "id=\"mail-editor-reference-message-container\"",
        "class=\"gmail_quote",
        "<blockquote type=\"cite\"",
    ];
    let lower = html.to_ascii_lowercase();
    let cut = MARKERS
        .iter()
        .filter_map(|m| lower.find(m))
        .min()
        .map(|at| lower[..at].rfind('<').unwrap_or(at));
    match cut {
        Some(at) => &html[..at],
        None => html,
    }
}

/// Trailing spaces off, at most one empty line in a row, no empty lines at
/// either end.
pub fn tidy(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim_end) {
        if line.is_empty() && out.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn message(uid: u32, id: &str, links: &[&str], subject: &str, at: i64) -> MailMessage {
        MailMessage {
            folder: "INBOX".into(),
            uid,
            message_id: id.into(),
            conversation: String::new(),
            subject: subject.into(),
            from: Address {
                name: "Robin Vos".into(),
                email: "robin@acme.example".into(),
            },
            to: vec![],
            cc: vec![],
            date: Some(Timestamp::from_second(at).unwrap()),
            seen: false,
            flagged: false,
            answered: false,
            attachments: false,
            size: 0,
            links: links.iter().map(|l| (*l).to_owned()).collect(),
        }
    }

    #[test]
    fn replies_join_their_conversation_through_any_link() {
        let mut list = vec![
            message(1, "a@x", &["ti:1"], "Invoice", 100),
            message(2, "b@x", &["a@x"], "RE: Invoice", 200),
            // An external reply without Thread-Index, linked by References.
            message(3, "c@y", &["a@x", "b@x"], "RE: Invoice", 300),
            message(4, "d@x", &[], "Lunch", 250),
        ];
        group(&mut list);
        assert_eq!(list[0].conversation, "ti:1");
        assert_eq!(list[1].conversation, "ti:1");
        assert_eq!(list[2].conversation, "ti:1");
        assert_eq!(list[3].conversation, "d@x");

        let refs: Vec<&MailMessage> = list.iter().collect();
        let found = conversations(&refs);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "ti:1");
        assert_eq!(
            found[0].messages.iter().map(|m| m.uid).collect::<Vec<_>>(),
            [3, 2, 1]
        );
        assert_eq!(found[0].unread(), 3);
    }

    #[test]
    fn quoted_history_is_cut_from_a_reply() {
        let outlook = "Thanks, done.\n\nRobin\n\n________________________________\nFrom: Mila\nSent: Monday\nSubject: x\n\nold";
        assert_eq!(strip_quoted(outlook), "Thanks, done.\n\nRobin");
        let dutch =
            "Prima!\nVan: Mila Peters <mila@acme.example>\nVerzonden: maandag\nOnderwerp: x\n\noud";
        assert_eq!(strip_quoted(dutch), "Prima!");
        let gmail = "Sure.\n\nOn Mon, 1 Dec 2026 at 10:00, Mila wrote:\n> old\n> older";
        assert_eq!(strip_quoted(gmail), "Sure.");
        assert_eq!(
            strip_quoted("No quote here.\n\n\n\nBye"),
            "No quote here.\n\nBye"
        );
    }
}
