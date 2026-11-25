pub mod cmd;
pub mod keymap;
pub mod msg;
pub mod state;
pub mod update;

use std::sync::Arc;
use std::time::Duration;

use color_eyre::eyre::{Context, Result};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, sleep_until};

use crate::config::{Config, ScopeConfig};
use crate::domain::Scope;
use crate::jira::JiraClient;
use crate::paths::Paths;
use crate::store::Store;
use crate::term::{input::InputTask, tui};
use crate::{sync, ui};
use cmd::Executor;
use msg::Msg;
use state::State;

const FRAME: Duration = Duration::from_millis(16);
const SPINNER_TICK: Duration = Duration::from_millis(120);

pub async fn run(config: Config, paths: &Paths) -> Result<()> {
    let token = config.jira.token.resolve().wrap_err("jira.token")?;
    let client = JiraClient::new(&config.jira.host, &config.jira.email, token)?;

    let store = match Store::open(&paths.cache_db()).await {
        Ok(store) => Some(store),
        Err(err) => {
            tracing::warn!(%err, "running without cache");
            None
        }
    };

    let scope = match config.ui.default_scope {
        ScopeConfig::Mine => Scope::Mine,
        ScopeConfig::All => Scope::All,
    };
    let mut state = State::new(scope);
    if let Some(store) = &store {
        match store.load_board().await {
            Ok(Some(cached)) => {
                state.apply_snapshot(cached.snapshot);
                state.sync.last_ok = Some(cached.fetched_at);
                state.sync.from_cache = true;
            }
            Ok(None) => {}
            Err(err) => tracing::warn!(%err, "ignoring unreadable cache"),
        }
    }

    let (tx, mut rx) = mpsc::unbounded_channel();
    let refresh = Arc::new(Notify::new());
    let jira_sync = sync::spawn_jira(
        client,
        config.jira.clone(),
        Duration::from_secs(config.sync.jira_interval_secs),
        refresh.clone(),
        tx.clone(),
    );
    spawn_signal_handler(tx.clone())?;
    let exec = Executor { store, refresh };

    let (mut terminal, _guard) = tui::init()?;
    let input = InputTask::start(tx.clone());
    let mut spinner = tokio::time::interval(SPINNER_TICK);
    let mut next_draw = Instant::now();

    loop {
        if state.dirty && Instant::now() >= next_draw {
            terminal.draw(|frame| ui::view(frame, &state))?;
            state.dirty = false;
            next_draw = Instant::now() + FRAME;
        }

        tokio::select! {
            Some(msg) = rx.recv() => {
                handle(&mut state, msg, &exec);
                // Drain whatever else is queued so a burst becomes one draw.
                while let Ok(msg) = rx.try_recv() {
                    handle(&mut state, msg, &exec);
                }
            }
            _ = spinner.tick(), if state.sync.in_flight => handle(&mut state, Msg::Tick, &exec),
            _ = sleep_until(next_draw), if state.dirty => {}
        }

        if state.quit {
            break;
        }
    }

    input.stop().await;
    jira_sync.abort();
    Ok(())
}

fn handle(state: &mut State, msg: Msg, exec: &Executor) {
    for cmd in update::update(state, msg) {
        exec.run(cmd);
    }
}

fn spawn_signal_handler(tx: mpsc::UnboundedSender<Msg>) -> Result<()> {
    let mut term = signal(SignalKind::terminate())?;
    let mut hup = signal(SignalKind::hangup())?;
    tokio::spawn(async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = hup.recv() => {}
        }
        let _ = tx.send(Msg::Quit);
    });
    Ok(())
}
