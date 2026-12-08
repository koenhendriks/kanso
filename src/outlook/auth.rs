//! OAuth 2.0 device code flow (RFC 8628) for Microsoft Graph, hand-rolled over
//! `reqwest` to match the rest of the codebase: the two token endpoints are
//! plain form POSTs, so no OAuth SDK is pulled in.
//!
//! Device code is not supported under the `common` tenant, so the default is
//! `organizations` (work and school accounts).

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use secrecy::{ExposeSecret, SecretString};

use super::client::OutlookError;
use super::dto::{DeviceCodeResponse, OauthError, TokenResponse};

/// The "Microsoft Graph Command Line Tools" public client, a Microsoft
/// first-party app preauthorized for delegated Graph scopes over device code
/// (the Azure CLI client is not: it fails with AADSTS65002 for Graph). Lets
/// Kanso sign in without registering an app of its own.
pub const DEFAULT_CLIENT_ID: &str = "14d82eec-204b-4c2f-b7e8-296a70dab67e";

/// Device code needs a real tenant; `organizations` covers work and school
/// accounts without naming the tenant.
pub const DEFAULT_TENANT: &str = "organizations";

/// Calendar read plus RSVP, with a refresh token and the id claims the doctor
/// check reads.
pub const SCOPE: &str =
    "https://graph.microsoft.com/Calendars.ReadWrite offline_access openid profile";

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// What to show the user so they can authorize the device.
pub struct DevicePrompt {
    pub user_code: String,
    pub verification_uri: String,
    pub message: Option<String>,
    pub device_code: String,
    pub interval: Duration,
    pub expires_in: Duration,
}

/// The tokens from a successful grant. The refresh token is persisted; the
/// access token lives only in memory and `expires_at` says when it is stale.
#[derive(Clone)]
pub struct Tokens {
    pub access: SecretString,
    pub refresh: SecretString,
    pub expires_at: Timestamp,
}

fn authority(tenant: &str) -> String {
    format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0")
}

/// Asks the device code endpoint for a code to show the user.
pub async fn device_start(
    http: &reqwest::Client,
    client_id: &str,
    tenant: &str,
) -> Result<DevicePrompt, OutlookError> {
    let response = http
        .post(format!("{}/devicecode", authority(tenant)))
        .form(&[("client_id", client_id), ("scope", SCOPE)])
        .send()
        .await
        .map_err(OutlookError::Network)?;
    let dto: DeviceCodeResponse = OutlookClientResponse::json(response).await?;
    Ok(DevicePrompt {
        user_code: dto.user_code,
        verification_uri: dto.verification_uri,
        message: dto.message,
        device_code: dto.device_code,
        interval: Duration::from_secs(dto.interval.max(1)),
        expires_in: Duration::from_secs(dto.expires_in),
    })
}

/// Polls the token endpoint until the user authorizes, waiting `interval`
/// between tries and backing off when told to. `authorization_pending` and
/// `slow_down` mean keep waiting; anything else is fatal.
pub async fn device_poll(
    http: &reqwest::Client,
    client_id: &str,
    tenant: &str,
    prompt: &DevicePrompt,
) -> Result<Tokens, OutlookError> {
    let deadline = Timestamp::now() + SignedDuration::try_from(prompt.expires_in).unwrap();
    let mut interval = prompt.interval;
    loop {
        if Timestamp::now() >= deadline {
            return Err(OutlookError::Oauth(
                "the device code expired, try again".into(),
            ));
        }
        tokio::time::sleep(interval).await;
        let response = http
            .post(format!("{}/token", authority(tenant)))
            .form(&[
                ("client_id", client_id),
                ("grant_type", DEVICE_GRANT),
                ("device_code", prompt.device_code.as_str()),
            ])
            .send()
            .await
            .map_err(OutlookError::Network)?;
        match token_outcome(response).await? {
            Outcome::Tokens(tokens) => return Ok(tokens),
            Outcome::Pending => {}
            Outcome::SlowDown => interval += Duration::from_secs(5),
        }
    }
}

/// Exchanges a refresh token for a fresh access token. Microsoft rotates
/// refresh tokens, so the returned one replaces the stored one. An
/// `invalid_grant` means the refresh token is dead: surface it as `SignedOut`.
pub async fn refresh(
    http: &reqwest::Client,
    client_id: &str,
    tenant: &str,
    refresh_token: &SecretString,
) -> Result<Tokens, OutlookError> {
    let response = http
        .post(format!("{}/token", authority(tenant)))
        .form(&[
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose_secret()),
            ("scope", SCOPE),
        ])
        .send()
        .await
        .map_err(OutlookError::Network)?;
    match token_outcome(response).await? {
        Outcome::Tokens(tokens) => Ok(tokens),
        // The endpoint returned 200 with a pending/slow-down body to a
        // refresh, which should not happen; treat it as signed out.
        _ => Err(OutlookError::SignedOut),
    }
}

enum Outcome {
    Tokens(Tokens),
    Pending,
    SlowDown,
}

/// Reads a token response: 200 is tokens, an OAuth error body decides between
/// "keep polling" and fatal.
async fn token_outcome(response: reqwest::Response) -> Result<Outcome, OutlookError> {
    let status = response.status();
    let bytes = response.bytes().await.map_err(OutlookError::Network)?;
    if status.is_success() {
        let dto: TokenResponse = serde_json::from_slice(&bytes).map_err(OutlookError::Decode)?;
        return Ok(Outcome::Tokens(tokens_from(dto)));
    }
    let err: OauthError = serde_json::from_slice(&bytes).map_err(OutlookError::Decode)?;
    match err.error.as_str() {
        "authorization_pending" => Ok(Outcome::Pending),
        "slow_down" => Ok(Outcome::SlowDown),
        "invalid_grant" | "expired_token" => Err(OutlookError::SignedOut),
        "authorization_declined" | "access_denied" => Err(OutlookError::DeviceDenied),
        _ => Err(OutlookError::Oauth(err.description())),
    }
}

fn tokens_from(dto: TokenResponse) -> Tokens {
    // Microsoft always returns expires_in; fall back to an hour if it is ever
    // missing so the client refreshes rather than trusting a stale token.
    let secs = if dto.expires_in > 0 {
        dto.expires_in
    } else {
        3600
    };
    Tokens {
        access: SecretString::from(dto.access_token),
        refresh: SecretString::from(dto.refresh_token),
        expires_at: Timestamp::now() + SignedDuration::from_secs(secs),
    }
}

/// Minimal response reader for the device-start call (the only non-token
/// endpoint here), so a 4xx carries the body into the log.
struct OutlookClientResponse;

impl OutlookClientResponse {
    async fn json<T: serde::de::DeserializeOwned>(
        response: reqwest::Response,
    ) -> Result<T, OutlookError> {
        let status = response.status();
        let bytes = response.bytes().await.map_err(OutlookError::Network)?;
        if !status.is_success() {
            if let Ok(err) = serde_json::from_slice::<OauthError>(&bytes) {
                return Err(OutlookError::Oauth(err.description()));
            }
            return Err(OutlookError::Http {
                status,
                body: String::from_utf8_lossy(&bytes).chars().take(300).collect(),
            });
        }
        serde_json::from_slice(&bytes).map_err(OutlookError::Decode)
    }
}
