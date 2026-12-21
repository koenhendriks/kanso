use std::path::Path;

use jiff::Timestamp;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::domain::ignored::{Ignored, Target};
use crate::domain::notify::Sent;

/// Notifications the Notifications view keeps.
pub const SENT_KEPT: i64 = 1000;
use crate::domain::{BoardLayout, ClaudeSession, Issue, Me, Sprint};
use crate::gitlab::GitlabSnapshot;
use crate::jira::JiraSnapshot;

/// Bump when the cached JSON shapes change incompatibly. Cache tables are
/// dropped and refetched rather than migrated. The `claude_sessions` and
/// `ignored` tables are not caches (they hold what the user set up) and are
/// never dropped.
const SCHEMA_VERSION: i64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("cache database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("cache database connection closed")]
    Closed,
    #[error("cache entry could not be decoded: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<tokio_rusqlite::Error<StoreError>> for StoreError {
    fn from(err: tokio_rusqlite::Error<StoreError>) -> Self {
        match err {
            tokio_rusqlite::Error::Error(e) => e,
            tokio_rusqlite::Error::Close((_, e)) => Self::Sqlite(e),
            _ => Self::Closed,
        }
    }
}

impl From<tokio_rusqlite::Error<rusqlite::Error>> for StoreError {
    fn from(err: tokio_rusqlite::Error<rusqlite::Error>) -> Self {
        match err {
            tokio_rusqlite::Error::Error(e) | tokio_rusqlite::Error::Close((_, e)) => {
                Self::Sqlite(e)
            }
            _ => Self::Closed,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CachedBoard {
    pub snapshot: JiraSnapshot,
    pub fetched_at: Timestamp,
}

#[derive(Clone)]
pub struct Store {
    conn: tokio_rusqlite::Connection,
}

impl Store {
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = tokio_rusqlite::Connection::open(path).await?;
        Self::init(conn).await
    }

    #[cfg(test)]
    pub async fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(tokio_rusqlite::Connection::open_in_memory().await?).await
    }

    async fn init(conn: tokio_rusqlite::Connection) -> Result<Self, StoreError> {
        conn.call(|conn| {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if version != SCHEMA_VERSION {
                conn.execute_batch(
                    "DROP TABLE IF EXISTS issues;
                     DROP TABLE IF EXISTS kv;",
                )?;
            }
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS issues (
                     key TEXT PRIMARY KEY,
                     json TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS kv (
                     k TEXT PRIMARY KEY,
                     v TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS claude_sessions (
                     id TEXT PRIMARY KEY,
                     json TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS notified (
                     id TEXT PRIMARY KEY,
                     at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS sent_notifications (
                     id TEXT PRIMARY KEY,
                     at INTEGER NOT NULL,
                     json TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS ignored (
                     id TEXT PRIMARY KEY,
                     json TEXT NOT NULL
                 );",
            )?;
            // Sessions were kept one per ticket before an item could have
            // several; they move to the table keyed by session id once.
            let old_sessions: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'sessions')",
                [],
                |row| row.get(0),
            )?;
            if old_sessions {
                conn.execute_batch(
                    "INSERT OR IGNORE INTO claude_sessions (id, json)
                         SELECT json_extract(json, '$.session_id'), json FROM sessions;
                     DROP TABLE sessions;",
                )?;
            }
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await?;
        Ok(Self { conn })
    }

    pub async fn load_board(&self) -> Result<Option<CachedBoard>, StoreError> {
        let board = self
            .conn
            .call(|conn| {
                let Some(me) = kv_get::<Me>(conn, "jira.me")? else {
                    return Ok(None);
                };
                let Some(layout) = kv_get::<BoardLayout>(conn, "jira.layout")? else {
                    return Ok(None);
                };
                let Some(fetched_at) = kv_get::<Timestamp>(conn, "jira.fetched_at")? else {
                    return Ok(None);
                };
                let mut stmt = conn.prepare("SELECT json FROM issues")?;
                let issues = stmt
                    .query_map([], |row| row.get::<_, String>(0))?
                    .map(|json| Ok(serde_json::from_str::<Issue>(&json?)?))
                    .collect::<Result<Vec<_>, StoreError>>()?;
                // Absent in caches written before sprints were tracked.
                let sprints = kv_get::<Vec<Sprint>>(conn, "jira.sprints")?.unwrap_or_default();
                let backlog = kv_get::<Option<Sprint>>(conn, "jira.backlog")?.flatten();
                let mr_links = kv_get(conn, "jira.mr_links")?.unwrap_or_default();
                Ok::<_, StoreError>(Some(CachedBoard {
                    snapshot: JiraSnapshot {
                        me,
                        layout,
                        issues,
                        sprints,
                        backlog,
                        mr_links,
                    },
                    fetched_at,
                }))
            })
            .await?;
        Ok(board)
    }

    pub async fn save_board(
        &self,
        snapshot: JiraSnapshot,
        fetched_at: Timestamp,
    ) -> Result<(), StoreError> {
        self.conn
            .call(move |conn| {
                let tx = conn.transaction()?;
                tx.execute("DELETE FROM issues", [])?;
                {
                    let mut insert =
                        tx.prepare("INSERT INTO issues (key, json) VALUES (?1, ?2)")?;
                    for issue in &snapshot.issues {
                        insert.execute(params![issue.key.0, serde_json::to_string(issue)?])?;
                    }
                }
                kv_set(&tx, "jira.me", &snapshot.me)?;
                kv_set(&tx, "jira.layout", &snapshot.layout)?;
                kv_set(&tx, "jira.sprints", &snapshot.sprints)?;
                kv_set(&tx, "jira.backlog", &snapshot.backlog)?;
                kv_set(&tx, "jira.mr_links", &snapshot.mr_links)?;
                kv_set(&tx, "jira.fetched_at", &fetched_at)?;
                tx.commit()?;
                Ok::<_, StoreError>(())
            })
            .await?;
        Ok(())
    }
}

impl Store {
    pub async fn load_sessions(&self) -> Result<Vec<ClaudeSession>, StoreError> {
        let sessions = self
            .conn
            .call(|conn| {
                let mut stmt = conn.prepare("SELECT json FROM claude_sessions")?;
                let rows = stmt
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok::<_, StoreError>(rows)
            })
            .await?;
        // One unreadable row (e.g. from a newer Kanso) should not hide the rest.
        Ok(sessions
            .iter()
            .filter_map(|json| match serde_json::from_str(json) {
                Ok(session) => Some(session),
                Err(err) => {
                    tracing::warn!(%err, "skipping unreadable session row");
                    None
                }
            })
            .collect())
    }

    pub async fn save_session(&self, session: ClaudeSession) -> Result<(), StoreError> {
        self.conn
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO claude_sessions (id, json) VALUES (?1, ?2)
                     ON CONFLICT(id) DO UPDATE SET json = excluded.json",
                    params![session.session_id, serde_json::to_string(&session)?],
                )?;
                Ok::<_, StoreError>(())
            })
            .await?;
        Ok(())
    }

    /// Adds notifications shown to the Notifications view's history, which
    /// keeps the latest [`SENT_KEPT`].
    pub async fn log_sent(&self, sent: Vec<Sent>) -> Result<(), StoreError> {
        self.conn
            .call(move |conn| {
                let tx = conn.transaction()?;
                for entry in &sent {
                    tx.execute(
                        "INSERT OR REPLACE INTO sent_notifications (id, at, json) VALUES (?1, ?2, ?3)",
                        params![entry.id, entry.at.as_second(), serde_json::to_string(entry)?],
                    )?;
                }
                tx.execute(
                    "DELETE FROM sent_notifications WHERE id NOT IN
                     (SELECT id FROM sent_notifications ORDER BY at DESC LIMIT ?1)",
                    params![SENT_KEPT],
                )?;
                tx.commit()?;
                Ok::<_, StoreError>(())
            })
            .await?;
        Ok(())
    }

    /// The notifications shown, newest first; ones a later Kanso no longer
    /// reads are skipped.
    pub async fn load_sent(&self) -> Result<Vec<Sent>, StoreError> {
        let sent = self
            .conn
            .call(|conn| {
                let mut statement = conn
                    .prepare("SELECT json FROM sent_notifications ORDER BY at DESC, rowid DESC")?;
                let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                let mut sent = Vec::new();
                for json in rows {
                    match serde_json::from_str::<Sent>(&json?) {
                        Ok(entry) => sent.push(entry),
                        Err(err) => tracing::debug!(%err, "a sent notification not read"),
                    }
                }
                Ok::<_, StoreError>(sent)
            })
            .await?;
        Ok(sent)
    }

    /// Records notifications as shown and returns the ids that were not
    /// yet, so each is shown once, also across restarts.
    pub async fn mark_notified(&self, ids: Vec<String>) -> Result<Vec<String>, StoreError> {
        let fresh = self
            .conn
            .call(move |conn| {
                let tx = conn.transaction()?;
                let mut fresh = Vec::new();
                for id in ids {
                    let inserted = tx.execute(
                        "INSERT OR IGNORE INTO notified (id, at) VALUES (?1, unixepoch())",
                        params![id],
                    )?;
                    if inserted == 1 {
                        fresh.push(id);
                    }
                }
                tx.commit()?;
                Ok::<_, StoreError>(fresh)
            })
            .await?;
        Ok(fresh)
    }
}

impl Store {
    pub async fn load_gitlab(&self) -> Result<Option<(GitlabSnapshot, Timestamp)>, StoreError> {
        let cached = self
            .conn
            .call(|conn| {
                let snapshot = kv_get::<GitlabSnapshot>(conn, "gitlab.snapshot")?;
                let at = kv_get::<Timestamp>(conn, "gitlab.fetched_at")?;
                Ok::<_, StoreError>(snapshot.zip(at))
            })
            .await?;
        Ok(cached)
    }

    pub async fn save_gitlab(
        &self,
        snapshot: GitlabSnapshot,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        self.conn
            .call(move |conn| {
                kv_set(conn, "gitlab.snapshot", &snapshot)?;
                kv_set(conn, "gitlab.fetched_at", &at)
            })
            .await?;
        Ok(())
    }
}

/// View preferences that should survive a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LanePrefs {
    pub unassigned_collapsed: bool,
    pub backlog_collapsed: bool,
    /// The Merge requests view groups each section by project.
    pub mrs_by_project: bool,
    /// The All scope shows a lane per assignee (`P`).
    pub by_person: bool,
    /// Account ids of the people whose lanes are folded.
    pub collapsed_people: Vec<String>,
    /// The Outlook view shows the agenda rather than the week grid (`w`).
    pub outlook_agenda: bool,
    /// The Dashboard's daily summary shows only its headline (`z`).
    pub summary_folded: bool,
}

impl Store {
    pub async fn load_lane_prefs(&self) -> Result<LanePrefs, StoreError> {
        let prefs = self
            .conn
            .call(|conn| kv_get::<LanePrefs>(conn, "ui.lanes"))
            .await?;
        Ok(prefs.unwrap_or_default())
    }

    /// A small value kept under `key`, such as the palette's recents.
    pub async fn load_value<T: DeserializeOwned + Send + 'static>(
        &self,
        key: &'static str,
    ) -> Result<Option<T>, StoreError> {
        let value = self.conn.call(move |conn| kv_get::<T>(conn, key)).await?;
        Ok(value)
    }

    pub async fn save_value<T: Serialize + Send + 'static>(
        &self,
        key: &'static str,
        value: T,
    ) -> Result<(), StoreError> {
        self.conn
            .call(move |conn| kv_set(conn, key, &value))
            .await?;
        Ok(())
    }

    pub async fn save_lane_prefs(&self, prefs: LanePrefs) -> Result<(), StoreError> {
        self.conn
            .call(move |conn| kv_set(conn, "ui.lanes", &prefs))
            .await?;
        Ok(())
    }
}

impl Store {
    pub async fn load_ignored(&self) -> Result<Vec<Ignored>, StoreError> {
        let rows = self
            .conn
            .call(|conn| {
                let mut stmt = conn.prepare("SELECT json FROM ignored")?;
                let rows = stmt
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok::<_, StoreError>(rows)
            })
            .await?;
        Ok(rows
            .iter()
            .filter_map(|json| match serde_json::from_str(json) {
                Ok(ignored) => Some(ignored),
                Err(err) => {
                    tracing::warn!(%err, "skipping unreadable ignored row");
                    None
                }
            })
            .collect())
    }

    pub async fn save_ignored(&self, ignored: Ignored) -> Result<(), StoreError> {
        self.conn
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO ignored (id, json) VALUES (?1, ?2)
                     ON CONFLICT(id) DO UPDATE SET json = excluded.json",
                    params![ignored.target.id(), serde_json::to_string(&ignored)?],
                )?;
                Ok::<_, StoreError>(())
            })
            .await?;
        Ok(())
    }

    pub async fn delete_ignored(&self, target: Target) -> Result<(), StoreError> {
        self.conn
            .call(move |conn| {
                conn.execute("DELETE FROM ignored WHERE id = ?1", params![target.id()])?;
                Ok::<_, StoreError>(())
            })
            .await?;
        Ok(())
    }
}

fn kv_get<T: DeserializeOwned>(
    conn: &rusqlite::Connection,
    key: &str,
) -> Result<Option<T>, StoreError> {
    let json: Option<String> = conn
        .query_row("SELECT v FROM kv WHERE k = ?1", [key], |row| row.get(0))
        .optional()?;
    Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
}

fn kv_set<T: Serialize>(
    conn: &rusqlite::Connection,
    key: &str,
    value: &T,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO kv (k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        params![key, serde_json::to_string(value)?],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::board::tests::{issue, layout};

    fn snapshot(keys: &[&str]) -> JiraSnapshot {
        JiraSnapshot {
            me: Me {
                account_id: "me".into(),
                display_name: "Me".into(),
            },
            layout: layout(),
            issues: keys
                .iter()
                .enumerate()
                .map(|(i, k)| issue(k, "1", i as u32))
                .collect(),
            sprints: vec![],
            backlog: None,
            mr_links: Default::default(),
        }
    }

    #[tokio::test]
    async fn empty_store_has_no_board() {
        let store = Store::open_in_memory().await.unwrap();
        assert!(store.load_board().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn each_notification_is_new_only_once() {
        let store = Store::open_in_memory().await.unwrap();
        let ids = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            store.mark_notified(ids(&["a", "b"])).await.unwrap(),
            ["a", "b"]
        );
        assert_eq!(store.mark_notified(ids(&["b", "c"])).await.unwrap(), ["c"]);
    }

    #[tokio::test]
    async fn sent_notifications_come_back_newest_first() {
        use crate::domain::notify::{EventKind, Opens};
        let store = Store::open_in_memory().await.unwrap();
        let sent = |id: &str, second| Sent {
            id: id.into(),
            at: Timestamp::from_second(second).unwrap(),
            kind: EventKind::PipelineFailed,
            title: format!("Pipeline failed: {id}"),
            body: String::new(),
            urgent: true,
            opens: Opens::Mr(crate::domain::MrId::new("shop/storefront", 482)),
            read: false,
        };
        store
            .log_sent(vec![sent("a", 1_800_000_000), sent("b", 1_800_000_060)])
            .await
            .unwrap();
        store
            .log_sent(vec![sent("c", 1_800_000_030)])
            .await
            .unwrap();
        let ids: Vec<String> = store
            .load_sent()
            .await
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, ["b", "c", "a"]);
    }

    #[tokio::test]
    async fn save_replaces_previous_snapshot() {
        let store = Store::open_in_memory().await.unwrap();
        let at = Timestamp::from_second(1_800_000_000).unwrap();
        store
            .save_board(snapshot(&["A-1", "A-2"]), at)
            .await
            .unwrap();
        store.save_board(snapshot(&["A-3"]), at).await.unwrap();

        let cached = store.load_board().await.unwrap().unwrap();
        assert_eq!(cached.fetched_at, at);
        assert_eq!(cached.snapshot.layout, layout());
        let keys: Vec<_> = cached
            .snapshot
            .issues
            .iter()
            .map(|i| i.key.0.as_str())
            .collect();
        assert_eq!(keys, ["A-3"]);
    }

    #[tokio::test]
    async fn ignored_items_survive_a_schema_bump_and_can_be_removed() {
        let store = Store::open_in_memory().await.unwrap();
        let ignored = |target: Target| Ignored {
            label: target.id(),
            title: "Title".into(),
            target,
            at: Timestamp::UNIX_EPOCH,
        };
        let ticket = ignored(Target::Ticket("KAN-1".into()));
        let mr_id = crate::domain::MrId::new("group/api", 4);
        let mr = ignored(Target::Mr(mr_id.clone()));
        store.save_ignored(ticket.clone()).await.unwrap();
        store.save_ignored(mr.clone()).await.unwrap();
        store.save_ignored(mr.clone()).await.unwrap();
        store
            .conn
            .call(|conn| conn.pragma_update(None, "user_version", 0))
            .await
            .unwrap();
        let store = Store::init(store.conn).await.unwrap();

        let mut loaded = store.load_ignored().await.unwrap();
        loaded.sort_by_key(|i| i.target.id());
        assert_eq!(loaded, [mr, ticket.clone()]);

        store.delete_ignored(Target::Mr(mr_id)).await.unwrap();
        assert_eq!(store.load_ignored().await.unwrap(), [ticket]);
    }

    #[tokio::test]
    async fn sessions_of_one_ticket_are_kept_apart_and_upserted() {
        use crate::claude::prompt::PromptKind;
        use crate::domain::session::tests::session;

        let store = Store::open_in_memory().await.unwrap();
        let mut work = session("KAN-1", "work", Some(PromptKind::Ticket), 1);
        let job = session("KAN-1", "job", Some(PromptKind::FailedJob), 2);
        store.save_session(work.clone()).await.unwrap();
        store.save_session(job.clone()).await.unwrap();
        work.tmux_target = Some("kanso-work".into());
        store.save_session(work.clone()).await.unwrap();

        let mut loaded = store.load_sessions().await.unwrap();
        loaded.sort_by_key(|s| s.session_id.clone());
        assert_eq!(loaded, [job, work]);
    }

    #[tokio::test]
    async fn sessions_kept_per_ticket_move_to_their_own_rows() {
        let store = Store::open_in_memory().await.unwrap();
        let legacy = r#"{"key":"KAN-1","repo":"api","cwd":"/code/api","branch":null,"session_id":"old","tmux_target":"@3","created_at":"1970-01-01T00:00:00Z","last_used_at":"1970-01-01T00:00:00Z"}"#;
        store
            .conn
            .call(move |conn| {
                conn.execute_batch(
                    "CREATE TABLE sessions (key TEXT PRIMARY KEY, json TEXT NOT NULL)",
                )?;
                conn.execute("INSERT INTO sessions VALUES ('KAN-1', ?1)", [legacy])
            })
            .await
            .unwrap();
        let store = Store::init(store.conn).await.unwrap();

        let loaded = store.load_sessions().await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].session_id, "old");
        assert_eq!(loaded[0].kind, None, "not recorded back then");
        assert_eq!(loaded[0].tmux_target.as_deref(), Some("@3"));
    }
}
