use std::fmt;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IssueKey(pub String);

impl fmt::Display for IssueKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl IssueKey {
    /// The key of the chats started from the Claude view's New chat row
    /// about no ticket or merge request. Jira keys always have a dash and
    /// a number, so no ticket is called this.
    pub fn chat() -> Self {
        Self("chat".to_owned())
    }

    /// The key of sessions about mail, which, like chats, have no ticket.
    pub fn mail() -> Self {
        Self("mail".to_owned())
    }

    /// Whether sessions under this key are about no ticket: chats and mail.
    pub fn is_chat(&self) -> bool {
        self.0 == "chat" || self.0 == "mail"
    }
}

impl From<&str> for IssueKey {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusCategory {
    ToDo,
    InProgress,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub id: String,
    pub name: String,
    pub category: StatusCategory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub account_id: String,
    pub display_name: String,
}

impl Person {
    /// "Ada Lovelace" -> "AL"; used where a card has no room for the full name.
    pub fn initials(&self) -> String {
        self.display_name
            .split_whitespace()
            .filter_map(|part| part.chars().next())
            .flat_map(char::to_uppercase)
            .take(2)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sprint {
    pub id: u64,
    pub name: String,
}

impl Sprint {
    /// Sprint names carry the team, e.g. "Otter Sprint 42".
    pub fn belongs_to(&self, team: &str) -> bool {
        self.name.to_lowercase().contains(&team.to_lowercase())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parent {
    pub key: IssueKey,
    pub summary: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub key: IssueKey,
    pub summary: String,
    pub status: Status,
    pub issue_type: String,
    pub priority: Option<String>,
    pub assignee: Option<Person>,
    pub reporter: Option<Person>,
    pub labels: Vec<String>,
    pub components: Vec<String>,
    pub description_md: String,
    pub updated: Timestamp,
    pub url: String,
    /// Position in the board's rank order at the time of the last sync.
    pub rank: u32,
    /// The active sprint the issue is in, when the board is filtered on sprints.
    #[serde(default)]
    pub sprint: Option<Sprint>,
    /// The epic or story it is a part of.
    #[serde(default)]
    pub parent: Option<Parent>,
    /// Image attachments by file name, for resolving the images a comment's
    /// Markdown references (the description's are already resolved into
    /// `description_md`). Only images, since only they are shown.
    #[serde(default)]
    pub image_attachments: std::collections::HashMap<String, String>,
}

/// The latest comments on a ticket, oldest first, and how many it has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Comments {
    pub latest: Vec<Comment>,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub author: String,
    pub created: Option<Timestamp>,
    pub body_md: String,
}

/// A status change Jira allows from an issue's current status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub id: String,
    pub name: String,
    pub to: Status,
    /// The transition has a screen with required fields, which Kanso cannot
    /// fill in; it is done in the browser instead.
    pub needs_input: bool,
}

/// An issue type a project can create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueType {
    pub id: String,
    pub name: String,
    pub subtask: bool,
    /// Jira's hierarchy: -1 for subtasks, 0 for stories, tasks and bugs, 1
    /// for epics, higher for the levels Premium adds above epics.
    pub hierarchy_level: i32,
}

/// What Kanso fills in when it creates a ticket. Fields a project requires
/// beyond these are reported by `JiraClient::create_fields` and
/// `jira::map::fields_to_fill`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewIssue {
    pub project_key: String,
    pub issue_type_id: String,
    pub summary: String,
    pub description_md: Option<String>,
    pub assignee_account_id: Option<String>,
    pub labels: Vec<String>,
    /// The epic, or for a subtask the story, it belongs to.
    pub parent_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Me {
    pub account_id: String,
    pub display_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_take_first_two_words() {
        let person = Person {
            account_id: "1".into(),
            display_name: "ada king lovelace".into(),
        };
        assert_eq!(person.initials(), "AK");
    }
}
