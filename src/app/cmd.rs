use std::sync::Arc;

use jiff::Timestamp;
use tokio::sync::Notify;

use crate::jira::JiraSnapshot;
use crate::store::Store;

#[derive(Debug)]
pub enum Cmd {
    Refresh,
    SaveBoard {
        snapshot: Box<JiraSnapshot>,
        at: Timestamp,
    },
}

pub struct Executor {
    pub store: Option<Store>,
    pub refresh: Arc<Notify>,
}

impl Executor {
    pub fn run(&self, cmd: Cmd) {
        match cmd {
            Cmd::Refresh => self.refresh.notify_one(),
            Cmd::SaveBoard { snapshot, at } => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(err) = store.save_board(*snapshot, at).await {
                        tracing::warn!(%err, "could not write board cache");
                    }
                });
            }
        }
    }
}
