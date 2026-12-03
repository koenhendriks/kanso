use serde::{Deserialize, Serialize};

use super::issue::{Issue, IssueKey};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDef {
    pub name: String,
    pub status_ids: Vec<String>,
    /// Lowercased status names; used when columns come from the user's config.
    pub status_names: Vec<String>,
}

impl ColumnDef {
    pub fn accepts(&self, issue: &Issue) -> bool {
        self.status_ids.contains(&issue.status.id)
            || self
                .status_names
                .iter()
                .any(|name| *name == issue.status.name.to_lowercase())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardLayout {
    pub name: String,
    pub columns: Vec<ColumnDef>,
}

impl BoardLayout {
    /// Issues whose status maps to no column are left out, as on the Jira board itself.
    pub fn group<'a>(&self, issues: impl IntoIterator<Item = &'a Issue>) -> Vec<Vec<IssueKey>> {
        let mut issues: Vec<&Issue> = issues.into_iter().collect();
        issues.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.key.cmp(&b.key)));

        let mut columns = vec![Vec::new(); self.columns.len()];
        for issue in issues {
            if let Some(index) = self.columns.iter().position(|c| c.accepts(issue)) {
                columns[index].push(issue.key.clone());
            }
        }
        columns
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::domain::issue::{Person, Status, StatusCategory};

    pub fn issue(key: &str, status_id: &str, rank: u32) -> Issue {
        Issue {
            key: key.into(),
            summary: format!("Summary of {key}"),
            status: Status {
                id: status_id.into(),
                name: format!("Status {status_id}"),
                category: StatusCategory::ToDo,
            },
            issue_type: "Story".into(),
            priority: None,
            assignee: Some(Person {
                account_id: "me".into(),
                display_name: "Me Myself".into(),
            }),
            reporter: None,
            labels: vec![],
            components: vec![],
            description_md: String::new(),
            updated: Timestamp::UNIX_EPOCH,
            url: format!("https://example.atlassian.net/browse/{key}"),
            rank,
            sprint: None,
            parent: None,
            image_attachments: std::collections::HashMap::new(),
        }
    }

    pub fn layout() -> BoardLayout {
        BoardLayout {
            name: "Board".into(),
            columns: vec![
                ColumnDef {
                    name: "To Do".into(),
                    status_ids: vec!["1".into()],
                    status_names: vec![],
                },
                ColumnDef {
                    name: "Doing".into(),
                    status_ids: vec!["2".into()],
                    status_names: vec![],
                },
                ColumnDef {
                    name: "Done".into(),
                    status_ids: vec![],
                    status_names: vec!["status 3".into()],
                },
            ],
        }
    }

    #[test]
    fn groups_by_status_in_rank_order_and_drops_unmapped() {
        let issues = [
            issue("A-2", "1", 2),
            issue("A-1", "1", 1),
            issue("A-3", "2", 0),
            issue("A-4", "3", 0),
            issue("A-5", "99", 0),
        ];
        let grouped = layout().group(&issues);
        assert_eq!(
            grouped,
            vec![
                vec![IssueKey::from("A-1"), "A-2".into()],
                vec!["A-3".into()],
                vec!["A-4".into()],
            ]
        );
    }
}
