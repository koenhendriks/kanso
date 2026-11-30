mod chat;
pub(crate) mod claude_task;
pub mod cmd;
pub mod dashboard;
mod ignore;
pub mod keymap;
mod launch;
mod menu;
pub mod msg;
mod settings;
pub mod state;
pub mod textarea;
pub mod thread;
pub mod update;

use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use color_eyre::eyre::{Context, Result};
use ratatui::DefaultTerminal;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::{Instant, sleep_until};

use crate::claude::launch::LaunchSpec;
use crate::claude::{self, tmux};
use crate::config::{ClaudeConfig, Config, ScopeConfig, ThemeConfig};
use crate::domain::Scope;
use crate::gitlab::{self, GitlabClient};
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
    state.view = state::View::Dashboard;
    state.repos = config.repos.clone();
    // Checked with the rest of the config when it was loaded.
    state.keymap = keymap::Keymap::new(&config.keys).unwrap_or_default();
    ui::glyphs::set_ascii(config.ui.ascii);
    // Before prompt files, the ticket prompt was `claude.initial_prompt`.
    let seed = Some(config.claude.initial_prompt.as_str())
        .filter(|prompt| *prompt != ClaudeConfig::default().initial_prompt);
    if let Err(err) = claude::prompt::write_defaults(&claude::prompt::dir(&paths.config), seed) {
        tracing::warn!(%err, "could not write the default Claude prompts");
    }
    state.team = config.jira.team().map(str::to_owned);
    state.backlog_name = config.jira.backlog_sprint();
    if let Some(store) = &store {
        match store.load_lane_prefs().await {
            Ok(prefs) => {
                state.gitlab.by_project = prefs.mrs_by_project;
                state.lane_prefs = prefs;
            }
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
        match store.load_ignored().await {
            Ok(list) => list
                .into_iter()
                .for_each(|ignored| state.set_ignored(ignored)),
            Err(err) => tracing::warn!(%err, "could not load ignored items"),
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
        client.clone(),
        config.jira.clone(),
        Duration::from_secs(config.sync.jira_interval_secs),
        refresh.clone(),
        tx.clone(),
    );
    let mut refreshers = vec![refresh];
    let mut referenced_mrs = None;
    let gitlab = match gitlab_client(&config) {
        Ok(client) => client,
        Err(err) => {
            state.gitlab.sync.error = Some(err);
            None
        }
    };
    if let Some(client) = &gitlab {
        state.gitlab.enabled = true;
        if let Some(store) = &store {
            match store.load_gitlab().await {
                Ok(Some((snapshot, at))) => {
                    state.apply_gitlab(snapshot);
                    state.gitlab.sync.last_ok = Some(at);
                    state.gitlab.sync.from_cache = true;
                }
                Ok(None) => {}
                Err(err) => tracing::warn!(%err, "ignoring unreadable GitLab cache"),
            }
        }
        let gitlab_refresh = Arc::new(Notify::new());
        let (referenced_tx, referenced_rx) = watch::channel(state.gitlab.jira_referenced());
        referenced_mrs = Some(referenced_tx);
        let repo_projects = repo_projects(&config, client.host()).await;
        let mut projects = config.gitlab.projects.clone();
        for project in repo_projects.keys() {
            if !projects.contains(project) {
                projects.push(project.clone());
            }
        }
        state.repo_projects = repo_projects;
        sync::spawn_gitlab(
            client.clone(),
            projects,
            referenced_rx,
            (
                Duration::from_secs(config.sync.gitlab_interval_secs),
                Duration::from_secs(config.sync.gitlab_active_interval_secs),
            ),
            gitlab_refresh.clone(),
            tx.clone(),
        );
        refreshers.push(gitlab_refresh);
    }
    spawn_signal_handler(tx.clone())?;
    if tmux::in_tmux() {
        spawn_tmux_poll(tx.clone());
    }
    if config.ui.theme == ThemeConfig::Auto {
        spawn_theme_poll(tx.clone());
    }
    let mut exec = Executor {
        store,
        refresh: refreshers,
        config: config.clone(),
        config_path: paths.config.clone(),
        sessions_dir: paths.sessions_dir(),
        prompts_dir: claude::prompt::dir(&paths.config),
        tx: tx.clone(),
        launch_task: None,
        gitlab,
        jira: client,
        referenced_mrs,
        chats: HashMap::new(),
    };

    let (mut terminal, _guard) = tui::init()?;
    ui::images::init();
    let mut input = Some(InputTask::start(tx.clone()));
    let mut spinner = tokio::time::interval(SPINNER_TICK);
    let mut next_draw = Instant::now();
    let mut foreground: Option<Foreground> = None;

    // Every exit, errors included, goes through tui::shutdown below.
    let result: Result<()> = async {
        loop {
            if let Some(away) = foreground.take() {
                match away {
                    Foreground::Claude(spec) => {
                        run_foreground(&mut terminal, &mut input, *spec, &tx).await?;
                    }
                    Foreground::Suspend => suspend(&mut terminal, &mut input, &tx).await?,
                }
                // The terminal was someone else's meanwhile.
                ui::images::forget();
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
        Ok(())
    }
    .await;

    if let Some(input) = input {
        input.stop().await;
    }
    jira_sync.abort();
    tui::shutdown(terminal);
    result
}

/// `Ok(None)` when GitLab is not configured; `Err` when it is but the token
/// cannot be read, which the status bar then shows.
fn gitlab_client(config: &Config) -> Result<Option<GitlabClient>, String> {
    if !config.gitlab.enabled() {
        return Ok(None);
    }
    let token = config
        .gitlab
        .token
        .as_ref()
        .map(|t| t.resolve())
        .transpose()
        .map_err(|e| format!("GitLab token: {e}"))?
        .ok_or("GitLab token is not set")?;
    GitlabClient::new(config.gitlab.host.trim(), token)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// The GitLab project behind each configured repo's `origin` remote, when
/// it lives on this GitLab, mapped to the repo's name.
async fn repo_projects(config: &Config, host: &str) -> HashMap<String, String> {
    let mut projects = HashMap::new();
    for repo in &config.repos {
        let output = tokio::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["remote", "get-url", "origin"])
            .stdin(std::process::Stdio::null())
            .output()
            .await;
        let output = match output {
            Ok(output) if output.status.success() => output,
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                tracing::warn!(repo = %repo.name, stderr = %stderr.trim(), "no origin remote; its merge requests are not watched");
                continue;
            }
            Err(err) => {
                tracing::warn!(repo = %repo.name, %err, "could not run git");
                continue;
            }
        };
        let remote = String::from_utf8_lossy(&output.stdout);
        match gitlab::project_from_remote(&remote, host) {
            Some(project) => {
                tracing::debug!(repo = %repo.name, %project, "repo checks out a GitLab project");
                projects.entry(project).or_insert_with(|| repo.name.clone());
            }
            None => tracing::info!(
                repo = %repo.name,
                remote = %remote.trim(),
                "origin is not on this GitLab; its merge requests are not watched"
            ),
        }
    }
    projects
}

fn handle(state: &mut State, msg: Msg, exec: &mut Executor, foreground: &mut Option<Foreground>) {
    // The theme lives outside State (see ui::theme), so it is applied here.
    if let Msg::Theme(theme) = msg {
        ui::theme::set(theme);
        state.dirty = true;
        return;
    }
    for cmd in update::update(state, msg) {
        match cmd {
            Cmd::RunForeground(spec) => *foreground = Some(Foreground::Claude(spec)),
            Cmd::Suspend => *foreground = Some(Foreground::Suspend),
            cmd => exec.run(cmd),
        }
    }
}

/// What the app loop hands the terminal to, outside the TUI.
enum Foreground {
    Claude(Box<LaunchSpec>),
    /// `Ctrl-z`: back to the shell until `fg`.
    Suspend,
}

/// Stops Kanso like a shell job. In raw mode `Ctrl-z` is a key, not a
/// signal, so Kanso gives the terminal back and stops itself; `fg`
/// continues right after `raise`, where the terminal is taken back.
async fn suspend(
    terminal: &mut DefaultTerminal,
    input: &mut Option<InputTask>,
    tx: &UnboundedSender<Msg>,
) -> Result<()> {
    if !started_from_shell() {
        let _ = tx.send(Msg::Error(
            "Ctrl-z needs a shell to come back to with fg; Kanso was not started from one".into(),
        ));
        return Ok(());
    }
    if let Some(task) = input.take() {
        task.stop().await;
    }
    tui::restore()?;
    tracing::info!("suspended");
    // SAFETY: raise only sends a signal to this process.
    unsafe {
        libc::raise(libc::SIGTSTP);
    }
    tracing::info!("resumed");
    tui::enter()?;
    terminal.clear()?;
    *input = Some(InputTask::start(tx.clone()));
    Ok(())
}

/// Whether the parent process is a shell with job control. Started any
/// other way (as a tmux window's command, from a launcher) a stopped Kanso
/// would have nobody to continue it.
fn started_from_shell() -> bool {
    const SHELLS: [&str; 12] = [
        "bash", "zsh", "fish", "sh", "dash", "ksh", "mksh", "nu", "xonsh", "elvish", "tcsh", "csh",
    ];
    if !cfg!(target_os = "linux") {
        return true;
    }
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() };
    std::fs::read_to_string(format!("/proc/{parent}/comm"))
        .is_ok_and(|name| SHELLS.contains(&name.trim().trim_start_matches('-')))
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
    tracing::info!(key = %spec.key, cwd = %spec.cwd.display(), "Claude started in the foreground");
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
        Ok(status) => {
            tracing::info!(key = %spec.key, code = ?status.code(), "Claude exited");
            LaunchEvent::Exited {
                key: spec.key,
                code: status.code(),
            }
        }
        Err(err) => {
            tracing::warn!(key = %spec.key, program = %spec.program, %err, "could not run Claude");
            LaunchEvent::Failed(format!("could not run {}: {err}", spec.program))
        }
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
                _ = term.recv() => {
                    tracing::info!("SIGTERM, quitting");
                    break;
                }
                _ = hup.recv() => {
                    // The terminal closed. Detach right away: the app loop may
                    // still draw before it sees the quit message.
                    tui::detach();
                    tracing::info!("SIGHUP, the terminal closed; quitting");
                    break;
                }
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
            let theme = ui::theme::load_omarchy().unwrap_or_else(|| {
                tracing::info!("the Omarchy theme is gone or unreadable; using terminal colors");
                ui::theme::Theme::TERMINAL
            });
            tracing::debug!("Omarchy theme changed");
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
