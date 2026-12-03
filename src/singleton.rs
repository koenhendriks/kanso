//! One Kanso at a time. `kanso` runs its interface in a tmux session of its
//! own (`tmux -L kanso-ui`), so starting `kanso` again, in any terminal,
//! attaches to the one that runs, taking it from the terminal it was in,
//! instead of starting another. Ctrl-z leaves it running there.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const SOCKET: &str = "kanso-ui";
const SESSION: &str = "kanso";

/// `TMUX` of the terminal `kanso` was started in. Inside Kanso's session
/// `TMUX` names Kanso's own server, while Claude sessions started before
/// the Claude view live in the user's.
const OUTER_TMUX: &str = "KANSO_OUTER_TMUX";

/// Read when the server starts: no status line and no prefix key, so the
/// session looks and behaves like Kanso in a plain terminal. A Kanso that
/// fails stays on screen, its error readable, until the next start. Extended
/// keys are forwarded so the embedded Claude tells Shift+Enter (a new line)
/// from Enter; the kitty (`csi-u`) form is the one crossterm parses. Mouse
/// reporting starts off and is turned on (`set_mouse`) only while a Claude
/// session has the keys, so elsewhere the terminal keeps its own selection
/// and link clicking.
const CONFIG: &str = "\
set -g status off
set -g prefix None
set -g prefix2 None
unbind-key -a
unbind-key -a -T root
set -g escape-time 0
set -g mouse off
set -g focus-events on
set -g set-clipboard on
set -g allow-passthrough on
set -g window-size latest
set -g default-terminal tmux-256color
set -as terminal-features ',*:RGB,*:hyperlinks,*:extkeys'
set -g extended-keys always
set -g extended-keys-format csi-u
set -g remain-on-exit failed
";

/// Whether this process is the interface inside Kanso's own session.
pub fn inside() -> bool {
    std::env::var("TMUX").is_ok_and(|tmux| is_kanso_server(&tmux))
}

/// `TMUX` is `<socket path>,<server pid>,<session>`; a shell in one of the
/// Claude sessions has another server's socket there.
fn is_kanso_server(tmux: &str) -> bool {
    tmux.split(',')
        .next()
        .and_then(|socket| Path::new(socket).file_name())
        .is_some_and(|name| name == SOCKET)
}

/// The user's own tmux (its `TMUX` value), when there is one.
pub fn user_tmux() -> Option<String> {
    let value = if inside() {
        std::env::var(OUTER_TMUX).ok()
    } else {
        std::env::var("TMUX").ok()
    };
    value.filter(|v| !v.is_empty())
}

/// Takes the terminal over to Kanso's session: the running Kanso, or a new
/// one started there with the same arguments. Returns only when Kanso is to
/// run in this process: inside that session already, or without tmux.
pub fn enter(config_file: &Path) -> std::io::Result<()> {
    if inside() {
        return Ok(());
    }
    let tmux_works = Command::new("tmux")
        .arg("-V")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !tmux_works {
        return Ok(());
    }
    if let Some(dir) = config_file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(config_file, CONFIG)?;
    // One that ended with an error stays for its message to be read; the
    // next start replaces it.
    if pane_dead() {
        let _ = tmux().args(["kill-session", "-t", SESSION]).status();
    }
    let program = std::env::current_exe()?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let outer = std::env::var("TMUX").unwrap_or_default();
    let error = tmux()
        .arg("-f")
        .arg(config_file)
        // -A attaches when it runs, -D takes it from other terminals.
        .args(["new-session", "-A", "-D", "-s", SESSION, "-e"])
        .arg(format!("{OUTER_TMUX}={outer}"))
        .arg("--")
        .arg(program)
        .args(args)
        // tmux refuses to start a session from inside one of its own.
        .env_remove("TMUX")
        .exec();
    Err(error)
}

/// Turns mouse reporting on or off in Kanso's own tmux server, to match the
/// terminal: on while the embedded Claude session has the keys (so the wheel
/// forwards to it), off everywhere else (so the terminal's own selection and
/// link clicking keep working). A no-op when Kanso runs without its session.
pub fn set_mouse(on: bool) {
    if !inside() {
        return;
    }
    let value = if on { "on" } else { "off" };
    let result = tmux()
        .args(["set", "-g", "mouse", value])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Err(err) = result {
        tracing::debug!(%err, "could not toggle mouse in Kanso's tmux session");
    }
}

/// Ctrl-z: the terminal goes back to the shell, Kanso keeps running.
pub fn detach() {
    let result = tmux()
        .args(["detach-client", "-s", SESSION])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Err(err) = result {
        tracing::warn!(%err, "could not leave Kanso's tmux session");
    }
}

fn tmux() -> Command {
    let mut command = Command::new("tmux");
    command.args(["-L", SOCKET]);
    command
}

fn pane_dead() -> bool {
    tmux()
        .args(["list-panes", "-t", SESSION, "-F", "#{pane_dead}"])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kansos_own_server_counts_as_inside() {
        assert!(is_kanso_server("/tmp/tmux-1000/kanso-ui,4242,0"));
        assert!(
            !is_kanso_server("/tmp/tmux-1000/default,17,3"),
            "the user's tmux"
        );
        assert!(
            !is_kanso_server("/tmp/tmux-1000/kanso,99,1"),
            "a Claude session"
        );
        assert!(!is_kanso_server(""));
    }
}
