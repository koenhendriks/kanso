use std::sync::Arc;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use reqwest::{StatusCode, header};
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;

use super::auth::{self, Tokens};
use super::dto;
use crate::config::{OUTLOOK_REFRESH_KEYRING_ENTRY, store_in_keyring};

/// Microsoft Graph, overridable so wiremock can stand in for it.
const GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";

/// Refresh an access token this long before it actually expires, so a call
/// does not race the expiry.
const REFRESH_SKEW: SignedDuration = SignedDuration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum OutlookError {
    #[error("not signed in to Outlook; run `kanso outlook login`")]
    SignedOut,
    #[error("the sign-in was declined")]
    DeviceDenied,
    #[error("Microsoft rate limit hit")]
    RateLimited(Option<Duration>),
    #[error("Microsoft Graph returned {status}: {body}")]
    Http { status: StatusCode, body: String },
    #[error("Microsoft sign-in failed: {0}")]
    Oauth(String),
    #[error("{}", network_message(.0))]
    Network(#[source] reqwest::Error),
    #[error("unexpected response from Microsoft Graph: {0}")]
    Decode(#[source] serde_json::Error),
}

/// reqwest's own message embeds the full URL; the details go to the log.
fn network_message(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "Microsoft Graph timed out"
    } else if err.is_connect() {
        "cannot connect to Microsoft Graph"
    } else {
        "network error talking to Microsoft Graph"
    }
}

struct TokenCache {
    access: SecretString,
    refresh: SecretString,
    expires_at: Timestamp,
}

#[derive(Clone)]
pub struct OutlookClient {
    http: reqwest::Client,
    base: String,
    client_id: String,
    tenant: String,
    tokens: Arc<Mutex<TokenCache>>,
    /// Whether a rotated refresh token is written back to the keyring. The
    /// standalone `login` already stores it, and a `cmd:`/`env:` source cannot
    /// be written to, so only a keyring-backed client persists rotations.
    persist_refresh: bool,
}

impl OutlookClient {
    pub fn new(
        client_id: String,
        tenant: String,
        refresh: SecretString,
        persist_refresh: bool,
    ) -> Result<Self, OutlookError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("kanso/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(OutlookError::Network)?;
        Ok(Self {
            http,
            base: GRAPH_BASE.to_owned(),
            client_id,
            tenant,
            tokens: Arc::new(Mutex::new(TokenCache {
                access: SecretString::from(String::new()),
                // Forces the first call to refresh before it runs.
                refresh,
                expires_at: Timestamp::UNIX_EPOCH,
            })),
            persist_refresh,
        })
    }

    #[cfg(test)]
    fn with_base(mut self, base: &str) -> Self {
        self.base = base.trim_end_matches('/').to_owned();
        self
    }

    /// A valid access token, refreshing when it is within the skew of expiry.
    /// A rotated refresh token is stored back so the next run starts fresh.
    async fn access_token(&self) -> Result<SecretString, OutlookError> {
        let mut cache = self.tokens.lock().await;
        if Timestamp::now() + REFRESH_SKEW < cache.expires_at {
            return Ok(cache.access.clone());
        }
        let refreshed =
            auth::refresh(&self.http, &self.client_id, &self.tenant, &cache.refresh).await?;
        self.remember(&mut cache, refreshed);
        Ok(cache.access.clone())
    }

    fn remember(&self, cache: &mut TokenCache, tokens: Tokens) {
        cache.access = tokens.access;
        cache.expires_at = tokens.expires_at;
        let rotated = tokens.refresh.expose_secret();
        if !rotated.is_empty() && rotated != cache.refresh.expose_secret() {
            cache.refresh = tokens.refresh.clone();
            if self.persist_refresh
                && let Err(e) = store_in_keyring(OUTLOOK_REFRESH_KEYRING_ENTRY, rotated)
            {
                tracing::warn!(%e, "could not store the rotated Outlook refresh token");
            }
        }
    }

    pub async fn me(&self) -> Result<dto::User, OutlookError> {
        self.get_json("/me", &[]).await
    }

    pub async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, OutlookError> {
        let token = self.access_token().await?;
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(token.expose_secret())
            .query(query)
            .send()
            .await
            .map_err(OutlookError::Network)?;
        let bytes = Self::check(response)
            .await?
            .bytes()
            .await
            .map_err(OutlookError::Network)?;
        serde_json::from_slice(&bytes).map_err(OutlookError::Decode)
    }

    /// Every call passes here, so this is where each one is logged; tokens
    /// travel in headers, never in the URL.
    async fn check(response: reqwest::Response) -> Result<reqwest::Response, OutlookError> {
        let status = response.status();
        if status.is_success() {
            tracing::trace!(url = %response.url(), %status, "Graph");
            return Ok(response);
        }
        tracing::debug!(url = %response.url(), %status, "Graph answered with an error");
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .map(Duration::from_secs);
        let body = response.text().await.unwrap_or_default();
        Err(match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => OutlookError::SignedOut,
            StatusCode::TOO_MANY_REQUESTS => OutlookError::RateLimited(retry_after),
            _ => OutlookError::Http {
                status,
                body: body.chars().take(300).collect(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use secrecy::SecretString;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    /// A client pointed at the mock for Graph, with a non-expired access token
    /// seeded so calls do not try to refresh against the real sign-in host.
    async fn signed_in(base: &str) -> OutlookClient {
        let c = OutlookClient::new(
            auth::AZURE_CLI_CLIENT_ID.to_owned(),
            "organizations".to_owned(),
            SecretString::from("refresh-token".to_owned()),
            false,
        )
        .unwrap()
        .with_base(base);
        {
            let mut cache = c.tokens.lock().await;
            cache.access = SecretString::from("seeded".to_owned());
            cache.expires_at = Timestamp::now() + SignedDuration::from_hours(1);
        }
        c
    }

    #[tokio::test]
    async fn me_returns_the_signed_in_user() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "displayName": "Koen",
                "userPrincipalName": "koen@example.com",
            })))
            .mount(&server)
            .await;
        let user = signed_in(&server.uri()).await.me().await.unwrap();
        assert_eq!(user.label(), "Koen");
    }

    #[tokio::test]
    async fn unauthorized_is_signed_out() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let c = signed_in(&server.uri()).await;
        assert!(matches!(c.me().await, Err(OutlookError::SignedOut)));
    }

    #[tokio::test]
    async fn rate_limit_reads_retry_after() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "30"))
            .mount(&server)
            .await;
        let c = signed_in(&server.uri()).await;
        assert!(matches!(
            c.me().await,
            Err(OutlookError::RateLimited(Some(d))) if d == Duration::from_secs(30)
        ));
    }
}
