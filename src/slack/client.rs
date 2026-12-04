use std::time::Duration;

use reqwest::{StatusCode, header};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde::de::DeserializeOwned;

const API: &str = "https://slack.com/api";
const PAGE_SIZE: &str = "200";
/// A big workspace's `users.list` is tens of pages; this only stops a
/// cursor that never ends.
const MAX_PAGES: usize = 100;

#[derive(Debug, thiserror::Error)]
pub enum SlackError {
    #[error("Slack signed you out: run kanso slack login")]
    SignedOut,
    #[error("Slack rate limit hit")]
    RateLimited(Option<Duration>),
    #[error("Slack: {0}")]
    Api(String),
    #[error("Slack returned {0}")]
    Http(StatusCode),
    #[error("{}", network_message(.0))]
    Network(#[source] reqwest::Error),
    #[error("unexpected response from Slack: {0}")]
    Decode(#[source] serde_json::Error),
}

fn network_message(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "Slack timed out"
    } else if err.is_connect() {
        "cannot connect to Slack"
    } else {
        "network error talking to Slack"
    }
}

/// The Web API as the Slack web client calls it: the session token in the
/// form body and the browser's `d` cookie, which the token needs.
#[derive(Clone)]
pub struct SlackClient {
    http: reqwest::Client,
    api: String,
    token: SecretString,
    cookie: SecretString,
}

#[derive(Deserialize)]
struct Envelope {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize, Default)]
struct Paging {
    #[serde(default)]
    response_metadata: Option<NextCursor>,
}

#[derive(Deserialize, Default)]
struct NextCursor {
    #[serde(default)]
    next_cursor: String,
}

impl SlackClient {
    pub fn new(token: SecretString, cookie: SecretString) -> Result<Self, SlackError> {
        Self::with_api(API, token, cookie)
    }

    pub fn with_api(
        api: &str,
        token: SecretString,
        cookie: SecretString,
    ) -> Result<Self, SlackError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("kanso/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(SlackError::Network)?;
        let token = SecretString::from(clean_token(token.expose_secret()));
        let cookie = SecretString::from(clean_cookie(cookie.expose_secret()));
        Ok(Self {
            http,
            api: api.trim_end_matches('/').to_owned(),
            token,
            cookie,
        })
    }

    /// One Web API method. Slack answers 200 with `ok: false` for most
    /// failures, so the envelope decides, not the status.
    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &[(&str, &str)],
    ) -> Result<T, SlackError> {
        let mut form: Vec<(&str, &str)> = vec![("token", self.token.expose_secret())];
        form.extend_from_slice(params);
        let response = self
            .http
            .post(format!("{}/{method}", self.api))
            .header(header::COOKIE, format!("d={}", self.cookie.expose_secret()))
            .form(&form)
            .send()
            .await
            .map_err(SlackError::Network)?;
        let bytes = Self::check(method, response)
            .await?
            .bytes()
            .await
            .map_err(SlackError::Network)?;
        let envelope: Envelope = serde_json::from_slice(&bytes).map_err(SlackError::Decode)?;
        if !envelope.ok {
            let error = envelope.error.unwrap_or_else(|| "unknown error".into());
            tracing::debug!(method, %error, "Slack answered with an error");
            return Err(match error.as_str() {
                "invalid_auth" | "not_authed" | "token_revoked" | "token_expired"
                | "account_inactive" => SlackError::SignedOut,
                "ratelimited" => SlackError::RateLimited(None),
                _ => SlackError::Api(error),
            });
        }
        serde_json::from_slice(&bytes).map_err(SlackError::Decode)
    }

    /// A list method followed through `response_metadata.next_cursor`.
    pub async fn pages<P: DeserializeOwned, T>(
        &self,
        method: &str,
        params: &[(&str, &str)],
        items: impl Fn(P) -> Vec<T>,
    ) -> Result<Vec<T>, SlackError> {
        #[derive(Deserialize)]
        struct Page<P> {
            #[serde(flatten)]
            paging: Paging,
            #[serde(flatten)]
            page: P,
        }
        let mut all = Vec::new();
        let mut cursor = String::new();
        for _ in 0..MAX_PAGES {
            let mut query = params.to_vec();
            query.push(("limit", PAGE_SIZE));
            if !cursor.is_empty() {
                query.push(("cursor", cursor.as_str()));
            }
            let page: Page<P> = self.call(method, &query).await?;
            all.extend(items(page.page));
            cursor = page
                .paging
                .response_metadata
                .map(|m| m.next_cursor)
                .unwrap_or_default();
            if cursor.is_empty() {
                return Ok(all);
            }
        }
        tracing::warn!(
            method,
            pages = MAX_PAGES,
            "Slack list stopped at the page limit"
        );
        Ok(all)
    }

    /// A file Slack hosts (an image in a message). The session only goes
    /// along to Slack's own hosts, never to a file hosted elsewhere.
    pub async fn bytes(&self, url: &str) -> Result<Vec<u8>, SlackError> {
        let mut request = self.http.get(url);
        if slack_host(url) {
            request = request
                .bearer_auth(self.token.expose_secret())
                .header(header::COOKIE, format!("d={}", self.cookie.expose_secret()));
        }
        let response = request.send().await.map_err(SlackError::Network)?;
        let bytes = Self::check("file", response)
            .await?
            .bytes()
            .await
            .map_err(SlackError::Network)?;
        Ok(bytes.to_vec())
    }

    /// Every call passes here, so this is where each one is logged. The
    /// secrets travel in the body and a header, never in the URL.
    async fn check(
        method: &str,
        response: reqwest::Response,
    ) -> Result<reqwest::Response, SlackError> {
        let status = response.status();
        if status.is_success() {
            tracing::trace!(method, %status, "Slack");
            return Ok(response);
        }
        tracing::debug!(method, %status, "Slack answered with an error");
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .map(Duration::from_secs);
        Err(match status {
            StatusCode::TOO_MANY_REQUESTS => SlackError::RateLimited(retry_after),
            StatusCode::UNAUTHORIZED => SlackError::SignedOut,
            _ => SlackError::Http(status),
        })
    }
}

fn slack_host(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host == "slack.com" || host.ends_with(".slack.com"))
    })
}

/// What a user copies from the developer tools often carries the field
/// name too (`token=xoxc-…`).
fn clean_token(raw: &str) -> String {
    let raw = raw.trim();
    raw.strip_prefix("token=").unwrap_or(raw).trim().to_owned()
}

/// The cookie as a `Cookie` header needs it: without a pasted `d=` or
/// trailing `;`, and percent-encoded, which browsers show it as in one
/// place and not in another.
fn clean_cookie(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw.strip_prefix("d=").unwrap_or(raw);
    let raw = raw.trim_end_matches(';').trim();
    if raw.contains('%') {
        return raw.to_owned();
    }
    let mut encoded = String::with_capacity(raw.len() * 3 / 2);
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[derive(Debug, Deserialize)]
    struct Auth {
        user: String,
    }

    fn client(server: &MockServer) -> SlackClient {
        SlackClient::with_api(
            &server.uri(),
            SecretString::from("token=xoxc-1"),
            SecretString::from("d=ab/c+d=;"),
        )
        .unwrap()
    }

    #[test]
    fn the_session_only_goes_to_slack() {
        assert!(slack_host("https://files.slack.com/files-pri/T1-F1/a.png"));
        assert!(!slack_host("https://slack.com.evil.example/a.png"));
        assert!(!slack_host("http://files.slack.com/a.png"));
        assert!(!slack_host("https://example.com/slack.com"));
    }

    #[test]
    fn cleans_what_is_pasted() {
        assert_eq!(clean_token(" token=xoxc-1 "), "xoxc-1");
        assert_eq!(clean_token("xoxc-1"), "xoxc-1");
        assert_eq!(clean_cookie("d=ab/c+d=;"), "ab%2Fc%2Bd%3D");
        assert_eq!(clean_cookie("ab%2Fc"), "ab%2Fc");
    }

    #[tokio::test]
    async fn sends_the_token_and_the_cookie() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth.test"))
            .and(header("cookie", "d=ab%2Fc%2Bd%3D"))
            .and(body_string_contains("token=xoxc-1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"ok": true, "user": "ada"})),
            )
            .mount(&server)
            .await;
        let auth: Auth = client(&server).call("auth.test", &[]).await.unwrap();
        assert_eq!(auth.user, "ada");
    }

    #[tokio::test]
    async fn maps_errors() {
        let server = MockServer::start().await;
        Mock::given(path("/auth.test"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": false, "error": "invalid_auth"})),
            )
            .mount(&server)
            .await;
        Mock::given(path("/chat.postMessage"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": false, "error": "channel_not_found"})),
            )
            .mount(&server)
            .await;
        Mock::given(path("/users.list"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "7"))
            .mount(&server)
            .await;
        let client = client(&server);
        assert!(matches!(
            client.call::<Auth>("auth.test", &[]).await,
            Err(SlackError::SignedOut)
        ));
        assert!(matches!(
            client.call::<Auth>("chat.postMessage", &[]).await,
            Err(SlackError::Api(e)) if e == "channel_not_found"
        ));
        assert!(matches!(
            client.call::<Auth>("users.list", &[]).await,
            Err(SlackError::RateLimited(Some(d))) if d == Duration::from_secs(7)
        ));
    }

    #[tokio::test]
    async fn follows_the_cursor() {
        #[derive(Deserialize)]
        struct Members {
            members: Vec<Auth>,
        }
        let server = MockServer::start().await;
        Mock::given(path("/users.list"))
            .and(body_string_contains("cursor=next"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true, "members": [{"user": "b"}],
                "response_metadata": {"next_cursor": ""}
            })))
            .mount(&server)
            .await;
        Mock::given(path("/users.list"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true, "members": [{"user": "a"}],
                "response_metadata": {"next_cursor": "next"}
            })))
            .mount(&server)
            .await;
        let users = client(&server)
            .pages("users.list", &[], |p: Members| p.members)
            .await
            .unwrap();
        let names: Vec<_> = users.into_iter().map(|u| u.user).collect();
        assert_eq!(names, ["a", "b"]);
    }
}
