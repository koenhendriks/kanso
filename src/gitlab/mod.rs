mod client;
mod dto;

use std::collections::HashMap;

use jiff::{Timestamp, ToSpan};
use serde_json::json;

pub use client::{GitlabClient, GitlabError};

use crate::domain::link::keys_in;
use crate::domain::mr::{FailedJob, MrRole, ReviewThread, ThreadNote};
use crate::domain::{
    GitlabUser, MergeRequest, MrDetail, MrId, MrState, MyReview, PipelineStatus, Verdict,
};

/// How far back merged merge requests are fetched, so Done tickets keep
/// their (merged) badge for a while.
const MERGED_DAYS: i64 = 14;

// GitLab refuses a query scoring over 250 in complexity, and each nested
// list of people costs about as much as all the plain fields together
// (times `first`), so reviewers carry their review state in one list.
// `PROJECT` scores about 228; check with `queryComplexity { score limit }`
// after adding a field.
const MR_FIELDS: &str = r#"
fragment Mr on MergeRequest {
  iid title description sourceBranch state draft webUrl updatedAt mergedAt detailedMergeStatus
  approved approvalsLeft approvedBy { nodes { username } }
  resolvableDiscussionsCount resolvedDiscussionsCount conflicts
  headPipeline { id status }
  project { fullPath }
  author { username name }
  reviewers { nodes { id username name mergeRequestInteraction { reviewState } } }
  assignees { nodes { id username name } }
}"#;

const BY_IID_MAX: usize = 50;

const MINE: &str = r#"
query Mine {
  currentUser {
    id username name
    authoredMergeRequests(state: opened, first: 50, sort: UPDATED_DESC) { nodes { ...Mr } }
    reviewRequestedMergeRequests(state: opened, first: 50, sort: UPDATED_DESC) { nodes { ...Mr } }
  }
}"#;

const PROJECT: &str = r#"
query Project($path: ID!, $since: Time!) {
  project(fullPath: $path) {
    opened: mergeRequests(state: opened, first: 100, sort: UPDATED_DESC) { nodes { ...Mr } }
    merged: mergeRequests(state: merged, updatedAfter: $since, first: 100, sort: UPDATED_DESC) { nodes { ...Mr } }
  }
}"#;

const BY_IID: &str = r#"
query ByIid($path: ID!, $iids: [String!], $first: Int!) {
  project(fullPath: $path) {
    mergeRequests(iids: $iids, first: $first) { nodes { ...Mr } }
  }
}"#;

const MERGED: &str = r#"
query Merged($first: Int!) {
  currentUser {
    username
    merged: authoredMergeRequests(state: merged, first: $first, sort: MERGED_AT_DESC) {
      pageInfo { hasNextPage }
      nodes { ...Mr }
    }
  }
}"#;

/// The latest notes, system ones included: a system note of mine
/// ("requested changes") marks when I gave my verdict.
const NOTES: &str = r#"
query Notes($path: ID!, $iid: String!) {
  project(fullPath: $path) {
    mergeRequest(iid: $iid) {
      notes(last: 100) { nodes { system createdAt author { username } } }
    }
  }
}"#;

const REQUEST_CHANGES: &str = r#"
mutation RequestChanges($path: ID!, $iid: String!) {
  mergeRequestRequestChanges(input: { projectPath: $path, iid: $iid }) { errors }
}"#;

const DETAIL: &str = r#"
query Detail($path: ID!, $iid: String!) {
  project(fullPath: $path) {
    mergeRequest(iid: $iid) {
      description
      discussions(first: 100) {
        nodes {
          id resolvable resolved
          notes(first: 50) { nodes { body system createdAt author { username name } position { newPath newLine oldPath oldLine } } }
        }
      }
      headPipeline { jobs(statuses: [FAILED], first: 20) { nodes { id name stage { name } webPath } } }
    }
  }
}"#;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GitlabSnapshot {
    pub me: GitlabUser,
    /// My numeric GitLab id (`gid://gitlab/User/123` → 123), for assigning
    /// merge requests, which the REST API takes by id, not username.
    #[serde(default)]
    pub me_id: Option<u64>,
    pub mrs: Vec<MergeRequest>,
    /// Projects that could not be read; the rest of the snapshot is still valid.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

pub async fn current_user(client: &GitlabClient) -> Result<GitlabUser, GitlabError> {
    let data: dto::MeOnly = client
        .graphql("query { currentUser { username name } }", json!({}))
        .await?;
    data.current_user
        .map(|u| GitlabUser {
            username: u.username,
            name: u.name,
        })
        .ok_or(GitlabError::Unauthorized)
}

/// My open merge requests and review requests, plus open and recently
/// merged merge requests of the watched projects (which is how teammates'
/// work on board tickets shows up).
pub async fn fetch_snapshot(
    client: &GitlabClient,
    projects: &[String],
    referenced: &[MrId],
) -> Result<GitlabSnapshot, GitlabError> {
    let mine: dto::Mine = client
        .graphql(&format!("{MINE}\n{MR_FIELDS}"), json!({}))
        .await?;
    let user = mine.current_user.ok_or(GitlabError::Unauthorized)?;
    let me_id = numeric_id(&user.id);
    let me = GitlabUser {
        username: user.username,
        name: user.name,
    };

    let mut by_id: HashMap<MrId, MergeRequest> = HashMap::new();
    let add = |by_id: &mut HashMap<MrId, MergeRequest>, raw: dto::Mr, review_requested: bool| {
        let mut mr = map(raw, &me.username, client.host());
        if let Some(existing) = by_id.get(&mr.id) {
            mr.review_requested |= existing.review_requested;
        }
        mr.review_requested |= review_requested;
        by_id.insert(mr.id.clone(), mr);
    };
    for raw in user.authored.nodes {
        add(&mut by_id, raw, false);
    }
    for raw in user.review_requested.nodes {
        add(&mut by_id, raw, true);
    }

    // Timestamps only do fixed-length arithmetic, hence hours rather than days.
    let since = Timestamp::now()
        .checked_sub((MERGED_DAYS * 24).hours())
        .unwrap_or(Timestamp::UNIX_EPOCH);
    let mut warnings = Vec::new();
    for path in projects {
        let result: Result<dto::ProjectMrs, _> = client
            .graphql(
                &format!("{PROJECT}\n{MR_FIELDS}"),
                json!({ "path": path, "since": since.to_string() }),
            )
            .await;
        match result {
            Ok(dto::ProjectMrs {
                project: Some(project),
            }) => {
                for raw in project.opened.nodes.into_iter().chain(project.merged.nodes) {
                    add(&mut by_id, raw, false);
                }
            }
            Ok(dto::ProjectMrs { project: None }) => {
                warnings.push(format!("GitLab project {path} not found or not visible"));
            }
            Err(GitlabError::Query(message)) => warnings.push(format!("{path}: {message}")),
            Err(err) => return Err(err),
        }
    }

    // Merge requests Jira links to tickets, in projects not watched above.
    let mut wanted: HashMap<&str, Vec<String>> = HashMap::new();
    for id in referenced.iter().filter(|id| !by_id.contains_key(*id)) {
        if let Some((project, iid)) = id.0.rsplit_once('!') {
            wanted.entry(project).or_default().push(iid.to_owned());
        }
    }
    // With `iids` GitLab scores the whole `first`, not what comes back:
    // 100 scores 382, 50 about 200.
    let chunks: Vec<(&str, &[String])> = wanted
        .iter()
        .flat_map(|(path, iids)| iids.chunks(BY_IID_MAX).map(|iids| (*path, iids)))
        .collect();
    for (path, iids) in chunks {
        let result: Result<dto::ByIid, _> = client
            .graphql(
                &format!("{BY_IID}\n{MR_FIELDS}"),
                json!({ "path": path, "iids": iids, "first": iids.len() }),
            )
            .await;
        match result {
            Ok(dto::ByIid {
                project: Some(project),
            }) => {
                for raw in project.merge_requests.nodes {
                    add(&mut by_id, raw, false);
                }
            }
            Ok(_) => warnings.push(format!("GitLab project {path} not found or not visible")),
            Err(GitlabError::Query(message)) => warnings.push(format!("{path}: {message}")),
            Err(err) => return Err(err),
        }
    }

    let mut mrs: Vec<MergeRequest> = by_id.into_values().collect();
    for mr in mrs
        .iter_mut()
        .filter(|mr| mr.state == MrState::Opened && mr.my_review == MyReview::ChangesRequested)
    {
        match answered_since_me(client, mr, &me.username).await {
            Ok(true) => mr.my_review = MyReview::ChangesAnswered,
            Ok(false) => {}
            Err(GitlabError::Query(message)) => {
                warnings.push(format!("{}: {message}", mr.id));
            }
            Err(err) => return Err(err),
        }
    }
    mrs.sort_by_key(|mr| std::cmp::Reverse(mr.updated_at));
    Ok(GitlabSnapshot {
        me,
        me_id,
        mrs,
        warnings,
    })
}

/// Whether the author commented on `mr` after my last note.
async fn answered_since_me(
    client: &GitlabClient,
    mr: &MergeRequest,
    me: &str,
) -> Result<bool, GitlabError> {
    let data: dto::Notes = client
        .graphql(
            NOTES,
            json!({ "path": mr.project, "iid": mr.iid.to_string() }),
        )
        .await?;
    let notes = data
        .project
        .and_then(|p| p.merge_request)
        .map(|mr| mr.notes.nodes)
        .unwrap_or_default();
    Ok(answered(&notes, me, &mr.author.username))
}

/// The author answered my requested changes: a comment of theirs on the
/// merge request after my last note. Another reviewer also commenting is not
/// an answer to my feedback, and system notes and pushes do not count, so it
/// stays on the author until they reply.
fn answered(notes: &[dto::NoteMeta], me: &str, author: &str) -> bool {
    let at = |note: &dto::NoteMeta| -> Option<Timestamp> { note.created_at.as_ref()?.parse().ok() };
    let by =
        |note: &dto::NoteMeta, who: &str| note.author.as_ref().is_some_and(|a| a.username == who);
    let Some(mine) = notes.iter().filter(|n| by(n, me)).filter_map(at).max() else {
        return false;
    };
    notes
        .iter()
        .any(|note| !note.system && by(note, author) && at(note).is_some_and(|t| t > mine))
}

/// Approves `mr` or requests changes on it, as myself.
pub async fn give_verdict(
    client: &GitlabClient,
    (project, iid): (&str, u64),
    verdict: Verdict,
) -> Result<(), GitlabError> {
    match verdict {
        Verdict::Approve => {
            client
                .rest_send(
                    reqwest::Method::POST,
                    &format!(
                        "/projects/{}/merge_requests/{iid}/approve",
                        project.replace('/', "%2F")
                    ),
                    &json!({}),
                )
                .await
        }
        Verdict::RequestChanges => {
            let data: dto::RequestChanges = client
                .graphql(
                    REQUEST_CHANGES,
                    json!({ "path": project, "iid": iid.to_string() }),
                )
                .await?;
            match data.merge_request_request_changes {
                Some(payload) if !payload.errors.is_empty() => {
                    Err(GitlabError::Query(payload.errors.join("; ")))
                }
                Some(_) => Ok(()),
                None => Err(GitlabError::Query(
                    "GitLab did not record the requested changes".to_owned(),
                )),
            }
        }
    }
}

/// My most recently merged merge requests, newest merge first, and whether
/// there are more than `first`.
pub async fn fetch_merged(
    client: &GitlabClient,
    first: usize,
) -> Result<(Vec<MergeRequest>, bool), GitlabError> {
    let data: dto::Merged = client
        .graphql(&format!("{MERGED}\n{MR_FIELDS}"), json!({ "first": first }))
        .await?;
    let user = data.current_user.ok_or(GitlabError::Unauthorized)?;
    let mrs = user
        .merged
        .nodes
        .into_iter()
        .map(|raw| map(raw, &user.username, client.host()))
        .collect();
    Ok((mrs, user.merged.page_info.has_next_page))
}

/// The REST path of a review thread: the project, the merge request and
/// the discussion, by the id GraphQL gave it.
fn discussion_path(project: &str, iid: u64, discussion: &str) -> String {
    let project = project.replace('/', "%2F");
    let id = discussion.rsplit('/').next().unwrap_or(discussion);
    format!("/projects/{project}/merge_requests/{iid}/discussions/{id}")
}

/// Adds a reply to a review thread.
pub async fn reply(
    client: &GitlabClient,
    (project, iid, discussion): (&str, u64, &str),
    body: &str,
) -> Result<(), GitlabError> {
    client
        .rest_send(
            reqwest::Method::POST,
            &format!("{}/notes", discussion_path(project, iid, discussion)),
            &json!({ "body": body }),
        )
        .await
}

/// The number at the end of a GraphQL global id (`gid://gitlab/User/123`).
fn numeric_id(gid: &str) -> Option<u64> {
    gid.rsplit('/').next()?.parse().ok()
}

/// Sets the merge request's whole list of people in `role` (`assignee_ids`
/// or `reviewer_ids`, by numeric id, which is all the REST API takes); an
/// empty list clears that role.
pub async fn set_people(
    client: &GitlabClient,
    (project, iid): (&str, u64),
    role: MrRole,
    ids: &[u64],
) -> Result<(), GitlabError> {
    let project = project.replace('/', "%2F");
    client
        .rest_send(
            reqwest::Method::PUT,
            &format!("/projects/{project}/merge_requests/{iid}"),
            &json!({ role.field(): ids }),
        )
        .await
}

/// Marks a review thread resolved.
pub async fn resolve(
    client: &GitlabClient,
    (project, iid, discussion): (&str, u64, &str),
) -> Result<(), GitlabError> {
    client
        .rest_send(
            reqwest::Method::PUT,
            &discussion_path(project, iid, discussion),
            &json!({ "resolved": true }),
        )
        .await
}

/// Lines kept from the end of a job's log.
const JOB_LOG_LINES: usize = 400;

/// Images are kept at most this many pixels wide or high; that is more than
/// a terminal shows and keeps memory and encoding time in check.
const IMAGE_MAX_SIDE: u32 = 2400;

/// Where an image a merge request's Markdown points at can be fetched, in
/// the order to try. GitLab writes uploads relative to the project
/// (`/uploads/<secret>/<file>`); the API serves those to a token since
/// GitLab 17.4, older versions only on the web path.
pub fn image_urls(host: &str, project: &str, src: &str) -> Vec<String> {
    let host = host.trim_end_matches('/');
    if src.starts_with("https://") || src.starts_with("http://") {
        return vec![src.to_owned()];
    }
    if let Some(rest) = src.strip_prefix("/uploads/") {
        let encoded = project.replace('/', "%2F");
        return vec![
            format!("{host}/api/v4/projects/{encoded}/uploads/{rest}"),
            format!("{host}/{project}/uploads/{rest}"),
        ];
    }
    match src.strip_prefix('/') {
        Some(path) => vec![format!("{host}/{path}")],
        None => vec![format!("{host}/{project}/{src}")],
    }
}

/// An image from a merge request, decoded and scaled down when huge.
pub async fn fetch_image(
    client: &GitlabClient,
    project: &str,
    src: &str,
) -> Result<image::DynamicImage, String> {
    let mut error = String::from("no address to fetch it from");
    for url in image_urls(client.host(), project, src) {
        let bytes = match client.bytes(&url).await {
            Ok(bytes) => bytes,
            Err(err) => {
                error = err.to_string();
                continue;
            }
        };
        // A sign-in page answers with 200 too, so the bytes decide.
        let decoded = tokio::task::spawn_blocking(move || {
            image::load_from_memory(&bytes).map(|image| {
                if image.width().max(image.height()) > IMAGE_MAX_SIDE {
                    image.resize(
                        IMAGE_MAX_SIDE,
                        IMAGE_MAX_SIDE,
                        image::imageops::FilterType::Triangle,
                    )
                } else {
                    image
                }
            })
        })
        .await
        .map_err(|e| e.to_string())?;
        match decoded {
            Ok(image) => return Ok(image),
            Err(err) => error = format!("not an image GitLab served ({err})"),
        }
    }
    Err(error)
}

/// The last lines of a job's log, with its ANSI colors, fetched only when
/// someone opens the job.
pub async fn fetch_job_log(
    client: &GitlabClient,
    project: &str,
    job_id: u64,
) -> Result<Vec<String>, GitlabError> {
    let project = project.replace('/', "%2F");
    let log = client
        .rest_text(&format!("/projects/{project}/jobs/{job_id}/trace"))
        .await?;
    Ok(log_tail(&log, JOB_LOG_LINES))
}

/// What a terminal would show for each line: GitLab logs rewrite lines with
/// a carriage return (progress output, and the `section_start:…` markers
/// in front of every step), so only the text after the last one counts.
fn log_tail(log: &str, lines: usize) -> Vec<String> {
    let shown: Vec<String> = log
        .lines()
        .map(|line| {
            let line = line.trim_end_matches('\r');
            line.rsplit('\r').next().unwrap_or(line).to_owned()
        })
        .collect();
    let skip = shown.len().saturating_sub(lines);
    shown.into_iter().skip(skip).collect()
}

pub async fn fetch_detail(
    client: &GitlabClient,
    mr: &MergeRequest,
) -> Result<MrDetail, GitlabError> {
    let data: dto::Detail = client
        .graphql(
            DETAIL,
            json!({ "path": mr.project, "iid": mr.iid.to_string() }),
        )
        .await?;
    let Some(raw) = data.project.and_then(|p| p.merge_request) else {
        return Ok(MrDetail::default());
    };

    let threads = raw
        .discussions
        .nodes
        .into_iter()
        .filter(|d| d.resolvable && !d.resolved)
        .filter_map(|d| {
            let mut notes = d.notes.nodes.into_iter().filter(|n| !n.system);
            let first = notes.next()?;
            let replies = notes
                .map(|note| ThreadNote {
                    author: author_name(note.author),
                    body: note.body,
                    created_at: note.created_at.and_then(|t| t.parse().ok()),
                })
                .collect();
            Some(ReviewThread {
                id: d.id,
                author: author_name(first.author),
                location: first.position.and_then(|p| {
                    let path = p.new_path.or(p.old_path)?;
                    Some(match p.new_line.or(p.old_line) {
                        Some(line) => format!("{path}:{line}"),
                        None => path,
                    })
                }),
                body: first.body,
                created_at: first.created_at.and_then(|t| t.parse().ok()),
                replies,
            })
        })
        .collect();
    let failed_jobs = raw
        .head_pipeline
        .map(|p| p.jobs.nodes)
        .unwrap_or_default()
        .into_iter()
        .map(|job| FailedJob {
            id: job
                .id
                .as_deref()
                .and_then(|gid| gid.rsplit('/').next())
                .and_then(|id| id.parse().ok()),
            name: job.name,
            stage: job.stage.map(|s| s.name).unwrap_or_default(),
            web_url: job.web_path.map(|p| format!("{}{p}", client.host())),
        })
        .collect();
    Ok(MrDetail {
        description: raw.description.unwrap_or_default(),
        threads,
        failed_jobs,
    })
}

fn author_name(user: Option<dto::User>) -> String {
    user.map_or_else(|| "someone".into(), |u| u.name)
}

fn map(raw: dto::Mr, me: &str, host: &str) -> MergeRequest {
    let iid = raw.iid.parse().unwrap_or_default();
    let project = raw.project.full_path;
    let author = GitlabUser {
        username: raw.author.username,
        name: raw.author.name,
    };
    let unresolved = raw
        .resolvable_discussions_count
        .unwrap_or(0)
        .saturating_sub(raw.resolved_discussions_count.unwrap_or(0));
    MergeRequest {
        id: MrId::new(&project, iid),
        project: project.clone(),
        iid,
        title: raw.title,
        source_branch: raw.source_branch,
        state: match raw.state.as_str() {
            "merged" => MrState::Merged,
            "closed" | "locked" => MrState::Closed,
            _ => MrState::Opened,
        },
        draft: raw.draft,
        pipeline: raw
            .head_pipeline
            .as_ref()
            .map(|p| PipelineStatus::from_gitlab(&p.status)),
        pipeline_id: raw.head_pipeline.and_then(|p| p.id),
        approved: raw.approved.unwrap_or(false),
        approvals_left: raw.approvals_left.unwrap_or(0).max(0) as u32,
        approved_by: raw
            .approved_by
            .nodes
            .into_iter()
            .map(|u| u.username)
            .collect(),
        unresolved_threads: unresolved as u32,
        conflicts: raw.conflicts.unwrap_or(false),
        merge_status: raw.detailed_merge_status.unwrap_or_default().to_lowercase(),
        authored_by_me: author.username == me,
        author,
        my_review: if raw.reviewers.nodes.iter().any(|r| {
            r.username == me
                && r.merge_request_interaction
                    .as_ref()
                    .and_then(|i| i.review_state.as_deref())
                    == Some("REQUESTED_CHANGES")
        }) {
            MyReview::ChangesRequested
        } else {
            MyReview::Open
        },
        reviewers: raw.reviewers.nodes.iter().map(gql_user).collect(),
        reviewer_ids: raw.reviewers.nodes.iter().filter_map(gql_id).collect(),
        assignees: raw.assignees.nodes.iter().map(gql_user).collect(),
        assignee_ids: raw.assignees.nodes.iter().filter_map(gql_id).collect(),
        web_url: if raw.web_url.is_empty() {
            format!("{host}/{project}/-/merge_requests/{iid}")
        } else {
            raw.web_url
        },
        updated_at: raw.updated_at.parse().unwrap_or(Timestamp::UNIX_EPOCH),
        merged_at: raw.merged_at.and_then(|t| t.parse().ok()),
        mentions: raw.description.as_deref().map(keys_in).unwrap_or_default(),
        sentry_refs: raw
            .description
            .as_deref()
            .map(crate::domain::sentry::references)
            .unwrap_or_default(),
        review_requested: false,
        partial: false,
    }
}

fn gql_user(u: &dto::GqlUser) -> GitlabUser {
    GitlabUser {
        username: u.username.clone(),
        name: u.name.clone(),
    }
}

fn gql_id(u: &dto::GqlUser) -> Option<u64> {
    numeric_id(&u.id)
}

fn rest_user(u: dto::RestUser) -> GitlabUser {
    GitlabUser {
        username: u.username,
        name: u.name,
    }
}

/// `group/project!123` as the project and iid; a bare `!123` names no
/// project.
fn merge_request_reference(query: &str) -> Option<(&str, u64)> {
    let (project, iid) = query.trim().rsplit_once('!')?;
    let valid_path = project.contains('/')
        && project.split('/').all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        });
    let iid = iid.parse().ok().filter(|iid| *iid > 0)?;
    valid_path.then_some((project, iid))
}

/// `8303` or `!8303`: a merge request's number without its project.
fn bare_number(query: &str) -> Option<u64> {
    let digits = query.strip_prefix('!').unwrap_or(query);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|iid| *iid > 0)
}

/// `api!482`: a project's own name (no group) and a number.
fn short_reference(query: &str) -> Option<(&str, u64)> {
    let (name, iid) = query.rsplit_once('!')?;
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    let iid = iid.parse().ok().filter(|iid| *iid > 0)?;
    valid.then_some((name, iid))
}

/// The paths of the projects GitLab has with exactly this name.
async fn projects_named(client: &GitlabClient, name: &str) -> Result<Vec<String>, GitlabError> {
    #[derive(serde::Deserialize)]
    struct Project {
        path: String,
        path_with_namespace: String,
    }
    let found: Vec<Project> = client
        .rest_json(
            "/projects",
            &[("search", name), ("simple", "true"), ("per_page", "20")],
        )
        .await?;
    Ok(found
        .into_iter()
        .filter(|p| p.path.eq_ignore_ascii_case(name))
        .map(|p| p.path_with_namespace)
        .collect())
}

/// Merge request `iid` in each of `projects`, newest update first.
async fn numbered(client: &GitlabClient, projects: &[String], iid: u64) -> Vec<MergeRequest> {
    let mut mrs = Vec::new();
    // A few at a time: a `buffer_unordered` stream here is not `Send`
    // enough for the `tokio::spawn` the palette search runs in.
    for chunk in projects.chunks(8) {
        let lookups = chunk
            .iter()
            .map(|project| merge_request(client, project, iid));
        let found = futures::future::join_all(lookups).await;
        for (project, result) in chunk.iter().zip(found) {
            match result {
                Ok(mr) => mrs.extend(mr),
                // One project out of reach does not hide the others.
                Err(err) => {
                    tracing::debug!(project, %err, "merge request number not looked up")
                }
            }
        }
    }
    mrs.sort_by_key(|mr| std::cmp::Reverse(mr.updated_at));
    mrs
}

async fn merge_request(
    client: &GitlabClient,
    project: &str,
    iid: u64,
) -> Result<Option<MergeRequest>, GitlabError> {
    let path = format!(
        "/projects/{}/merge_requests/{iid}",
        project.replace('/', "%2F")
    );
    match client.rest_json::<dto::RestMr>(&path, &[]).await {
        Ok(raw) => Ok(map_rest(raw, client.host())),
        Err(GitlabError::Http {
            status: reqwest::StatusCode::NOT_FOUND,
            ..
        }) => {
            tracing::debug!(mr = %MrId::new(project, iid), "no such merge request");
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// Merge requests anywhere on GitLab matching `query`, most recently updated
/// first; `group/project!123` fetches that one, and a bare number is looked
/// up in each of `projects` (those Kanso knows), ahead of the text search.
/// Partial, as REST does not give approvals or threads.
pub async fn search_merge_requests(
    client: &GitlabClient,
    query: &str,
    limit: usize,
    projects: &[String],
) -> Result<Vec<MergeRequest>, GitlabError> {
    let query = query.trim();
    if query.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    if let Some((project, iid)) = merge_request_reference(query) {
        return Ok(merge_request(client, project, iid)
            .await?
            .into_iter()
            .collect());
    }
    // `api!482`: the project by its own name, as GitLab shows references
    // within a group. Known projects first, else GitLab's projects by name.
    if let Some((name, iid)) = short_reference(query) {
        let mut named: Vec<String> = projects
            .iter()
            .filter(|p| {
                p.rsplit('/')
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
            })
            .cloned()
            .collect();
        if named.is_empty() {
            named = projects_named(client, name).await?;
        }
        return Ok(numbered(client, &named, iid).await);
    }
    // GitLab's search matches text only, so a number finds titles that
    // mention it, never the merge request it names.
    let mut numbered = match bare_number(query) {
        Some(iid) => numbered(client, projects, iid).await,
        None => Vec::new(),
    };
    let text = query.strip_prefix('!').unwrap_or(query);
    // The search API orders by creation or relevance only, so the newest
    // update first is sorted here.
    let per_page = limit.min(100).to_string();
    let found: Vec<dto::RestMr> = client
        .rest_json(
            "/search",
            &[
                ("scope", "merge_requests"),
                ("search", text),
                ("per_page", &per_page),
            ],
        )
        .await?;
    let mut mrs: Vec<MergeRequest> = found
        .into_iter()
        .filter_map(|raw| map_rest(raw, client.host()))
        .collect();
    mrs.sort_by_key(|mr| std::cmp::Reverse(mr.updated_at));
    mrs.retain(|mr| !numbered.iter().any(|n| n.id == mr.id));
    numbered.extend(mrs);
    numbered.truncate(limit);
    Ok(numbered)
}

/// `None` when neither the references nor the web URL name the project.
fn map_rest(raw: dto::RestMr, host: &str) -> Option<MergeRequest> {
    let project = match raw.references.as_ref() {
        Some(references) => references.full.rsplit_once('!')?.0.to_owned(),
        None => raw
            .web_url
            .strip_prefix(host.trim_end_matches('/'))?
            .split_once("/-/merge_requests/")?
            .0
            .trim_start_matches('/')
            .to_owned(),
    };
    let iid = raw.iid;
    Some(MergeRequest {
        id: MrId::new(&project, iid),
        project: project.clone(),
        iid,
        title: raw.title,
        source_branch: raw.source_branch,
        state: match raw.state.as_str() {
            "merged" => MrState::Merged,
            "closed" | "locked" => MrState::Closed,
            _ => MrState::Opened,
        },
        draft: raw.draft,
        pipeline: raw
            .head_pipeline
            .as_ref()
            .map(|p| PipelineStatus::from_gitlab(&p.status)),
        // In the form GraphQL gives it, so a later full fetch compares equal.
        pipeline_id: raw
            .head_pipeline
            .and_then(|p| p.id)
            .map(|id| format!("gid://gitlab/Ci::Pipeline/{id}")),
        approved: false,
        approvals_left: 0,
        approved_by: Vec::new(),
        unresolved_threads: 0,
        conflicts: raw.has_conflicts,
        merge_status: raw.detailed_merge_status.unwrap_or_default().to_lowercase(),
        author: raw.author.map_or_else(
            || GitlabUser {
                username: String::new(),
                name: String::new(),
            },
            |u| GitlabUser {
                username: u.username,
                name: u.name,
            },
        ),
        reviewer_ids: raw.reviewers.iter().map(|u| u.id).collect(),
        reviewers: raw.reviewers.into_iter().map(rest_user).collect(),
        assignee_ids: raw.assignees.iter().map(|u| u.id).collect(),
        assignees: raw.assignees.into_iter().map(rest_user).collect(),
        web_url: if raw.web_url.is_empty() {
            format!("{host}/{project}/-/merge_requests/{iid}")
        } else {
            raw.web_url
        },
        updated_at: raw.updated_at.parse().unwrap_or(Timestamp::UNIX_EPOCH),
        merged_at: raw.merged_at.and_then(|t| t.parse().ok()),
        mentions: raw.description.as_deref().map(keys_in).unwrap_or_default(),
        sentry_refs: raw
            .description
            .as_deref()
            .map(crate::domain::sentry::references)
            .unwrap_or_default(),
        authored_by_me: false,
        review_requested: false,
        partial: true,
        my_review: MyReview::Open,
    })
}

/// The GitLab project path of a git remote URL on `host`, e.g.
/// `git@git.example.com:group/app.git` -> `group/app`.
pub fn project_from_remote(remote: &str, host: &str) -> Option<String> {
    let host = host
        .trim_end_matches('/')
        .split("://")
        .last()
        .unwrap_or(host)
        .split(':')
        .next()?;
    let remote = remote.trim();
    let rest = if let Some(after) = remote.split_once("://").map(|(_, r)| r) {
        // https://host/group/app.git or ssh://git@host:2222/group/app.git
        let after = after.rsplit_once('@').map_or(after, |(_, r)| r);
        let (authority, path) = after.split_once('/')?;
        if authority.split(':').next()? != host {
            return None;
        }
        path
    } else {
        // scp-like: git@host:group/app.git
        let (authority, path) = remote.split_once(':')?;
        if authority.rsplit('@').next()? != host {
            return None;
        }
        path
    };
    let path = rest.trim_matches('/').trim_end_matches(".git");
    (!path.is_empty()).then(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replies_and_resolves_a_thread_by_its_discussion() {
        use wiremock::matchers::{body_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let thread = "/api/v4/projects/group%2Fapi/merge_requests/482/discussions/6a9c1750b37d";
        Mock::given(method("POST"))
            .and(path(format!("{thread}/notes")))
            .and(body_json(json!({"body": "Fixed in the next commit"})))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 1})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(thread))
            .and(body_json(json!({"resolved": true})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;

        let client = GitlabClient::new(&server.uri(), secrecy::SecretString::from("tok")).unwrap();
        let at = ("group/api", 482, "gid://gitlab/Discussion/6a9c1750b37d");
        reply(&client, at, "Fixed in the next commit")
            .await
            .unwrap();
        resolve(&client, at).await.unwrap();
    }

    #[test]
    fn numeric_id_reads_the_tail_of_a_global_id() {
        assert_eq!(numeric_id("gid://gitlab/User/123"), Some(123));
        assert_eq!(numeric_id("123"), Some(123));
        assert_eq!(numeric_id("gid://gitlab/User/"), None);
    }

    #[tokio::test]
    async fn sets_assignees_and_reviewers_by_numeric_id() {
        use wiremock::matchers::{body_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let at = "/api/v4/projects/group%2Fapi/merge_requests/482";
        Mock::given(method("PUT"))
            .and(path(at))
            .and(body_json(json!({"assignee_ids": [7]})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(at))
            .and(body_json(json!({"reviewer_ids": [3, 7]})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;

        let client = GitlabClient::new(&server.uri(), secrecy::SecretString::from("tok")).unwrap();
        set_people(&client, ("group/api", 482), MrRole::Assignee, &[7])
            .await
            .unwrap();
        set_people(&client, ("group/api", 482), MrRole::Reviewer, &[3, 7])
            .await
            .unwrap();
    }

    #[test]
    fn image_addresses_for_uploads_paths_and_full_urls() {
        let host = "https://git.example.com/";
        assert_eq!(
            image_urls(host, "group/api", "/uploads/abc123/shot.png"),
            [
                "https://git.example.com/api/v4/projects/group%2Fapi/uploads/abc123/shot.png",
                "https://git.example.com/group/api/uploads/abc123/shot.png",
            ]
        );
        assert_eq!(
            image_urls(host, "group/api", "/-/project/7/uploads/abc/a.png"),
            ["https://git.example.com/-/project/7/uploads/abc/a.png"]
        );
        assert_eq!(
            image_urls(host, "group/api", "https://cdn.example.org/a.png"),
            ["https://cdn.example.org/a.png"]
        );
    }

    #[test]
    fn job_log_keeps_what_the_terminal_shows_at_the_end() {
        let log = "section_start:1:prepare\r\u{1b}[0KPreparing\nDownloading 10%\rDownloading 100%\r\n\u{1b}[31mFAIL\u{1b}[0m tests\nsection_end:1:script\r\u{1b}[0K\nJob failed\n";
        let tail = log_tail(log, 3);
        assert_eq!(
            tail,
            ["\u{1b}[31mFAIL\u{1b}[0m tests", "\u{1b}[0K", "Job failed"]
        );
        assert_eq!(log_tail(log, 100)[1], "Downloading 100%");
        assert_eq!(log_tail(log, 100)[0], "\u{1b}[0KPreparing");
    }

    #[test]
    fn project_paths_from_remotes() {
        let host = "https://git.example.com";
        let cases = [
            (
                "git@git.example.com:sandbox/riverfront.git",
                Some("sandbox/riverfront"),
            ),
            (
                "https://git.example.com/group/sub/app.git",
                Some("group/sub/app"),
            ),
            (
                "ssh://git@git.example.com:2222/group/app.git",
                Some("group/app"),
            ),
            (
                "https://user:pw@git.example.com/group/app",
                Some("group/app"),
            ),
            ("git@github.com:someone/app.git", None),
        ];
        for (remote, expected) in cases {
            assert_eq!(
                project_from_remote(remote, host).as_deref(),
                expected,
                "{remote}"
            );
        }
    }

    #[test]
    fn changes_are_answered_only_when_the_author_replies_after_my_last_note() {
        let note = |system: bool, at: &str, who: &str| dto::NoteMeta {
            system,
            created_at: Some(at.to_owned()),
            author: Some(dto::NoteAuthor {
                username: who.to_owned(),
            }),
        };
        // My thread, then my "requested changes" system note. "ann" is the
        // author, "rev" another reviewer.
        let mut notes = vec![
            note(false, "2026-11-30T10:00:00Z", "me"),
            note(true, "2026-11-30T10:05:00Z", "me"),
            note(false, "2026-11-30T09:00:00Z", "ann"),
            note(true, "2026-11-30T11:00:00Z", "ann"),
        ];
        assert!(!answered(&notes, "me", "ann"), "older notes and pushes");

        // Another reviewer commenting is not the author answering me.
        notes.push(note(false, "2026-11-30T11:30:00Z", "rev"));
        assert!(
            !answered(&notes, "me", "ann"),
            "another reviewer is not an answer"
        );

        notes.push(note(false, "2026-11-30T12:00:00Z", "ann"));
        assert!(answered(&notes, "me", "ann"), "the author replied");

        notes.push(note(false, "2026-11-30T13:00:00Z", "me"));
        assert!(
            !answered(&notes, "me", "ann"),
            "my reply hands it back to the author"
        );
    }

    #[test]
    fn my_requested_changes_come_from_my_reviewer_state() {
        let raw = |state: &str| -> dto::Mr {
            serde_json::from_value(json!({
                "iid": "8", "title": "Fix", "sourceBranch": "fix", "state": "opened",
                "updatedAt": "2026-11-25T10:00:00Z", "project": {"fullPath": "group/api"},
                "author": {"username": "ann", "name": "Ann"},
                "reviewers": {"nodes": [
                    {"id": "gid://gitlab/User/1", "username": "me", "name": "Me",
                     "mergeRequestInteraction": {"reviewState": state}},
                    {"id": "gid://gitlab/User/2", "username": "bob", "name": "Bob",
                     "mergeRequestInteraction": {"reviewState": "REQUESTED_CHANGES"}}
                ]}
            }))
            .unwrap()
        };
        let host = "https://git.example.com";
        assert_eq!(
            map(raw("REQUESTED_CHANGES"), "me", host).my_review,
            MyReview::ChangesRequested
        );
        assert_eq!(map(raw("UNREVIEWED"), "me", host).my_review, MyReview::Open);
    }

    #[test]
    fn maps_counts_and_flags() {
        let raw: dto::Mr = serde_json::from_value(json!({
            "iid": "42", "title": "ORB-1 export", "sourceBranch": "ORB-1-export",
            "state": "opened", "draft": true, "webUrl": "", "updatedAt": "2026-11-25T10:00:00Z",
            "detailedMergeStatus": "NOT_APPROVED", "approved": false, "approvalsLeft": 1,
            "approvedBy": {"nodes": []}, "resolvableDiscussionsCount": 3, "resolvedDiscussionsCount": 1,
            "conflicts": false, "headPipeline": {"status": "FAILED"},
            "project": {"fullPath": "group/api"}, "author": {"username": "me", "name": "Me"},
            "reviewers": {"nodes": [{"id": "gid://gitlab/User/5", "username": "rev", "name": "Rev"}]}
        }))
        .unwrap();
        let mr = map(raw, "me", "https://git.example.com");
        assert_eq!(mr.id, MrId::new("group/api", 42));
        assert_eq!(mr.unresolved_threads, 2);
        assert_eq!(mr.pipeline, Some(PipelineStatus::Failed));
        assert_eq!(mr.merge_status, "not_approved");
        assert!(mr.draft && mr.authored_by_me);
        assert_eq!(
            mr.web_url,
            "https://git.example.com/group/api/-/merge_requests/42"
        );
    }

    #[test]
    fn merge_request_references_need_a_project_path() {
        assert_eq!(
            merge_request_reference(" group/sub/api!482 "),
            Some(("group/sub/api", 482))
        );
        assert_eq!(
            merge_request_reference("my-group/web.app_2!7"),
            Some(("my-group/web.app_2", 7))
        );
        for not_one in [
            "!482",
            "api!482",
            "group/api!",
            "group/api!0",
            "group/api!4x",
            "group//api!1",
            "/api!1",
            "group/api !1",
            "fix group/api!1",
        ] {
            assert_eq!(merge_request_reference(not_one), None, "{not_one}");
        }
    }

    fn rest_mr(iid: u64, updated_at: &str) -> serde_json::Value {
        json!({
            "id": 9000 + iid, "iid": iid, "project_id": 3,
            "title": "ORB-1 export", "description": "Closes ORB-1 and ORB-2",
            "state": "merged", "draft": false, "source_branch": "ORB-1-export",
            "web_url": format!("https://git.example.com/group/api/-/merge_requests/{iid}"),
            "updated_at": updated_at, "merged_at": "2026-11-24T09:00:00.000Z",
            "detailed_merge_status": "not_open", "has_conflicts": false,
            "author": {"id": 1, "username": "ada", "name": "Ada", "state": "active"},
            "reviewers": [{"id": 2, "username": "rev", "name": "Rev"}],
            "references": {"short": format!("!{iid}"), "full": format!("group/api!{iid}")}
        })
    }

    #[test]
    fn maps_a_rest_merge_request_as_partial() {
        let mut raw = rest_mr(42, "2026-11-25T10:00:00.000Z");
        raw["head_pipeline"] = json!({"id": 77, "status": "failed"});
        let raw: dto::RestMr = serde_json::from_value(raw).unwrap();
        let mr = map_rest(raw, "https://git.example.com").unwrap();
        assert_eq!(mr.id, MrId::new("group/api", 42));
        assert_eq!(mr.project, "group/api");
        assert_eq!(mr.state, MrState::Merged);
        assert_eq!(mr.author.username, "ada");
        assert_eq!(mr.reviewers[0].name, "Rev");
        assert_eq!(mr.pipeline, Some(PipelineStatus::Failed));
        assert_eq!(
            mr.pipeline_id.as_deref(),
            Some("gid://gitlab/Ci::Pipeline/77")
        );
        assert_eq!(mr.updated_at, "2026-11-25T10:00:00Z".parse().unwrap());
        assert!(mr.merged_at.is_some());
        assert_eq!(mr.mentions.len(), 2);
        assert!(mr.partial && !mr.authored_by_me && !mr.review_requested);
    }

    #[test]
    fn rest_project_falls_back_to_the_web_url() {
        let mut raw = rest_mr(5, "2026-11-25T10:00:00Z");
        raw.as_object_mut().unwrap().remove("references");
        raw["web_url"] = json!("https://git.example.com/group/sub/app/-/merge_requests/5");
        let raw: dto::RestMr = serde_json::from_value(raw).unwrap();
        let mr = map_rest(raw, "https://git.example.com/").unwrap();
        assert_eq!(mr.id, MrId::new("group/sub/app", 5));

        let mut raw = rest_mr(5, "2026-11-25T10:00:00Z");
        raw.as_object_mut().unwrap().remove("references");
        raw["web_url"] = json!("https://elsewhere.example.org/x/-/merge_requests/5");
        let raw: dto::RestMr = serde_json::from_value(raw).unwrap();
        assert_eq!(map_rest(raw, "https://git.example.com"), None);
    }

    #[tokio::test]
    async fn searches_merge_requests_newest_update_first() {
        use wiremock::matchers::{header, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v4/search"))
            .and(query_param("scope", "merge_requests"))
            .and(query_param("search", "export csv"))
            .and(query_param("per_page", "2"))
            .and(header("authorization", "Bearer tok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                rest_mr(1, "2026-11-20T10:00:00Z"),
                rest_mr(2, "2026-11-25T10:00:00Z"),
            ])))
            .expect(1)
            .mount(&server)
            .await;

        let client = GitlabClient::new(&server.uri(), secrecy::SecretString::from("tok")).unwrap();
        let found = search_merge_requests(&client, " export csv ", 2, &[])
            .await
            .unwrap();
        let iids: Vec<u64> = found.iter().map(|mr| mr.iid).collect();
        assert_eq!(iids, [2, 1]);
        assert!(found.iter().all(|mr| mr.partial));
        assert!(
            search_merge_requests(&client, "  ", 2, &[])
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn fetches_a_referenced_merge_request_and_takes_a_404_as_none() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let mut raw = rest_mr(482, "2026-11-25T10:00:00Z");
        raw["head_pipeline"] = json!({"id": 77, "status": "running"});
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/group%2Fapi/merge_requests/482"))
            .respond_with(ResponseTemplate::new(200).set_body_json(raw))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/group%2Fapi/merge_requests/483"))
            .respond_with(
                ResponseTemplate::new(404).set_body_json(json!({"message": "404 Not found"})),
            )
            .mount(&server)
            .await;

        let client = GitlabClient::new(&server.uri(), secrecy::SecretString::from("tok")).unwrap();
        let found = search_merge_requests(&client, "group/api!482", 10, &[])
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, MrId::new("group/api", 482));
        assert_eq!(found[0].pipeline, Some(PipelineStatus::Running));
        assert!(
            search_merge_requests(&client, "group/api!483", 10, &[])
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_short_reference_names_the_project_by_its_own_name() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/group%2Fapi/merge_requests/482"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(rest_mr(482, "2026-11-20T10:00:00Z")),
            )
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects"))
            .and(query_param("search", "API"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"path": "api", "path_with_namespace": "group/api"},
                {"path": "api-docs", "path_with_namespace": "group/api-docs"},
            ])))
            .expect(1)
            .mount(&server)
            .await;

        let client = GitlabClient::new(&server.uri(), secrecy::SecretString::from("tok")).unwrap();
        let known = ["group/api".to_owned(), "group/web".to_owned()];
        let found = search_merge_requests(&client, "api!482", 10, &known)
            .await
            .unwrap();
        assert_eq!(found.len(), 1, "a known project, without asking GitLab");
        let found = search_merge_requests(&client, "API!482", 10, &[])
            .await
            .unwrap();
        assert_eq!(found[0].id, MrId::new("group/api", 482), "found by name");
    }

    #[tokio::test]
    async fn a_bare_number_is_looked_up_in_each_known_project_first() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/group%2Fapi/merge_requests/482"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(rest_mr(482, "2026-11-20T10:00:00Z")),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/group%2Fweb/merge_requests/482"))
            .respond_with(
                ResponseTemplate::new(404).set_body_json(json!({"message": "404 Not found"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/search"))
            .and(query_param("search", "482"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                rest_mr(7, "2026-11-25T10:00:00Z"),
                rest_mr(482, "2026-11-20T10:00:00Z"),
            ])))
            .expect(1)
            .mount(&server)
            .await;

        let client = GitlabClient::new(&server.uri(), secrecy::SecretString::from("tok")).unwrap();
        let projects = ["group/api".to_owned(), "group/web".to_owned()];
        let found = search_merge_requests(&client, "!482", 10, &projects)
            .await
            .unwrap();
        let iids: Vec<u64> = found.iter().map(|mr| mr.iid).collect();
        assert_eq!(
            iids,
            [482, 7],
            "the number first, then the text search, once each"
        );
        assert_eq!(bare_number("12a"), None);
        assert_eq!(short_reference("api!482"), Some(("api", 482)));
        assert_eq!(short_reference("!482"), None);
        assert_eq!(short_reference("fix api!482"), None);
        assert_eq!(bare_number("!0"), None);
    }
}
