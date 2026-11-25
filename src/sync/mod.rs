use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use tokio::sync::{Notify, mpsc::UnboundedSender};
use tokio::task::JoinHandle;

use crate::app::msg::{Msg, SyncEvent};
use crate::config::JiraConfig;
use crate::jira::{self, JiraClient, JiraError};

const BACKOFF_BASE: Duration = Duration::from_secs(15);
const BACKOFF_MAX: Duration = Duration::from_secs(300);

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
        loop {
            if tx.send(Msg::Sync(SyncEvent::Started)).is_err() {
                return;
            }
            let delay = match jira::fetch_snapshot(&client, &config).await {
                Ok(snapshot) => {
                    failures = 0;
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
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = refresh.notified() => {}
            }
        }
    })
}

fn retry_delay(err: &JiraError, every: Duration, failures: u32) -> Duration {
    match err {
        JiraError::RateLimited(Some(after)) => (*after).max(BACKOFF_BASE),
        // Retrying bad credentials quickly only risks locking the account.
        JiraError::Unauthorized | JiraError::Forbidden(_) => BACKOFF_MAX,
        _ => {
            let exp = BACKOFF_BASE.saturating_mul(2u32.saturating_pow(failures.saturating_sub(1)));
            exp.min(BACKOFF_MAX).min(every.max(BACKOFF_BASE))
        }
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
