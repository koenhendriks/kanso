use std::io::{self, stdout};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::DefaultTerminal;
use ratatui::backend::CrosstermBackend;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static DETACHED: AtomicBool = AtomicBool::new(false);
/// Whether the kitty keyboard protocol was turned on, so it is turned off
/// again exactly once on the matching restore.
static ENHANCED_KEYS: AtomicBool = AtomicBool::new(false);
/// Whether mouse reporting is on, so `set_mouse` toggles it only on a change.
static MOUSE: AtomicBool = AtomicBool::new(false);

/// Restores the terminal when dropped, so an early `?` return out of the app
/// loop cannot leave the shell in raw mode.
pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = restore();
    }
}

pub fn init() -> io::Result<(DefaultTerminal, Guard)> {
    install_panic_hook();
    enter()?;
    let mut terminal = ratatui::Terminal::new(CrosstermBackend::new(stdout()))?;
    terminal.clear()?;
    Ok((terminal, Guard))
}

pub fn enter() -> io::Result<()> {
    enable_raw_mode()?;
    ACTIVE.store(true, Ordering::SeqCst);
    execute!(stdout(), EnterAlternateScreen, EnableBracketedPaste, Hide)?;
    // The mouse is captured only while a Claude session has the keys (see
    // `set_mouse`), so everywhere else the terminal keeps its own text
    // selection and link clicking.
    // The kitty keyboard protocol, so modified keys the legacy encoding
    // cannot tell apart arrive whole: Shift+Enter (a newline in Claude)
    // apart from Enter above all. Terminals without it ignore the request;
    // under tmux the UI session forwards it (`extended-keys on`).
    if execute!(
        stdout(),
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )
    .is_ok()
    {
        ENHANCED_KEYS.store(true, Ordering::SeqCst);
    }
    Ok(())
}

/// Safe to call any number of times, from any path (panic hook, Drop, signals).
/// Turns mouse reporting on or off: on while the embedded Claude session has
/// the keys, so its wheel scrolls; off everywhere else, so the terminal's own
/// selection and link clicking keep working. Tracked so it is toggled once.
pub fn set_mouse(on: bool) {
    if MOUSE.swap(on, Ordering::SeqCst) == on {
        return;
    }
    let _ = if on {
        execute!(stdout(), EnableMouseCapture)
    } else {
        execute!(stdout(), DisableMouseCapture)
    };
}

pub fn restore() -> io::Result<()> {
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return Ok(());
    }
    MOUSE.store(false, Ordering::SeqCst);
    if ENHANCED_KEYS.swap(false, Ordering::SeqCst) {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let screen = execute!(
        stdout(),
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        Show
    );
    disable_raw_mode()?;
    screen
}

/// Gives up on a terminal that is gone (window closed, tmux pane killed):
/// points stdout and stderr at /dev/null and stops any restore attempts.
///
/// Writing to a closed pseudo-terminal fails with EIO. Left alone, the
/// shutdown path writes anyway: ratatui's `Terminal` drop reports a failed
/// cursor restore with `eprintln!`, which panics on the dead stderr, and the
/// panic hook's own report panics again, so the process aborts with a core
/// dump.
pub fn detach() {
    if DETACHED.swap(true, Ordering::SeqCst) {
        return;
    }
    ACTIVE.store(false, Ordering::SeqCst);
    let Ok(null) = std::fs::OpenOptions::new().write(true).open("/dev/null") else {
        return;
    };
    let fd = std::os::fd::AsRawFd::as_raw_fd(&null);
    // SAFETY: dup2 only repoints descriptors 1 and 2; `null` stays open until
    // both duplicates exist, and nothing holds borrowed views of fds 1 and 2
    // that this could invalidate.
    unsafe {
        libc::dup2(fd, libc::STDOUT_FILENO);
        libc::dup2(fd, libc::STDERR_FILENO);
    }
}

/// Ends the TUI on every exit path, including after errors. A terminal that
/// can no longer be written to is detached first, so dropping `terminal`
/// (which restores the cursor itself) cannot crash.
pub fn shutdown(mut terminal: DefaultTerminal) {
    let restored = restore();
    let cursor = terminal.show_cursor();
    if restored.is_err() || cursor.is_err() {
        detach();
    }
    drop(terminal);
}

/// Must run after color-eyre installs its hook, so the report is printed to a
/// restored terminal instead of into the alternate screen.
fn install_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // The terminal shows the panic only until it is closed.
            tracing::error!(%info, "panic");
            let _ = restore();
            previous(info);
        }));
    });
}
