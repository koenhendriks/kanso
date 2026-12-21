//! Claude Code sessions running on this machine, found in `/proc`, for the
//! Claude view's section of sessions Kanso did not start. Which of them
//! Kanso started is up to the caller: their session ids are Kanso's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::domain::OtherSession;
use crate::domain::link::keys_in;

/// Commands of `claude` that are not an interactive session.
const NOT_SESSIONS: [&str; 12] = [
    "daemon",
    "bg-spare",
    "attach",
    "mcp",
    "update",
    "doctor",
    "config",
    "install",
    "setup-token",
    "migrate-installer",
    "plugin",
    "agents",
];

/// Whether `args` (a process's command line) is an interactive Claude
/// Code session, and if so the session id it names, when it names one.
pub fn session(args: &[String]) -> Option<Option<String>> {
    let program = Path::new(args.first()?).file_name()?;
    if program != "claude" {
        return None;
    }
    let rest = &args[1..];
    // A background session (`claude --bg`) runs in a host process whose
    // command line ends with the session's own.
    if rest.first().is_some_and(|a| a == "bg-pty-host") {
        let inner = rest.iter().position(|a| a == "--")?;
        return session(&rest[inner + 1..]);
    }
    if rest
        .first()
        .is_some_and(|a| NOT_SESSIONS.contains(&a.as_str()))
    {
        return None;
    }
    if rest.iter().any(|a| a == "-p" || a == "--print") {
        return None;
    }
    let id = rest
        .windows(2)
        .find(|pair| matches!(pair[0].as_str(), "--resume" | "-r" | "--session-id"))
        .map(|pair| pair[1].clone());
    // A spare kept warm for the next background session: nothing yet.
    if id.is_none() && rest.iter().any(|a| a == "--bg") {
        return None;
    }
    Some(id)
}

/// Every Claude Code session running, one per session: a background
/// session's host and the process it runs name the same id, and the one
/// with a terminal wins.
pub fn scan() -> Vec<OtherSession> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    let projects = super::transcript::projects_dir();
    let records = projects
        .as_deref()
        .and_then(Path::parent)
        .map(|base| records(&base.join("sessions")))
        .unwrap_or_default();
    let mut found: HashMap<String, OtherSession> = HashMap::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let proc = entry.path();
        let Ok(raw) = std::fs::read(proc.join("cmdline")) else {
            continue;
        };
        let args: Vec<String> = raw
            .split(|b| *b == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect();
        // A background session can run in a process still called a spare;
        // Claude's record of it says what it runs.
        let record = records.get(&pid).filter(|record| record.started_as(&proc));
        // Its first argument reads `claude bg-spare`, as one.
        let spare = args.iter().any(|arg| arg == "--bg-spare");
        let Some(id) = session(&args).or_else(|| record.filter(|_| spare).map(|_| None)) else {
            continue;
        };
        let Ok(cwd) = std::fs::read_link(proc.join("cwd")) else {
            continue;
        };
        let session_id = record
            .map(|record| record.session_id.clone())
            .or(id)
            .or_else(|| {
                projects
                    .as_deref()
                    .and_then(|projects| super::transcript::newest(projects, &cwd))
            });
        let tty = std::fs::read_link(proc.join("fd/0"))
            .ok()
            .map(|path| path.to_string_lossy().into_owned())
            .filter(|path| path.starts_with("/dev/pts/"));
        let branch = branch(&cwd);
        let ticket = branch
            .as_deref()
            .and_then(|b| keys_in(b).into_iter().next());
        let other = OtherSession {
            pid,
            cwd,
            session_id: session_id.clone(),
            branch,
            ticket,
            tty,
            name: record.and_then(|record| record.name.clone()),
            background: record.is_some_and(|record| record.kind.as_deref() == Some("bg")),
            job: record.and_then(|record| record.job_id.clone()),
        };
        let key = session_id.unwrap_or_else(|| format!("pid:{pid}"));
        match found.get(&key) {
            Some(kept) if kept.tty.is_some() || other.tty.is_none() => {}
            _ => {
                found.insert(key, other);
            }
        }
    }
    let mut sessions: Vec<OtherSession> = found.into_values().collect();
    sessions.sort_by(|a, b| a.cwd.cmp(&b.cwd).then(a.pid.cmp(&b.pid)));
    sessions
}

/// Claude Code's own record of a process it runs, in
/// `~/.claude/sessions/<pid>.json`. Only what Kanso uses is read; a record
/// it cannot read is left out, and the command line decides.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    session_id: String,
    /// `bg` for a background session, `interactive` otherwise.
    kind: Option<String>,
    name: Option<String>,
    /// The short id `claude attach` takes, for a background session.
    job_id: Option<String>,
    /// The process's start time as `/proc/<pid>/stat` gives it.
    proc_start: Option<String>,
    /// Claude Code's own view of the session: `busy` while it works (a
    /// turn, a background agent, a permission prompt), `idle` when it waits
    /// for the user.
    status: Option<String>,
}

/// Claude Code's status (`busy` / `idle`) for each live session, by session
/// id, read from its records in `~/.claude/sessions`. Only processes that
/// are still running are kept, so a crashed session's stale status is left
/// out.
pub fn session_statuses() -> HashMap<String, String> {
    let Some(sessions) = super::transcript::projects_dir()
        .as_deref()
        .and_then(Path::parent)
        .map(|base| base.join("sessions"))
    else {
        return HashMap::new();
    };
    records(&sessions)
        .into_iter()
        .filter(|(pid, record)| record.started_as(&PathBuf::from(format!("/proc/{pid}"))))
        .filter_map(|(_, record)| Some((record.session_id, record.status?)))
        .collect()
}

impl Record {
    /// A record outlives its process, and a pid is used again: only one
    /// started when the record says belongs to it.
    fn started_as(&self, proc: &Path) -> bool {
        let Some(recorded) = &self.proc_start else {
            return true;
        };
        let Ok(stat) = std::fs::read_to_string(proc.join("stat")) else {
            return false;
        };
        start_time(&stat).is_some_and(|start| start == recorded)
    }
}

/// Field 22 of `/proc/<pid>/stat`; the command name before it, in
/// parentheses, can hold spaces and parentheses itself.
fn start_time(stat: &str) -> Option<&str> {
    let (_, after_name) = stat.rsplit_once(") ")?;
    after_name.split_whitespace().nth(19)
}

fn records(dir: &Path) -> HashMap<u32, Record> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return HashMap::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let pid = path
                .file_name()?
                .to_str()?
                .strip_suffix(".json")?
                .parse()
                .ok()?;
            let text = std::fs::read_to_string(&path).ok()?;
            match serde_json::from_str::<Record>(&text) {
                Ok(record) => Some((pid, record)),
                Err(err) => {
                    tracing::debug!(path = %path.display(), %err, "unreadable Claude session record");
                    None
                }
            }
        })
        .collect()
}

/// The branch checked out in `cwd`, read from git's `HEAD` file so a scan
/// runs no processes. Worktrees point to their own `HEAD` from a `.git` file.
fn branch(cwd: &Path) -> Option<String> {
    let mut dir: Option<&Path> = Some(cwd);
    while let Some(here) = dir {
        let git = here.join(".git");
        let git_dir: Option<PathBuf> = if git.is_dir() {
            Some(git)
        } else if git.is_file() {
            std::fs::read_to_string(&git)
                .ok()?
                .strip_prefix("gitdir:")
                .map(|path| here.join(path.trim()))
        } else {
            None
        };
        if let Some(git_dir) = git_dir {
            let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
            return head
                .trim()
                .strip_prefix("ref: refs/heads/")
                .map(str::to_owned);
        }
        dir = here.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn interactive_sessions_and_the_ids_they_name() {
        assert_eq!(session(&args("/usr/bin/claude")), Some(None));
        assert_eq!(
            session(&args(
                "/home/me/.local/share/claude/2.1/claude --resume abc"
            )),
            Some(Some("abc".into()))
        );
        assert_eq!(
            session(&args("claude --session-id abc --name KAN-1 do it")),
            Some(Some("abc".into()))
        );
        assert_eq!(
            session(&args(
                "claude bg-pty-host --bg-pty-host /tmp/x.sock 200 50 -- /bin/claude --resume abc"
            )),
            Some(Some("abc".into())),
            "a background session's host"
        );
    }

    #[test]
    fn helpers_spares_and_one_shot_runs_are_not_sessions() {
        for line in [
            "claude daemon run --origin transient",
            "claude bg-spare --bg-spare /tmp/x.claim.sock",
            "claude attach 9879c15c",
            "claude bg-pty-host --bg-pty-host /tmp/x.sock 200 50 -- /bin/claude --bg",
            "claude -p --output-format stream-json",
            "/usr/bin/bash -c claude",
            "node server.js",
        ] {
            assert_eq!(session(&args(line)), None, "{line}");
        }
    }

    #[test]
    fn records_name_the_session_and_its_start() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("440813.json"),
            r#"{"pid":440813,"sessionId":"93cf10e7-5b1d-4c2e-9f3a-0d6e2b8c4a71","cwd":"/w","kind":"bg","name":"ORB-17823 (2)","jobId":"93cf10e7","procStart":"1305121","status":"idle"}"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("12.json"), "not json").unwrap();
        std::fs::write(tmp.path().join("13.json.lock"), "{}").unwrap();
        let records = records(tmp.path());
        assert_eq!(records.len(), 1);
        let record = &records[&440813];
        assert_eq!(record.session_id, "93cf10e7-5b1d-4c2e-9f3a-0d6e2b8c4a71");
        assert_eq!(record.job_id.as_deref(), Some("93cf10e7"));
        assert_eq!(record.kind.as_deref(), Some("bg"));
        assert_eq!(record.name.as_deref(), Some("ORB-17823 (2)"));

        let stat = "440813 (claude (x) 2) S 440788 440813 440788 34828 440813 4194560 \
                    1 2 3 4 5 6 7 8 20 0 12 0 1305121 1000";
        assert_eq!(start_time(stat), Some("1305121"));
    }

    #[test]
    fn the_branch_of_a_worktree_is_read_through_its_git_file() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let worktree_git = repo.join(".git/worktrees/KAN-1");
        std::fs::create_dir_all(&worktree_git).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(worktree_git.join("HEAD"), "ref: refs/heads/KAN-1-export\n").unwrap();
        let worktree = tmp.path().join("KAN-1");
        std::fs::create_dir_all(worktree.join("src")).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", worktree_git.display()),
        )
        .unwrap();

        assert_eq!(branch(&repo).as_deref(), Some("main"));
        assert_eq!(
            branch(&worktree.join("src")).as_deref(),
            Some("KAN-1-export")
        );
    }
}
