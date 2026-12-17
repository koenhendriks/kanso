//! `kanso doctor`: everything Kanso depends on, checked at once, each with
//! what to do when it is not right. Unlike `kanso config check` it never
//! stops at the first problem.

use std::fmt::Write;
use std::process::Stdio;

use tokio::process::Command;

use crate::config::{self, Config};
use crate::paths::Paths;
use crate::{gitlab, jira};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// Works, with a limitation worth knowing.
    Warn,
    /// Something Kanso needs does not work.
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub verdict: Verdict,
    pub detail: String,
}

impl Check {
    fn ok(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            verdict: Verdict::Ok,
            detail: detail.into(),
        }
    }

    fn warn(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            verdict: Verdict::Warn,
            detail: detail.into(),
        }
    }

    fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            verdict: Verdict::Fail,
            detail: detail.into(),
        }
    }
}

/// Runs every check; the config ones are skipped when there is no config.
pub async fn run(paths: &Paths) -> Vec<Check> {
    let mut checks = Vec::new();
    let config = match config::load(&paths.config) {
        Ok(config) => {
            checks.push(Check::ok("config", paths.config.display().to_string()));
            Some(config)
        }
        Err(err) => {
            checks.push(Check::fail(
                "config",
                format!("{err}; run kanso to set it up"),
            ));
            None
        }
    };
    if let Some(config) = &config {
        checks.push(check_jira(config).await);
        checks.push(check_gitlab(config).await);
        checks.push(check_slack(config).await);
        checks.push(check_outlook(config).await);
        checks.push(check_sentry(config).await);
        checks.push(check_mail(config).await);
        checks.extend(check_repos(config).await);
    }
    checks.push(check_git().await);
    checks.push(check_claude(config.as_ref()).await);
    checks.push(check_tmux().await);
    checks.push(check_notifications(config.as_ref()).await);
    checks.push(check_cache(paths).await);
    checks
}

pub(crate) async fn check_jira(config: &Config) -> Check {
    let token = match config.jira.token.resolve() {
        Ok(token) => token,
        Err(err) => return Check::fail("jira", format!("the token: {err}")),
    };
    let client = match jira::JiraClient::new(&config.jira.host, &config.jira.email, token) {
        Ok(client) => client,
        Err(err) => return Check::fail("jira", err.to_string()),
    };
    let me = match client.myself().await {
        Ok(me) => me,
        Err(err) => {
            return Check::fail("jira", format!("signing in to {}: {err}", config.jira.host));
        }
    };
    match client.board_configuration(config.jira.board_id).await {
        Ok(board) => Check::ok(
            "jira",
            format!(
                "signed in as {}; board {} \"{}\"",
                me.display_name, config.jira.board_id, board.name
            ),
        ),
        Err(err) => Check::fail(
            "jira",
            format!(
                "signed in as {}, but board {}: {err}",
                me.display_name, config.jira.board_id
            ),
        ),
    }
}

pub(crate) async fn check_gitlab(config: &Config) -> Check {
    let Some(token) = config
        .gitlab
        .token
        .as_ref()
        .filter(|_| config.gitlab.enabled())
    else {
        return Check::warn("gitlab", "not set up; merge requests are not shown");
    };
    let token = match token.resolve() {
        Ok(token) => token,
        Err(err) => return Check::fail("gitlab", format!("the token: {err}")),
    };
    let client = match gitlab::GitlabClient::new(config.gitlab.host.trim(), token) {
        Ok(client) => client,
        Err(err) => return Check::fail("gitlab", err.to_string()),
    };
    match gitlab::current_user(&client).await {
        Ok(me) => Check::ok(
            "gitlab",
            format!("signed in as {} ({})", me.name, me.username),
        ),
        Err(err) => Check::fail(
            "gitlab",
            format!("signing in to {}: {err}", config.gitlab.host),
        ),
    }
}

pub(crate) async fn check_slack(config: &Config) -> Check {
    if !config.slack.enabled {
        return Check::ok("slack", "turned off");
    }
    let client = match crate::slack::client(&config.slack) {
        Ok(Some(client)) => client,
        Ok(None) => {
            return Check::warn("slack", "not logged in; kanso slack login sets it up");
        }
        Err(err) => return Check::fail("slack", err),
    };
    match crate::slack::auth_test(&client).await {
        Ok(me) => Check::ok("slack", format!("signed in as {} in {}", me.user, me.team)),
        Err(err) => Check::fail("slack", err.to_string()),
    }
}

pub(crate) async fn check_outlook(config: &Config) -> Check {
    if !config.outlook.enabled {
        return Check::ok("outlook", "turned off");
    }
    let client = match crate::outlook::client(&config.outlook, &config.mail) {
        Ok(Some(client)) => client,
        Ok(None) => {
            return Check::warn(
                "outlook",
                "no calendar; kanso mail login reads it over Exchange, kanso outlook login from a feed",
            );
        }
        Err(err) => return Check::fail("outlook", err),
    };
    let tz = jiff::tz::TimeZone::system();
    let today = jiff::Timestamp::now().to_zoned_datetime(tz.clone()).date();
    let week = crate::outlook::Window::week_of(today);
    match (client.exchange_user(), client.fetch_events(week, &tz).await) {
        (Some(user), Ok(events))
            if events.is_empty() || events.iter().any(|e| e.meeting.item.is_some()) =>
        {
            Check::ok(
                "outlook",
                format!("{user} over Exchange, {} events this week", events.len()),
            )
        }
        (Some(_), Ok(events)) => Check::warn(
            "outlook",
            format!(
                "Exchange failed, the feed answered ({} events this week); invitations cannot be answered",
                events.len()
            ),
        ),
        (None, Ok(events)) => Check::ok(
            "outlook",
            format!("calendar feed, {} events this week", events.len()),
        ),
        (_, Err(err)) => Check::fail("outlook", err.to_string()),
    }
}

async fn check_sentry(config: &Config) -> Check {
    let client = match crate::sentry::client(&config.sentry) {
        Ok(Some(client)) => client,
        Ok(None) => return Check::ok("sentry", "turned off"),
        Err(err) => return Check::warn("sentry", format!("{err}, or turn sentry off")),
    };
    match client.whoami().await {
        Ok(who) => Check::ok("sentry", format!("signed in as {who}")),
        Err(err) => Check::fail("sentry", err),
    }
}

async fn check_mail(config: &Config) -> Check {
    let client = match crate::mail::client(&config.mail) {
        Ok(Some(client)) => client,
        Ok(None) => return Check::ok("mail", "not signed in; kanso mail login turns it on"),
        Err(err) => return Check::fail("mail", err),
    };
    let unread = crate::mail::Query {
        unread: true,
        ..crate::mail::Query::default()
    };
    match client.list("INBOX", &unread, 10_000).await {
        Ok(found) => Check::ok(
            "mail",
            format!("signed in as {}, {} unread", client.user(), found.len()),
        ),
        Err(err) => Check::fail("mail", err.to_string()),
    }
}

/// Each repo is a git checkout, ideally of a project on the GitLab Kanso
/// knows, so `c` on a merge request finds it.
async fn check_repos(config: &Config) -> Vec<Check> {
    if config.repos.is_empty() {
        return vec![Check::warn(
            "repos",
            "none yet; c asks for one the first time",
        )];
    }
    let mut checks = Vec::new();
    for repo in &config.repos {
        let path = repo.path();
        let remote = output(
            "git",
            &["-C", &path.to_string_lossy(), "remote", "get-url", "origin"],
        )
        .await;
        let check = match remote {
            Err(err) if !path.join(".git").exists() && !path.is_dir() => Check::fail(
                "repo",
                format!("{}: {} does not exist ({err})", repo.name, path.display()),
            ),
            Err(_) => Check::fail(
                "repo",
                format!(
                    "{}: {} is not a git checkout with an origin",
                    repo.name,
                    path.display()
                ),
            ),
            Ok(remote) => match config
                .gitlab
                .enabled()
                .then(|| gitlab::project_from_remote(&remote, config.gitlab.host.trim()))
            {
                Some(None) => Check::warn(
                    "repo",
                    format!(
                        "{}: origin {} is not on {}; c on its merge requests asks which repo",
                        repo.name,
                        remote.trim(),
                        config.gitlab.host.trim()
                    ),
                ),
                Some(Some(project)) => {
                    Check::ok("repo", format!("{} checks out {project}", repo.name))
                }
                None => Check::ok("repo", format!("{} at {}", repo.name, path.display())),
            },
        };
        checks.push(check);
    }
    checks
}

async fn check_git() -> Check {
    match output("git", &["--version"]).await {
        Ok(version) => Check::ok("git", version.trim().to_owned()),
        Err(err) => Check::fail("git", format!("{err}; worktrees and repos need it")),
    }
}

/// The flags Kanso passes to `claude`; an older version without one would
/// fail at launch.
const CLAUDE_FLAGS: [&str; 6] = [
    "--append-system-prompt",
    "--session-id",
    "--resume",
    "--input-format",
    "--include-partial-messages",
    "--permission-mode",
];

async fn check_claude(config: Option<&Config>) -> Check {
    let binary = config.map_or("claude", |c| c.claude.binary.as_str());
    let version = match output(binary, &["--version"]).await {
        Ok(version) => version.trim().to_owned(),
        Err(err) => {
            return Check::fail(
                "claude",
                format!("{binary}: {err}; c and a need Claude Code"),
            );
        }
    };
    let help = output(binary, &["--help"]).await.unwrap_or_default();
    let missing = missing_flags(&help);
    if missing.is_empty() {
        Check::ok("claude", version)
    } else {
        Check::fail(
            "claude",
            format!("{version} lacks {}; update Claude Code", missing.join(", ")),
        )
    }
}

fn missing_flags(help: &str) -> Vec<&'static str> {
    CLAUDE_FLAGS
        .into_iter()
        .filter(|flag| !help.contains(flag))
        .collect()
}

async fn check_tmux() -> Check {
    match output("tmux", &["-V"]).await {
        Ok(version) => Check::ok(
            "tmux",
            format!(
                "{}; Claude sessions run on Kanso's own tmux server",
                version.trim()
            ),
        ),
        Err(_) => Check::fail(
            "tmux",
            "not installed; Claude sessions run in tmux, so c cannot start them",
        ),
    }
}

async fn check_notifications(config: Option<&Config>) -> Check {
    if config.is_some_and(|c| !c.notifications.enabled) {
        return Check::ok("notify", "turned off in the config");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let server = tokio::task::spawn_blocking(notify_rust::get_server_information).await;
        match server {
            Ok(Ok(server)) => {
                let name = [server.name.trim(), server.version.trim()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                match crate::sound::player() {
                    Some(player) => Check::ok(
                        "notify",
                        format!("{name} shows desktop notifications, {player} plays their sound"),
                    ),
                    None => Check::warn(
                        "notify",
                        format!(
                            "{name} shows desktop notifications, but no player is found for their sound (pw-play, paplay, mpv or ffplay)"
                        ),
                    ),
                }
            }
            Ok(Err(err)) => Check::warn(
                "notify",
                format!("no notification daemon answers ({err}); notifications are not shown"),
            ),
            Err(err) => Check::warn("notify", err.to_string()),
        }
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    Check::ok("notify", "uses the system's notifications")
}

async fn check_cache(paths: &Paths) -> Check {
    if let Err(err) = paths.create_dirs() {
        return Check::fail("cache", format!("{}: {err}", paths.cache_dir.display()));
    }
    match crate::store::Store::open(&paths.cache_db()).await {
        Ok(_) => Check::ok("cache", paths.cache_db().display().to_string()),
        Err(err) => Check::warn(
            "cache",
            format!(
                "{}: {err}; Kanso runs without it, starting slower",
                paths.cache_db().display()
            ),
        ),
    }
}

/// A command's standard output, or why it did not run or failed.
async fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let result = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await;
    match result {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("{program} is not installed"))
        }
        Err(err) => Err(err.to_string()),
    }
}

/// One line per check: `✓ name  detail`.
pub fn report(checks: &[Check]) -> String {
    let mut out = String::new();
    for check in checks {
        let mark = match check.verdict {
            Verdict::Ok => "✓",
            Verdict::Warn => "!",
            Verdict::Fail => "✗",
        };
        let _ = writeln!(out, "{mark} {:<7} {}", check.name, check.detail);
    }
    out
}

/// Exits non-zero when anything failed, so scripts can rely on it.
pub fn healthy(checks: &[Check]) -> bool {
    checks.iter().all(|c| c.verdict != Verdict::Fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_flags_an_older_claude_lacks() {
        let help = "--append-system-prompt <p>\n--session-id <id>\n--resume\n--permission-mode";
        assert_eq!(
            missing_flags(help),
            ["--input-format", "--include-partial-messages"]
        );
    }

    #[test]
    fn report_marks_each_line_and_failures_make_it_unhealthy() {
        let checks = vec![
            Check::ok("git", "git version 2.50"),
            Check::warn("tmux", "not installed"),
            Check::fail("jira", "401"),
        ];
        assert_eq!(
            report(&checks),
            "✓ git     git version 2.50\n! tmux    not installed\n✗ jira    401\n"
        );
        assert!(!healthy(&checks));
        assert!(healthy(&checks[..2]));
    }
}
