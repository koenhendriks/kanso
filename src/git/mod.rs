//! Worktree and branch preparation by shelling out to `git`, so hooks,
//! credential helpers, SSH config and signing behave like the user's own git.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::config::WorktreeStrategy;

const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("{0} is not a git repository")]
    NotARepo(PathBuf),
    #[error("`git {args}` failed: {stderr}")]
    Command { args: String, stderr: String },
    #[error("could not run git: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("{0} has uncommitted changes; commit or stash them, or use the worktree strategy")]
    Dirty(PathBuf),
}

#[derive(Debug, Clone)]
pub struct Request {
    pub repo: PathBuf,
    pub branch: String,
    pub strategy: WorktreeStrategy,
    /// Directory that holds this repo's worktrees; `None` uses `<repo>.worktrees` next to the repo.
    pub worktree_root: Option<PathBuf>,
    pub post_commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub cwd: PathBuf,
    pub branch: Option<String>,
    pub created: bool,
    /// Problems that did not stop the launch, such as a failed fetch.
    pub warnings: Vec<String>,
}

pub type Log<'a> = &'a (dyn Fn(String) + Send + Sync);

pub async fn prepare(req: &Request, log: Log<'_>) -> Result<Workspace, GitError> {
    if git(&req.repo, &["rev-parse", "--git-dir"]).await.is_err() {
        return Err(GitError::NotARepo(req.repo.clone()));
    }
    match req.strategy {
        WorktreeStrategy::None => Ok(Workspace {
            cwd: req.repo.clone(),
            branch: None,
            created: false,
            warnings: vec![],
        }),
        WorktreeStrategy::Worktree => prepare_worktree(req, log).await,
        WorktreeStrategy::Checkout => prepare_checkout(req, log).await,
    }
}

pub fn worktree_path(req: &Request) -> PathBuf {
    let root = req.worktree_root.clone().unwrap_or_else(|| {
        let name = req
            .repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "repo".into());
        req.repo
            .parent()
            .unwrap_or(Path::new("/"))
            .join(format!("{name}.worktrees"))
    });
    root.join(req.branch.replace('/', "-"))
}

async fn prepare_worktree(req: &Request, log: Log<'_>) -> Result<Workspace, GitError> {
    let listing = git(&req.repo, &["worktree", "list", "--porcelain"]).await?;
    if let Some((path, _)) = parse_worktrees(&listing)
        .into_iter()
        .find(|(_, branch)| branch.as_deref() == Some(req.branch.as_str()))
    {
        log(format!("Using existing worktree {}", path.display()));
        return Ok(Workspace {
            cwd: path,
            branch: Some(req.branch.clone()),
            created: false,
            warnings: vec![],
        });
    }

    let mut warnings = Vec::new();
    fetch(&req.repo, log, &mut warnings).await;

    let path = worktree_path(req);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(GitError::Spawn)?;
    }
    let path_arg = path.to_string_lossy().into_owned();
    let branch = req.branch.as_str();
    let remote = format!("origin/{branch}");

    let args: Vec<String> = if ref_exists(&req.repo, &format!("refs/heads/{branch}")).await {
        vec!["worktree".into(), "add".into(), path_arg, branch.into()]
    } else if ref_exists(&req.repo, &format!("refs/remotes/{remote}")).await {
        vec![
            "worktree".into(),
            "add".into(),
            "--track".into(),
            "-b".into(),
            branch.into(),
            path_arg,
            remote,
        ]
    } else {
        let base = base_ref(&req.repo).await;
        vec![
            "worktree".into(),
            "add".into(),
            "--no-track".into(),
            "-b".into(),
            branch.into(),
            path_arg,
            base,
        ]
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    log(format!("$ git {}", args.join(" ")));
    git(&req.repo, &args).await?;

    run_post_commands(&path, &req.post_commands, log, &mut warnings).await;
    Ok(Workspace {
        cwd: path,
        branch: Some(req.branch.clone()),
        created: true,
        warnings,
    })
}

async fn prepare_checkout(req: &Request, log: Log<'_>) -> Result<Workspace, GitError> {
    let branch = req.branch.as_str();
    let current = git(&req.repo, &["branch", "--show-current"]).await?;
    let workspace = |created, warnings| Workspace {
        cwd: req.repo.clone(),
        branch: Some(branch.to_owned()),
        created,
        warnings,
    };
    if current == branch {
        return Ok(workspace(false, vec![]));
    }
    if !git(&req.repo, &["status", "--porcelain"]).await?.is_empty() {
        return Err(GitError::Dirty(req.repo.clone()));
    }

    let mut warnings = Vec::new();
    fetch(&req.repo, log, &mut warnings).await;
    let remote = format!("origin/{branch}");
    let args: Vec<String> = if ref_exists(&req.repo, &format!("refs/heads/{branch}")).await {
        vec!["switch".into(), branch.into()]
    } else if ref_exists(&req.repo, &format!("refs/remotes/{remote}")).await {
        vec![
            "switch".into(),
            "--track".into(),
            "-c".into(),
            branch.into(),
            remote,
        ]
    } else {
        let base = base_ref(&req.repo).await;
        vec![
            "switch".into(),
            "--no-track".into(),
            "-c".into(),
            branch.into(),
            base,
        ]
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    log(format!("$ git {}", args.join(" ")));
    git(&req.repo, &args).await?;
    Ok(workspace(true, warnings))
}

/// Several launches can prepare at once, and two fetches in one repo fail on
/// each other's ref locks.
static FETCHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn fetch(repo: &Path, log: Log<'_>, warnings: &mut Vec<String>) {
    let _one_at_a_time = FETCHING.lock().await;
    log("$ git fetch origin --prune".into());
    match tokio::time::timeout(FETCH_TIMEOUT, git(repo, &["fetch", "origin", "--prune"])).await {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            log(format!("fetch failed, continuing with local refs: {err}"));
            warnings.push("git fetch failed; branch is based on local refs".into());
        }
        Err(_) => {
            log("fetch timed out, continuing with local refs".into());
            warnings.push("git fetch timed out; branch is based on local refs".into());
        }
    }
}

async fn run_post_commands(
    cwd: &Path,
    commands: &[String],
    log: Log<'_>,
    warnings: &mut Vec<String>,
) {
    for cmd in commands {
        log(format!("$ {cmd}"));
        let output = Command::new("sh")
            .args(["-c", cmd])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await;
        match output {
            Ok(out) => {
                for line in String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .chain(String::from_utf8_lossy(&out.stderr).lines())
                {
                    log(line.to_owned());
                }
                if !out.status.success() {
                    warnings.push(format!("`{cmd}` exited with {}", out.status));
                }
            }
            Err(err) => warnings.push(format!("could not run `{cmd}`: {err}")),
        }
    }
}

/// `origin/HEAD` when the remote advertises it, else the usual default names,
/// else whatever is checked out.
async fn base_ref(repo: &Path) -> String {
    if let Ok(head) = git(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .await
    {
        return head;
    }
    for candidate in ["origin/main", "origin/master"] {
        if ref_exists(repo, &format!("refs/remotes/{candidate}")).await {
            return candidate.into();
        }
    }
    "HEAD".into()
}

async fn ref_exists(repo: &Path, reference: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", reference])
        .await
        .is_ok()
}

async fn git(repo: &Path, args: &[&str]) -> Result<String, GitError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        // Never wait on a credential prompt nobody can see.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(GitError::Spawn)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        // Probes such as "does this ref exist" fail on purpose; callers log
        // the failures that matter.
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        tracing::debug!(repo = %repo.display(), args = %args.join(" "), %stderr, "git failed");
        Err(GitError::Command {
            args: args.join(" "),
            stderr,
        })
    }
}

fn parse_worktrees(porcelain: &str) -> Vec<(PathBuf, Option<String>)> {
    porcelain
        .split("\n\n")
        .filter_map(|entry| {
            let mut path = None;
            let mut branch = None;
            for line in entry.lines() {
                if let Some(p) = line.strip_prefix("worktree ") {
                    path = Some(PathBuf::from(p));
                } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
                    branch = Some(b.to_owned());
                }
            }
            path.map(|p| (p, branch))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::process::Command as StdCommand;

    use tempfile::TempDir;

    use super::*;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let out = StdCommand::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// A bare "origin" with one commit on main, and a clone of it at `repo`.
    fn fixture() -> (TempDir, PathBuf) {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        sh(root, &["init", "--bare", "-b", "main", "origin.git"]);
        sh(root, &["clone", "-q", "origin.git", "repo"]);
        let repo = root.join("repo");
        std::fs::write(repo.join("README"), "hi").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-qm", "init"]);
        sh(&repo, &["push", "-q", "origin", "main"]);
        sh(&repo, &["remote", "set-head", "origin", "--auto"]);
        (tmp, repo)
    }

    fn request(repo: &Path, branch: &str, strategy: WorktreeStrategy) -> Request {
        Request {
            repo: repo.to_owned(),
            branch: branch.into(),
            strategy,
            worktree_root: None,
            post_commands: vec![],
        }
    }

    fn no_log() -> impl Fn(String) + Send + Sync {
        |_| {}
    }

    #[tokio::test]
    async fn creates_new_branch_from_origin_head_then_reuses_it() {
        let (tmp, repo) = fixture();
        let mut req = request(&repo, "KAN-1-add-export", WorktreeStrategy::Worktree);
        req.post_commands = vec!["touch .env".into(), "exit 3".into()];

        let ws = prepare(&req, &no_log()).await.unwrap();
        assert_eq!(ws.cwd, tmp.path().join("repo.worktrees/KAN-1-add-export"));
        assert!(ws.created);
        assert!(
            ws.cwd.join(".env").exists(),
            "post command ran in the worktree"
        );
        assert_eq!(ws.warnings, ["`exit 3` exited with exit status: 3"]);
        assert_eq!(
            sh(&ws.cwd, &["branch", "--show-current"]),
            "KAN-1-add-export"
        );
        assert_eq!(
            sh(&ws.cwd, &["rev-parse", "HEAD"]),
            sh(&repo, &["rev-parse", "origin/main"])
        );

        let again = prepare(&req, &no_log()).await.unwrap();
        assert_eq!(again.cwd, ws.cwd);
        assert!(!again.created);
    }

    #[tokio::test]
    async fn tracks_a_branch_that_only_exists_on_the_remote() {
        let (tmp, repo) = fixture();
        sh(tmp.path(), &["clone", "-q", "origin.git", "other"]);
        let other = tmp.path().join("other");
        sh(&other, &["switch", "-qc", "KAN-2-review"]);
        std::fs::write(other.join("work"), "x").unwrap();
        sh(&other, &["add", "."]);
        sh(&other, &["commit", "-qm", "work"]);
        sh(&other, &["push", "-q", "origin", "KAN-2-review"]);

        let ws = prepare(
            &request(&repo, "KAN-2-review", WorktreeStrategy::Worktree),
            &no_log(),
        )
        .await
        .unwrap();
        assert!(ws.cwd.join("work").exists());
        assert_eq!(
            sh(&ws.cwd, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
            "origin/KAN-2-review"
        );
    }

    #[tokio::test]
    async fn checkout_refuses_a_dirty_repo() {
        let (_tmp, repo) = fixture();
        std::fs::write(repo.join("README"), "changed").unwrap();
        let err = prepare(
            &request(&repo, "KAN-3", WorktreeStrategy::Checkout),
            &no_log(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, GitError::Dirty(_)));
    }

    #[tokio::test]
    async fn checkout_switches_branch_in_place() {
        let (_tmp, repo) = fixture();
        let ws = prepare(
            &request(&repo, "KAN-4", WorktreeStrategy::Checkout),
            &no_log(),
        )
        .await
        .unwrap();
        assert_eq!(ws.cwd, repo);
        assert_eq!(sh(&repo, &["branch", "--show-current"]), "KAN-4");
    }

    #[tokio::test]
    async fn rejects_a_directory_that_is_not_a_repo() {
        let tmp = TempDir::new().unwrap();
        let err = prepare(
            &request(tmp.path(), "KAN-5", WorktreeStrategy::None),
            &no_log(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, GitError::NotARepo(_)));
    }

    #[test]
    fn parses_porcelain_listing() {
        let listing = "worktree /code/api\nHEAD abc\nbranch refs/heads/main\n\nworktree /code/api.worktrees/x\nHEAD def\ndetached\n";
        assert_eq!(
            parse_worktrees(listing),
            vec![
                (PathBuf::from("/code/api"), Some("main".into())),
                (PathBuf::from("/code/api.worktrees/x"), None),
            ]
        );
    }
}
