//! Sentry issues, as the `sentry` CLI lists and shows them, and how they
//! are tied to tickets and merge requests. Sentry itself links an issue to
//! nothing Kanso knows (its integrations link GitLab issues, not merge
//! requests or Jira tickets), so a link is a mention: the issue's short id
//! or its address in a ticket's or merge request's text, the way GitLab's
//! "Fixes ACME-1A" ties a merge request to an issue.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentryIssue {
    /// Numeric, as in its address.
    pub id: String,
    /// `ACME-1A`: the project's slug in capitals and a number.
    pub short_id: String,
    pub title: String,
    /// Where it happened: a function, a route or a job.
    pub culprit: String,
    pub project: String,
    /// `fatal`, `error`, `warning`, `info` or `debug`.
    pub level: String,
    /// `unresolved`, `resolved` or `ignored`.
    pub status: String,
    pub substatus: Option<String>,
    pub priority: Option<String>,
    pub count: u64,
    pub users: u64,
    pub first_seen: Option<Timestamp>,
    pub last_seen: Option<Timestamp>,
    pub permalink: String,
    pub assignee: Option<String>,
    pub unhandled: bool,
    /// What Sentry links to it (issues in GitLab): what it says and where.
    pub annotations: Vec<(String, String)>,
}

impl SentryIssue {
    /// Whether `text` names this issue: its short id as a word, or its
    /// address (`/issues/<id>`).
    /// Whether `refs` (from `references`) name this issue.
    pub fn named_by(&self, refs: &[String]) -> bool {
        refs.iter().any(|r| {
            r.eq_ignore_ascii_case(&self.short_id)
                || r.strip_prefix("issues/") == Some(self.id.as_str())
        })
    }

    pub fn mentioned_in(&self, text: &str) -> bool {
        let short = self.short_id.to_ascii_uppercase();
        let upper = text.to_ascii_uppercase();
        let as_word = upper.match_indices(&short).any(|(at, _)| {
            let before = upper[..at].chars().next_back();
            let after = upper[at + short.len()..].chars().next();
            !before.is_some_and(is_id_char) && !after.is_some_and(is_id_char)
        });
        as_word
            || text.contains(&format!("/issues/{}/", self.id))
            || text.ends_with(&format!("/issues/{}", self.id))
            || text.contains(&format!("/issues/{})", self.id))
            || text.contains(&format!("/issues/{} ", self.id))
            || text.contains(&format!("/issues/{}\n", self.id))
    }
}

/// The words in `text` that may name a Sentry issue: short ids
/// (`ACME-1A`, in capitals) and addresses (`issues/4512`). Kept for a merge
/// request instead of its description.
pub fn references(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|c: char| !is_id_char(c) && c != '/') {
        for part in word.split('/') {
            let short_id = part.split_once('-').is_some_and(|(project, number)| {
                project.starts_with(|c: char| c.is_ascii_alphabetic())
                    && !number.is_empty()
                    && number.chars().all(|c| c.is_ascii_alphanumeric())
            });
            if short_id {
                found.push(part.to_ascii_uppercase());
            }
        }
        if let Some((_, after)) = word.split_once("issues/") {
            let id: String = after.chars().take_while(char::is_ascii_digit).collect();
            if !id.is_empty() {
                found.push(format!("issues/{id}"));
            }
        }
    }
    found.sort();
    found.dedup();
    found.truncate(64);
    found
}

fn is_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// A listing, kept between runs so the view opens on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentryList {
    pub issues: Vec<SentryIssue>,
    pub at: Timestamp,
}

/// An issue's latest event, for its details.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SentryDetail {
    pub event_id: String,
    pub at: Option<Timestamp>,
    pub message: String,
    pub release: Option<String>,
    pub environment: Option<String>,
    /// The innermost exception first, as Sentry shows them.
    pub exceptions: Vec<SentryException>,
    pub tags: Vec<(String, String)>,
    /// The request's method and address, when the event came from one;
    /// never its headers, cookies or body.
    pub request: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SentryException {
    pub kind: String,
    pub value: String,
    pub handled: Option<bool>,
    /// Innermost call first.
    pub frames: Vec<SentryFrame>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SentryFrame {
    pub file: String,
    pub function: String,
    pub line: Option<u64>,
    /// The application's own code, not a library's.
    pub in_app: bool,
    /// The source line the frame stopped on, when Sentry has it.
    pub code: Option<String>,
}

impl SentryDetail {
    /// The details as text for Claude: the exceptions with the
    /// application's frames, then the tags.
    pub fn to_text(&self, issue: &SentryIssue) -> String {
        let mut out = format!("{}: {}\n", issue.short_id, issue.title);
        if !issue.culprit.is_empty() {
            out.push_str(&format!("In: {}\n", issue.culprit));
        }
        out.push_str(&format!(
            "Level {}, {} events, {} users, project {}\n",
            issue.level, issue.count, issue.users, issue.project
        ));
        if let Some(release) = &self.release {
            out.push_str(&format!("Release: {release}\n"));
        }
        if let Some(request) = &self.request {
            out.push_str(&format!("Request: {request}\n"));
        }
        if !self.message.is_empty() {
            out.push_str(&format!("\n{}\n", self.message));
        }
        for exception in &self.exceptions {
            out.push_str(&format!("\n{}: {}\n", exception.kind, exception.value));
            for frame in exception.frames.iter().filter(|f| f.in_app).take(15) {
                let line = frame.line.map(|l| format!(":{l}")).unwrap_or_default();
                out.push_str(&format!("  at {} ({}{line})\n", frame.function, frame.file));
                if let Some(code) = &frame.code {
                    out.push_str(&format!("      {}\n", code.trim()));
                }
            }
        }
        // The user tags name an end user (an address, an email): not for
        // Claude.
        let tags: Vec<_> = self
            .tags
            .iter()
            .filter(|(key, _)| key != "user" && !key.starts_with("user."))
            .collect();
        if !tags.is_empty() {
            out.push('\n');
            for (key, value) in tags {
                out.push_str(&format!("{key}: {value}\n"));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue() -> SentryIssue {
        SentryIssue {
            id: "4512".into(),
            short_id: "STOREFRONT-1A".into(),
            title: "TypeError: total is undefined".into(),
            culprit: "checkout/summary".into(),
            project: "storefront".into(),
            level: "error".into(),
            status: "unresolved".into(),
            substatus: None,
            priority: None,
            count: 12,
            users: 3,
            first_seen: None,
            last_seen: None,
            permalink: "https://sentry.example.com/organizations/acme/issues/4512/".into(),
            assignee: None,
            unhandled: true,
            annotations: vec![],
        }
    }

    #[test]
    fn an_issue_is_mentioned_by_its_short_id_or_address() {
        let issue = issue();
        assert!(issue.mentioned_in("Fixes STOREFRONT-1A"));
        assert!(issue.mentioned_in("fix storefront-1a: guard the total"));
        assert!(issue.mentioned_in(
            "See https://sentry.example.com/organizations/acme/issues/4512/ for the trace"
        ));
        assert!(issue.mentioned_in("[the error](https://sentry.example.com/issues/4512)"));
        assert!(!issue.mentioned_in("Fixes STOREFRONT-1AB"));
        assert!(!issue.mentioned_in("XSTOREFRONT-1A"));
        assert!(!issue.mentioned_in("https://sentry.example.com/issues/45120/"));
    }

    #[test]
    fn a_description_keeps_only_what_may_name_an_issue() {
        let refs = references(
            "Fixes storefront-1a and KAN-12.\nTrace: https://sentry.example.com/organizations/acme/issues/4512/?project=3",
        );
        assert_eq!(refs, ["KAN-12", "STOREFRONT-1A", "issues/4512"]);
        assert!(issue().named_by(&refs));
        assert!(!issue().named_by(&references("Fixes STOREFRONT-1B, see /issues/45")));
    }
}
