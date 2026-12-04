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
                let label = match c.kind {
                    ConversationKind::Channel { .. } => format!("#{}", c.name),
                    _ => c.name.clone(),
                };
                Some(Recipient {
                    target: Target::Conversation(c.id.clone()),
                    label,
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
}

impl Item {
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

#[cfg(test)]
mod tests {
    use super::*;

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
