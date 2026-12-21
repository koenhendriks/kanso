//! Outlook mail over IMAP (see `docs/MAIL.md`). Signed in once through the
//! OAuth device code flow (`auth`); the refresh token in the keyring gets an
//! access token for each connection, which IMAP takes as XOAUTH2. Each
//! operation opens its own connection: the view polls every few minutes and
//! the `kanso mail` commands run one operation each.

pub mod auth;
pub mod cli;
pub mod parse;
pub mod workspace;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_imap::Session;
use async_imap::types::{Fetch, Flag, NameAttribute};
use futures::TryStreamExt;
use jiff::Timestamp;
use secrecy::{ExposeSecret, SecretString};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_rustls::client::TlsStream;

use crate::config::{MailConfig, SecretSource, store_in_keyring};
use crate::domain::mail::{MailBody, MailMessage, group};

#[derive(Debug, thiserror::Error)]
pub enum MailError {
    #[error("Mail: signed out; run kanso mail login")]
    SignedOut,
    #[error("Mail sign-in: {0}")]
    Auth(String),
    #[error("Mail: cannot reach the server ({0})")]
    Network(String),
    #[error("Mail: {0}")]
    Imap(String),
    #[error("Mail: the server took too long")]
    Timeout,
    #[error("Mail: no message {uid} in {folder}")]
    NotFound { folder: String, uid: u32 },
}

type Imap = Session<TlsStream<TcpStream>>;

const TIMEOUT: Duration = Duration::from_secs(60);

/// The headers the list needs, fetched without the bodies.
const HEADERS: &str = "BODY.PEEK[HEADER.FIELDS (FROM TO CC DATE SUBJECT MESSAGE-ID IN-REPLY-TO REFERENCES THREAD-INDEX CONTENT-TYPE)]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagChange {
    Read,
    Unread,
    Flag,
    Unflag,
}

impl FlagChange {
    fn store(self) -> &'static str {
        match self {
            Self::Read => "+FLAGS (\\Seen)",
            Self::Unread => "-FLAGS (\\Seen)",
            Self::Flag => "+FLAGS (\\Flagged)",
            Self::Unflag => "-FLAGS (\\Flagged)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Folder {
    pub name: String,
    /// `archive`, `sent`, `trash`, `drafts`, `junk`, from the server's
    /// special-use marks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<&'static str>,
}

/// What to look for: every field given must match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub from: Option<String>,
    pub to: Option<String>,
    pub subject: Option<String>,
    pub text: Option<String>,
    pub since: Option<jiff::civil::Date>,
    pub before: Option<jiff::civil::Date>,
    pub unread: bool,
    pub flagged: bool,
}

impl Query {
    /// As an IMAP SEARCH: `FROM "mila" SINCE 1-Dec-2026 UNSEEN`, or `ALL`.
    pub fn imap(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (key, value) in [
            ("FROM", &self.from),
            ("TO", &self.to),
            ("SUBJECT", &self.subject),
            ("TEXT", &self.text),
        ] {
            if let Some(value) = value.as_deref().filter(|v| !v.trim().is_empty()) {
                parts.push(format!("{key} {}", quote(value)));
            }
        }
        for (key, date) in [("SINCE", self.since), ("BEFORE", self.before)] {
            if let Some(date) = date {
                parts.push(format!("{key} {}", date.strftime("%-d-%b-%Y")));
            }
        }
        if self.unread {
            parts.push("UNSEEN".into());
        }
        if self.flagged {
            parts.push("FLAGGED".into());
        }
        if parts.is_empty() {
            "ALL".into()
        } else {
            parts.join(" ")
        }
    }
}

/// An IMAP quoted string. Line breaks cannot be quoted and are dropped.
fn quote(value: &str) -> String {
    let clean: String = value.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    format!("\"{}\"", clean.replace('\\', "\\\\").replace('"', "\\\""))
}

struct Inner {
    http: reqwest::Client,
    host: String,
    user: String,
    tenant: String,
    client_id: String,
    archive: String,
    /// The keyring entry a rotated refresh token is written back to.
    keyring: Option<String>,
    refresh: Mutex<SecretString>,
    access: Mutex<Option<(SecretString, Instant)>>,
}

#[derive(Clone)]
pub struct MailClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for MailClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MailClient")
            .field("user", &self.inner.user)
            .finish_non_exhaustive()
    }
}

pub fn http() -> Result<reqwest::Client, MailError> {
    reqwest::Client::builder()
        .user_agent(concat!("kanso/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| MailError::Network(e.to_string()))
}

/// A client from the config, or `None` when mail is off or not signed in.
pub fn client(config: &MailConfig) -> Result<Option<MailClient>, String> {
    if !config.active() {
        return Ok(None);
    }
    let Some(source) = &config.refresh else {
        return Ok(None);
    };
    let refresh = source.resolve().map_err(|e| format!("mail.refresh: {e}"))?;
    let keyring = match source {
        SecretSource::Keyring { keyring } => Some(keyring.clone()),
        _ => None,
    };
    let http = http().map_err(|e| e.to_string())?;
    Ok(Some(MailClient {
        inner: Arc::new(Inner {
            http,
            host: config.host.clone(),
            user: config.user.clone(),
            tenant: config.tenant.clone(),
            client_id: config.client_id.clone(),
            archive: config.archive.clone(),
            keyring,
            refresh: Mutex::new(refresh),
            access: Mutex::new(None),
        }),
    }))
}

struct XOAuth2(Option<String>);

impl async_imap::Authenticator for XOAuth2 {
    type Response = String;

    // A failed sign-in answers with a challenge holding the error; an empty
    // response then ends the exchange so the server says NO.
    fn process(&mut self, _challenge: &[u8]) -> String {
        self.0.take().unwrap_or_default()
    }
}

fn imap_error(e: async_imap::error::Error) -> MailError {
    MailError::Imap(e.to_string())
}

async fn timed<T>(
    what: impl std::future::Future<Output = Result<T, MailError>>,
) -> Result<T, MailError> {
    tokio::time::timeout(TIMEOUT, what)
        .await
        .map_err(|_| MailError::Timeout)?
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

impl MailClient {
    pub fn user(&self) -> &str {
        &self.inner.user
    }

    pub(crate) async fn token(&self) -> Result<SecretString, MailError> {
        let mut access = self.inner.access.lock().await;
        if let Some((token, until)) = access.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let mut refresh = self.inner.refresh.lock().await;
        let tokens = auth::refresh(
            &self.inner.http,
            &self.inner.tenant,
            &self.inner.client_id,
            &refresh,
        )
        .await?;
        if let Some(new) = tokens.refresh
            && new.expose_secret() != refresh.expose_secret()
        {
            if let Some(entry) = &self.inner.keyring
                && let Err(err) = store_in_keyring(entry, new.expose_secret())
            {
                tracing::warn!(%err, "could not keep the new mail refresh token");
            }
            *refresh = new;
        }
        let until = Instant::now() + Duration::from_secs(tokens.expires_in.saturating_sub(120));
        *access = Some((tokens.access.clone(), until));
        Ok(tokens.access)
    }

    async fn connect(&self) -> Result<Imap, MailError> {
        let token = self.token().await?;
        timed(async {
            let tcp = TcpStream::connect((self.inner.host.as_str(), 993))
                .await
                .map_err(|e| MailError::Network(e.to_string()))?;
            let tls = tls()?;
            let name = rustls::pki_types::ServerName::try_from(self.inner.host.clone())
                .map_err(|e| MailError::Network(e.to_string()))?;
            let stream = tls
                .connect(name, tcp)
                .await
                .map_err(|e| MailError::Network(e.to_string()))?;
            let mut client = async_imap::Client::new(stream);
            client
                .read_response()
                .await
                .map_err(|e| MailError::Network(e.to_string()))?;
            let login = format!(
                "user={}\x01auth=Bearer {}\x01\x01",
                self.inner.user,
                token.expose_secret()
            );
            client
                .authenticate("XOAUTH2", XOAuth2(Some(login)))
                .await
                .map_err(|(e, _)| {
                    tracing::debug!(error = %e, "IMAP refused the sign-in");
                    MailError::Auth(format!("IMAP refused the sign-in: {e}"))
                })
        })
        .await
    }

    pub async fn folders(&self) -> Result<Vec<Folder>, MailError> {
        let mut imap = self.connect().await?;
        let folders = timed(folders(&mut imap)).await;
        let _ = imap.logout().await;
        folders
    }

    /// The newest `limit` messages in `folder` matching `query`, newest first,
    /// grouped into conversations.
    pub async fn list(
        &self,
        folder: &str,
        query: &Query,
        limit: usize,
    ) -> Result<Vec<MailMessage>, MailError> {
        let mut imap = self.connect().await?;
        let found = timed(list(&mut imap, folder, &query.imap(), limit)).await;
        let _ = imap.logout().await;
        let mut found = found?;
        group(&mut found);
        Ok(found)
    }

    pub async fn message(
        &self,
        folder: &str,
        uid: u32,
    ) -> Result<(MailMessage, MailBody), MailError> {
        let mut imap = self.connect().await?;
        let found = timed(message(&mut imap, folder, uid)).await;
        let _ = imap.logout().await;
        found
    }

    /// The text of each of `uids` in `folder`, over one connection; a
    /// message that is gone is left out.
    pub async fn texts(
        &self,
        folder: &str,
        uids: &[u32],
    ) -> Result<HashMap<u32, String>, MailError> {
        if uids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut imap = self.connect().await?;
        let found = timed(texts(&mut imap, folder, uids)).await;
        let _ = imap.logout().await;
        found
    }

    /// The conversation `uid` is in, oldest first: the messages in `folder`
    /// and in Sent with its subject that link to it, with their text.
    pub async fn thread(
        &self,
        folder: &str,
        uid: u32,
    ) -> Result<Vec<(MailMessage, MailBody)>, MailError> {
        let mut imap = self.connect().await?;
        let found = timed(thread(&mut imap, folder, uid)).await;
        let _ = imap.logout().await;
        found
    }

    pub async fn set_flags(
        &self,
        folder: &str,
        uids: &[u32],
        change: FlagChange,
    ) -> Result<(), MailError> {
        let mut imap = self.connect().await?;
        let done = timed(async {
            imap.select(folder).await.map_err(imap_error)?;
            let updates: Vec<Fetch> = imap
                .uid_store(uid_set(uids), change.store())
                .await
                .map_err(imap_error)?
                .try_collect()
                .await
                .map_err(imap_error)?;
            drop(updates);
            Ok(())
        })
        .await;
        let _ = imap.logout().await;
        done
    }

    pub async fn move_to(&self, folder: &str, uids: &[u32], to: &str) -> Result<(), MailError> {
        let mut imap = self.connect().await?;
        let done = timed(async {
            imap.select(folder).await.map_err(imap_error)?;
            imap.uid_mv(uid_set(uids), to).await.map_err(imap_error)
        })
        .await;
        let _ = imap.logout().await;
        done
    }

    /// The folder `archive` moves to: the configured one, else the one the
    /// server marks as the archive, else `Archive`.
    pub async fn archive_folder(&self) -> Result<String, MailError> {
        if !self.inner.archive.is_empty() {
            return Ok(self.inner.archive.clone());
        }
        let folders = self.folders().await?;
        Ok(role_folder(&folders, "archive").unwrap_or_else(|| "Archive".into()))
    }

    /// Moves to the archive folder; answers its name.
    pub async fn archive(&self, folder: &str, uids: &[u32]) -> Result<String, MailError> {
        let to = self.archive_folder().await?;
        self.move_to(folder, uids, &to).await?;
        Ok(to)
    }
}

pub fn role_folder(folders: &[Folder], role: &str) -> Option<String> {
    folders
        .iter()
        .find(|f| f.role == Some(role))
        .map(|f| f.name.clone())
}

fn tls() -> Result<tokio_rustls::TlsConnector, MailError> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_platform_verifier())
        .map_err(|e| MailError::Network(e.to_string()))?
        .with_no_client_auth();
    Ok(tokio_rustls::TlsConnector::from(Arc::new(config)))
}

async fn folders(imap: &mut Imap) -> Result<Vec<Folder>, MailError> {
    let names: Vec<_> = imap
        .list(Some(""), Some("*"))
        .await
        .map_err(imap_error)?
        .try_collect()
        .await
        .map_err(imap_error)?;
    Ok(names
        .iter()
        .filter(|n| !n.attributes().contains(&NameAttribute::NoSelect))
        .map(|n| Folder {
            name: n.name().to_owned(),
            role: n.attributes().iter().find_map(|a| match a {
                NameAttribute::Archive => Some("archive"),
                NameAttribute::Sent => Some("sent"),
                NameAttribute::Trash => Some("trash"),
                NameAttribute::Drafts => Some("drafts"),
                NameAttribute::Junk => Some("junk"),
                _ => None,
            }),
        })
        .collect())
}

fn fetched<'a>(folder: &'a str, fetch: &'a Fetch, raw: &'a [u8]) -> parse::Fetched<'a> {
    let flags: Vec<Flag> = fetch.flags().collect();
    parse::Fetched {
        folder,
        uid: fetch.uid.unwrap_or_default(),
        seen: flags.contains(&Flag::Seen),
        flagged: flags.contains(&Flag::Flagged),
        answered: flags.contains(&Flag::Answered),
        size: fetch.size.unwrap_or_default(),
        internal_date: fetch
            .internal_date()
            .and_then(|d| Timestamp::from_second(d.timestamp()).ok()),
        raw,
    }
}

async fn list(
    imap: &mut Imap,
    folder: &str,
    search: &str,
    limit: usize,
) -> Result<Vec<MailMessage>, MailError> {
    imap.examine(folder).await.map_err(imap_error)?;
    let mut uids: Vec<u32> = imap
        .uid_search(search)
        .await
        .map_err(imap_error)?
        .into_iter()
        .collect();
    uids.sort_unstable_by(|a, b| b.cmp(a));
    uids.truncate(limit);
    if uids.is_empty() {
        return Ok(vec![]);
    }
    let fetches: Vec<Fetch> = imap
        .uid_fetch(
            uid_set(&uids),
            format!("(UID FLAGS INTERNALDATE RFC822.SIZE {HEADERS})"),
        )
        .await
        .map_err(imap_error)?
        .try_collect()
        .await
        .map_err(imap_error)?;
    let mut messages: Vec<MailMessage> = fetches
        .iter()
        .filter(|f| f.uid.is_some())
        .map(|f| parse::message(&fetched(folder, f, f.header().unwrap_or_default())))
        .collect();
    messages.sort_by_key(|m| std::cmp::Reverse((m.date, m.uid)));
    Ok(messages)
}

async fn message(
    imap: &mut Imap,
    folder: &str,
    uid: u32,
) -> Result<(MailMessage, MailBody), MailError> {
    imap.examine(folder).await.map_err(imap_error)?;
    let fetches: Vec<Fetch> = imap
        .uid_fetch(
            uid.to_string(),
            "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])",
        )
        .await
        .map_err(imap_error)?
        .try_collect()
        .await
        .map_err(imap_error)?;
    let fetch = fetches
        .iter()
        .find(|f| f.uid == Some(uid))
        .ok_or_else(|| MailError::NotFound {
            folder: folder.to_owned(),
            uid,
        })?;
    let raw = fetch.body().unwrap_or_default();
    Ok((
        parse::message(&fetched(folder, fetch, raw)),
        parse::body(raw),
    ))
}

async fn texts(
    imap: &mut Imap,
    folder: &str,
    uids: &[u32],
) -> Result<HashMap<u32, String>, MailError> {
    imap.examine(folder).await.map_err(imap_error)?;
    let fetches: Vec<Fetch> = imap
        .uid_fetch(uid_set(uids), "(UID BODY.PEEK[])")
        .await
        .map_err(imap_error)?
        .try_collect()
        .await
        .map_err(imap_error)?;
    Ok(fetches
        .iter()
        .filter_map(|f| Some((f.uid?, parse::body(f.body()?).text)))
        .collect())
}

/// The words of a subject IMAP can search on: without reply and forward
/// marks, and only its longest ASCII run, since a quoted search string
/// cannot carry other characters.
fn subject_words(subject: &str) -> String {
    let name = mail_parser::thread_name(subject).trim();
    if name.is_ascii() {
        return name.to_owned();
    }
    name.split(|c: char| !c.is_ascii())
        .max_by_key(|s| s.trim().len())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

async fn thread(
    imap: &mut Imap,
    folder: &str,
    uid: u32,
) -> Result<Vec<(MailMessage, MailBody)>, MailError> {
    let (first, _) = message(imap, folder, uid).await?;
    let words = subject_words(&first.subject);
    let search = if words.len() < 3 {
        "ALL".to_owned()
    } else {
        format!("SUBJECT {}", quote(&words))
    };
    let all_folders = folders(imap).await?;
    let sent = role_folder(&all_folders, "sent").unwrap_or_else(|| "Sent Items".into());
    let mut candidates = list(imap, folder, &search, 100).await?;
    if sent != folder {
        match list(imap, &sent, &search, 100).await {
            Ok(found) => candidates.extend(found),
            Err(err) => tracing::debug!(%err, folder = %sent, "no sent mail for the thread"),
        }
    }
    if !candidates
        .iter()
        .any(|m| m.uid == uid && m.folder == folder)
    {
        candidates.push(first);
    }
    group(&mut candidates);
    let conversation = candidates
        .iter()
        .find(|m| m.uid == uid && m.folder == folder)
        .map(|m| m.conversation.clone())
        .unwrap_or_default();
    let mut members: Vec<MailMessage> = candidates
        .into_iter()
        .filter(|m| m.conversation == conversation)
        .collect();
    members.sort_by_key(|m| (m.date, m.uid));
    let mut out = Vec::new();
    for m in members {
        let (_, body) = message(imap, &m.folder, m.uid).await?;
        out.push((m, body));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_becomes_an_imap_search() {
        assert_eq!(Query::default().imap(), "ALL");
        let query = Query {
            from: Some("mila".into()),
            subject: Some("say \"hi\"".into()),
            since: Some(jiff::civil::date(2026, 12, 1)),
            unread: true,
            ..Query::default()
        };
        assert_eq!(
            query.imap(),
            r#"FROM "mila" SUBJECT "say \"hi\"" SINCE 1-Dec-2026 UNSEEN"#
        );
    }

    #[test]
    fn a_thread_is_searched_by_its_subject_without_reply_marks() {
        assert_eq!(subject_words("RE: FW: Invoice export"), "Invoice export");
        assert_eq!(
            subject_words("Re: Café opening hours"),
            " opening hours".trim()
        );
    }
}
