//! What deserves a desktop notification: the differences between two syncs
//! that are about me. Pure, so every rule is tested without a desktop.
//!
//! Each notification has an id that names the event itself (this pipeline
//! of this merge request failed), so it is shown once, also across restarts.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use super::issue::{Issue, IssueKey, Me};
use super::mr::{MergeRequest, MrId, MrState, PipelineStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// A pipeline of my merge request failed.
    PipelineFailed,
    /// A pipeline of my merge request passed after running.
    PipelinePassed,
    /// Someone approved my merge request.
    MrApproved,
    /// My merge request has more unresolved threads.
    NewThread,
    /// Someone asked me to review their merge request.
    ReviewRequested,
    /// Someone else assigned a ticket to me.
    AssignedToMe,
    /// Someone else moved one of my tickets.
    StatusChangedByOther,
    /// A Claude session in tmux finished and waits for me.
    ClaudeDone,
    /// Threads on my merge request wait for my reply.
    AwaitingReply,
    /// My merge request has conflicts.
    Conflicts,
    /// My merge request is approved and green.
    ReadyToMerge,
    /// My draft merge request has a green pipeline.
    DraftReady,
    /// A teammate's merge request needs approval.
    TeamReview,
    /// A ticket of mine is in progress without a merge request.
    NoMergeRequest,
    /// A meeting in my Outlook calendar starts soon.
    Meeting,
}

impl EventKind {
    pub const ALL: [Self; 15] = [
        Self::PipelineFailed,
        Self::PipelinePassed,
        Self::MrApproved,
        Self::NewThread,
        Self::ReviewRequested,
        Self::AssignedToMe,
        Self::StatusChangedByOther,
        Self::ClaudeDone,
        Self::AwaitingReply,
        Self::Conflicts,
        Self::ReadyToMerge,
        Self::DraftReady,
        Self::TeamReview,
        Self::NoMergeRequest,
        Self::Meeting,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: String,
    pub kind: EventKind,
    pub title: String,
    pub body: String,
    /// Shown as critical: something of mine broke.
    pub urgent: bool,
}

/// Merge request events between two GitLab syncs. `me` is my GitLab
/// username. Merge requests new in `after` notify only when they ask me
/// for a review; everything else needs a before to compare with.
pub fn gitlab_changes(
    before: &HashMap<MrId, MergeRequest>,
    after: &HashMap<MrId, MergeRequest>,
    me: &str,
) -> Vec<Notification> {
    let mut out = Vec::new();
    let mut ids: Vec<&MrId> = after.keys().collect();
    ids.sort();
    for id in ids {
        let mr = &after[id];
        if mr.state != MrState::Opened {
            continue;
        }
        let name = format!("{}{}", short_project(&mr.project), mr.reference());
        let previous = before.get(id);

        let newly_requested = mr.review_requested && previous.is_none_or(|p| !p.review_requested);
        if !mr.authored_by_me && newly_requested && !mr.approved_by.iter().any(|u| u == me) {
            out.push(Notification {
                id: format!("review_requested:{id}"),
                kind: EventKind::ReviewRequested,
                title: format!("Review requested: {name}"),
                body: format!("{} by {}", mr.title, mr.author.name),
                urgent: false,
            });
        }

        let (Some(previous), true) = (previous, mr.authored_by_me) else {
            continue;
        };
        let run = mr
            .pipeline_id
            .clone()
            .unwrap_or_else(|| mr.updated_at.as_second().to_string());
        if previous.pipeline != mr.pipeline {
            match mr.pipeline {
                Some(PipelineStatus::Failed) => out.push(Notification {
                    id: format!("pipeline_failed:{id}:{run}"),
                    kind: EventKind::PipelineFailed,
                    title: format!("Pipeline failed: {name}"),
                    body: mr.title.clone(),
                    urgent: true,
                }),
                Some(PipelineStatus::Success)
                    if matches!(
                        previous.pipeline,
                        Some(PipelineStatus::Running | PipelineStatus::Pending)
                    ) =>
                {
                    out.push(Notification {
                        id: format!("pipeline_passed:{id}:{run}"),
                        kind: EventKind::PipelinePassed,
                        title: format!("Pipeline passed: {name}"),
                        body: mr.title.clone(),
                        urgent: false,
                    });
                }
                _ => {}
            }
        }
        for approver in mr
            .approved_by
            .iter()
            .filter(|u| *u != me && !previous.approved_by.contains(u))
        {
            out.push(Notification {
                id: format!("mr_approved:{id}:{approver}"),
                kind: EventKind::MrApproved,
                title: format!("Approved: {name}"),
                body: format!("{approver} approved {}", mr.title),
                urgent: false,
            });
        }
        if mr.unresolved_threads > previous.unresolved_threads {
            let new = mr.unresolved_threads - previous.unresolved_threads;
            out.push(Notification {
                id: format!("new_thread:{id}:{}", mr.updated_at.as_second()),
                kind: EventKind::NewThread,
                title: format!("New review thread: {name}"),
                body: match new {
                    1 => format!("1 new unresolved thread on {}", mr.title),
                    n => format!("{n} new unresolved threads on {}", mr.title),
                },
                urgent: false,
            });
        }
    }
    out
}

/// Ticket events between two Jira syncs. `own` holds tickets I changed
/// myself from Kanso (pending moves and assignments): those are not news.
pub fn jira_changes(
    before: &HashMap<IssueKey, Issue>,
    after: &HashMap<IssueKey, Issue>,
    me: &Me,
    own: &HashSet<IssueKey>,
) -> Vec<Notification> {
    let mine = |issue: &Issue| {
        issue
            .assignee
            .as_ref()
            .is_some_and(|a| a.account_id == me.account_id)
    };
    let mut out = Vec::new();
    let mut keys: Vec<&IssueKey> = after.keys().collect();
    keys.sort();
    for key in keys {
        let issue = &after[key];
        let Some(previous) = before.get(key) else {
            continue;
        };
        if !mine(issue) || own.contains(key) {
            continue;
        }
        let updated = issue.updated.as_second();
        if !mine(previous) {
            out.push(Notification {
                id: format!("assigned_to_me:{key}:{updated}"),
                kind: EventKind::AssignedToMe,
                title: format!("Assigned to you: {key}"),
                body: issue.summary.clone(),
                urgent: false,
            });
        } else if previous.status.id != issue.status.id {
            out.push(Notification {
                id: format!("status_changed:{key}:{}:{updated}", issue.status.id),
                kind: EventKind::StatusChangedByOther,
                title: format!("{key} moved to {}", issue.status.name),
                body: issue.summary.clone(),
                urgent: false,
            });
        }
    }
    out
}

fn short_project(project: &str) -> &str {
    project.rsplit('/').next().unwrap_or(project)
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::domain::Person;
    use crate::domain::board::tests::issue;
    use crate::domain::link::tests::mr;

    fn map(mrs: Vec<MergeRequest>) -> HashMap<MrId, MergeRequest> {
        mrs.into_iter().map(|m| (m.id.clone(), m)).collect()
    }

    fn kinds(changes: &[Notification]) -> Vec<EventKind> {
        changes.iter().map(|c| c.kind).collect()
    }

    #[test]
    fn my_merge_requests_notify_pipelines_approvals_and_threads() {
        let mut before = mr(4, "KAN-1-export", "Export");
        before.pipeline = Some(PipelineStatus::Running);
        before.pipeline_id = Some("p1".into());
        let mut failed = before.clone();
        failed.pipeline = Some(PipelineStatus::Failed);
        failed.approved_by = vec!["ada".into()];
        failed.unresolved_threads = 2;

        let changes = gitlab_changes(&map(vec![before.clone()]), &map(vec![failed.clone()]), "me");
        assert_eq!(
            kinds(&changes),
            [
                EventKind::PipelineFailed,
                EventKind::MrApproved,
                EventKind::NewThread
            ]
        );
        assert_eq!(changes[0].id, "pipeline_failed:group/api!4:p1");
        assert!(changes[0].urgent);
        assert_eq!(changes[2].body, "2 new unresolved threads on Export");

        // Nothing changed: nothing to say.
        assert!(
            gitlab_changes(&map(vec![failed.clone()]), &map(vec![failed.clone()]), "me").is_empty()
        );

        // A retry that passes notifies once more, with its own id.
        let mut retried = failed.clone();
        retried.pipeline = Some(PipelineStatus::Running);
        retried.pipeline_id = Some("p2".into());
        let mut passed = retried.clone();
        passed.pipeline = Some(PipelineStatus::Success);
        let changes = gitlab_changes(&map(vec![retried]), &map(vec![passed]), "me");
        assert_eq!(kinds(&changes), [EventKind::PipelinePassed]);
        assert_eq!(changes[0].id, "pipeline_passed:group/api!4:p2");
    }

    #[test]
    fn others_merge_requests_only_notify_when_my_review_is_asked() {
        let mut theirs = mr(9, "KAN-2-fix", "Fix");
        theirs.authored_by_me = false;
        let mut asked = theirs.clone();
        asked.review_requested = true;
        asked.pipeline = Some(PipelineStatus::Failed);
        asked.unresolved_threads = 3;

        let changes = gitlab_changes(&map(vec![theirs]), &map(vec![asked.clone()]), "me");
        assert_eq!(kinds(&changes), [EventKind::ReviewRequested]);
        assert_eq!(changes[0].id, "review_requested:group/api!9");

        // New to Kanso and already asking: also news. Approved by me: not.
        assert_eq!(
            kinds(&gitlab_changes(
                &HashMap::new(),
                &map(vec![asked.clone()]),
                "me"
            )),
            [EventKind::ReviewRequested]
        );
        let mut approved = asked;
        approved.approved_by = vec!["me".into()];
        assert!(gitlab_changes(&HashMap::new(), &map(vec![approved]), "me").is_empty());
    }

    #[test]
    fn tickets_notify_when_someone_else_assigns_or_moves_mine() {
        let me = Me {
            account_id: "me".into(),
            display_name: "Me".into(),
        };
        let person = |id: &str| Person {
            account_id: id.into(),
            display_name: id.into(),
        };
        let with = |key: &str, status: &str, assignee: &str, updated: i64| {
            let mut i = issue(key, status, 0);
            i.assignee = Some(person(assignee));
            i.updated = Timestamp::from_second(updated).unwrap();
            i
        };
        let to_map = |issues: Vec<Issue>| -> HashMap<IssueKey, Issue> {
            issues.into_iter().map(|i| (i.key.clone(), i)).collect()
        };
        let before = to_map(vec![
            with("KAN-1", "1", "ada", 1),
            with("KAN-2", "1", "me", 1),
        ]);
        let after = to_map(vec![
            with("KAN-1", "1", "me", 2),
            with("KAN-2", "2", "me", 2),
        ]);

        let changes = jira_changes(&before, &after, &me, &HashSet::new());
        assert_eq!(
            kinds(&changes),
            [EventKind::AssignedToMe, EventKind::StatusChangedByOther]
        );

        // Changes I made myself from Kanso are not news.
        let own: HashSet<IssueKey> = ["KAN-1".into(), "KAN-2".into()].into();
        assert!(jira_changes(&before, &after, &me, &own).is_empty());
    }
}
