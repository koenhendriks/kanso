//! Copying text to the system clipboard: the desktop's own tool when there
//! is one, otherwise the terminal's OSC 52 sequence, which also reaches the
//! clipboard over SSH in terminals that allow it.

use std::io::Write;
use std::process::{Command, Stdio};

use base64::Engine;

/// The tools tried in order, each with the arguments that read stdin into
/// the clipboard.
const TOOLS: &[(&str, &[&str])] = &[
    ("wl-copy", &[]),
    ("xclip", &["-selection", "clipboard"]),
    ("xsel", &["--clipboard", "--input"]),
    ("pbcopy", &[]),
];

/// Returns what did the copying.
pub fn copy(text: &str) -> Result<&'static str, String> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    for (tool, args) in TOOLS {
        let usable = match *tool {
            "wl-copy" => wayland,
            "xclip" | "xsel" => x11,
            _ => cfg!(target_os = "macos"),
        };
        if usable && run(tool, args, text).is_ok() {
            return Ok(tool);
        }
    }
    osc52(text).map(|()| "the terminal")
}

fn run(tool: &str, args: &[&str], text: &str) -> std::io::Result<()> {
    // Its output would land in the middle of the screen Kanso draws.
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("no stdin"))?
        .write_all(text.as_bytes())?;
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        tracing::debug!(tool, %status, "clipboard tool failed");
        Err(std::io::Error::other(format!(
            "{tool} exited with {status}"
        )))
    }
}

fn osc52(text: &str) -> Result<(), String> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text);
    let sequence = format!("\x1b]52;c;{encoded}\x07");
    // Inside tmux the sequence is passed on to the terminal around it.
    let sequence = if std::env::var_os("TMUX").is_some() {
        format!("\x1bPtmux;{}\x1b\\", sequence.replace('\x1b', "\x1b\x1b"))
    } else {
        sequence
    };
    let mut stdout = std::io::stdout();
    stdout
        .write_all(sequence.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|err| format!("no clipboard tool, and the terminal could not be told: {err}"))
}
