//! A Claude session shown inside Kanso: a tmux client of Kanso's server
//! running in a pseudo terminal, its output kept as a screen by vt100 for
//! the Claude view to draw. Dropping it ends the client only; the session
//! keeps running on the server.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::mpsc::UnboundedSender;
use tui_term::vt100;

use crate::app::msg::{Msg, TermEvent};
use crate::claude::tmux;

/// The session's screen, written by the reader thread and drawn by the UI.
#[derive(Clone)]
pub struct Screen(Arc<Mutex<vt100::Parser>>);

impl Screen {
    pub fn new((cols, rows): (u16, u16)) -> Self {
        Self(Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 0))))
    }

    pub fn lock(&self) -> MutexGuard<'_, vt100::Parser> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for Screen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (rows, cols) = self.lock().screen().size();
        write!(f, "Screen({cols}x{rows})")
    }
}

impl PartialEq for Screen {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Screen {}

pub struct Embedded {
    pub session_id: String,
    screen: Screen,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    /// Set before the client is ended on purpose, so its end is not taken
    /// for the session's.
    detached: Arc<AtomicBool>,
}

impl Embedded {
    pub fn attach(
        config: &Path,
        session_id: &str,
        (cols, rows): (u16, u16),
        tx: UnboundedSender<Msg>,
    ) -> Result<Self, String> {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system()
            .openpty(size)
            .map_err(|e| format!("could not open a terminal for Claude: {e}"))?;
        let (program, args) = tmux::attach_command(config, session_id);
        let mut command = CommandBuilder::new(program);
        command.args(args);
        command.env("TERM", "xterm-256color");
        // tmux refuses to attach from inside one of its own clients.
        command.env_remove("TMUX");
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|e| format!("could not run tmux: {e}"))?;
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("could not read Claude's terminal: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("could not write to Claude's terminal: {e}"))?;

        let screen = Screen::new((cols, rows));
        let detached = Arc::new(AtomicBool::new(false));
        let (shared, gone, id) = (screen.clone(), detached.clone(), session_id.to_owned());
        std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        shared.lock().process(&buf[..n]);
                        if tx.send(Msg::Terminal(TermEvent::Output)).is_err() {
                            return;
                        }
                    }
                }
            }
            if !gone.load(Ordering::SeqCst) {
                let _ = tx.send(Msg::Terminal(TermEvent::Closed { session_id: id }));
            }
        });
        tracing::info!(session = session_id, cols, rows, "Claude session shown");
        Ok(Self {
            session_id: session_id.to_owned(),
            screen,
            writer,
            master: pair.master,
            child,
            detached,
        })
    }

    pub fn screen(&self) -> Screen {
        self.screen.clone()
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if let Err(err) = self
            .writer
            .write_all(bytes)
            .and_then(|()| self.writer.flush())
        {
            tracing::debug!(session = %self.session_id, %err, "could not type into Claude's terminal");
        }
    }

    pub fn resize(&mut self, (cols, rows): (u16, u16)) {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        if let Err(err) = self.master.resize(size) {
            tracing::debug!(session = %self.session_id, %err, "could not resize Claude's terminal");
        }
        self.screen.lock().screen_mut().set_size(rows, cols);
    }
}

impl Drop for Embedded {
    fn drop(&mut self) {
        self.detached.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
    }
}
