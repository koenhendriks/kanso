use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use tokio::sync::{Notify, mpsc::UnboundedSender, watch};
use tokio::task::JoinHandle;

use crate::app::msg::{GitlabEvent, Msg, SyncEvent};
use crate::config::JiraConfig;
use crate::domain::{MrId, MrState};
use crate::gitlab::{self, GitlabClient, GitlabError};
use crate::jira::{self, JiraClient, JiraError};

const BACKOFF_BASE: Duration = Duration::from_secs(15);
const BACKOFF_MAX: Duration = Duration::from_secs(300);
const MR_LINKS_EVERY: Duration = Duration::from_secs(300);

/// Polls Jira forever. Fetches never overlap: a refresh requested while one
/// is running is remembered by the `Notify` permit and starts right after.
pub fn spawn_jira(
    client: JiraClient,
    config: JiraConfig,
    every: Duration,
    refresh: Arc<Notify>,
    tx: UnboundedSender<Msg>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut failures = 0u32;
        let mut mr_links = HashMap::new();
        let mut mr_sources = Vec::new();
        let mut links_fetched: Option<Instant> = None;
        // Logged as a warning once, not on every retry.
        let mut links_error: Option<String> = None;
        let mut forced = false;
        loop {
            if tx.send(Msg::Sync(SyncEvent::Started)).is_err() {
                return;
            }
            let started = Instant::now();
            let delay = match jira::fetch_snapshot(&client, &config).await {
                Ok(mut snapshot) => {
                    failures = 0;
                    tracing::debug!(
                        issues = snapshot.issues.len(),
                        ms = started.elapsed().as_millis(),
                        "Jira sync done"
                    );
                    // Development-panel links change rarely and cost a
                    // request per linked ticket, so they refresh slower.
                    let due =
                        forced || links_fetched.is_none_or(|at| at.elapsed() >= MR_LINKS_EVERY);
                    if due {
                        let keys: Vec<String> =
                            snapshot.issues.iter().map(|i| i.key.0.clone()).collect();
                        // Retried at the same slower pace when it fails: an
                        // account without access gets Forbidden every time.
                        links_fetched = Some(Instant::now());
                        match jira::fetch_mr_links(&client, &keys, &mut mr_sources).await {
                            Ok(links) => {
                                mr_links = links;
                                links_error = None;
                            }
                            Err(err) => {
                                let text = format!("{err:?}");
                                if links_error.as_ref() != Some(&text) {
                                    tracing::warn!(err = %text, "could not read Jira development links");
                                } else {
                                    tracing::debug!(err = %text, "Jira development links still failing");
                                }
                                links_error = Some(text);
                            }
                        }
                    }
                    snapshot.mr_links = mr_links.clone();
                    let event = SyncEvent::Finished {
                        snapshot: Box::new(snapshot),
                        at: Timestamp::now(),
                    };
                    if tx.send(Msg::Sync(event)).is_err() {
                        return;
                    }
                    every
                }
                Err(err) => {
                    failures += 1;
                    let delay = retry_delay(&err, every, failures);
                    tracing::warn!(?err, ?delay, "Jira sync failed");
                    let event = SyncEvent::Failed {
                        error: err.to_string(),
                        retry_in: delay,
                    };
                    if tx.send(Msg::Sync(event)).is_err() {
                        return;
                    }
                    delay
                }
            };
            forced = tokio::select! {
                _ = tokio::time::sleep(delay) => false,
                _ = refresh.notified() => true,
            };
        }
    })
}

/// Polls GitLab forever, faster while a pipeline of an open merge request
/// is running so its result shows up soon after it finishes.
pub fn spawn_gitlab(
    client: GitlabClient,
    projects: Vec<String>,
    mut referenced: watch::Receiver<Vec<MrId>>,
    (every, active): (Duration, Duration),
    refresh: Arc<Notify>,
    tx: UnboundedSender<Msg>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut failures = 0u32;
        // Warned about when they appear, not on every sync.
        let mut warned: Vec<String> = Vec::new();
        loop {
            if tx.send(Msg::Gitlab(GitlabEvent::Started)).is_err() {
                return;
            }
            let wanted = referenced.borrow_and_update().clone();
            let started = Instant::now();
            let (event, delay) = match gitlab::fetch_snapshot(&client, &projects, &wanted).await {
                Ok(snapshot) => {
                    failures = 0;
                    tracing::debug!(
                        projects = projects.len(),
                        mrs = snapshot.mrs.len(),
                        ms = started.elapsed().as_millis(),
                        "GitLab sync done"
                    );
                    for warning in snapshot.warnings.iter().filter(|w| !warned.contains(w)) {
                        tracing::warn!(%warning, "GitLab sync");
                    }
                    warned.clone_from(&snapshot.warnings);
                    let busy = snapshot.mrs.iter().any(|mr| {
                        mr.state == MrState::Opened && mr.pipeline.is_some_and(|p| p.is_active())
                    });
                    let event = GitlabEvent::Finished {
                        snapshot: Box::new(snapshot),
                        at: Timestamp::now(),
                    };
                    (event, if busy { active } else { every })
                }
                Err(err) => {
                    failures += 1;
                    let delay = match &err {
                        GitlabError::RateLimited(Some(after)) => (*after).max(BACKOFF_BASE),
                        GitlabError::Unauthorized => BACKOFF_MAX,
                        _ => backoff(every, failures),
                    };
                    tracing::warn!(?err, ?delay, "GitLab sync failed");
                    let event = GitlabEvent::Failed {
                        error: err.to_string(),
                        retry_in: delay,
                    };
                    (event, delay)
                }
            };
            if tx.send(Msg::Gitlab(event)).is_err() {
                return;
            }
            // New Jira links wake the loop so their badges fill in quickly.
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = refresh.notified() => {}
                Ok(()) = referenced.changed() => {}
            }
        }
    })
}

fn backoff(every: Duration, failures: u32) -> Duration {
    let exp = BACKOFF_BASE.saturating_mul(2u32.saturating_pow(failures.saturating_sub(1)));
    exp.min(BACKOFF_MAX).min(every.max(BACKOFF_BASE))
}

fn retry_delay(err: &JiraError, every: Duration, failures: u32) -> Duration {
    match err {
        JiraError::RateLimited(Some(after)) => (*after).max(BACKOFF_BASE),
        // Retrying bad credentials quickly only risks locking the account.
        JiraError::Unauthorized | JiraError::Forbidden(_) => BACKOFF_MAX,
        _ => backoff(every, failures),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_is_capped_by_interval() {
        let every = Duration::from_secs(60);
        let network = || JiraError::RateLimited(None);
        let delays: Vec<u64> = (1..=4)
            .map(|n| retry_delay(&network(), every, n).as_secs())
            .collect();
        assert_eq!(delays, [15, 30, 60, 60]);
    }

    #[test]
    fn honours_retry_after_and_slows_down_on_auth_errors() {
        let every = Duration::from_secs(60);
        assert_eq!(
            retry_delay(
                &JiraError::RateLimited(Some(Duration::from_secs(90))),
                every,
                1
            ),
            Duration::from_secs(90)
        );
        assert_eq!(retry_delay(&JiraError::Unauthorized, every, 1), BACKOFF_MAX);
    }
}
