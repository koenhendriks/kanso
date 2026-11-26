use std::collections::HashSet;
use std::process::Stdio;

use tokio::process::Command;

use super::launch::{LaunchSpec, Launcher};

pub fn in_tmux() -> bool {
    std::env::var_os("TMUX").is_some_and(|v| !v.is_empty())
}

/// Returns the new window id (`@3`) or pane id (`%7`).
pub async fn spawn(spec: &LaunchSpec, launcher: Launcher) -> Result<String, String> {
    let mut args: Vec<String> = match launcher {
        Launcher::TmuxSplit => vec![
            "split-window".into(),
            "-h".into(),
            "-P".into(),
            "-F".into(),
            "#{pane_id}".into(),
        ],
        _ => vec![
            "new-window".into(),
            "-P".into(),
            "-F".into(),
            "#{window_id}".into(),
            "-n".into(),
            spec.key.0.clone(),
        ],
    };
    args.push("-c".into());
    args.push(spec.cwd.to_string_lossy().into_owned());
    for (name, value) in &spec.env {
        args.push("-e".into());
        args.push(format!("{name}={value}"));
    }
    // With more than one argument after `--`, tmux execs the command directly
    // instead of passing a joined string to a shell.
    args.push("--".into());
    args.push(spec.program.clone());
    args.extend(spec.args.iter().cloned());

    tmux(&args).await
}

pub async fn focus(target: &str) -> Result<(), String> {
    tmux(&["select-window".into(), "-t".into(), target.into()]).await?;
    if target.starts_with('%') {
        tmux(&["select-pane".into(), "-t".into(), target.into()]).await?;
    }
    Ok(())
}

/// All window and pane ids on the server, or `None` when tmux is unreachable.
pub async fn live_targets() -> Option<HashSet<String>> {
    let out = tmux(&[
        "list-panes".into(),
        "-a".into(),
        "-F".into(),
        "#{window_id} #{pane_id}".into(),
    ])
    .await
    .ok()?;
    Some(out.split_whitespace().map(str::to_owned).collect())
}

/// Only the subcommand is logged: the rest can hold Claude's prompt and
/// environment values.
async fn tmux(args: &[String]) -> Result<String, String> {
    let subcommand = args.first().map_or("", String::as_str);
    let output = Command::new("tmux")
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
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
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
