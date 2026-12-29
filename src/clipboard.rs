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

/// A link to paste as rich text: `title` linking to `url` where the app
/// takes HTML (chat, mail, Jira, GitLab), the bare `url` everywhere else.
/// Returns what did the copying.
pub fn copy_link(title: &str, url: &str) -> Result<&'static str, String> {
    match serve_in_background(title, url) {
        Ok(()) => Ok("rich text"),
        Err(err) => {
            tracing::warn!(%err, "no rich text clipboard; copying the address");
            copy(url)
        }
    }
}

/// On Linux the clipboard holds what a process serves, for as long as it
/// serves it. Like wl-copy, a process of its own does that
/// (`kanso serve-link`), so the link stays after Kanso quits; it ends
/// once something else is copied.
fn serve_in_background(title: &str, url: &str) -> Result<(), String> {
    use std::io::BufRead;
    use std::os::unix::process::CommandExt;

    let exe = crate::singleton::program().map_err(|err| err.to_string())?;
    let mut child = Command::new(exe)
        .args(["serve-link", "--title", title, "--url", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Out of Kanso's process group: the hangup that ends Kanso's tmux
        // session must not take the clipboard with it.
        .process_group(0)
        .spawn()
        .map_err(|err| format!("could not start kanso serve-link: {err}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or("no output from kanso serve-link")?;
    let mut line = String::new();
    // It says `ok` once the link is on the clipboard, or exits.
    let _ = std::io::BufReader::new(stdout).read_line(&mut line);
    if line.trim() == "ok" {
        // Reaped when it ends, so it does not linger as a zombie.
        std::thread::spawn(move || child.wait());
        Ok(())
    } else {
        let status = child.wait().map_err(|err| err.to_string())?;
        Err(format!("kanso serve-link exited with {status}"))
    }
}

/// `kanso serve-link`: puts the link on the clipboard, says `ok`, then
/// serves it until something else is copied.
pub fn serve_link(title: &str, url: &str) -> Result<(), String> {
    let html = link_html(title, url);
    let mut clipboard = arboard::Clipboard::new().map_err(|err| err.to_string())?;
    // Set once without waiting, so a failure is reported before `ok`.
    clipboard
        .set_html(html.as_str(), Some(url))
        .map_err(|err| err.to_string())?;
    println!("ok");
    let _ = std::io::stdout().flush();
    #[cfg(target_os = "linux")]
    {
        use arboard::SetExtLinux;
        clipboard
            .set()
            .wait()
            .html(html.as_str(), Some(url))
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// A bare `<a>` is ignored by some apps (Slack among them), which then fall
/// back to the plain URL; the full document wrapper browsers put on the
/// clipboard is honored.
fn link_html(title: &str, url: &str) -> String {
    format!(
        "<html><head><meta charset=\"utf-8\"></head><body><a href=\"{}\">{}</a></body></html>",
        escape(url),
        escape(title)
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_is_html_with_the_title_escaped() {
        assert_eq!(
            link_html(
                "Fix <b>rounding</b> & \"totals\"",
                "https://code.example.com/a/-/merge_requests/7?x=1&y=2"
            ),
            "<html><head><meta charset=\"utf-8\"></head><body>\
             <a href=\"https://code.example.com/a/-/merge_requests/7?x=1&amp;y=2\">\
             Fix &lt;b&gt;rounding&lt;/b&gt; &amp; &quot;totals&quot;</a></body></html>"
        );
    }
}
