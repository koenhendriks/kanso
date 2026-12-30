//! One Kanso at a time. `kanso` runs its interface in a tmux session of its
//! own (`tmux -L kanso-ui`), so starting `kanso` again, in any terminal,
//! attaches to the one that runs, taking it from the terminal it was in,
//! instead of starting another. Ctrl-z leaves it running there. On Hyprland,
//! when a window already shows it, that window is focused instead (`--take`
//! takes it anyway), so a launcher shortcut finds the open Kanso.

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
/// and link clicking. tmux passes Ctrl-Shift-c on as Ctrl-c whatever
/// `extended-keys` says, so its `csi-u` form (`ESC [ 99 ; 6 u`) is sent by
/// hand, for the small letter and the capital terminals report.
const CONFIG: &str = "\
set -g status off
set -g prefix None
set -g prefix2 None
unbind-key -a
unbind-key -a -T root
bind-key -n C-S-c send-keys -H 1b 5b 39 39 3b 36 75
bind-key -n C-S-C send-keys -H 1b 5b 39 39 3b 36 75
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
set -g set-titles on
set -g set-titles-string kanso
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
/// run in this process: inside that session already, or without tmux. When
/// a window on this desktop shows Kanso already, it is focused and this
/// process ends, unless `take`.
pub fn enter(config_file: &Path, take: bool) -> std::io::Result<()> {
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
    if !take && focus_shown() {
        eprintln!("Kanso is open in another window; focused it (kanso --take shows it here).");
        std::process::exit(0);
    }
    let program = program()?;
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

/// Whether Kanso's session runs (and has not ended with an error).
pub fn running() -> bool {
    let exists = tmux()
        .args(["has-session", "-t", SESSION])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    exists && !pane_dead()
}

/// Starts Kanso in its session without a terminal showing it: behind the
/// tray icon, syncing, until `kanso` or the icon shows it.
pub fn start_hidden(config_file: &Path) -> std::io::Result<()> {
    if let Some(dir) = config_file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(config_file, CONFIG)?;
    if pane_dead() {
        let _ = tmux().args(["kill-session", "-t", SESSION]).status();
    }
    let status = tmux()
        .arg("-f")
        .arg(config_file)
        // A size to draw at until a terminal attaches and gives its own.
        .args([
            "new-session",
            "-d",
            "-s",
            SESSION,
            "-x",
            "200",
            "-y",
            "50",
            "-e",
        ])
        .arg(format!("{OUTER_TMUX}="))
        .arg("--")
        .arg(program()?)
        .env_remove("TMUX")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("tmux new-session: {status}")))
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

/// This program's file. After `cargo install` or an upgrade replaced it,
/// Linux names the running one `<path> (deleted)`; the new file is at the
/// path, which is what starting Kanso again wants.
pub fn program() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe().map(installed)
}

fn installed(exe: std::path::PathBuf) -> std::path::PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(path) => path.into(),
        None => exe,
    }
}

/// The terminal window Kanso is in, as the user sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// No terminal shows Kanso: it runs behind its tray icon.
    Hidden,
    /// A terminal shows it, but another window may have the keyboard.
    Shown,
    /// Its window has the keyboard.
    Active,
}

/// Outside Kanso's own session (`--here`) nothing tells whether the window
/// is the active one, so it counts as `Shown`.
pub fn window() -> Window {
    if !inside() {
        return Window::Shown;
    }
    tmux()
        .args(["list-clients", "-t", SESSION, "-F", "#{client_flags}"])
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map_or(Window::Hidden, |out| {
            window_from(&String::from_utf8_lossy(&out.stdout))
        })
}

/// Whether a terminal shows Kanso's session.
pub fn shown() -> bool {
    window() != Window::Hidden
}

/// One line of comma-separated flags per terminal attached to the session.
fn window_from(clients: &str) -> Window {
    if clients.trim().is_empty() {
        Window::Hidden
    } else if clients
        .lines()
        .any(|flags| flags.split(',').any(|flag| flag == "focused"))
    {
        Window::Active
    } else {
        Window::Shown
    }
}

/// Brings Kanso to the front: the window that shows it, else a new
/// terminal running `kanso`, which attaches to the running one.
pub fn show() {
    if focus_shown() {
        return;
    }
    let Ok(program) = program() else {
        tracing::warn!("could not find Kanso's own program to open it");
        return;
    };
    // Omarchy and most desktops name the user's terminal through
    // xdg-terminal-exec; $TERMINAL is the older convention.
    let terminal = std::env::var("TERMINAL").ok();
    let mut tries = vec![Command::new("xdg-terminal-exec")];
    if let Some(terminal) = terminal.filter(|t| !t.is_empty()) {
        let mut command = Command::new(terminal);
        command.arg("-e");
        tries.push(command);
    }
    for mut command in tries {
        command
            .arg(&program)
            // The new terminal is not inside Kanso's session, whatever this
            // process inherited.
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        match command.spawn() {
            Ok(_) => {
                tracing::info!(terminal = ?command.get_program(), "opened Kanso in a terminal");
                return;
            }
            Err(err) => {
                tracing::debug!(terminal = ?command.get_program(), %err, "could not open a terminal");
            }
        }
    }
    tracing::warn!("no terminal to open Kanso in: set TERMINAL or install xdg-terminal-exec");
}

/// Runs Kanso again in this process, with the same arguments: in its tmux
/// session the terminal that shows it stays. Returns only on failure.
pub fn restart() -> std::io::Error {
    let program = match program() {
        Ok(program) => program,
        Err(err) => return err,
    };
    Command::new(program)
        .args(std::env::args_os().skip(1))
        .exec()
}

/// Focuses the Hyprland window whose terminal shows Kanso's session, when
/// there is one. Anything that does not answer as expected (another
/// desktop, no client attached, Kanso over ssh) leaves it to attaching.
fn focus_shown() -> bool {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return false;
    }
    let Ok(out) = tmux()
        .args(["list-clients", "-t", SESSION, "-F", "#{client_pid}"])
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    // Nearest first: the terminal that runs the tmux client, then its parents.
    let pids: Vec<u32> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .flat_map(ancestors)
        .collect();
    if pids.is_empty() {
        return false;
    }
    let Ok(clients) = Command::new("hyprctl")
        .args(["clients", "-j"])
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    let Some(address) = window_of(&clients.stdout, &pids) else {
        return false;
    };
    // Hyprland with a Lua config takes a Lua dispatcher, older ones the
    // classic form; both answer "ok" when it worked.
    let focused = |args: &[&str]| {
        Command::new("hyprctl")
            .args(args)
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "ok")
    };
    focused(&[
        "dispatch",
        &format!("hl.dsp.focus({{ window = \"address:{address}\" }})"),
    ]) || focused(&["dispatch", "focuswindow", &format!("address:{address}")])
}

/// `pid` and its parents, up to init.
fn ancestors(pid: u32) -> Vec<u32> {
    let mut chain = vec![pid];
    let mut current = pid;
    while chain.len() < 64 {
        let Some(parent) = std::fs::read_to_string(format!("/proc/{current}/stat"))
            .ok()
            .and_then(|stat| parent_of(&stat))
        else {
            break;
        };
        if parent <= 1 {
            break;
        }
        chain.push(parent);
        current = parent;
    }
    chain
}

/// The parent pid in `/proc/<pid>/stat`, after the command name, which is in
/// parentheses and may hold spaces (`tmux: client`).
fn parent_of(stat: &str) -> Option<u32> {
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// The address of the window (from `hyprctl clients -j`) of the nearest of
/// `pids`. One terminal process can hold several windows; then the one
/// titled `kanso` (`set-titles` in the session's config), else none.
fn window_of(clients: &[u8], pids: &[u32]) -> Option<String> {
    let clients: Vec<serde_json::Value> = serde_json::from_slice(clients).ok()?;
    pids.iter().find_map(|pid| {
        let windows: Vec<&serde_json::Value> = clients
            .iter()
            .filter(|c| c["pid"].as_u64() == Some(u64::from(*pid)))
            .collect();
        let window = match windows.as_slice() {
            [] => return None,
            [only] => *only,
            several => several.iter().find(|c| {
                c["title"]
                    .as_str()
                    .is_some_and(|t| t.eq_ignore_ascii_case("kanso"))
            })?,
        };
        window["address"].as_str().map(str::to_owned)
    })
}

/// `kanso back` / `kanso forward`: tells the running Kanso to go back
/// (`by` -1) or forward, with SIGUSR1 or SIGUSR2, so it works whatever has
/// the keys there (even a Claude session).
pub fn navigate(by: isize) -> color_eyre::Result<()> {
    let out = tmux()
        .args([
            "display-message",
            "-p",
            "-t",
            SESSION,
            "#{pane_pid} #{pane_dead}",
        ])
        .stderr(Stdio::null())
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let pid = match text.split_whitespace().collect::<Vec<_>>().as_slice() {
        [pid, "0"] if out.status.success() => pid.parse::<i32>().ok(),
        _ => None,
    };
    let Some(pid) = pid else {
        color_eyre::eyre::bail!("Kanso is not running");
    };
    let signal = if by < 0 { libc::SIGUSR1 } else { libc::SIGUSR2 };
    // SAFETY: kill only sends a signal.
    if unsafe { libc::kill(pid, signal) } != 0 {
        color_eyre::eyre::bail!("could not reach Kanso: {}", std::io::Error::last_os_error());
    }
    Ok(())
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
    fn a_replaced_binary_is_started_from_its_path() {
        for exe in ["/usr/bin/kanso", "/usr/bin/kanso (deleted)"] {
            assert_eq!(
                installed(exe.into()),
                std::path::Path::new("/usr/bin/kanso")
            );
        }
    }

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

    #[test]
    fn the_window_is_active_when_a_terminal_showing_it_has_focus() {
        assert_eq!(window_from(""), Window::Hidden);
        assert_eq!(window_from("attached,UTF-8\n"), Window::Shown);
        assert_eq!(
            window_from("attached,UTF-8\nattached,focused,UTF-8\n"),
            Window::Active
        );
    }

    #[test]
    fn the_window_that_shows_kanso_is_its_terminals() {
        assert_eq!(
            parent_of("47391 (tmux: client) S 47355 47391 47355 34825"),
            Some(47355)
        );
        let clients = br#"[
            {"pid": 900, "address": "0xa", "title": "notes"},
            {"pid": 47355, "address": "0xb", "title": "kanso"},
            {"pid": 700, "address": "0xc", "title": "vim"},
            {"pid": 700, "address": "0xd", "title": "Kanso"}
        ]"#;
        assert_eq!(
            window_of(clients, &[47391, 47355, 1200]).as_deref(),
            Some("0xb")
        );
        assert_eq!(
            window_of(clients, &[701, 700]).as_deref(),
            Some("0xd"),
            "one terminal process with several windows: the one titled kanso"
        );
        assert_eq!(window_of(clients, &[1, 2]), None);
    }
}
