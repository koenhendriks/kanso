//! The Microsoft 365 calendar, read from a published iCalendar (`.ics`) feed
//! (see `docs/OUTLOOK.md`). A published feed needs no OAuth or admin consent,
//! just the secret feed URL, at the cost of being read-only and carrying no
//! attendees or response status. Fetch lives here; parsing and recurrence
//! expansion are in `ics`.

pub mod ics;

use std::time::Duration;

use jiff::tz::TimeZone;
use reqwest::StatusCode;
use secrecy::{ExposeSecret, SecretString};

pub use ics::{Window, shift_days};

use crate::config::OutlookConfig;
use crate::domain::outlook::CalendarEvent;

#[derive(Debug, thiserror::Error)]
pub enum OutlookError {
    #[error("the calendar feed returned {status}")]
    Http { status: StatusCode, body: String },
    #[error("{}", network_message(.0))]
    Network(#[source] reqwest::Error),
}

fn network_message(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "the calendar feed timed out"
    } else if err.is_connect() {
        "cannot reach the calendar feed"
    } else {
        "network error fetching the calendar feed"
    }
}

#[derive(Clone)]
pub struct OutlookClient {
    http: reqwest::Client,
    url: SecretString,
}

impl OutlookClient {
    pub fn new(url: SecretString) -> Result<Self, OutlookError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("kanso/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(OutlookError::Network)?;
        Ok(Self { http, url })
    }

    /// The raw feed. The secret URL travels in the request line, never logged.
    pub async fn fetch_text(&self) -> Result<String, OutlookError> {
        let response = self
            .http
            .get(self.url.expose_secret())
            .send()
            .await
            .map_err(OutlookError::Network)?;
        let status = response.status();
        if !status.is_success() {
            tracing::debug!(%status, "the calendar feed answered with an error");
            let body = response.text().await.unwrap_or_default();
            return Err(OutlookError::Http {
                status,
                body: body.chars().take(300).collect(),
            });
        }
        tracing::trace!(%status, "calendar feed");
        response.text().await.map_err(OutlookError::Network)
    }

    /// Fetches the feed and expands it into the events within `window`.
    pub async fn fetch_events(
        &self,
        window: Window,
        display_tz: &TimeZone,
    ) -> Result<Vec<CalendarEvent>, OutlookError> {
        let text = self.fetch_text().await?;
        Ok(ics::events_in_window(&text, window, display_tz))
    }

    /// How many events the feed holds, for the doctor check: a cheap proof it
    /// fetches and is really an iCalendar document.
    pub async fn event_count(&self) -> Result<usize, OutlookError> {
        let text = self.fetch_text().await?;
        Ok(text.match_indices("BEGIN:VEVENT").count())
    }
}

/// Builds a client from the config, or `None` when Outlook is off or has no
/// feed URL yet.
pub fn client(config: &OutlookConfig) -> Result<Option<OutlookClient>, String> {
    if !config.active() {
        return Ok(None);
    }
    let Some(source) = &config.ics_url else {
        return Ok(None);
    };
    let url: SecretString = source
        .resolve()
        .map_err(|e| format!("outlook.ics_url: {e}"))?;
    OutlookClient::new(url).map(Some).map_err(|e| e.to_string())
}
