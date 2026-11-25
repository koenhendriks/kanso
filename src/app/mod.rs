pub mod cmd;
pub mod keymap;
mod launch;
pub mod msg;
pub mod state;
pub mod update;

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use color_eyre::eyre::{Context, Result};
use ratatui::DefaultTerminal;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, sleep_until};

use crate::claude::launch::LaunchSpec;
use crate::claude::tmux;
use crate::config::{Config, ScopeConfig, ThemeConfig};
use crate::domain::Scope;
use crate::jira::JiraClient;
use crate::paths::Paths;
use crate::store::Store;
use crate::term::{input::InputTask, tui};
use crate::{sync, ui};
use cmd::{Cmd, Executor};
use msg::{LaunchEvent, Msg};
use state::State;

const FRAME: Duration = Duration::from_millis(16);
const SPINNER_TICK: Duration = Duration::from_millis(120);
const TMUX_POLL: Duration = Duration::from_secs(3);
const THEME_POLL: Duration = Duration::from_secs(2);

pub async fn run(config: Config, paths: &Paths) -> Result<()> {
    let config = Arc::new(config);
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
        ScopeConfig::MineUnassigned => Scope::MineAndUnassigned,
        ScopeConfig::Mine => Scope::Mine,
        ScopeConfig::All => Scope::All,
    };
    let mut state = State::new(scope);
    state.repos = config.repos.clone();
    state.team = config.jira.team().map(str::to_owned);
    state.backlog_name = config.jira.backlog_sprint();
    if let Some(store) = &store {
        match store.load_lane_prefs().await {
            Ok(prefs) => state.lane_prefs = prefs,
            Err(err) => tracing::warn!(%err, "could not load lane preferences"),
        }
        match store.load_board().await {
            Ok(Some(cached)) => {
                state.apply_snapshot(cached.snapshot);
                state.sync.last_ok = Some(cached.fetched_at);
                state.sync.from_cache = true;
            }
            Ok(None) => {}
            Err(err) => tracing::warn!(%err, "ignoring unreadable cache"),
        }
        match store.load_sessions().await {
            Ok(sessions) => {
                state.sessions = sessions.into_iter().map(|s| (s.key.clone(), s)).collect();
            }
            Err(err) => tracing::warn!(%err, "could not load Claude sessions"),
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
    if tmux::in_tmux() {
        spawn_tmux_poll(tx.clone());
    }
    if config.ui.theme == ThemeConfig::Auto {
        spawn_theme_poll(tx.clone());
    }
    let mut exec = Executor {
        store,
        refresh,
        config: config.clone(),
        config_path: paths.config.clone(),
        sessions_dir: paths.sessions_dir(),
        tx: tx.clone(),
        launch_task: None,
    };

    let (mut terminal, _guard) = tui::init()?;
    let mut input = Some(InputTask::start(tx.clone()));
    let mut spinner = tokio::time::interval(SPINNER_TICK);
    let mut next_draw = Instant::now();
    let mut foreground: Option<Box<LaunchSpec>> = None;

    loop {
        if let Some(spec) = foreground.take() {
            run_foreground(&mut terminal, &mut input, *spec, &tx).await?;
            state.dirty = true;
        }
        if state.dirty && Instant::now() >= next_draw {
            terminal.draw(|frame| ui::view(frame, &state))?;
            state.dirty = false;
            next_draw = Instant::now() + FRAME;
        }

        tokio::select! {
            Some(msg) = rx.recv() => {
                handle(&mut state, msg, &mut exec, &mut foreground);
                // Drain whatever else is queued so a burst becomes one draw.
                while let Ok(msg) = rx.try_recv() {
                    handle(&mut state, msg, &mut exec, &mut foreground);
                }
            }
            _ = spinner.tick(), if state.animating() => {
                handle(&mut state, Msg::Tick, &mut exec, &mut foreground);
            }
            _ = sleep_until(next_draw), if state.dirty => {}
        }

        if state.quit {
            break;
        }
    }

    if let Some(input) = input {
        input.stop().await;
    }
    jira_sync.abort();
    Ok(())
}

fn handle(
    state: &mut State,
    msg: Msg,
    exec: &mut Executor,
    foreground: &mut Option<Box<LaunchSpec>>,
) {
    // The theme lives outside State (see ui::theme), so it is applied here.
    if let Msg::Theme(theme) = msg {
        ui::theme::set(theme);
        state.dirty = true;
        return;
    }
    for cmd in update::update(state, msg) {
        match cmd {
            Cmd::RunForeground(spec) => *foreground = Some(spec),
            cmd => exec.run(cmd),
        }
    }
}

/// Hands the terminal to `claude` and takes it back afterwards.
///
/// The input task is stopped and awaited first: its `EventStream` reads
/// stdin, and if it were still alive it would swallow the first keystrokes
/// meant for Claude. Background sync keeps running; its messages queue up
/// and are applied as soon as the loop resumes.
async fn run_foreground(
    terminal: &mut DefaultTerminal,
    input: &mut Option<InputTask>,
    spec: LaunchSpec,
    tx: &UnboundedSender<Msg>,
) -> Result<()> {
    if let Some(task) = input.take() {
        task.stop().await;
    }
    tui::restore()?;
    let mut stdout = std::io::stdout();
    let _ = writeln!(
        stdout,
        "kanso: Claude Code for {} in {} (exit Claude to return)",
        spec.key,
        spec.cwd.display()
    );
    let _ = stdout.flush();

    let status = tokio::process::Command::new(&spec.program)
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .status()
        .await;

    tui::enter()?;
    terminal.clear()?;
    *input = Some(InputTask::start(tx.clone()));

    let event = match status {
        Ok(status) => LaunchEvent::Exited {
            key: spec.key,
            code: status.code(),
        },
        Err(err) => LaunchEvent::Failed(format!("could not run {}: {err}", spec.program)),
    };
    let _ = tx.send(Msg::Launch(event));
    Ok(())
}

fn spawn_signal_handler(tx: UnboundedSender<Msg>) -> Result<()> {
    let mut term = signal(SignalKind::terminate())?;
    let mut hup = signal(SignalKind::hangup())?;
    // In raw mode Ctrl-C arrives as a key, not a signal. SIGINT only shows up
    // while Claude runs in the foreground with the terminal in cooked mode,
    // and must not kill Kanso then. Listening replaces the default "terminate"
    // disposition; child processes still get the default after exec.
    let mut int = signal(SignalKind::interrupt())?;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = term.recv() => break,
                _ = hup.recv() => break,
                _ = int.recv() => continue,
            }
        }
        let _ = tx.send(Msg::Quit);
    });
    Ok(())
}

/// Omarchy rewrites the theme's `colors.toml` on every theme switch; a stat
/// every few seconds notices that without depending on inotify.
fn spawn_theme_poll(tx: UnboundedSender<Msg>) {
    tokio::spawn(async move {
        let mut last = ui::theme::omarchy_fingerprint();
        let mut every = tokio::time::interval(THEME_POLL);
        loop {
            every.tick().await;
            let now = ui::theme::omarchy_fingerprint();
            if now == last {
                continue;
            }
            last = now;
            let theme = ui::theme::load_omarchy().unwrap_or(ui::theme::Theme::TERMINAL);
            if tx.send(Msg::Theme(theme)).is_err() {
                return;
            }
        }
    });
}

fn spawn_tmux_poll(tx: UnboundedSender<Msg>) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(TMUX_POLL);
        loop {
            every.tick().await;
            if let Some(live) = tmux::live_targets().await
                && tx.send(Msg::TmuxLive(live)).is_err()
            {
                return;
            }
        }
    });
}
