pub mod adf;
mod client;
pub mod dto;
pub mod map;

pub use client::{JiraClient, JiraError};

use crate::config::JiraConfig;
use crate::domain::{BoardLayout, Issue, Me, Sprint};

#[derive(Debug, Clone)]
pub struct JiraSnapshot {
    pub me: Me,
    pub layout: BoardLayout,
    pub issues: Vec<Issue>,
    /// The board's active sprints; empty when the board is not sprint based.
    pub sprints: Vec<Sprint>,
}

pub fn board_jql(filter_id: &str, config: &JiraConfig, sprint: Option<u64>) -> String {
    let mut clauses = vec![format!("filter = {filter_id}")];
    if let Some(id) = sprint {
        clauses.push(format!("sprint = {id}"));
    }
    clauses.push(format!(
        "(statusCategory != Done OR updated >= -{}d)",
        config.done_days
    ));
    if let Some(extra) = config.jql_extra.as_deref().filter(|s| !s.trim().is_empty()) {
        clauses.push(format!("({extra})"));
    }
    format!("{} ORDER BY Rank ASC", clauses.join(" AND "))
}

/// On a sprint board, issues are fetched per active sprint so each one knows
/// its sprint; that is what lets the team filter switch without refetching.
pub async fn fetch_snapshot(
    client: &JiraClient,
    config: &JiraConfig,
) -> Result<JiraSnapshot, JiraError> {
    let (me, board) =
        tokio::try_join!(client.myself(), client.board_configuration(config.board_id))?;
    let sprint_based = config.only_active_sprint && board.kind != "kanban";

    let mut raw = Vec::new();
    let mut sprints = Vec::new();
    if sprint_based {
        for sprint in client.active_sprints(config.board_id).await? {
            let sprint = Sprint {
                id: sprint.id,
                name: sprint.name,
            };
            let jql = board_jql(&board.filter.id, config, Some(sprint.id));
            raw.extend(
                client
                    .search(&jql)
                    .await?
                    .into_iter()
                    .map(|issue| (issue, Some(sprint.clone()))),
            );
            sprints.push(sprint);
        }
    } else {
        let jql = board_jql(&board.filter.id, config, None);
        raw.extend(
            client
                .search(&jql)
                .await?
                .into_iter()
                .map(|issue| (issue, None)),
        );
    }

    let issues = raw
        .into_iter()
        .enumerate()
        .map(|(rank, (issue, sprint))| {
            let mut issue = map::issue(issue, rank as u32, client.host());
            issue.sprint = sprint;
            issue
        })
        .collect();
    Ok(JiraSnapshot {
        me: map::me(me),
        layout: map::layout(&board, config),
        issues,
        sprints,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jql_combines_configured_clauses() {
        let mut config: crate::config::Config =
            toml::from_str(include_str!("../../config.example.toml")).unwrap();
        config.jira.jql_extra = Some("component = API".into());
        assert_eq!(
            board_jql("10010", &config.jira, Some(7)),
            "filter = 10010 AND sprint = 7 AND (statusCategory != Done OR updated >= -14d) AND (component = API) ORDER BY Rank ASC"
        );
        assert_eq!(
            board_jql("10010", &config.jira, None),
            "filter = 10010 AND (statusCategory != Done OR updated >= -14d) AND (component = API) ORDER BY Rank ASC"
        );
    }
}
