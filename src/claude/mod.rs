pub mod chat;
pub mod context;
pub mod index;
pub mod launch;
pub mod processes;
pub mod prompt;
pub mod summary;
pub mod task;
pub mod tmux;
pub mod transcript;

use std::path::{Path, PathBuf};

use jiff::Timestamp;

use crate::config::{ClaudeConfig, RepoConfig, WorktreeConfig, expand_tilde};
use crate::domain::repo::branch_name;
use crate::domain::{ClaudeSession, IssueKey, MergeRequest, MrDetail, MrState};
use crate::git::{self, Workspace};
use crate::gitlab::{self, GitlabClient};
use crate::jira::JiraClient;
use launch::{LaunchSpec, SessionMode, SpecInput};
use task::{Subject, Task};

/// Comments fetched for Claude when the ticket's are not loaded yet; the
/// context keeps the latest few of them.
const CONTEXT_COMMENTS_FETCHED: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Claude {
        resume: bool,
    },
    WorktreeOnly,
    /// A chat inside Kanso (`a`), continuing the session when there is one.
    Chat,
}

pub struct Request {
    pub task: Task,
    pub repo: RepoConfig,
    pub worktree: WorktreeConfig,
    pub claude: ClaudeConfig,
    pub sessions_dir: PathBuf,
    pub prompts_dir: PathBuf,
    pub intent: Intent,
    pub previous: Option<ClaudeSession>,
    pub gitlab: Option<GitlabClient>,
    pub jira: JiraClient,
}

#[derive(Debug)]
pub enum Prepared {
    Claude {
        spec: Box<LaunchSpec>,
        session: Box<ClaudeSession>,
        warnings: Vec<String>,
    },
    Worktree(Workspace),
    /// The session already runs on Kanso's tmux server.
    Running {
        session_id: String,
    },
    /// The session already runs in a window of the user's tmux, started
    /// before the Claude view; that window is focused now.
    Focused,
    Chat {
        spec: Box<LaunchSpec>,
        session: Box<ClaudeSession>,
        warnings: Vec<String>,
    },
}

/// Everything between pressing `c` and having a `claude` command ready to run.
pub async fn prepare(req: Request, log: git::Log<'_>) -> Result<Prepared, String> {
    // A chat always continues the session it is given.
    let resume = matches!(req.intent, Intent::Claude { resume: true } | Intent::Chat);
    let previous = req.previous.as_ref().filter(|_| resume);

    if let Some(session) = previous
        && let Some(target) = session.tmux_target.as_deref()
        && req.intent != Intent::Chat
        && tmux::live_targets()
            .await
            .is_some_and(|live| live.contains(target))
    {
        if session.in_kanso_tmux() || req.task.stay {
            return Ok(Prepared::Running {
                session_id: session.session_id.clone(),
            });
        }
        tmux::focus(target).await?;
        return Ok(Prepared::Focused);
    }

    let workspace = match (&req.task.cwd, &req.task.subject) {
        (Some(cwd), _) => {
            if !cwd.is_dir() {
                return Err(format!("{} is not a directory", cwd.display()));
            }
            Workspace {
                cwd: cwd.clone(),
                branch: None,
                created: false,
                warnings: vec![],
            }
        }
        (None, Subject::Unlinked) => Workspace {
            cwd: req.repo.path(),
            branch: None,
            created: false,
            warnings: vec![],
        },
        _ => prepare_worktree(&req, previous, log).await?,
    };

    if req.intent == Intent::WorktreeOnly {
        return Ok(Prepared::Worktree(workspace));
    }

    let mode = match previous {
        Some(session) => SessionMode::Resume(session.session_id.clone()),
        None => SessionMode::New(uuid::Uuid::new_v4().to_string()),
    };
    let context = build_context(&req, log).await;
    let context_file = write_context(&req.sessions_dir, &req.task.key, mode.id(), &context)
        .await
        .map_err(|e| format!("could not write Claude's context: {e}"))?;
    // A chat starts empty; the user writes its first message.
    let prompt = match (&req.task.prompt, req.intent) {
        (_, Intent::Chat) => String::new(),
        (Some(edited), _) => edited.clone(),
        (None, _) => prompt::render(
            &prompt::load(&req.prompts_dir, req.task.kind),
            &req.task.vars,
        ),
    };
    let input = SpecInput {
        key: &req.task.key,
        name: &req.task.label,
        ticket: req.task.issue().map(|issue| &issue.key),
        mode: &mode,
        context_file: &context_file,
        cwd: &workspace.cwd,
        prompt: &prompt,
        model: req.task.model.as_deref(),
        effort: req.task.effort.as_deref(),
    };
    let spec = match req.intent {
        Intent::Chat => launch::chat_spec(&req.claude, input),
        _ => launch::spec(&req.claude, input),
    };
    let now = Timestamp::now();
    let session = ClaudeSession {
        key: req.task.key.clone(),
        repo: req.repo.name.clone(),
        cwd: workspace.cwd.clone(),
        branch: workspace.branch.clone(),
        session_id: mode.id().to_owned(),
        tmux_target: None,
        created_at: previous.map_or(now, |s| s.created_at),
        last_used_at: now,
        kind: Some(previous.and_then(|s| s.kind).unwrap_or(req.task.kind)),
        label: req.task.label.clone(),
        finished_at: None,
    };
    if req.intent == Intent::Chat {
        return Ok(Prepared::Chat {
            spec: Box::new(spec),
            session: Box::new(session),
            warnings: workspace.warnings,
        });
    }
    Ok(Prepared::Claude {
        spec: Box::new(spec),
        session: Box::new(session),
        warnings: workspace.warnings,
    })
}

async fn prepare_worktree(
    req: &Request,
    previous: Option<&ClaudeSession>,
    log: git::Log<'_>,
) -> Result<Workspace, String> {
    let branch = match previous.and_then(|s| s.branch.clone()) {
        Some(branch) => branch,
        None => match &req.task.subject {
            // Reviewers comment on the MR's branch, so that is the one to work on.
            Subject::Ticket { issue, mrs, .. } => mrs
                .iter()
                .find(|mr| mr.state == MrState::Opened)
                .map(|mr| mr.source_branch.clone())
                .unwrap_or_else(|| branch_name(&req.worktree.branch_template, issue)),
            Subject::MergeRequest { mr, .. } => mr.source_branch.clone(),
            Subject::Unlinked => return Err("a chat linked to nothing has no worktree".to_owned()),
        },
    };
    let worktree_root = Some(req.worktree.root.trim())
        .filter(|r| !r.is_empty())
        .map(|r| expand_tilde(r).join(&req.repo.name));
    let git_request = git::Request {
        repo: req.repo.path(),
        branch,
        strategy: req.repo.strategy.unwrap_or(req.worktree.strategy),
        worktree_root,
        post_commands: req.repo.post_worktree.clone(),
    };
    git::prepare(&git_request, log)
        .await
        .map_err(|e| e.to_string())
}

/// What Claude gets as extra system prompt. Review threads and job logs
/// not loaded in Kanso yet are fetched now.
async fn build_context(req: &Request, log: git::Log<'_>) -> String {
    let budget = req.claude.context_budget_chars;
    match &req.task.subject {
        Subject::Ticket {
            issue,
            mrs,
            comments,
        } => {
            let mut with_details = Vec::new();
            for mr in mrs {
                let detail = fetch_detail(req.gitlab.as_ref(), mr, log).await;
                with_details.push((mr.clone(), detail));
            }
            let comments = match comments {
                Some(comments) => Some(comments.clone()),
                None => {
                    log(format!("Reading the comments of {}", issue.key));
                    match req
                        .jira
                        .comments(&issue.key.0, CONTEXT_COMMENTS_FETCHED)
                        .await
                    {
                        Ok(page) => Some(crate::jira::map::comments(
                            page,
                            &crate::jira::adf::Attachments::default(),
                        )),
                        Err(err) => {
                            tracing::warn!(key = %issue.key, %err, "starting Claude without the comments");
                            log(format!(
                                "Could not read the comments, going on without them: {err}"
                            ));
                            None
                        }
                    }
                }
            };
            context::build(issue, &with_details, comments.as_ref(), budget)
        }
        Subject::MergeRequest {
            mr,
            detail,
            ticket,
            job,
        } => {
            let detail = match detail {
                Some(detail) => Some(detail.clone()),
                None => fetch_detail(req.gitlab.as_ref(), mr, log).await,
            };
            let mut job_log = None;
            if let Some(job) = job {
                job_log = match (&job.lines, job.id, &req.gitlab) {
                    (Some(lines), _, _) => Some(lines.clone()),
                    (None, Some(id), Some(client)) => {
                        log(format!("Reading the log of the {} job", job.name));
                        match gitlab::fetch_job_log(client, &mr.project, id).await {
                            Ok(lines) => Some(lines),
                            Err(err) => {
                                tracing::warn!(mr = %mr.id, job = id, %err, "starting Claude without the job log");
                                log(format!(
                                    "Could not read the job log, going on without it: {err}"
                                ));
                                None
                            }
                        }
                    }
                    _ => None,
                };
            }
            let job = job
                .as_ref()
                .zip(job_log.as_deref())
                .map(|(job, lines)| (job.name.as_str(), lines));
            context::build_mr(mr, detail.as_ref(), ticket.as_deref(), job, budget)
        }
        Subject::Unlinked => String::new(),
    }
}

async fn fetch_detail(
    client: Option<&GitlabClient>,
    mr: &MergeRequest,
    log: git::Log<'_>,
) -> Option<MrDetail> {
    let client = client.filter(|_| mr.state == MrState::Opened && !mr.partial)?;
    log(format!(
        "Reading review threads of {} {}",
        mr.project,
        mr.reference()
    ));
    match gitlab::fetch_detail(client, mr).await {
        Ok(detail) => Some(detail),
        Err(err) => {
            tracing::warn!(mr = %mr.id, %err, "starting Claude without the review threads");
            log(format!(
                "Could not read the review threads, going on without them: {err}"
            ));
            None
        }
    }
}

/// `sessions/KAN-1/<session id>.md`, or `sessions/group-api!482/<session id>.md`:
/// one per session, since the sessions of one item each get their own.
pub fn context_path(sessions_dir: &Path, key: &IssueKey, session_id: &str) -> PathBuf {
    sessions_dir
        .join(key.0.replace('/', "-"))
        .join(format!("{session_id}.md"))
}

async fn write_context(
    sessions_dir: &Path,
    key: &IssueKey,
    session_id: &str,
    context: &str,
) -> std::io::Result<PathBuf> {
    let path = context_path(sessions_dir, key, session_id);
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::write(&path, context).await?;
    Ok(path)
}
