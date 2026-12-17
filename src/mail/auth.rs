//! OAuth for IMAP on Microsoft 365: the device code flow to sign in once, and
//! the refresh token to get an access token each time after. Two form posts
//! to the Microsoft identity platform; no SDK.

use std::time::Duration;

use base64::Engine;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;

use super::MailError;

/// IMAP and EWS (the calendar), and a refresh token. `openid email` add the
/// ID token that names the mailbox signed in with.
const SCOPE: &str = "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/EWS.AccessAsUser.All offline_access openid email";

fn endpoint(tenant: &str, what: &str) -> String {
    format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/{what}")
}

pub struct DevicePrompt {
    pub user_code: String,
    pub verification_uri: String,
    device_code: SecretString,
    interval: u64,
    expires_in: u64,
}

pub struct Tokens {
    pub access: SecretString,
    /// Microsoft returns a new one with each refresh.
    pub refresh: Option<SecretString>,
    pub expires_in: u64,
    /// The mailbox signed in with, from the ID token.
    pub user: Option<String>,
}

#[derive(Deserialize)]
struct DeviceResponse {
    user_code: String,
    verification_uri: String,
    device_code: String,
    #[serde(default = "five")]
    interval: u64,
    #[serde(default)]
    expires_in: u64,
}

fn five() -> u64 {
    5
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: u64,
    id_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct Claims {
    preferred_username: Option<String>,
    email: Option<String>,
}

async fn post(
    http: &reqwest::Client,
    url: &str,
    form: &[(&str, &str)],
) -> Result<TokenResponse, MailError> {
    let response = http
        .post(url)
        .form(form)
        .send()
        .await
        .map_err(|e| MailError::Network(e.to_string()))?;
    let status = response.status();
    tracing::trace!(%status, "microsoft token endpoint");
    response
        .json::<TokenResponse>()
        .await
        .map_err(|e| MailError::Auth(format!("unreadable answer from Microsoft ({status}): {e}")))
}

fn tokens(answer: TokenResponse) -> Result<Tokens, MailError> {
    if let Some(error) = answer.error {
        let first = answer
            .error_description
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        if error == "invalid_grant" || error == "interaction_required" {
            tracing::debug!(%error, %first, "the mail sign-in is no longer valid");
            return Err(MailError::SignedOut);
        }
        return Err(MailError::Auth(format!("{error}: {first}")));
    }
    let access = answer
        .access_token
        .ok_or_else(|| MailError::Auth("Microsoft sent no access token".into()))?;
    let user = answer.id_token.as_deref().and_then(user_of);
    Ok(Tokens {
        access: SecretString::from(access),
        refresh: answer.refresh_token.map(SecretString::from),
        expires_in: answer.expires_in,
        user,
    })
}

/// The mailbox an ID token names. The token came straight from Microsoft over
/// TLS, so its signature is not checked: it only labels the sign-in.
fn user_of(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Claims = serde_json::from_slice(&bytes).ok()?;
    claims.preferred_username.or(claims.email)
}

pub async fn device_start(
    http: &reqwest::Client,
    tenant: &str,
    client_id: &str,
) -> Result<DevicePrompt, MailError> {
    let response = http
        .post(endpoint(tenant, "devicecode"))
        .form(&[("client_id", client_id), ("scope", SCOPE)])
        .send()
        .await
        .map_err(|e| MailError::Network(e.to_string()))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| MailError::Network(e.to_string()))?;
    if !status.is_success() {
        let answer: Option<TokenResponse> = serde_json::from_str(&text).ok();
        let why = answer
            .and_then(|a| a.error_description)
            .unwrap_or_else(|| status.to_string());
        return Err(MailError::Auth(format!(
            "Microsoft refused the sign-in: {}",
            why.lines().next().unwrap_or_default()
        )));
    }
    let answer: DeviceResponse = serde_json::from_str(&text)
        .map_err(|e| MailError::Auth(format!("unreadable device code answer: {e}")))?;
    Ok(DevicePrompt {
        user_code: answer.user_code,
        verification_uri: answer.verification_uri,
        device_code: SecretString::from(answer.device_code),
        interval: answer.interval.max(1),
        expires_in: answer.expires_in,
    })
}

/// Waits until the code is entered and signed in with, or it expires.
pub async fn device_wait(
    http: &reqwest::Client,
    tenant: &str,
    client_id: &str,
    prompt: &DevicePrompt,
) -> Result<Tokens, MailError> {
    let mut interval = prompt.interval;
    let deadline = std::time::Instant::now() + Duration::from_secs(prompt.expires_in.max(60));
    loop {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        if std::time::Instant::now() > deadline {
            return Err(MailError::Auth("the code expired; run it again".into()));
        }
        let answer = post(
            http,
            &endpoint(tenant, "token"),
            &[
                ("client_id", client_id),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", prompt.device_code.expose_secret()),
            ],
        )
        .await?;
        match answer.error.as_deref() {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                interval += 5;
                continue;
            }
            _ => return tokens(answer),
        }
    }
}

pub async fn refresh(
    http: &reqwest::Client,
    tenant: &str,
    client_id: &str,
    refresh_token: &SecretString,
) -> Result<Tokens, MailError> {
    let answer = post(
        http,
        &endpoint(tenant, "token"),
        &[
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose_secret()),
            ("scope", SCOPE),
        ],
    )
    .await?;
    tokens(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_token_names_the_mailbox() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"preferred_username":"robin@acme.example"}"#);
        assert_eq!(
            user_of(&format!("x.{payload}.sig")).as_deref(),
            Some("robin@acme.example")
        );
        assert_eq!(user_of("nonsense"), None);
    }

    #[test]
    fn an_expired_sign_in_asks_to_sign_in_again() {
        let answer = TokenResponse {
            access_token: None,
            refresh_token: None,
            expires_in: 0,
            id_token: None,
            error: Some("invalid_grant".into()),
            error_description: Some("AADSTS700082: expired".into()),
        };
        assert!(matches!(tokens(answer), Err(MailError::SignedOut)));
    }
}
