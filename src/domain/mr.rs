use std::fmt;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::issue::IssueKey;

/// `group/project!iid`, unique across projects.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MrId(pub String);

/// A person's role on a merge request that Kanso can put me into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MrRole {
    Assignee,
    Reviewer,
}

impl MrRole {
    /// The REST field that sets this role's whole list, by numeric id.
    pub fn field(self) -> &'static str {
        match self {
            Self::Assignee => "assignee_ids",
            Self::Reviewer => "reviewer_ids",
        }
    }

    /// `assigned` / `a reviewer`, for notices.
    pub fn done(self) -> &'static str {
        match self {
            Self::Assignee => "assigned to you",
            Self::Reviewer => "a reviewer on",
        }
    }
}

impl MrId {
    pub fn new(project: &str, iid: u64) -> Self {
        Self(format!("{project}!{iid}"))
    }

    /// `group/api!4` shown as `api!4`: the last path segment and the number.
    pub fn short(&self) -> &str {
        match self.0.rsplit_once('/') {
            Some((_, short)) => short,
            None => &self.0,
        }
    }
}

impl fmt::Display for MrId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MrState {
    Opened,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PipelineStatus {
    Running,
    Pending,
    Success,
    Failed,
    Canceled,
    Skipped,
    Manual,
    Other,
}

impl PipelineStatus {
    pub fn from_gitlab(status: &str) -> Self {
        match status.to_ascii_uppercase().as_str() {
            "RUNNING" => Self::Running,
            "PENDING"
            | "CREATED"
            | "WAITING_FOR_RESOURCE"
            | "PREPARING"
            | "SCHEDULED"
            | "WAITING_FOR_CALLBACK" => Self::Pending,
            "SUCCESS" => Self::Success,
            "FAILED" => Self::Failed,
            "CANCELED" | "CANCELING" => Self::Canceled,
            "SKIPPED" => Self::Skipped,
            "MANUAL" => Self::Manual,
            _ => Self::Other,
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Pending)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Pending => "pending",
            Self::Success => "passed",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Skipped => "skipped",
            Self::Manual => "manual",
            Self::Other => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitlabUser {
    pub username: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeRequest {
    pub id: MrId,
    pub project: String,
    pub iid: u64,
    pub title: String,
    pub source_branch: String,
    pub state: MrState,
    pub draft: bool,
    pub pipeline: Option<PipelineStatus>,
    /// GitLab's id of the head pipeline, telling one run from the next.
    #[serde(default)]
    pub pipeline_id: Option<String>,
    pub approved: bool,
    pub approvals_left: u32,
    pub approved_by: Vec<String>,
    pub unresolved_threads: u32,
    pub conflicts: bool,
    /// GitLab's own summary, e.g. "mergeable", "not_approved", "ci_still_running".
    pub merge_status: String,
    pub author: GitlabUser,
    pub reviewers: Vec<GitlabUser>,
    #[serde(default)]
    pub assignees: Vec<GitlabUser>,
    /// Numeric GitLab ids of the reviewers and assignees above, to add
    /// myself without dropping them (the REST API sets the whole list by
    /// id). Empty for merge requests Kanso only partly knows.
    #[serde(default)]
    pub reviewer_ids: Vec<u64>,
    #[serde(default)]
    pub assignee_ids: Vec<u64>,
    pub web_url: String,
    pub updated_at: Timestamp,
    #[serde(default)]
    pub merged_at: Option<Timestamp>,
    /// Ticket keys its description mentions; the text itself is not kept.
    #[serde(default)]
    pub mentions: Vec<IssueKey>,
    /// Words in its description that may name a Sentry issue
    /// (`domain::sentry::references`).
    #[serde(default)]
    pub sentry_refs: Vec<String>,
    pub authored_by_me: bool,
    pub review_requested: bool,
    /// Only known from Jira's development panel: state and link, but no
    /// pipeline, approvals or threads (GitLab off or not fetched yet).
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub my_review: MyReview,
}

/// Where my review of someone else's merge request stands, after GitLab's
/// reviewer state. Approval is told apart by `approved_by`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MyReview {
    #[default]
    Open,
    /// I requested changes and nobody answered since my last note: the
    /// author has the next move.
    ChangesRequested,
    /// I requested changes and the author commented after my last note, so
    /// it waits on me again. Re-requesting my review makes GitLab drop the
    /// requested changes altogether.
    ChangesAnswered,
}

/// The review verdict GitLab records: approving, or requesting changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Approve,
    RequestChanges,
}

impl Verdict {
    pub const ALL: [Verdict; 2] = [Verdict::Approve, Verdict::RequestChanges];

    pub fn label(self) -> &'static str {
        match self {
            Self::Approve => "Approve",
            Self::RequestChanges => "Request changes",
        }
    }

    pub fn key(self) -> char {
        match self {
            Self::Approve => 'a',
            Self::RequestChanges => 'x',
        }
    }
}

/// A merge request as Jira's development panel reports it for a ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMrRef {
    pub id: MrId,
    pub title: String,
    pub url: String,
    pub state: MrState,
    pub branch: String,
}

impl JiraMrRef {
    pub fn project_and_iid(&self) -> Option<(&str, u64)> {
        let (project, iid) = self.id.0.rsplit_once('!')?;
        Some((project, iid.parse().ok()?))
    }

    /// Stand-in used until GitLab provides the full merge request.
    pub fn to_partial(&self) -> Option<MergeRequest> {
        let (project, iid) = self.project_and_iid()?;
        Some(MergeRequest {
            id: self.id.clone(),
            project: project.to_owned(),
            iid,
            title: self.title.clone(),
            source_branch: self.branch.clone(),
            state: self.state,
            draft: false,
            pipeline: None,
            pipeline_id: None,
            approved: false,
            approvals_left: 0,
            approved_by: vec![],
            unresolved_threads: 0,
            conflicts: false,
            merge_status: String::new(),
            author: GitlabUser {
                username: String::new(),
                name: String::new(),
            },
            reviewers: vec![],
            assignees: vec![],
            reviewer_ids: vec![],
            assignee_ids: vec![],
            web_url: self.url.clone(),
            updated_at: Timestamp::UNIX_EPOCH,
            merged_at: None,
            mentions: vec![],
            sentry_refs: vec![],
            authored_by_me: false,
            review_requested: false,
            partial: true,
            my_review: MyReview::Open,
        })
    }
}

impl MergeRequest {
    pub fn reference(&self) -> String {
        format!("!{}", self.iid)
    }

    /// Whether `username` is already in the given role.
    pub fn has(&self, role: MrRole, username: &str) -> bool {
        self.people(role).iter().any(|u| u.username == username)
    }

    pub fn people(&self, role: MrRole) -> &[GitlabUser] {
        match role {
            MrRole::Assignee => &self.assignees,
            MrRole::Reviewer => &self.reviewers,
        }
    }

    pub fn people_mut(&mut self, role: MrRole) -> &mut Vec<GitlabUser> {
        match role {
            MrRole::Assignee => &mut self.assignees,
            MrRole::Reviewer => &mut self.reviewers,
        }
    }

    pub fn ids(&self, role: MrRole) -> &[u64] {
        match role {
            MrRole::Assignee => &self.assignee_ids,
            MrRole::Reviewer => &self.reviewer_ids,
        }
    }

    /// Approvals given and required, e.g. (1, 2). `None` when the project
    /// requires none and nobody approved, so there is nothing to show.
    pub fn approvals(&self) -> Option<(usize, usize)> {
        let given = self.approved_by.len();
        let required = given + self.approvals_left as usize;
        (required > 0).then_some((given, required))
    }
}

/// Review feedback and CI failures of one merge request, fetched on demand
/// for the detail view and the Claude context.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MrDetail {
    /// The merge request's own description, Markdown.
    pub description: String,
    pub threads: Vec<ReviewThread>,
    pub failed_jobs: Vec<FailedJob>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    /// GitLab's id of the discussion, for replying to and resolving it.
    pub id: String,
    /// Author and text of the comment that opened the thread.
    pub author: String,
    /// `path:line` for comments on the diff, `None` for general comments.
    pub location: Option<String>,
    pub body: String,
    pub created_at: Option<Timestamp>,
    /// The comments after the first, oldest first, without GitLab's own
    /// system notes ("changed this line in version 2").
    pub replies: Vec<ThreadNote>,
}

impl ReviewThread {
    /// Who wrote the latest comment, so whose turn it is not.
    pub fn last_author(&self) -> &str {
        self.replies
            .last()
            .map_or(&self.author, |reply| &reply.author)
    }

    /// The images on lines of their own, in the opening comment and the
    /// replies, in order.
    pub fn images(&self) -> Vec<super::markdown::ImageRef> {
        std::iter::once(&self.body)
            .chain(self.replies.iter().map(|reply| &reply.body))
            .flat_map(|body| super::markdown::images_in(body))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadNote {
    pub author: String,
    pub body: String,
    pub created_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedJob {
    /// GitLab's numeric job id, for fetching its log.
    pub id: Option<u64>,
    pub name: String,
    pub stage: String,
    pub web_url: Option<String>,
}
