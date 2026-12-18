//! Writes the daily summary with `claude -p`: the prompt on stdin, the
//! answer as JSON in the shape of `domain::summary::SCHEMA`.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::config::SummaryConfig;
use crate::domain::summary::{Answer, SCHEMA, parse_output};

/// Opus at a high effort over a full day can take a few minutes.
const TIMEOUT: Duration = Duration::from_secs(600);

const SYSTEM: &str = "You write a short daily focus summary for a software developer, \
    from a snapshot of their work tools. Be concrete and brief, use the names, keys and \
    references as given, and never invent work that is not in the snapshot. Answer in \
    the language of the snapshot's prompt.";

/// Asks Claude for the summary of `prompt`; the model it named comes back
/// with the answer.
pub async fn write(
    binary: &str,
    config: &SummaryConfig,
    prompt: &str,
) -> Result<(Answer, String), String> {
    // No tools, MCP servers, skills or settings: the snapshot is all it
    // needs, and the user's own setup would add a hundred thousand tokens.
    // It runs in the temp folder so no project's CLAUDE.md is read.
    let mut child = Command::new(binary)
        .args(["-p", "--output-format", "json", "--no-session-persistence"])
        .args(["--model", &config.model, "--effort", &config.effort])
        .args([
            "--tools",
            "",
            "--strict-mcp-config",
            "--disable-slash-commands",
        ])
        .args(["--setting-sources", ""])
        .args(["--system-prompt", SYSTEM, "--json-schema", SCHEMA])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| format!("could not start {binary}: {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(prompt.as_bytes())
            .await
            .map_err(|err| format!("could not hand Claude the prompt: {err}"))?;
    }
    let output = tokio::time::timeout(TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "Claude took too long".to_owned())?
        .map_err(|err| format!("{binary} failed: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() && stdout.trim().is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let why = stderr
            .lines()
            .last()
            .unwrap_or("no output")
            .trim()
            .to_owned();
        tracing::debug!(status = %output.status, "claude -p for the summary failed");
        return Err(format!("{binary} exited with {}: {why}", output.status));
    }
    parse_output(&stdout)
}
