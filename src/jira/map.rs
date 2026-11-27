use jiff::Timestamp;

use super::{adf, dto};
use crate::config::JiraConfig;
use crate::domain::{
    BoardLayout, ColumnDef, Comment, Comments, Issue, IssueKey, JiraMrRef, Me, MrId, MrState,
    Parent, Person, Status, StatusCategory, Transition,
};

pub fn me(user: dto::User) -> Me {
    Me {
        account_id: user.account_id,
        display_name: user.display_name,
    }
}

fn person(user: dto::User) -> Person {
    Person {
        account_id: user.account_id,
        display_name: user.display_name,
    }
}

pub fn layout(board: &dto::BoardConfiguration, config: &JiraConfig) -> BoardLayout {
    let hidden = |name: &str| {
        config
            .hidden_columns
            .iter()
            .any(|h| h.eq_ignore_ascii_case(name))
    };

    let columns = if config.columns.is_empty() {
        board
            .column_config
            .columns
            .iter()
            .filter(|c| !hidden(&c.name))
            .map(|c| ColumnDef {
                name: c.name.clone(),
                status_ids: c.statuses.iter().map(|s| s.id.clone()).collect(),
                status_names: vec![],
            })
            .collect()
    } else {
        config
            .columns
            .iter()
            .filter(|c| !hidden(&c.name))
            .map(|c| ColumnDef {
                name: c.name.clone(),
                status_ids: vec![],
                status_names: c.statuses.iter().map(|s| s.to_lowercase()).collect(),
            })
            .collect()
    };

    BoardLayout {
        name: board.name.clone(),
        columns,
    }
}

pub fn issue(raw: dto::Issue, rank: u32, host: &str) -> Issue {
    let fields = raw.fields;
    let browse = |key: &str| format!("{}/browse/{key}", host.trim_end_matches('/'));
    let url = browse(&raw.key);
    let parent = fields.parent.map(|parent| Parent {
        url: browse(&parent.key),
        summary: parent.fields.map(|f| f.summary).unwrap_or_default(),
        key: IssueKey(parent.key),
    });

    Issue {
        key: IssueKey(raw.key),
        summary: fields.summary,
        status: status(fields.status),
        issue_type: fields.issuetype.map(|t| t.name).unwrap_or_default(),
        priority: fields.priority.map(|p| p.name),
        assignee: fields.assignee.map(person),
        reporter: fields.reporter.map(person),
        labels: fields.labels,
        components: fields.components.into_iter().map(|c| c.name).collect(),
        description_md: fields
            .description
            .as_ref()
            .map(adf::to_markdown)
            .unwrap_or_default(),
        updated: parse_timestamp(&fields.updated).unwrap_or(Timestamp::UNIX_EPOCH),
        url,
        rank,
        sprint: None,
        parent,
    }
}

/// Jira lists them newest first; Kanso shows them as a conversation.
pub fn comments(page: dto::CommentPage) -> Comments {
    let total = page.total.max(page.comments.len());
    let mut latest: Vec<Comment> = page
        .comments
        .into_iter()
        .map(|raw| Comment {
            author: raw
                .author
                .map_or_else(|| "Someone".to_owned(), |a| a.display_name),
            created: parse_timestamp(&raw.created),
            body_md: raw.body.as_ref().map(adf::to_markdown).unwrap_or_default(),
        })
        .collect();
    latest.reverse();
    Comments { latest, total }
}

pub fn transition(raw: dto::Transition) -> Transition {
    Transition {
        id: raw.id,
        name: raw.name,
        to: status(raw.to),
        needs_input: raw
            .fields
            .values()
            .any(|f| f.required && !f.has_default_value),
    }
}

fn status(raw: dto::IssueStatus) -> Status {
    let category = match raw.status_category.key.as_str() {
        "done" => StatusCategory::Done,
        "indeterminate" => StatusCategory::InProgress,
        _ => StatusCategory::ToDo,
    };
    Status {
        id: raw.id,
        name: raw.name,
        category,
    }
}

/// GitLab ids look like `group/project!123`; other integrations' do not and
/// are skipped.
pub fn merge_request_ref(pr: dto::DevPullRequest) -> Option<JiraMrRef> {
    if !pr.id.contains('!') {
        return None;
    }
    let state = match pr.status.to_ascii_uppercase().as_str() {
        "MERGED" => MrState::Merged,
        "DECLINED" | "CLOSED" => MrState::Closed,
        _ => MrState::Opened,
    };
    let reference = JiraMrRef {
        id: MrId(pr.id),
        title: pr.name,
        url: pr.url,
        state,
        branch: pr.source.map(|s| s.branch).unwrap_or_default(),
    };
    reference.project_and_iid().is_some().then_some(reference)
}

/// Jira writes offsets without a colon (`+0100`), which RFC 3339 parsers reject.
pub fn parse_timestamp(value: &str) -> Option<Timestamp> {
    value.parse::<Timestamp>().ok().or_else(|| {
        jiff::fmt::strtime::parse("%Y-%m-%dT%H:%M:%S%.f%z", value)
            .and_then(|t| t.to_timestamp())
            .ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_read_oldest_first_from_jiras_newest_first() {
        let page: dto::CommentPage = serde_json::from_value(serde_json::json!({
            "total": 7,
            "comments": [
                {
                    "author": { "accountId": "2", "displayName": "Grace" },
                    "created": "2026-11-21T10:00:00.000+0000",
                    "body": { "type": "doc", "version": 1, "content": [
                        { "type": "paragraph", "content": [{ "type": "text", "text": "Second" }] }
                    ]}
                },
                {
                    "created": "2026-11-20T10:00:00.000+0000",
                    "body": { "type": "doc", "version": 1, "content": [
                        { "type": "paragraph", "content": [{ "type": "text", "text": "First" }] }
                    ]}
                }
            ]
        }))
        .unwrap();
        let comments = comments(page);
        assert_eq!(comments.total, 7);
        let read: Vec<(&str, &str)> = comments
            .latest
            .iter()
            .map(|c| (c.author.as_str(), c.body_md.trim()))
            .collect();
        assert_eq!(read, [("Someone", "First"), ("Grace", "Second")]);
    }

    #[test]
    fn an_issue_knows_its_parent_and_where_both_live() {
        let raw: dto::Issue = serde_json::from_value(serde_json::json!({
            "key": "KAN-7",
            "fields": {
                "summary": "Export",
                "status": {"id": "1", "name": "To Do", "statusCategory": {"key": "new"}},
                "updated": "2026-11-27T10:00:00.000+0100",
                "parent": {"id": "100", "key": "KAN-1", "fields": {"summary": "Invoices"}}
            }
        }))
        .unwrap();
        let issue = issue(raw, 0, "https://example.atlassian.net/");
        assert_eq!(issue.url, "https://example.atlassian.net/browse/KAN-7");
        assert_eq!(
            issue.parent,
            Some(Parent {
                key: "KAN-1".into(),
                summary: "Invoices".into(),
                url: "https://example.atlassian.net/browse/KAN-1".into(),
            })
        );
    }

    #[test]
    fn parses_jira_timestamps() {
        let ts = parse_timestamp("2026-11-20T10:30:00.123+0100").unwrap();
        assert_eq!(ts.to_string(), "2026-11-20T09:30:00.123Z");
        assert!(parse_timestamp("2026-11-20T09:30:00Z").is_some());
        assert!(parse_timestamp("yesterday").is_none());
    }
}
