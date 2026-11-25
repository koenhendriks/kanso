pub mod context;
pub mod launch;
pub mod tmux;

use std::path::{Path, PathBuf};

use jiff::Timestamp;

use crate::config::{ClaudeConfig, RepoConfig, WorktreeConfig, expand_tilde};
use crate::domain::repo::branch_name;
use crate::domain::{ClaudeSession, Issue, MergeRequest, MrDetail, MrState};
use crate::git::{self, Workspace};
use crate::gitlab::{self, GitlabClient};
use launch::{LaunchSpec, Launcher, SessionMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Claude { resume: bool },
    WorktreeOnly,
}

pub struct Request {
    pub issue: Issue,
    pub repo: RepoConfig,
    pub worktree: WorktreeConfig,
    pub claude: ClaudeConfig,
    pub sessions_dir: PathBuf,
    pub intent: Intent,
    pub previous: Option<ClaudeSession>,
    pub launcher: Launcher,
    /// The ticket's merge requests, open first.
    pub mrs: Vec<MergeRequest>,
    pub gitlab: Option<GitlabClient>,
}

#[derive(Debug)]
pub enum Prepared {
    Claude {
        spec: Box<LaunchSpec>,
        session: Box<ClaudeSession>,
        launcher: Launcher,
        warnings: Vec<String>,
    },
    Worktree(Workspace),
    /// The session already runs in a live tmux window, which is now focused.
    Focused,
}

/// Everything between pressing `c` and having a `claude` command ready to run.
pub async fn prepare(req: Request, log: git::Log<'_>) -> Result<Prepared, String> {
    let resume = matches!(req.intent, Intent::Claude { resume: true });
    let previous = req.previous.as_ref().filter(|_| resume);

    if let Some(target) = previous.and_then(|s| s.tmux_target.as_deref())
        && req.launcher.is_tmux()
        && tmux::live_targets()
            .await
            .is_some_and(|live| live.contains(target))
    {
        tmux::focus(target).await?;
        return Ok(Prepared::Focused);
    }

    // Reviewers comment on the MR's branch, so that is the one to work on.
    let open_mr_branch = req
        .mrs
        .iter()
        .find(|mr| mr.state == MrState::Opened)
        .map(|mr| mr.source_branch.clone());
    let branch = previous
        .and_then(|s| s.branch.clone())
        .or(open_mr_branch)
        .unwrap_or_else(|| branch_name(&req.worktree.branch_template, &req.issue));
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
    let workspace = git::prepare(&git_request, log)
        .await
        .map_err(|e| e.to_string())?;

    if req.intent == Intent::WorktreeOnly {
        return Ok(Prepared::Worktree(workspace));
    }

    let mut mrs = Vec::new();
    for mr in &req.mrs {
        let detail = match (&req.gitlab, mr.state, mr.partial) {
            (Some(client), MrState::Opened, false) => {
                log(format!(
                    "Reading review threads of {} {}",
                    mr.project,
                    mr.reference()
                ));
                gitlab::fetch_detail(client, mr).await.ok()
            }
            _ => None,
        };
        mrs.push((mr.clone(), detail));
    }
    let context_file = write_context(&req.sessions_dir, &req.issue, &mrs, &req.claude)
        .await
        .map_err(|e| format!("could not write ticket context: {e}"))?;

    let mode = match previous {
        Some(session) => SessionMode::Resume(session.session_id.clone()),
        None => SessionMode::New(uuid::Uuid::new_v4().to_string()),
    };
    let spec = launch::spec(
        &req.claude,
        &req.issue,
        &mode,
        &context_file,
        &workspace.cwd,
    );
    let now = Timestamp::now();
    let session = ClaudeSession {
        key: req.issue.key.clone(),
        repo: req.repo.name.clone(),
        cwd: workspace.cwd.clone(),
        branch: workspace.branch.clone(),
        session_id: mode.id().to_owned(),
        tmux_target: None,
        created_at: previous.map_or(now, |s| s.created_at),
        last_used_at: now,
    };
    Ok(Prepared::Claude {
        spec: Box::new(spec),
        session: Box::new(session),
        launcher: req.launcher,
        warnings: workspace.warnings,
    })
}

pub fn context_path(sessions_dir: &Path, issue: &Issue) -> PathBuf {
    sessions_dir.join(&issue.key.0).join("context.md")
}

async fn write_context(
    sessions_dir: &Path,
    issue: &Issue,
    mrs: &[(MergeRequest, Option<MrDetail>)],
    config: &ClaudeConfig,
) -> std::io::Result<PathBuf> {
    let path = context_path(sessions_dir, issue);
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::write(
        &path,
        context::build(issue, mrs, config.context_budget_chars),
    )
    .await?;
    Ok(path)
}
