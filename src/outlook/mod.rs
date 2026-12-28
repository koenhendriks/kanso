//! The Microsoft 365 calendar (see `docs/OUTLOOK.md`): over Exchange Web
//! Services with the mail sign-in (`ews`), with attendees and answers, or
//! from a published iCalendar feed (`ics`), read-only and without them.

pub mod cli;
pub mod ews;
pub mod ics;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use jiff::tz::TimeZone;
use reqwest::StatusCode;
use secrecy::{ExposeSecret, SecretString};

pub use ics::{Window, shift_days};

use crate::config::{CalendarSource, MailConfig, OutlookConfig};
use crate::domain::outlook::{CalendarEvent, Colleague, ItemRef, Rsvp, Sharing};

#[derive(Debug, thiserror::Error)]
pub enum OutlookError {
    #[error("the calendar feed returned {status}")]
    Http { status: StatusCode, body: String },
    #[error("{}", network_message(.0))]
    Network(#[source] reqwest::Error),
    #[error("{0}")]
    Exchange(String),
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

/// The published feed: read-only, no attendees or answers.
#[derive(Clone)]
struct Feed {
    http: reqwest::Client,
    url: SecretString,
}

impl Feed {
    /// The raw feed. The secret URL travels in the request line, never logged.
    async fn text(&self) -> Result<String, OutlookError> {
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
}

/// The calendar over Exchange when mail is signed in, with the feed as the
/// fallback when Exchange fails (EWS ends in April 2027).
#[derive(Clone)]
pub struct OutlookClient {
    ews: Option<ews::Ews>,
    feed: Option<Feed>,
    /// Set once the fallback to the feed was warned about.
    warned: Arc<AtomicBool>,
}

impl OutlookClient {
    /// A client over the feed alone, as `kanso outlook login` checks it.
    pub fn new(url: SecretString) -> Result<Self, OutlookError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("kanso/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(OutlookError::Network)?;
        Ok(Self {
            ews: None,
            feed: Some(Feed { http, url }),
            warned: Arc::default(),
        })
    }

    /// The mailbox when the calendar is read over Exchange.
    pub fn exchange_user(&self) -> Option<&str> {
        self.ews.as_ref().map(ews::Ews::user)
    }

    /// The events within `window`: over Exchange, else from the feed.
    pub async fn fetch_events(
        &self,
        window: Window,
        display_tz: &TimeZone,
    ) -> Result<Vec<CalendarEvent>, OutlookError> {
        if let Some(ews) = &self.ews {
            match ews.events(window, display_tz).await {
                Ok(events) => {
                    self.warned.store(false, Ordering::Relaxed);
                    return Ok(events);
                }
                Err(error) if self.feed.is_some() => {
                    if !self.warned.swap(true, Ordering::Relaxed) {
                        tracing::warn!(%error, "the calendar over Exchange failed; reading the feed instead");
                    } else {
                        tracing::debug!(%error, "the calendar over Exchange failed again");
                    }
                }
                Err(error) => return Err(OutlookError::Exchange(error)),
            }
        }
        let Some(feed) = &self.feed else {
            return Err(OutlookError::Exchange("no calendar source".into()));
        };
        let text = feed.text().await?;
        Ok(ics::events_in_window(&text, window, display_tz))
    }

    /// The people in the organization `query` names.
    pub async fn colleagues(&self, query: &str) -> Result<Vec<Colleague>, OutlookError> {
        self.exchange()?
            .colleagues(query)
            .await
            .map_err(OutlookError::Exchange)
    }

    pub async fn colleague_events(
        &self,
        email: &str,
        window: Window,
        display_tz: &TimeZone,
    ) -> Result<(Vec<CalendarEvent>, Sharing), OutlookError> {
        self.exchange()?
            .colleague_events(email, window, display_tz)
            .await
            .map_err(OutlookError::Exchange)
    }

    fn exchange(&self) -> Result<&ews::Ews, OutlookError> {
        self.ews.as_ref().ok_or_else(|| {
            OutlookError::Exchange(
                "a colleague's calendar needs the calendar over Exchange: kanso mail login".into(),
            )
        })
    }

    /// Answers an invitation read over Exchange; the organizer gets a mail.
    pub async fn respond(
        &self,
        item: &ItemRef,
        rsvp: Rsvp,
        note: &str,
        series: bool,
    ) -> Result<(), OutlookError> {
        match &self.ews {
            Some(ews) => ews
                .respond(item, rsvp, note, series)
                .await
                .map_err(OutlookError::Exchange),
            None => Err(OutlookError::Exchange(
                "answering needs the calendar over Exchange: sign in with kanso mail login".into(),
            )),
        }
    }

    /// Answers the meeting `id` as it is now, for `kanso outlook respond`.
    pub async fn respond_to(
        &self,
        id: &str,
        rsvp: Rsvp,
        note: &str,
        series: bool,
    ) -> Result<(), OutlookError> {
        let Some(ews) = &self.ews else {
            return self
                .respond(
                    &ItemRef {
                        id: id.to_owned(),
                        change_key: String::new(),
                    },
                    rsvp,
                    note,
                    series,
                )
                .await;
        };
        let item = ews.current(id).await.map_err(OutlookError::Exchange)?;
        self.respond(&item, rsvp, note, series).await
    }

    /// How many events the feed holds, for the doctor check and the login:
    /// a cheap proof it fetches and is really an iCalendar document.
    pub async fn event_count(&self) -> Result<usize, OutlookError> {
        let Some(feed) = &self.feed else {
            return Ok(0);
        };
        let text = feed.text().await?;
        Ok(text.match_indices("BEGIN:VEVENT").count())
    }
}

/// Builds a client from the config: over Exchange when mail is signed in
/// (unless `source = "feed"`), with the feed beside it when there is one
/// (unless `source = "ews"`). `None` when Outlook is off or has neither.
pub fn client(config: &OutlookConfig, mail: &MailConfig) -> Result<Option<OutlookClient>, String> {
    if !config.enabled {
        return Ok(None);
    }
    let ews = match config.source {
        CalendarSource::Feed => None,
        _ => crate::mail::client(mail)?.map(|client| {
            let http = crate::mail::http().map_err(|e| e.to_string());
            http.map(|http| ews::Ews::new(client, http))
        }),
    }
    .transpose()?;
    let feed = match (&config.ics_url, config.source) {
        (Some(source), CalendarSource::Auto | CalendarSource::Feed) => {
            let url: SecretString = source
                .resolve()
                .map_err(|e| format!("outlook.ics_url: {e}"))?;
            OutlookClient::new(url).map_err(|e| e.to_string())?.feed
        }
        _ => None,
    };
    if ews.is_none() && feed.is_none() {
        return match config.source {
            CalendarSource::Ews => {
                Err("Outlook reads over Exchange, which needs kanso mail login".to_owned())
            }
            _ => Ok(None),
        };
    }
    Ok(Some(OutlookClient {
        ews,
        feed,
        warned: Arc::default(),
    }))
}
