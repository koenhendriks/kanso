//! Microsoft Graph and OAuth wire types. Fields are optional so an endpoint
//! that drops one does not sink the whole response.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
}

fn default_interval() -> u64 {
    5
}

#[derive(Debug, Deserialize)]
pub struct TokenResponse {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_in: i64,
}

#[derive(Debug, Deserialize)]
pub struct OauthError {
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub error_description: Option<String>,
}

impl OauthError {
    pub fn description(&self) -> String {
        // The description carries a correlation id and newlines; the first
        // line is the human part.
        match &self.error_description {
            Some(text) => text.lines().next().unwrap_or(&self.error).trim().to_owned(),
            None => self.error.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct User {
    #[serde(default, rename = "displayName")]
    pub display_name: String,
    #[serde(default, rename = "userPrincipalName")]
    pub user_principal_name: String,
    #[serde(default)]
    pub mail: Option<String>,
}

impl User {
    /// What to call the signed-in user: their name, falling back to the
    /// address.
    pub fn label(&self) -> String {
        if !self.display_name.is_empty() {
            self.display_name.clone()
        } else if !self.user_principal_name.is_empty() {
            self.user_principal_name.clone()
        } else {
            self.mail.clone().unwrap_or_default()
        }
    }
}
