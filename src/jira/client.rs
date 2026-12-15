use std::time::Duration;

use reqwest::{StatusCode, header};
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;

use super::{adf, dto};
use crate::domain::issue::NewIssue;

const PAGE_SIZE: u32 = 100;
/// Guards against a server that keeps handing out page tokens.
const MAX_PAGES: usize = 50;

#[derive(Debug, thiserror::Error)]
pub enum JiraError {
    #[error("Jira rejected the credentials (check email and API token)")]
    Unauthorized,
    #[error("Jira denied access to {0}")]
    Forbidden(String),
    #[error("Jira returned 404 for {0}")]
    NotFound(String),
    #[error("Jira refused: {0}")]
    Rejected(String),
    #[error("Jira rate limit hit")]
    RateLimited(Option<Duration>),
    #[error("Jira returned {status} for {path}: {body}")]
    Http {
        status: StatusCode,
        path: String,
        body: String,
    },
    #[error("{}", network_message(.0))]
    Network(#[source] reqwest::Error),
    #[error("unexpected response from Jira for {path}: {source}")]
    Decode {
        path: String,
        #[source]
        source: serde_json::Error,
    },
}

/// reqwest's own message embeds the full URL, which is noise in a status bar.
/// The complete error still goes to the log.
fn network_message(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "Jira timed out"
    } else if err.is_connect() {
        "cannot connect to Jira"
    } else if err.is_decode() || err.is_body() {
        "Jira sent an incomplete response"
    } else {
        "network error talking to Jira"
    }
}

/// Jira explains rejected requests in `errorMessages` and per-field `errors`.
fn error_message(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let mut messages: Vec<String> = value
        .get("errorMessages")
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str().map(str::to_owned))
        .collect();
    if let Some(errors) = value.get("errors").and_then(|e| e.as_object()) {
        messages.extend(
            errors
                .values()
                .filter_map(|m| m.as_str().map(str::to_owned)),
        );
    }
    (!messages.is_empty()).then(|| messages.join("; "))
}

#[derive(Clone)]
pub struct JiraClient {
    http: reqwest::Client,
    host: String,
    email: String,
    token: SecretString,
}

impl JiraClient {
    pub fn new(host: &str, email: &str, token: SecretString) -> Result<Self, JiraError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("kanso/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(JiraError::Network)?;
        Ok(Self {
            http,
            host: host.trim_end_matches('/').to_owned(),
            email: email.to_owned(),
            token,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The raw bytes behind an absolute attachment URL. Jira redirects the
    /// content endpoint to signed media storage; reqwest follows it and drops
    /// the credentials on the cross-host hop, which is what that storage wants.
    pub async fn bytes(&self, url: &str) -> Result<Vec<u8>, JiraError> {
        let response = self
            .http
            .get(url)
            .basic_auth(&self.email, Some(self.token.expose_secret()))
            .send()
            .await
            .map_err(JiraError::Network)?;
        let response = Self::check(response, url).await?;
        Ok(response.bytes().await.map_err(JiraError::Network)?.to_vec())
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, JiraError> {
        let response = self
            .http
            .get(format!("{}{path}", self.host))
            .basic_auth(&self.email, Some(self.token.expose_secret()))
            .header(header::ACCEPT, "application/json")
            .query(query)
            .send()
            .await
            .map_err(JiraError::Network)?;
        Self::decode(Self::check(response, path).await?, path).await
    }

    async fn decode<T: DeserializeOwned>(
        response: reqwest::Response,
        path: &str,
    ) -> Result<T, JiraError> {
        let bytes = response.bytes().await.map_err(JiraError::Network)?;
        serde_json::from_slice(&bytes).map_err(|source| JiraError::Decode {
            path: path.to_owned(),
            source,
        })
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<(), JiraError> {
        self.request(method, path, body).await.map(drop)
    }

    /// Like `send`, for writes whose answer Kanso needs.
    async fn send_for<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<T, JiraError> {
        Self::decode(self.request(method, path, body).await?, path).await
    }

    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response, JiraError> {
        let response = self
            .http
            .request(method, format!("{}{path}", self.host))
            .basic_auth(&self.email, Some(self.token.expose_secret()))
            .header(header::ACCEPT, "application/json")
            .json(body)
            .send()
            .await
            .map_err(JiraError::Network)?;
        Self::check(response, path).await
    }

    /// Follows a list paged with `startAt` until its `total` is reached or a
    /// page comes back empty; `items` takes a page apart into its entries and
    /// that total.
    async fn offset_pages<P: DeserializeOwned, T>(
        &self,
        path: &str,
        items: impl Fn(P) -> (Vec<T>, Option<usize>),
    ) -> Result<Vec<T>, JiraError> {
        let page_size = PAGE_SIZE.to_string();
        let mut all = Vec::new();
        for _ in 0..MAX_PAGES {
            // Advancing by what arrived rather than by the page size asked
            // for keeps working when Jira caps pages lower.
            let start = all.len().to_string();
            let page: P = self
                .get(
                    path,
                    &[
                        ("startAt", start.as_str()),
                        ("maxResults", page_size.as_str()),
                    ],
                )
                .await?;
            let (found, total) = items(page);
            let short = found.len() < PAGE_SIZE as usize;
            let empty = found.is_empty();
            all.extend(found);
            let done = match total {
                Some(total) => all.len() >= total,
                None => short,
            };
            if empty || done {
                return Ok(all);
            }
        }
        tracing::warn!(
            path,
            pages = MAX_PAGES,
            "Jira list stopped at the page limit"
        );
        Ok(all)
    }

    async fn check(
        response: reqwest::Response,
        path: &str,
    ) -> Result<reqwest::Response, JiraError> {
        // Every call passes here, so this is where each one is logged; the
        // credentials travel in a header, never in the URL.
        let status = response.status();
        if status.is_success() {
            tracing::trace!(url = %response.url(), %status, "Jira");
            return Ok(response);
        }
        tracing::debug!(url = %response.url(), %status, "Jira answered with an error");
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .map(Duration::from_secs);
        let body = response.text().await.unwrap_or_default();
        Err(match status {
            StatusCode::UNAUTHORIZED => JiraError::Unauthorized,
            StatusCode::FORBIDDEN => JiraError::Forbidden(path.to_owned()),
            StatusCode::NOT_FOUND => JiraError::NotFound(path.to_owned()),
            StatusCode::TOO_MANY_REQUESTS => JiraError::RateLimited(retry_after),
            StatusCode::BAD_REQUEST if let Some(message) = error_message(&body) => {
                JiraError::Rejected(message)
            }
            _ => JiraError::Http {
                status,
                path: path.to_owned(),
                body: body.chars().take(300).collect(),
            },
        })
    }

    /// The newest `max` comments of a ticket, newest first.
    pub async fn comments(&self, key: &str, max: usize) -> Result<dto::CommentPage, JiraError> {
        self.get(
            &format!("/rest/api/3/issue/{key}/comment"),
            &[("orderBy", "-created"), ("maxResults", &max.to_string())],
        )
        .await
    }

    /// Adds a comment, its body in Jira's document format.
    pub async fn add_comment(&self, key: &str, body: serde_json::Value) -> Result<(), JiraError> {
        self.send(
            reqwest::Method::POST,
            &format!("/rest/api/3/issue/{key}/comment"),
            &serde_json::json!({ "body": body }),
        )
        .await
    }

    pub async fn transitions(&self, key: &str) -> Result<Vec<dto::Transition>, JiraError> {
        let page: dto::Transitions = self
            .get(
                &format!("/rest/api/3/issue/{key}/transitions"),
                &[("expand", "transitions.fields")],
            )
            .await?;
        Ok(page.transitions)
    }

    pub async fn transition(&self, key: &str, transition_id: &str) -> Result<(), JiraError> {
        self.send(
            reqwest::Method::POST,
            &format!("/rest/api/3/issue/{key}/transitions"),
            &serde_json::json!({ "transition": { "id": transition_id } }),
        )
        .await
    }

    /// Assigns the issue to `account_id`, or unassigns it with `None`.
    pub async fn assign(&self, key: &str, account_id: Option<&str>) -> Result<(), JiraError> {
        self.send(
            reqwest::Method::PUT,
            &format!("/rest/api/3/issue/{key}/assignee"),
            &serde_json::json!({ "accountId": account_id }),
        )
        .await
    }

    pub async fn move_to_sprint(&self, sprint_id: u64, key: &str) -> Result<(), JiraError> {
        self.send(
            reqwest::Method::POST,
            &format!("/rest/agile/1.0/sprint/{sprint_id}/issue"),
            &serde_json::json!({ "issues": [key] }),
        )
        .await
    }

    pub async fn issue_types(
        &self,
        project_key: &str,
    ) -> Result<Vec<dto::CreateIssueType>, JiraError> {
        self.offset_pages(
            &format!("/rest/api/3/issue/createmeta/{project_key}/issuetypes"),
            |page: dto::CreateMetaIssueTypes| (page.issue_types, page.total),
        )
        .await
    }

    /// Every field the create screen of this issue type has; see
    /// `map::fields_to_fill` for the ones Kanso cannot fill.
    pub async fn create_fields(
        &self,
        project_key: &str,
        issue_type_id: &str,
    ) -> Result<Vec<dto::CreateField>, JiraError> {
        self.offset_pages(
            &format!("/rest/api/3/issue/createmeta/{project_key}/issuetypes/{issue_type_id}"),
            |page: dto::CreateMetaFields| {
                let fields = if page.fields.is_empty() {
                    page.results
                } else {
                    page.fields
                };
                (fields, page.total)
            },
        )
        .await
    }

    /// Creates the ticket and returns its key.
    pub async fn create_issue(&self, new: &NewIssue) -> Result<String, JiraError> {
        let mut fields = serde_json::json!({
            "project": { "key": new.project_key },
            "issuetype": { "id": new.issue_type_id },
            "summary": new.summary,
        });
        if let Some(md) = new
            .description_md
            .as_deref()
            .filter(|md| !md.trim().is_empty())
        {
            fields["description"] = adf::from_markdown(md);
        }
        if let Some(account_id) = &new.assignee_account_id {
            fields["assignee"] = serde_json::json!({ "accountId": account_id });
        }
        if !new.labels.is_empty() {
            fields["labels"] = serde_json::json!(new.labels);
        }
        if let Some(parent) = &new.parent_key {
            fields["parent"] = serde_json::json!({ "key": parent });
        }
        let created: dto::CreatedIssue = self
            .send_for(
                reqwest::Method::POST,
                "/rest/api/3/issue",
                &serde_json::json!({ "fields": fields }),
            )
            .await?;
        Ok(created.key)
    }

    pub async fn myself(&self) -> Result<dto::User, JiraError> {
        self.get("/rest/api/3/myself", &[]).await
    }

    pub async fn board_configuration(
        &self,
        board_id: u64,
    ) -> Result<dto::BoardConfiguration, JiraError> {
        self.get(
            &format!("/rest/agile/1.0/board/{board_id}/configuration"),
            &[],
        )
        .await
    }

    pub async fn boards(&self) -> Result<Vec<dto::Board>, JiraError> {
        const BOARD_PAGE: usize = 50;
        let mut boards = Vec::new();
        for page in 0..MAX_PAGES {
            let start = (page * BOARD_PAGE).to_string();
            let max = BOARD_PAGE.to_string();
            let result: dto::BoardPage = self
                .get(
                    "/rest/agile/1.0/board",
                    &[("startAt", start.as_str()), ("maxResults", max.as_str())],
                )
                .await?;
            let done = result.is_last || result.values.is_empty();
            boards.extend(result.values);
            if done {
                break;
            }
        }
        Ok(boards)
    }

    pub async fn projects(&self) -> Result<Vec<dto::ProjectRef>, JiraError> {
        self.offset_pages("/rest/api/3/project/search", |page: dto::ProjectPage| {
            (page.values, page.total)
        })
        .await
    }

    pub async fn components(&self, project: &str) -> Result<Vec<dto::ComponentRef>, JiraError> {
        self.get(&format!("/rest/api/3/project/{project}/components"), &[])
            .await
    }

    pub async fn labels(&self) -> Result<Vec<String>, JiraError> {
        self.offset_pages("/rest/api/3/label", |page: dto::LabelPage| {
            (page.values, page.total)
        })
        .await
    }

    pub async fn active_sprints(&self, board_id: u64) -> Result<Vec<dto::SprintRef>, JiraError> {
        self.sprints(board_id, "active").await
    }

    /// Sprints that have not started; teams keep their backlog sprint here.
    pub async fn future_sprints(&self, board_id: u64) -> Result<Vec<dto::SprintRef>, JiraError> {
        self.sprints(board_id, "future").await
    }

    async fn sprints(&self, board_id: u64, state: &str) -> Result<Vec<dto::SprintRef>, JiraError> {
        let path = format!("/rest/agile/1.0/board/{board_id}/sprint");
        let mut sprints = Vec::new();
        for page in 0..MAX_PAGES {
            let start = (page * 50).to_string();
            let result: dto::SprintPage = self
                .get(
                    &path,
                    &[
                        ("state", state),
                        ("startAt", start.as_str()),
                        ("maxResults", "50"),
                    ],
                )
                .await?;
            let done = result.is_last || result.values.is_empty();
            sprints.extend(result.values);
            if done {
                break;
            }
        }
        Ok(sprints)
    }

    /// Ids of the given tickets that Jira's development panel links merge
    /// requests to.
    pub async fn issues_with_merge_requests(
        &self,
        keys: &[String],
    ) -> Result<Vec<dto::IssueId>, JiraError> {
        let mut found = Vec::new();
        for chunk in keys.chunks(100) {
            let jql = format!(
                "key in ({}) AND development[pullrequests].all > 0",
                chunk.join(",")
            );
            let page: dto::IdPage = self
                .get(
                    "/rest/api/3/search/jql",
                    &[
                        ("jql", jql.as_str()),
                        ("fields", "summary"),
                        ("maxResults", "100"),
                    ],
                )
                .await?;
            found.extend(page.issues);
        }
        Ok(found)
    }

    /// The development-panel integrations that report merge requests for a
    /// ticket, e.g. "oAuth-gitlab-jira-connect-gitlab.com".
    pub async fn merge_request_sources(&self, issue_id: &str) -> Result<Vec<String>, JiraError> {
        let summary: dto::DevSummary = self
            .get(
                "/rest/dev-status/latest/issue/summary",
                &[("issueId", issue_id)],
            )
            .await?;
        Ok(summary
            .summary
            .pullrequest
            .map(|p| p.by_instance_type.into_keys().collect())
            .unwrap_or_default())
    }

    pub async fn merge_requests(
        &self,
        issue_id: &str,
        source: &str,
    ) -> Result<Vec<dto::DevPullRequest>, JiraError> {
        let detail: dto::DevDetail = self
            .get(
                "/rest/dev-status/latest/issue/detail",
                &[
                    ("issueId", issue_id),
                    ("applicationType", source),
                    ("dataType", "pullrequest"),
                ],
            )
            .await?;
        Ok(detail
            .detail
            .into_iter()
            .flat_map(|d| d.pull_requests)
            .collect())
    }

    pub async fn search(&self, jql: &str) -> Result<Vec<dto::Issue>, JiraError> {
        let page_size = PAGE_SIZE.to_string();
        let mut issues = Vec::new();
        let mut token: Option<String> = None;

        for _ in 0..MAX_PAGES {
            let mut query = vec![
                ("jql", jql),
                ("fields", dto::ISSUE_FIELDS),
                ("maxResults", page_size.as_str()),
            ];
            if let Some(token) = &token {
                query.push(("nextPageToken", token));
            }
            let page: dto::SearchPage = self.get("/rest/api/3/search/jql", &query).await?;
            issues.extend(page.issues);

            match page.next_page_token {
                Some(next) if page.is_last != Some(true) => token = Some(next),
                _ => return Ok(issues),
            }
        }
        tracing::warn!(pages = MAX_PAGES, "Jira search stopped at the page limit");
        Ok(issues)
    }

    pub async fn search_page(&self, jql: &str, max: usize) -> Result<Vec<dto::Issue>, JiraError> {
        let max = max.to_string();
        let page: dto::SearchPage = self
            .get(
                "/rest/api/3/search/jql",
                &[
                    ("jql", jql),
                    ("fields", dto::ISSUE_FIELDS),
                    ("maxResults", max.as_str()),
                ],
            )
            .await?;
        Ok(page.issues)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{header_exists, method, path, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn issue_json(key: &str) -> serde_json::Value {
        json!({
            "key": key,
            "fields": {
                "summary": "s",
                "status": {"id": "1", "name": "To Do", "statusCategory": {"key": "new"}},
                "issuetype": {"name": "Task"},
                "priority": null,
                "assignee": null,
                "reporter": null,
                "updated": "2026-11-20T10:30:00.000+0100",
                "description": null
            }
        })
    }

    async fn client(server: &MockServer) -> JiraClient {
        JiraClient::new(&server.uri(), "me@example.com", SecretString::from("t")).unwrap()
    }

    #[tokio::test]
    async fn search_follows_page_tokens() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/search/jql"))
            .and(query_param_is_missing("nextPageToken"))
            .and(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [issue_json("A-1")],
                "nextPageToken": "p2",
                "isLast": false
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/search/jql"))
            .and(query_param("nextPageToken", "p2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [issue_json("A-2")],
                "isLast": true
            })))
            .expect(1)
            .mount(&server)
            .await;

        let issues = client(&server).await.search("project = A").await.unwrap();
        let keys: Vec<_> = issues.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, ["A-1", "A-2"]);
    }

    #[tokio::test]
    async fn match_values_come_from_projects_components_and_labels() {
        use crate::config::settings::RepoField;
        let server = MockServer::start().await;
        Mock::given(path("/rest/api/3/project/search"))
            .and(query_param("startAt", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "values": [{"key": "ORB", "name": "Acmecorp Development"}],
                "total": 2
            })))
            .mount(&server)
            .await;
        Mock::given(path("/rest/api/3/project/search"))
            .and(query_param("startAt", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "values": [{"key": "OPS", "name": "Operations"}],
                "total": 2
            })))
            .mount(&server)
            .await;
        Mock::given(path("/rest/api/3/project/ORB/components"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!([{"name": "Kestrel", "id": "1"}, {"name": "Cliff"}])),
            )
            .mount(&server)
            .await;
        Mock::given(path("/rest/api/3/project/GONE/components"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(path("/rest/api/3/label"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "values": ["security", "spike"],
                "total": 2,
                "isLast": true
            })))
            .mount(&server)
            .await;

        let client = client(&server).await;
        let values = |field| crate::jira::match_values(&client, field, &[]);
        assert_eq!(
            values(RepoField::Projects).await.unwrap(),
            [
                ("ORB".to_owned(), "Acmecorp Development".to_owned()),
                ("OPS".to_owned(), "Operations".to_owned())
            ]
        );
        assert_eq!(
            values(RepoField::Labels).await.unwrap(),
            [
                ("security".to_owned(), String::new()),
                ("spike".to_owned(), String::new())
            ]
        );
        let components = crate::jira::match_values(
            &client,
            RepoField::Components,
            &["GONE".into(), "ORB".into()],
        )
        .await
        .unwrap();
        assert_eq!(
            components,
            [
                ("Kestrel".to_owned(), "ORB".to_owned()),
                ("Cliff".to_owned(), "ORB".to_owned())
            ],
            "a project out of reach leaves the others"
        );
    }

    #[tokio::test]
    async fn maps_status_codes_to_errors() {
        let server = MockServer::start().await;
        Mock::given(path("/rest/api/3/myself"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        Mock::given(path("/rest/agile/1.0/board/7/configuration"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "12"))
            .mount(&server)
            .await;

        let client = client(&server).await;
        assert!(matches!(
            client.myself().await,
            Err(JiraError::Unauthorized)
        ));
        assert!(matches!(
            client.board_configuration(7).await,
            Err(JiraError::RateLimited(Some(d))) if d == Duration::from_secs(12)
        ));
    }

    #[tokio::test]
    async fn unreachable_host_gives_a_short_message() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let client = JiraClient::new(
            &format!("http://127.0.0.1:{port}"),
            "me@example.com",
            SecretString::from("t"),
        )
        .unwrap();
        let err = client.myself().await.unwrap_err();
        assert_eq!(err.to_string(), "cannot connect to Jira");
    }

    #[tokio::test]
    async fn transitions_list_and_post() {
        use wiremock::matchers::body_json;

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/issue/A-1/transitions"))
            .and(query_param("expand", "transitions.fields"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "transitions": [{
                    "id": "21", "name": "Start",
                    "to": {"id": "3", "name": "In Progress", "statusCategory": {"key": "indeterminate"}},
                    "fields": {"resolution": {"required": true, "hasDefaultValue": false}}
                }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/api/3/issue/A-1/transitions"))
            .and(body_json(json!({"transition": {"id": "21"}})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/api/3/issue/A-2/transitions"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "errorMessages": [], "errors": {"resolution": "Resolution is required."}
            })))
            .mount(&server)
            .await;

        let client = client(&server).await;
        let transitions = client.transitions("A-1").await.unwrap();
        assert_eq!(transitions[0].to.name, "In Progress");
        client.transition("A-1", "21").await.unwrap();
        let err = client.transition("A-2", "21").await.unwrap_err();
        assert_eq!(err.to_string(), "Jira refused: Resolution is required.");
    }

    #[tokio::test]
    async fn issue_types_follow_start_at_pages() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/issue/createmeta/KAN/issuetypes"))
            .and(query_param("startAt", "0"))
            .and(query_param("maxResults", "100"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issueTypes": [
                    {"id": "10000", "name": "Epic", "subtask": false, "hierarchyLevel": 1},
                    {"id": "10001", "name": "Story", "subtask": false, "hierarchyLevel": 0}
                ],
                "maxResults": 2, "startAt": 0, "total": 3
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/issue/createmeta/KAN/issuetypes"))
            .and(query_param("startAt", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issueTypes": [{"id": "10002", "name": "Bug", "subtask": false, "hierarchyLevel": 0}],
                "maxResults": 2, "startAt": 2, "total": 3
            })))
            .expect(1)
            .mount(&server)
            .await;

        let types = client(&server).await.issue_types("KAN").await.unwrap();
        let names: Vec<_> = types.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Epic", "Story", "Bug"]);
    }

    #[tokio::test]
    async fn create_fields_read_fields_or_results() {
        let field = |id: &str, name: &str| json!({"fieldId": id, "key": id, "name": name, "required": true, "hasDefaultValue": false, "operations": ["set"], "schema": {"type": "string"}});
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/issue/createmeta/KAN/issuetypes/10001"))
            .and(query_param("startAt", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "fields": [field("summary", "Summary"), field("customfield_10001", "Team")],
                "maxResults": 100, "startAt": 0, "total": 2
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/3/issue/createmeta/KAN/issuetypes/10002"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "results": [field("components", "Component/s")]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = client(&server).await;
        let story = client.create_fields("KAN", "10001").await.unwrap();
        let ids: Vec<_> = story.iter().map(|f| f.field_id.as_str()).collect();
        assert_eq!(ids, ["summary", "customfield_10001"]);
        let bug = client.create_fields("KAN", "10002").await.unwrap();
        assert_eq!(bug[0].name, "Component/s");
    }

    #[tokio::test]
    async fn create_issue_posts_fields_and_returns_the_key() {
        use wiremock::matchers::body_json;

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/rest/api/3/issue"))
            .and(body_json(json!({"fields": {
                "project": {"key": "KAN"},
                "issuetype": {"id": "10001"},
                "summary": "Export invoices",
                "description": {"type": "doc", "version": 1, "content": [
                    {"type": "paragraph", "content": [
                        {"type": "text", "text": "As "},
                        {"type": "text", "text": "csv", "marks": [{"type": "strong"}]}
                    ]}
                ]},
                "assignee": {"accountId": "me-123"},
                "labels": ["kanso", "export"],
                "parent": {"key": "KAN-1"}
            }})))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": "10050", "key": "KAN-42", "self": "https://example.atlassian.net/rest/api/3/issue/10050"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/api/3/issue"))
            .and(body_json(json!({"fields": {
                "project": {"key": "KAN"},
                "issuetype": {"id": "10002"},
                "summary": "Bare"
            }})))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(json!({"id": "10051", "key": "KAN-43"})),
            )
            .expect(1)
            .mount(&server)
            .await;

        let client = client(&server).await;
        let key = client
            .create_issue(&NewIssue {
                project_key: "KAN".into(),
                issue_type_id: "10001".into(),
                summary: "Export invoices".into(),
                description_md: Some("As **csv**".into()),
                assignee_account_id: Some("me-123".into()),
                labels: vec!["kanso".into(), "export".into()],
                parent_key: Some("KAN-1".into()),
            })
            .await
            .unwrap();
        assert_eq!(key, "KAN-42");
        let key = client
            .create_issue(&NewIssue {
                project_key: "KAN".into(),
                issue_type_id: "10002".into(),
                summary: "Bare".into(),
                description_md: Some("  \n".into()),
                ..NewIssue::default()
            })
            .await
            .unwrap();
        assert_eq!(key, "KAN-43");
    }

    #[tokio::test]
    async fn create_issue_reports_what_jira_refused() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/rest/api/3/issue"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "errors": {"customfield_10001": "Team is required.", "components": "Component/s is required."}
            })))
            .mount(&server)
            .await;

        let new = NewIssue {
            project_key: "KAN".into(),
            issue_type_id: "10001".into(),
            summary: "s".into(),
            ..NewIssue::default()
        };
        let err = client(&server).await.create_issue(&new).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Jira refused: Component/s is required.; Team is required."
        );
    }

    #[tokio::test]
    async fn assign_and_unassign() {
        use wiremock::matchers::body_json;

        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/rest/api/3/issue/A-1/assignee"))
            .and(body_json(json!({"accountId": "me-123"})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/rest/api/3/issue/A-1/assignee"))
            .and(body_json(json!({"accountId": null})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let client = client(&server).await;
        client.assign("A-1", Some("me-123")).await.unwrap();
        client.assign("A-1", None).await.unwrap();
    }

    #[tokio::test]
    async fn moves_an_issue_into_a_sprint() {
        use wiremock::matchers::body_json;

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/rest/agile/1.0/sprint/176/issue"))
            .and(body_json(json!({"issues": ["A-1"]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        client(&server)
            .await
            .move_to_sprint(176, "A-1")
            .await
            .unwrap();
    }
}
