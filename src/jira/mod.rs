pub mod adf;
mod client;
pub mod dto;
pub mod map;

pub use client::{JiraClient, JiraError};

use crate::config::JiraConfig;
use crate::domain::{BoardLayout, Issue, Me};

#[derive(Debug, Clone)]
pub struct JiraSnapshot {
    pub me: Me,
    pub layout: BoardLayout,
    pub issues: Vec<Issue>,
}

pub fn board_jql(filter_id: &str, config: &JiraConfig) -> String {
    let mut clauses = vec![format!("filter = {filter_id}")];
    if config.only_active_sprint {
        clauses.push("sprint in openSprints()".into());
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

pub async fn fetch_snapshot(
    client: &JiraClient,
    config: &JiraConfig,
) -> Result<JiraSnapshot, JiraError> {
    let (me, board) =
        tokio::try_join!(client.myself(), client.board_configuration(config.board_id))?;
    let raw = client.search(&board_jql(&board.filter.id, config)).await?;
    let issues = raw
        .into_iter()
        .enumerate()
        .map(|(rank, issue)| map::issue(issue, rank as u32, client.host()))
        .collect();
    Ok(JiraSnapshot {
        me: map::me(me),
        layout: map::layout(&board, config),
        issues,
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
            board_jql("10010", &config.jira),
            "filter = 10010 AND sprint in openSprints() AND (statusCategory != Done OR updated >= -14d) AND (component = API) ORDER BY Rank ASC"
        );
    }
}
