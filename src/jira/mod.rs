pub mod adf;
mod client;
pub mod dto;
pub mod map;

pub use client::{JiraClient, JiraError};

use crate::config::JiraConfig;
use std::collections::HashMap;

use crate::domain::{BoardLayout, Issue, IssueKey, JiraMrRef, Me, Sprint};

#[derive(Debug, Clone)]
pub struct JiraSnapshot {
    pub me: Me,
    pub layout: BoardLayout,
    pub issues: Vec<Issue>,
    /// The board's active sprints; empty when the board is not sprint based.
    pub sprints: Vec<Sprint>,
    /// The configured backlog sprint, when it exists on the board.
    pub backlog: Option<Sprint>,
    /// Merge requests Jira's development panel links to tickets.
    pub mr_links: HashMap<IssueKey, Vec<JiraMrRef>>,
}

/// Huge screenshots are scaled down before they reach the terminal renderer.
const IMAGE_MAX_SIDE: u32 = 2400;

/// An image attached to a ticket, decoded and scaled down when huge. `url` is
/// the attachment's content URL (`Attachment.content`), fetched with the
/// client's credentials.
pub async fn fetch_image(client: &JiraClient, url: &str) -> Result<image::DynamicImage, String> {
    let bytes = client.bytes(url).await.map_err(|err| err.to_string())?;
    // A sign-in page answers with 200 too, so the bytes decide.
    tokio::task::spawn_blocking(move || {
        image::load_from_memory(&bytes)
            .map(|image| {
                if image.width().max(image.height()) > IMAGE_MAX_SIDE {
                    image.resize(
                        IMAGE_MAX_SIDE,
                        IMAGE_MAX_SIDE,
                        image::imageops::FilterType::Triangle,
                    )
                } else {
                    image
                }
            })
            .map_err(|err| format!("not an image Jira served ({err})"))
    })
    .await
    .map_err(|err| err.to_string())?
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

    let mut backlog = None;
    if let Some(name) = config.backlog_sprint().filter(|_| sprint_based) {
        let found = client
            .future_sprints(config.board_id)
            .await?
            .into_iter()
            .find(|s| s.name.trim().eq_ignore_ascii_case(&name));
        if let Some(found) = found {
            let sprint = Sprint {
                id: found.id,
                name: found.name,
            };
            let jql = board_jql(&board.filter.id, config, Some(sprint.id));
            raw.extend(
                client
                    .search(&jql)
                    .await?
                    .into_iter()
                    .map(|issue| (issue, Some(sprint.clone()))),
            );
            backlog = Some(sprint);
        }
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
        backlog,
        mr_links: HashMap::new(),
    })
}

/// Merge requests linked to the given tickets in Jira's development panel
/// (filled by the GitLab for Jira integration). `sources` caches the panel's
/// integration names between calls, since they never change.
///
/// A project that denies the "View Development Tools" permission answers the
/// dev-status endpoints with 403 for all its issues. Such an issue is skipped,
/// not treated as a failure, so one forbidden project does not sink the whole
/// board's links. Any other error still aborts, so the caller can retry.
pub async fn fetch_mr_links(
    client: &JiraClient,
    keys: &[String],
    sources: &mut Vec<String>,
) -> Result<HashMap<IssueKey, Vec<JiraMrRef>>, JiraError> {
    let issues = client.issues_with_merge_requests(keys).await?;
    // The first issue decides the sources, but it may be a forbidden one, so
    // try issues in turn until one answers.
    if sources.is_empty() {
        for issue in &issues {
            match client.merge_request_sources(&issue.id).await {
                Ok(found) => {
                    *sources = found;
                    break;
                }
                Err(JiraError::Forbidden(_)) => continue,
                Err(err) => return Err(err),
            }
        }
    }
    let mut links = HashMap::new();
    for issue in issues {
        let mut refs = Vec::new();
        let mut forbidden = false;
        for source in sources.iter() {
            match client.merge_requests(&issue.id, source).await {
                Ok(prs) => refs.extend(prs.into_iter().filter_map(map::merge_request_ref)),
                Err(JiraError::Forbidden(_)) => {
                    forbidden = true;
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        if forbidden {
            tracing::debug!(key = %issue.key, "no dev-status access, skipping its links");
            continue;
        }
        links.insert(IssueKey(issue.key), refs);
    }
    Ok(links)
}

/// The searches behind finding a ticket anywhere in Jira. The key lookup is a
/// query of its own because Jira rejects `key = "FOO-1"` with a 400 when
/// project FOO or the issue does not exist, which would sink the text search
/// with it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AnywhereJql {
    pub by_key: Option<String>,
    pub by_text: Option<String>,
}

pub fn anywhere_jql(query: &str) -> AnywhereJql {
    let words: Vec<&str> = query.split_whitespace().collect();
    let by_key = match words.as_slice() {
        [word] => issue_key(word).map(|key| format!("key = \"{key}\"")),
        _ => None,
    };
    let by_text = words
        .iter()
        .any(|word| word.chars().any(char::is_alphanumeric))
        .then(|| {
            let text = words
                .iter()
                .map(|word| lucene_word(word))
                .collect::<Vec<_>>()
                .join(" ");
            let exact = format!("text ~ \"{}\"", jql_string(&text));
            // A trailing `*` finds "export" while "expo" is typed. Wildcard
            // terms skip Jira's analyzer (no stemming, no lowercasing, no
            // splitting on punctuation), so the plain search stays alongside
            // for whole words, the prefix is lowercased, and a last word
            // with punctuation gets no wildcard, as it would match nothing.
            let last = words.last().copied().unwrap_or_default();
            let clause = if last.chars().all(char::is_alphanumeric) {
                let prefix = format!("{}*", text.to_lowercase());
                format!("({exact} OR text ~ \"{}\")", jql_string(&prefix))
            } else {
                exact
            };
            format!("{clause} ORDER BY updated DESC")
        });
    AnywhereJql { by_key, by_text }
}

/// `abc-12` as the key `ABC-12`, matching `[A-Z][A-Z0-9_]+-\d+`.
fn issue_key(word: &str) -> Option<String> {
    let (project, number) = word.rsplit_once('-')?;
    let mut chars = project.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && project.len() >= 2
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit());
    valid.then(|| word.to_ascii_uppercase())
}

/// A word as a literal Lucene term: its operators escaped, and AND, OR and
/// NOT lowercased so they are searched for rather than parsed.
fn lucene_word(word: &str) -> String {
    if matches!(word, "AND" | "OR" | "NOT") {
        return word.to_lowercase();
    }
    let mut escaped = String::with_capacity(word.len());
    for c in word.chars() {
        if "+-&|!(){}[]^~*?:\\/\"".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

fn jql_string(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Tickets anywhere in Jira matching `query`, the one with that exact key
/// first, then the most recently updated.
pub async fn search_anywhere(
    client: &JiraClient,
    query: &str,
    limit: usize,
) -> Result<Vec<Issue>, JiraError> {
    let jql = anywhere_jql(query);
    if limit == 0 {
        return Ok(Vec::new());
    }
    let by_key = async {
        let Some(jql) = &jql.by_key else {
            return Ok(Vec::new());
        };
        match client.search_page(jql, 1).await {
            Err(JiraError::Rejected(_))
            | Err(JiraError::Http {
                status: reqwest::StatusCode::BAD_REQUEST,
                ..
            }) => {
                tracing::debug!(jql, "no such Jira issue key");
                Ok(Vec::new())
            }
            result => result,
        }
    };
    let by_text = async {
        match &jql.by_text {
            Some(jql) => client.search_page(jql, limit).await,
            None => Ok(Vec::new()),
        }
    };
    let (by_key, by_text) = tokio::try_join!(by_key, by_text)?;

    let mut seen = std::collections::HashSet::new();
    Ok(by_key
        .into_iter()
        .chain(by_text)
        .filter(|raw| seen.insert(raw.key.clone()))
        .take(limit)
        .enumerate()
        .map(|(rank, raw)| map::issue(raw, rank as u32, client.host()))
        .collect())
}

/// Values a ticket can be matched on, each with what it says about
/// itself: a project's name, a component's project.
pub async fn match_values(
    client: &JiraClient,
    field: crate::config::settings::RepoField,
    projects: &[String],
) -> Result<Vec<(String, String)>, JiraError> {
    use crate::config::settings::RepoField;
    Ok(match field {
        RepoField::Projects => client
            .projects()
            .await?
            .into_iter()
            .map(|p| (p.key, p.name))
            .collect(),
        RepoField::Components => {
            let mut all = Vec::new();
            for project in projects {
                match client.components(project).await {
                    Ok(found) => {
                        all.extend(found.into_iter().map(|c| (c.name, project.clone())));
                    }
                    // One project out of reach leaves the others' components.
                    Err(err @ (JiraError::NotFound(_) | JiraError::Forbidden(_))) => {
                        tracing::debug!(%project, %err, "no components from this project");
                    }
                    Err(err) => return Err(err),
                }
            }
            all
        }
        RepoField::Labels => client
            .labels()
            .await?
            .into_iter()
            .map(|label| (label, String::new()))
            .collect(),
        RepoField::Aliases | RepoField::Default | RepoField::Strategy | RepoField::Setup => {
            vec![]
        }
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

    #[test]
    fn anywhere_jql_searches_text_with_a_prefix_on_the_last_word() {
        assert_eq!(
            anywhere_jql("  fix Expo "),
            AnywhereJql {
                by_key: None,
                by_text: Some(
                    r#"(text ~ "fix Expo" OR text ~ "fix expo*") ORDER BY updated DESC"#.into()
                ),
            }
        );
    }

    #[test]
    fn anywhere_jql_looks_up_a_key_on_its_own() {
        let jql = anywhere_jql("orb-12");
        assert_eq!(jql.by_key.as_deref(), Some(r#"key = "ORB-12""#));
        assert_eq!(
            jql.by_text.as_deref(),
            Some(r#"text ~ "orb\\-12" ORDER BY updated DESC"#)
        );

        for not_a_key in ["S-1", "1AB-2", "AB-", "AB-1x", "AB-1 export", "A.B-1"] {
            assert_eq!(anywhere_jql(not_a_key).by_key, None, "{not_a_key}");
        }
        assert_eq!(
            anywhere_jql("MY_PROJ2-7").by_key.as_deref(),
            Some(r#"key = "MY_PROJ2-7""#)
        );
    }

    #[test]
    fn anywhere_jql_escapes_quotes_backslashes_and_lucene_operators() {
        assert_eq!(
            anywhere_jql(r#"say "hi""#).by_text.as_deref(),
            Some(r#"text ~ "say \\\"hi\\\"" ORDER BY updated DESC"#)
        );
        assert_eq!(
            anywhere_jql(r"a+b (c) C:\tmp").by_text.as_deref(),
            Some(r#"text ~ "a\\+b \\(c\\) C\\:\\\\tmp" ORDER BY updated DESC"#)
        );
        assert_eq!(
            anywhere_jql("cats AND dogs").by_text.as_deref(),
            Some(r#"(text ~ "cats and dogs" OR text ~ "cats and dogs*") ORDER BY updated DESC"#)
        );
    }

    #[test]
    fn anywhere_jql_asks_nothing_without_words() {
        assert_eq!(anywhere_jql(""), AnywhereJql::default());
        assert_eq!(anywhere_jql("   "), AnywhereJql::default());
        assert_eq!(anywhere_jql("?! -"), AnywhereJql::default());
    }

    #[tokio::test]
    async fn search_anywhere_puts_the_key_first_and_survives_an_unknown_key() {
        use secrecy::SecretString;
        use serde_json::json;
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        fn issue(key: &str) -> serde_json::Value {
            json!({
                "key": key,
                "fields": {
                    "summary": "s",
                    "status": {"id": "1", "name": "To Do", "statusCategory": {"key": "new"}},
                    "updated": "2026-11-20T10:30:00.000+0100"
                }
            })
        }

        let server = MockServer::start().await;
        let by_key = |key: &str| format!("key = \"{key}\"");
        Mock::given(method("GET"))
            .and(path("/rest/api/3/search/jql"))
            .and(query_param("jql", by_key("AB-1")))
            .and(query_param("maxResults", "1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"issues": [issue("AB-1")]})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/search/jql"))
            .and(query_param("jql", by_key("NOPE-1")))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "errorMessages": ["The value 'NOPE-1' does not exist for the field 'key'."]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/search/jql"))
            .and(query_param("jql", anywhere_jql("ab-1").by_text.unwrap()))
            .and(query_param("maxResults", "2"))
            .and(query_param("fields", dto::ISSUE_FIELDS))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [issue("AB-1"), issue("AB-7"), issue("AB-9")]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/search/jql"))
            .and(query_param("jql", anywhere_jql("nope-1").by_text.unwrap()))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"issues": [issue("AB-3")]})),
            )
            .mount(&server)
            .await;

        let client =
            JiraClient::new(&server.uri(), "me@example.com", SecretString::from("t")).unwrap();
        let keys = |issues: Vec<Issue>| -> Vec<String> {
            issues.into_iter().map(|issue| issue.key.0).collect()
        };
        let found = search_anywhere(&client, "ab-1", 2).await.unwrap();
        assert_eq!(found[0].url, format!("{}/browse/AB-1", server.uri()));
        assert_eq!(keys(found), ["AB-1", "AB-7"]);
        assert_eq!(
            keys(search_anywhere(&client, "nope-1", 5).await.unwrap()),
            ["AB-3"]
        );
        assert!(search_anywhere(&client, " ", 5).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn fetch_mr_links_skips_forbidden_issues() {
        use secrecy::SecretString;
        use serde_json::json;
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        // Two board issues have merge requests, the forbidden one first.
        Mock::given(method("GET"))
            .and(path("/rest/api/3/search/jql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [{"id": "1", "key": "ADM-1"}, {"id": "2", "key": "ORB-2"}]
            })))
            .mount(&server)
            .await;
        // Source discovery skips the forbidden issue and takes the next one's.
        Mock::given(method("GET"))
            .and(path("/rest/dev-status/latest/issue/summary"))
            .and(query_param("issueId", "1"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/dev-status/latest/issue/summary"))
            .and(query_param("issueId", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "summary": {"pullrequest": {"byInstanceType": {"gl": {}}}}
            })))
            .mount(&server)
            .await;
        // Detail: the forbidden issue 403s, the other returns a merge request.
        Mock::given(method("GET"))
            .and(path("/rest/dev-status/latest/issue/detail"))
            .and(query_param("issueId", "1"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/dev-status/latest/issue/detail"))
            .and(query_param("issueId", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "detail": [{"pullRequests": [{
                    "id": "grp/proj!7", "name": "T", "url": "http://x/7",
                    "status": "OPEN", "source": {"branch": "b"}
                }]}]
            })))
            .mount(&server)
            .await;

        let client =
            JiraClient::new(&server.uri(), "me@example.com", SecretString::from("t")).unwrap();
        let mut sources = Vec::new();
        let links = fetch_mr_links(&client, &["ADM-1".into(), "ORB-2".into()], &mut sources)
            .await
            .unwrap();

        assert_eq!(sources, ["gl"]);
        assert!(!links.contains_key(&IssueKey("ADM-1".into())));
        let refs = &links[&IssueKey("ORB-2".into())];
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].project_and_iid(), Some(("grp/proj", 7)));
    }
}
