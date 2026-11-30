use std::time::Duration;

use reqwest::{StatusCode, header};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub enum GitlabError {
    #[error("GitLab rejected the token (it needs the read_api scope)")]
    Unauthorized,
    #[error("GitLab rate limit hit")]
    RateLimited(Option<Duration>),
    #[error("GitLab returned {status}: {body}")]
    Http { status: StatusCode, body: String },
    #[error("{}", network_message(.0))]
    Network(#[source] reqwest::Error),
    #[error("unexpected response from GitLab: {0}")]
    Decode(#[source] serde_json::Error),
    #[error("GitLab: {0}")]
    Query(String),
}

/// reqwest's own message embeds the full URL; the details go to the log.
fn network_message(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "GitLab timed out"
    } else if err.is_connect() {
        "cannot connect to GitLab"
    } else {
        "network error talking to GitLab"
    }
}

#[derive(Clone)]
pub struct GitlabClient {
    http: reqwest::Client,
    host: String,
    token: SecretString,
}

#[derive(Deserialize)]
struct GraphqlResponse<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Deserialize)]
struct GraphqlError {
    message: String,
}

impl GitlabClient {
    pub fn new(host: &str, token: SecretString) -> Result<Self, GitlabError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("kanso/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(GitlabError::Network)?;
        Ok(Self {
            http,
            host: host.trim_end_matches('/').to_owned(),
            token,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub async fn graphql<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
    ) -> Result<T, GitlabError> {
        let response = self
            .http
            .post(format!("{}/api/graphql", self.host))
            .bearer_auth(self.token.expose_secret())
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .map_err(GitlabError::Network)?;
        let bytes = Self::check(response)
            .await?
            .bytes()
            .await
            .map_err(GitlabError::Network)?;
        let parsed: GraphqlResponse<T> =
            serde_json::from_slice(&bytes).map_err(GitlabError::Decode)?;
        match (parsed.data, parsed.errors.is_empty()) {
            (Some(data), true) => Ok(data),
            // An invalid token on GraphQL is a 200 with no data and an error.
            (None, true) => Err(GitlabError::Unauthorized),
            (_, false) => Err(GitlabError::Query(
                parsed
                    .errors
                    .into_iter()
                    .map(|e| e.message)
                    .collect::<Vec<_>>()
                    .join("; "),
            )),
        }
    }

    /// A file by full URL. The token only goes along to this GitLab's own
    /// host, never to an image hosted elsewhere.
    pub async fn bytes(&self, url: &str) -> Result<Vec<u8>, GitlabError> {
        let mut request = self.http.get(url);
        if url.starts_with(&format!("{}/", self.host)) {
            request = request.bearer_auth(self.token.expose_secret());
        }
        let response = request.send().await.map_err(GitlabError::Network)?;
        let bytes = Self::check(response)
            .await?
            .bytes()
            .await
            .map_err(GitlabError::Network)?;
        Ok(bytes.to_vec())
    }

    /// A REST call returning plain text, such as a job's log.
    pub async fn rest_text(&self, path: &str) -> Result<String, GitlabError> {
        let response = self
            .http
            .get(format!("{}/api/v4{path}", self.host))
            .bearer_auth(self.token.expose_secret())
            .send()
            .await
            .map_err(GitlabError::Network)?;
        Self::check(response)
            .await?
            .text()
            .await
            .map_err(GitlabError::Network)
    }

    #[allow(dead_code)]
    pub async fn rest_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, GitlabError> {
        let response = self
            .http
            .get(format!("{}/api/v4{path}", self.host))
            .bearer_auth(self.token.expose_secret())
            .query(query)
            .send()
            .await
            .map_err(GitlabError::Network)?;
        let bytes = Self::check(response)
            .await?
            .bytes()
            .await
            .map_err(GitlabError::Network)?;
        serde_json::from_slice(&bytes).map_err(GitlabError::Decode)
    }

    /// A REST call that changes something, with a JSON body; only success
    /// matters, not what GitLab answers with.
    pub async fn rest_send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &Value,
    ) -> Result<(), GitlabError> {
        let response = self
            .http
            .request(method, format!("{}/api/v4{path}", self.host))
            .bearer_auth(self.token.expose_secret())
            .json(body)
            .send()
            .await
            .map_err(GitlabError::Network)?;
        Self::check(response).await.map(|_| ())
    }

    /// Every call passes here, so this is where each one is logged; tokens
    /// travel in headers, never in the URL.
    async fn check(response: reqwest::Response) -> Result<reqwest::Response, GitlabError> {
        let status = response.status();
        if status.is_success() {
            tracing::trace!(url = %response.url(), %status, "GitLab");
            return Ok(response);
        }
        tracing::debug!(url = %response.url(), %status, "GitLab answered with an error");
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .map(Duration::from_secs);
        let body = response.text().await.unwrap_or_default();
        Err(match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => GitlabError::Unauthorized,
            StatusCode::TOO_MANY_REQUESTS => GitlabError::RateLimited(retry_after),
            _ => GitlabError::Http {
                status,
                body: body.chars().take(300).collect(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[derive(Debug, Deserialize)]
    struct Me {
        #[serde(rename = "currentUser")]
        current_user: Option<User>,
    }

    #[derive(Debug, Deserialize)]
    struct User {
        username: String,
    }

    async fn client(server: &MockServer) -> GitlabClient {
        GitlabClient::new(&server.uri(), SecretString::from("tok")).unwrap()
    }

    #[tokio::test]
    async fn sends_bearer_token_and_decodes_data() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/graphql"))
            .and(header("authorization", "Bearer tok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"currentUser": {"username": "ada"}}
            })))
            .mount(&server)
            .await;
        let me: Me = client(&server).await.graphql("q", json!({})).await.unwrap();
        assert_eq!(me.current_user.unwrap().username, "ada");
    }

    #[tokio::test]
    async fn maps_errors() {
        let server = MockServer::start().await;
        Mock::given(path("/api/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "errors": [{"message": "Field 'nope' doesn't exist"}]
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(path("/api/graphql"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let client = client(&server).await;
        let first = client.graphql::<Me>("q", json!({})).await.unwrap_err();
        assert_eq!(first.to_string(), "GitLab: Field 'nope' doesn't exist");
        assert!(matches!(
            client.graphql::<Me>("q", json!({})).await,
            Err(GitlabError::Unauthorized)
        ));
    }
}
