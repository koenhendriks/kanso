mod chat;
pub(crate) mod claude_task;
pub mod claude_view;
pub mod cmd;
pub mod colleague;
mod comment;
pub(crate) mod create;
pub mod dashboard;
pub mod history;
mod ignore;
pub mod keymap;
mod launch;
pub mod mail_view;
mod menu;
pub mod msg;
pub mod notifications_view;
pub mod outlook_view;
pub mod palette;
mod review;
pub mod sentry_view;
pub mod settings;
pub mod share;
pub mod slack_view;
pub mod state;
pub mod summary;
pub mod textarea;
pub mod thread;
pub mod update;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use color_eyre::eyre::{Context, Result};
use ratatui::DefaultTerminal;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::{Instant, sleep_until};

use crate::claude::{self, tmux};
use crate::config::{ClaudeConfig, Config, OthersConfig, ScopeConfig, ThemeConfig};
use crate::domain::Scope;
use crate::gitlab::{self, GitlabClient};
use crate::jira::JiraClient;
use crate::paths::Paths;
use crate::store::Store;
use crate::term::{input::InputTask, tui};
use crate::{sync, ui};
use cmd::{Cmd, Executor};
use msg::Msg;
use state::State;

const FRAME: Duration = Duration::from_millis(16);
const SPINNER_TICK: Duration = Duration::from_millis(120);
const TMUX_POLL: Duration = Duration::from_secs(3);
const SLACK_TICK: Duration = Duration::from_secs(5);
/// Every how many tmux polls the running Claude processes are looked at.
const PROCESS_SCAN_EVERY: u64 = 3;
const THEME_POLL: Duration = Duration::from_secs(2);

/// How `run` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Quit,
    Restart,
}

pub async fn run(config: Config, paths: &Paths) -> Result<Exit> {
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
    if store.is_none() {
        state.notice = Some(state::Notice::error(
            "No cache database (is another Kanso holding it?): ignored items and Claude sessions are not saved now",
        ));
    }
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
    state.claude_view.others = match config.ui.other_claude_sessions {
        OthersConfig::Folded => state::Others::Folded,
        OthersConfig::Open => state::Others::Open,
        OthersConfig::Hidden => state::Others::Hidden,
    };
    state.backlog_name = config.jira.backlog_sprint();
    state.claude_models = config.claude.models.clone();
    if let Some(store) = &store {
        match store.load_lane_prefs().await {
            Ok(prefs) => {
                state.gitlab.by_project = prefs.mrs_by_project;
                if prefs.outlook_agenda {
                    state.outlook_view.layout = state::OutlookLayout::Agenda;
                }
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
        match store.load_value(cmd::RECENTS_KEY).await {
            Ok(recents) => state.palette_recents = recents.unwrap_or_default(),
            // Recents from an older Kanso may not read; they are only a convenience.
            Err(err) => tracing::debug!(%err, "palette recents not read"),
        }
        match store.load_ignored().await {
            Ok(list) => list
                .into_iter()
                .for_each(|ignored| state.set_ignored(ignored)),
            Err(err) => tracing::warn!(%err, "could not load ignored items"),
        }
        match store.load_sessions().await {
            Ok(sessions) => {
                state.sessions = sessions.into_iter().collect();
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
    let (slack, slack_stale) = start_slack(&config, store.as_ref(), &mut state).await;
    if slack.is_some() {
        spawn_slack_tick(tx.clone());
    }
    let outlook = start_outlook(&config, store.as_ref(), &mut state).await;
    if outlook.is_some() {
        spawn_outlook_tick(tx.clone(), config.sync.outlook_interval_secs);
    }
    load_sent(store.as_ref(), &mut state).await;
    if config.summary.enabled {
        start_summary(store.as_ref(), &mut state).await;
        spawn_summary_tick(tx.clone());
    }
    let sentry = start_sentry(&config, store.as_ref(), &mut state).await;
    if sentry.is_some() {
        spawn_sentry_tick(tx.clone(), config.sync.sentry_interval_secs);
    }
    let mail = start_mail(&config, store.as_ref(), &mut state).await;
    if mail.is_some() {
        spawn_mail_tick(tx.clone(), config.sync.mail_interval_secs);
    }
    spawn_signal_handler(tx.clone())?;
    if let Err(err) = crate::autostart::sync(config.ui.start_at_login) {
        tracing::warn!(%err, "could not update the autostart entry");
    }
    // Only the Kanso in its own session: one icon, for the one that a
    // terminal can be brought to.
    if config.ui.tray && crate::singleton::inside() {
        state.quit_to_tray = crate::tray::spawn(tx.clone()).await && config.ui.quit_to_tray;
    }
    // Kanso's own tmux server runs the Claude sessions, in tmux or not.
    spawn_tmux_poll(
        tx.clone(),
        config.ui.other_claude_sessions != OthersConfig::Hidden,
    );
    if let Some(skill) = crate::mail::cli::skill_path() {
        match crate::mail::cli::refresh_skill(&skill) {
            Ok(true) => tracing::info!(path = %skill.display(), "kanso-mail skill updated"),
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(path = %skill.display(), %err, "could not update the kanso-mail skill");
            }
        }
    }
    let tmux_config = paths.tmux_config();
    if let Err(err) = tmux::write_config(&tmux_config) {
        tracing::warn!(path = %tmux_config.display(), %err, "could not write the tmux config for Claude sessions");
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
        claude_index: paths.claude_index(),
        tx: tx.clone(),
        launch_task: None,
        gitlab,
        slack,
        outlook,
        sentry,
        mail,
        jira: client,
        referenced_mrs,
        chats: HashMap::new(),
        tmux_config,
        sounds: crate::sound::Sounds::new(&paths.config, &paths.cache_dir),
        notified: Default::default(),
        embedded: None,
        term_size: (80, 24),
        palette_search: None,
        colleague_search: None,
    };

    if slack_stale {
        exec.run(Cmd::SlackDirectory);
    }

    let (mut terminal, _guard) = tui::init()?;
    ui::images::init();
    exec.resize_term(ui::claude::terminal_size(terminal.size()?));
    let mut input = Some(InputTask::start(tx.clone()));
    let mut spinner = tokio::time::interval(SPINNER_TICK);
    let mut next_draw = Instant::now();
    let mut suspend_asked = false;
    let mut mouse_on = false;

    // Every exit, errors included, goes through tui::shutdown below.
    let result: Result<()> = async {
        loop {
            if std::mem::take(&mut suspend_asked) {
                suspend(&mut terminal, &mut input, &tx).await?;
                // The terminal was the shell's meanwhile.
                ui::images::forget();
                state.dirty = true;
                // `restore` turned mouse reporting off; re-enable it below if
                // the Claude session still has the keys.
                mouse_on = false;
            }
            // Capture the mouse only while the embedded Claude session has the
            // keys, so its wheel scrolls; off everywhere else, so the terminal
            // keeps its own text selection and link clicking.
            let want = matches!(
                state.focus(),
                state::Focus::Claude(state::ClaudeFocus::Session)
            );
            if want != mouse_on {
                tui::set_mouse(want);
                crate::singleton::set_mouse(want);
                mouse_on = want;
            }
            if state.dirty && Instant::now() >= next_draw {
                let mut drawn = ui::Drawn::default();
                // Links go in last: test snapshots of ui::view stay
                // free of escape codes.
                terminal.draw(|frame| {
                    drawn = ui::view(frame, &state);
                    ui::links::apply(frame.buffer_mut());
                })?;
                state.dirty = false;
                handle(&mut state, Msg::Drawn(drawn), &mut exec, &mut suspend_asked);
                next_draw = Instant::now() + FRAME;
                // The shown Claude session follows the terminal's size.
                exec.resize_term(ui::claude::terminal_size(terminal.size()?));
            }

            tokio::select! {
                Some(msg) = rx.recv() => {
                    handle(&mut state, msg, &mut exec, &mut suspend_asked);
                    // Drain whatever else is queued so a burst becomes one draw.
                    while let Ok(msg) = rx.try_recv() {
                        handle(&mut state, msg, &mut exec, &mut suspend_asked);
                    }
                }
                _ = spinner.tick(), if state.animating() => {
                    handle(&mut state, Msg::Tick, &mut exec, &mut suspend_asked);
                }
                _ = sleep_until(next_draw), if state.dirty => {}
            }

            if state.quit && state.quit_to_tray && !state.restart {
                state.quit = false;
                tracing::info!("hidden to the tray, left running in its tmux session");
                crate::singleton::detach();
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
    result.map(|()| {
        if state.restart {
            Exit::Restart
        } else {
            Exit::Quit
        }
    })
}

/// How long the cached Slack directory is used before it is fetched again.
const SLACK_DIRECTORY_AGE: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// The Slack client, with the cached directory, recents and sends put in
/// `state`; and whether the directory should be fetched now.
async fn start_slack(
    config: &Config,
    store: Option<&Store>,
    state: &mut State,
) -> (Option<crate::slack::SlackClient>, bool) {
    let client = match crate::slack::client(&config.slack) {
        Ok(Some(client)) => client,
        Ok(None) => return (None, false),
        Err(err) => {
            tracing::warn!(%err, "Slack is set up, but its login could not be read");
            state.slack = state::Slack::Broken(err);
            return (None, false);
        }
    };
    let mut on = state::SlackOn::new(state::Loadable::Loading);
    on.groups = config.slack.groups.clone();
    if let Some(store) = store {
        match store
            .load_value::<Vec<state::SlackSection>>(cmd::SLACK_FOLDS_KEY)
            .await
        {
            Ok(folded) => on.folded = folded.unwrap_or_default().into_iter().collect(),
            Err(err) => tracing::debug!(%err, "folded Slack sections not read"),
        }
        match store
            .load_value::<crate::domain::slack::Directory>(cmd::SLACK_DIRECTORY_KEY)
            .await
        {
            Ok(Some(directory)) => on.directory = state::Loadable::Ready(directory),
            Ok(None) => {}
            Err(err) => tracing::debug!(%err, "cached Slack directory not read"),
        }
        match store.load_value(cmd::SLACK_RECENTS_KEY).await {
            Ok(recents) => on.recents = recents.unwrap_or_default(),
            Err(err) => tracing::debug!(%err, "Slack recents not read"),
        }
        match store.load_value(cmd::SLACK_SHARES_KEY).await {
            Ok(shares) => on.shares = shares.unwrap_or_default(),
            Err(err) => tracing::warn!(%err, "could not read what was sent to Slack"),
        }
    }
    let stale = match &on.directory {
        state::Loadable::Ready(directory) => {
            directory.team_id.is_empty()
                || directory.fetched.is_none_or(|at| {
                    jiff::Timestamp::now().duration_since(at) > SLACK_DIRECTORY_AGE
                })
        }
        _ => true,
    };
    state.slack = state::Slack::On(Box::new(on));
    (Some(client), stale)
}

/// Builds the Outlook client and seeds the view at this week, with the week
/// cached last time when it is still this one; `None` when Outlook is off,
/// with `state.outlook` left `Off` or set `Broken`. The fetch happens on entry
/// (`outlook_view::shown`), not here.
async fn start_outlook(
    config: &Config,
    store: Option<&Store>,
    state: &mut State,
) -> Option<crate::outlook::OutlookClient> {
    let client = match crate::outlook::client(&config.outlook, &config.mail) {
        Ok(Some(client)) => client,
        Ok(None) => return None,
        Err(err) => {
            tracing::warn!(%err, "Outlook is set up, but its feed could not be read");
            state.outlook = state::Outlook::Broken(err);
            return None;
        }
    };
    let mut on = state::OutlookOn::new(outlook_view::this_week());
    on.me = client.exchange_user().map(str::to_owned);
    on.remind = jiff::SignedDuration::from_mins(
        i64::try_from(config.outlook.remind_minutes).unwrap_or(i64::MAX / 60_000),
    );
    if let Some(store) = store {
        match store
            .load_value::<crate::domain::outlook::OutlookWeek>(cmd::OUTLOOK_WEEK_KEY)
            .await
        {
            Ok(Some(week)) if week.start == on.week_start => {
                on.weeks.insert(week.start, state::Loadable::Ready(week));
            }
            Ok(_) => {}
            Err(err) => tracing::debug!(%err, "cached Outlook week not read"),
        }
    }
    state.outlook = state::Outlook::On(Box::new(on));
    Some(client)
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

fn handle(state: &mut State, msg: Msg, exec: &mut Executor, suspend_asked: &mut bool) {
    // The theme lives outside State (see ui::theme), so it is applied here.
    if let Msg::Theme(theme) = msg {
        ui::theme::set(theme);
        state.dirty = true;
        return;
    }
    for cmd in update::update(state, msg) {
        match cmd {
            Cmd::Suspend => *suspend_asked = true,
            cmd => exec.run(cmd),
        }
    }
}

/// Stops Kanso like a shell job. In raw mode `Ctrl-z` is a key, not a
/// signal, so Kanso gives the terminal back and stops itself; `fg`
/// continues right after `raise`, where the terminal is taken back.
async fn suspend(
    terminal: &mut DefaultTerminal,
    input: &mut Option<InputTask>,
    tx: &UnboundedSender<Msg>,
) -> Result<()> {
    // In Kanso's own tmux session the terminal goes back to the shell and
    // Kanso keeps running, so `kanso` finds it again. Stopping it would
    // also stop it mid-write, holding the cache database locked.
    if crate::singleton::inside() {
        tracing::info!("left running in its tmux session");
        crate::singleton::detach();
        return Ok(());
    }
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

fn spawn_signal_handler(tx: UnboundedSender<Msg>) -> Result<()> {
    let mut term = signal(SignalKind::terminate())?;
    let mut hup = signal(SignalKind::hangup())?;
    // In raw mode Ctrl-C arrives as a key, not a signal. SIGINT only shows up
    // while Claude runs in the foreground with the terminal in cooked mode,
    // and must not kill Kanso then. Listening replaces the default "terminate"
    // disposition; child processes still get the default after exec.
    let mut int = signal(SignalKind::interrupt())?;
    // `kanso back` and `kanso forward`, for a mouse's side buttons.
    let mut usr1 = signal(SignalKind::user_defined1())?;
    let mut usr2 = signal(SignalKind::user_defined2())?;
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
                _ = usr1.recv() => {
                    let _ = tx.send(Msg::Navigate(-1));
                }
                _ = usr2.recv() => {
                    let _ = tx.send(Msg::Navigate(1));
                }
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

/// The Slack view polls what it shows on these ticks; `slack_view::event`
/// decides what each one fetches.
fn spawn_slack_tick(tx: UnboundedSender<Msg>) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SLACK_TICK);
        loop {
            every.tick().await;
            if tx.send(Msg::Slack(msg::SlackEvent::Tick)).is_err() {
                return;
            }
        }
    });
}

/// Builds the Sentry client and seeds the view with the list cached last
/// run; `None` when Sentry is turned off. The first tick lists anew.
async fn start_sentry(
    config: &Config,
    store: Option<&Store>,
    state: &mut State,
) -> Option<crate::sentry::SentryClient> {
    let client = match crate::sentry::client(&config.sentry) {
        Ok(client) => client?,
        Err(err) => {
            tracing::warn!(%err, "Sentry is on, but its CLI cannot run");
            state.sentry = state::Sentry::Broken(err);
            return None;
        }
    };
    let mut on = state::SentryOn::new();
    if let Some(store) = store {
        match store
            .load_value::<crate::domain::sentry::SentryList>(cmd::SENTRY_KEY)
            .await
        {
            Ok(Some(list)) => {
                on.issues = state::Loadable::Ready(list.issues);
                on.at = Some(list.at);
            }
            Ok(None) => {}
            Err(err) => tracing::debug!(%err, "cached Sentry issues not read"),
        }
    }
    state.sentry = state::Sentry::On(Box::new(on));
    Some(client)
}

async fn start_mail(
    config: &Config,
    store: Option<&Store>,
    state: &mut State,
) -> Option<crate::mail::MailClient> {
    let client = match crate::mail::client(&config.mail) {
        Ok(client) => client?,
        Err(err) => {
            tracing::warn!(%err, "mail is signed in, but its client cannot be made");
            state.mail = state::Mail::Broken(err);
            return None;
        }
    };
    let mut on = state::MailOn::new(config.mail.user.clone());
    on.remote_images = config.mail.remote_images;
    match crate::mail::workspace::prepare() {
        Ok(dir) => on.workspace = Some(dir),
        Err(err) => tracing::warn!(%err, "no folder for Claude to work on mail in"),
    }
    if let Some(store) = store {
        match store
            .load_value::<crate::domain::mail::MailList>(cmd::MAIL_KEY)
            .await
        {
            Ok(Some(list)) => {
                on.messages = state::Loadable::Ready(list.messages);
                on.at = Some(list.at);
            }
            Ok(None) => {}
            Err(err) => tracing::debug!(%err, "cached mail not read"),
        }
    }
    state.mail = state::Mail::On(Box::new(on));
    Some(client)
}

/// The inbox is listed again on these ticks, whatever view shows, so the
/// view opens on recent mail.
fn spawn_mail_tick(tx: UnboundedSender<Msg>, interval_secs: u64) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(interval_secs.max(30)));
        loop {
            every.tick().await;
            if tx.send(Msg::Mail(msg::MailEvent::Tick)).is_err() {
                return;
            }
        }
    });
}

/// Listing runs the CLI for seconds, so it is polled in minutes.
fn spawn_sentry_tick(tx: UnboundedSender<Msg>, interval_secs: u64) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(interval_secs.max(60)));
        loop {
            every.tick().await;
            if tx.send(Msg::Sentry(msg::SentryEvent::Tick)).is_err() {
                return;
            }
        }
    });
}

/// The Outlook view refetches the shown week on these ticks; a calendar
/// changes slowly, so the interval is in minutes, not seconds. A second
/// ticker marks each minute, for the line showing the present.
/// The daily summary, with the last one written shown until today's is.
/// The notifications shown before, for the Notifications view; without a
/// record of when it was opened, all of them count as seen.
async fn load_sent(store: Option<&Store>, state: &mut State) {
    let Some(store) = store else {
        return;
    };
    let view = &mut state.notifications;
    match store.load_sent().await {
        Ok(sent) => view.sent = sent,
        Err(err) => tracing::warn!(%err, "the notifications shown before were not read"),
    }
    view.seen = match store
        .load_value::<jiff::Timestamp>(self::notifications_view::SEEN_KEY)
        .await
    {
        Ok(Some(seen)) => Some(seen),
        Ok(None) => view.sent.first().map(|sent| sent.at),
        Err(err) => {
            tracing::debug!(%err, "when the notifications were seen is not read");
            view.sent.first().map(|sent| sent.at)
        }
    };
    tracing::debug!(count = view.sent.len(), "notifications shown before loaded");
}

async fn start_summary(store: Option<&Store>, state: &mut State) {
    let mut on = state::SummaryOn {
        folded: state.lane_prefs.summary_folded,
        ..Default::default()
    };
    if let Some(store) = store {
        match store
            .load_value::<crate::domain::summary::DailySummary>(cmd::SUMMARY_KEY)
            .await
        {
            Ok(shown) => on.shown = shown,
            Err(err) => tracing::debug!(%err, "cached daily summary not read"),
        }
    }
    state.summary = state::Summary::On(Box::new(on));
}

fn spawn_summary_tick(tx: UnboundedSender<Msg>) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(30));
        every.tick().await;
        loop {
            every.tick().await;
            if tx.send(Msg::Summary(msg::SummaryEvent::Tick)).is_err() {
                return;
            }
        }
    });
}

fn spawn_outlook_tick(tx: UnboundedSender<Msg>, interval_secs: u64) {
    let minute_tx = tx.clone();
    tokio::spawn(async move {
        // The first tick fires at once: the Dashboard and the reminders need
        // this week without the view having been opened.
        let mut every = tokio::time::interval(Duration::from_secs(interval_secs.max(30)));
        loop {
            every.tick().await;
            if tx.send(Msg::Outlook(msg::OutlookEvent::Tick)).is_err() {
                return;
            }
        }
    });
    tokio::spawn(async move {
        loop {
            // On the minute, so the clock by the line turns with the real one.
            let into = jiff::Timestamp::now().as_millisecond().rem_euclid(60_000);
            tokio::time::sleep(Duration::from_millis((60_000 - into) as u64)).await;
            if minute_tx
                .send(Msg::Outlook(msg::OutlookEvent::Minute))
                .is_err()
            {
                return;
            }
        }
    });
}

/// Which tmux sessions and windows exist, every few seconds, and, unless
/// `scan` is off, the Claude Code processes running, a little less often.
fn spawn_tmux_poll(tx: UnboundedSender<Msg>, scan: bool) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(TMUX_POLL);
        for tick in 0u64.. {
            every.tick().await;
            if let Some(live) = tmux::live_targets().await
                && tx.send(Msg::TmuxLive(live)).is_err()
            {
                return;
            }
            if scan && tick % PROCESS_SCAN_EVERY == 0 {
                let found = tokio::task::spawn_blocking(claude::processes::scan)
                    .await
                    .unwrap_or_default();
                if tx.send(Msg::ClaudeProcesses(found)).is_err() {
                    return;
                }
            }
        }
    });
}
