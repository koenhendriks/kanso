//! Microsoft 365 Outlook calendar over Microsoft Graph, authorized with the
//! OAuth device code flow (see `docs/OUTLOOK.md`). Graph is the one service
//! here with a refreshable token rather than a single static credential.

pub mod auth;
pub mod client;
pub mod dto;

use secrecy::SecretString;

pub use client::{OutlookClient, OutlookError};

use crate::config::OutlookConfig;

/// Builds a client from the config, or `None` when Outlook is off or has no
/// refresh token yet.
pub fn client(config: &OutlookConfig) -> Result<Option<OutlookClient>, String> {
    if !config.active() {
        return Ok(None);
    }
    let Some(source) = &config.refresh else {
        return Ok(None);
    };
    let refresh: SecretString = source
        .resolve()
        .map_err(|e| format!("outlook.refresh: {e}"))?;
    // A keyring-backed token is written back when Microsoft rotates it; a
    // scripted `cmd:`/`env:` source is the user's to manage, so leave it be.
    let persist = matches!(source, crate::config::SecretSource::Keyring { .. });
    OutlookClient::new(
        config.client_id().to_owned(),
        config.tenant().to_owned(),
        refresh,
        persist,
    )
    .map(Some)
    .map_err(|e| e.to_string())
}

/// The signed-in user, for the doctor check and the setup confirmation.
pub async fn me(client: &OutlookClient) -> Result<dto::User, OutlookError> {
    client.me().await
}

/// Runs the device code flow start to finish, calling `show` once with the
/// code and URL to put in front of the user while polling.
pub async fn device_login(
    client_id: &str,
    tenant: &str,
    show: impl FnOnce(&auth::DevicePrompt),
) -> Result<auth::Tokens, OutlookError> {
    let http = reqwest::Client::builder()
        .user_agent(concat!("kanso/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(OutlookError::Network)?;
    let prompt = auth::device_start(&http, client_id, tenant).await?;
    show(&prompt);
    auth::device_poll(&http, client_id, tenant, &prompt).await
}
