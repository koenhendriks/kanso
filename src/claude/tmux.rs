use std::collections::HashSet;
use std::path::Path;
use std::process::Stdio;
use std::sync::OnceLock;

use tokio::process::Command;

use super::launch::LaunchSpec;

/// Whether the user works in a tmux of their own; Kanso's own session
/// does not count.
pub fn in_tmux() -> bool {
    crate::singleton::user_tmux().is_some()
}

/// Switches the user's tmux to a window (`@3`) or pane (`%7`) where a
/// session started before the Claude view runs.
pub async fn focus(target: &str) -> Result<(), String> {
    tmux(&["select-window".into(), "-t".into(), target.into()]).await?;
    if target.starts_with('%') {
        tmux(&["select-pane".into(), "-t".into(), target.into()]).await?;
    }
    Ok(())
}

/// The sessions on Kanso's own server, plus, inside tmux, the window and
/// pane ids of the user's server (where sessions started before the Claude
/// view run). `None` when tmux cannot be run at all.
pub async fn live_targets() -> Option<HashSet<String>> {
    let mut live = kanso_sessions().await?;
    if in_tmux()
        && let Ok(out) = tmux(&[
            "list-panes".into(),
            "-a".into(),
            "-F".into(),
            "#{window_id} #{pane_id}".into(),
        ])
        .await
    {
        live.extend(out.split_whitespace().map(str::to_owned));
    }
    Some(live)
}

/// The socket name of Kanso's own tmux server (`tmux -L kanso`). Claude
/// runs there detached, one tmux session per Claude session, named after
/// its session id, so it keeps running while Kanso is closed.
static SOCKET: OnceLock<String> = OnceLock::new();

fn socket() -> &'static str {
    SOCKET.get().map_or("kanso", String::as_str)
}

/// Another server than Kanso's own, so `kanso demo` keeps its made-up
/// sessions apart from real ones. Only before the first tmux call.
pub fn use_socket(name: &str) {
    let _ = SOCKET.set(name.to_owned());
}

/// Read only when the server starts: no status line and no prefix key, so
/// every key reaches Claude, and colours passed through.
const CONFIG: &str = "\
set -g status off
set -g prefix None
set -g prefix2 None
unbind-key -a
unbind-key -a -T root
set -g escape-time 0
set -g mouse off
set -g history-limit 10000
set -g window-size latest
set -g default-terminal tmux-256color
set -as terminal-features ',xterm-256color:RGB'
";

/// Writes the server's config next to Kanso's other cache files; `-f`
/// points every call at it, though tmux reads it only when the server
/// starts.
pub fn write_config(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, CONFIG)
}

fn kanso_args(config: &Path, rest: &[String]) -> Vec<String> {
    let mut args = vec![
        "-L".to_owned(),
        socket().to_owned(),
        "-f".to_owned(),
        config.to_string_lossy().into_owned(),
    ];
    args.extend_from_slice(rest);
    args
}

/// Starts `spec` detached on Kanso's server as tmux session `name`, sized
/// like the pane it will be shown in.
pub async fn start(
    config: &Path,
    spec: &LaunchSpec,
    name: &str,
    (cols, rows): (u16, u16),
) -> Result<(), String> {
    let mut rest: Vec<String> = vec![
        "new-session".into(),
        "-d".into(),
        "-s".into(),
        name.into(),
        "-x".into(),
        cols.to_string(),
        "-y".into(),
        rows.to_string(),
        "-c".into(),
        spec.cwd.to_string_lossy().into_owned(),
    ];
    for (key, value) in &spec.env {
        rest.push("-e".into());
        rest.push(format!("{key}={value}"));
    }
    rest.push("--".into());
    rest.push(spec.program.clone());
    rest.extend(spec.args.iter().cloned());
    tmux(&kanso_args(config, &rest)).await.map(|_| ())
}

/// The command that shows session `name`: a tmux client of Kanso's server
/// attached to it. Ending the client leaves the session running.
pub fn attach_command(config: &Path, name: &str) -> (String, Vec<String>) {
    let rest = [
        "attach-session".to_owned(),
        "-t".to_owned(),
        name.to_owned(),
    ];
    ("tmux".to_owned(), kanso_args(config, &rest))
}

/// Row `row` (0 is the top) of what session `name` shows, with its colours
/// and hyperlinks as escape codes. One row at a time: tmux writes a link's
/// address only where it changes, so a row cut from a larger capture can
/// miss the one it starts in.
pub async fn capture_row(config: &Path, name: &str, row: u16) -> Result<String, String> {
    let rest = [
        "capture-pane".to_owned(),
        "-e".to_owned(),
        "-p".to_owned(),
        "-t".to_owned(),
        name.to_owned(),
        "-S".to_owned(),
        row.to_string(),
        "-E".to_owned(),
        row.to_string(),
    ];
    tmux_untrimmed(&kanso_args(config, &rest)).await
}

/// Ends session `name` on Kanso's server, and the Claude running in it.
pub async fn stop(config: &Path, name: &str) -> Result<(), String> {
    let rest = ["kill-session".to_owned(), "-t".to_owned(), name.to_owned()];
    tmux(&kanso_args(config, &rest)).await.map(|_| ())
}

/// Ends the server and every session on it; for `kanso demo`, whose
/// sessions are made up.
pub async fn kill_server() {
    let _ = Command::new("tmux")
        .args(["-L", socket(), "kill-server"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

/// Session names on Kanso's server; empty when it is not running.
async fn kanso_sessions() -> Option<HashSet<String>> {
    let output = Command::new("tmux")
        .args(["-L", socket(), "list-sessions", "-F", "#{session_name}"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    // Without a server list-sessions fails, and no session runs.
    let names = if output.status.success() {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    } else {
        HashSet::new()
    };
    Some(names)
}

/// Only the subcommand is logged: the rest can hold Claude's prompt and
/// environment values.
async fn tmux(args: &[String]) -> Result<String, String> {
    tmux_untrimmed(args).await.map(|out| out.trim().to_owned())
}

async fn tmux_untrimmed(args: &[String]) -> Result<String, String> {
    let subcommand = args.first().map_or("", String::as_str);
    let mut command = Command::new("tmux");
    // Without -L this is the user's own tmux, which `TMUX` does not name
    // inside Kanso's session.
    match crate::singleton::user_tmux() {
        Some(user) => command.env("TMUX", user),
        None => command.env_remove("TMUX"),
    };
    let output = command
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("could not run tmux: {e}"));
    // Callers decide what a failure is worth: list-panes runs every few
    // seconds and fails whenever the tmux server is gone.
    let result = match output {
        Ok(output) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        Ok(output) => Err(format!(
            "tmux {subcommand} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(err) => Err(err),
    };
    match &result {
        Ok(_) => tracing::trace!(subcommand, "tmux done"),
        Err(err) => tracing::debug!(subcommand, %err, "tmux failed"),
    }
    result
}
