//! First-run (and missing-config) setup, shown before the board.
//!
//! Asks only for what the config lacks, tests the Jira credentials, lets the
//! user pick a board from the list Jira returns, and writes each completed
//! step to the config file straight away so quitting halfway keeps progress.

mod gitlab;
mod slack;
mod view;

use std::time::Duration;

use color_eyre::eyre::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc::{self, UnboundedSender};
use tui_input::Input;

use crate::app::msg::Msg;
use crate::config::{self, ConfigDoc, Missing, SecretSource};
use crate::jira::JiraClient;
use crate::jira::dto::Board;
use crate::paths::{check_repo_dir, complete_dir, repo_name};
use crate::term::{input::InputTask, tui};
use crate::ui;
use gitlab::{GITLAB_FIELDS, GitlabField, GitlabForm};
use slack::{SLACK_FIELDS, SlackForm};

const TOKEN_ENV: &str = "KANSO_JIRA_TOKEN";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Connect,
    Board,
    Team,
    Backlog,
    Repo,
    Gitlab,
    Slack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Host,
    Email,
    Storage,
    Secret,
}

const FIELDS: [Field; 4] = [Field::Host, Field::Email, Field::Storage, Field::Secret];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Storage {
    Config,
    /// The system keyring; the config only names the entry.
    Keyring,
    Command,
    Env,
}

impl Storage {
    const ORDER: [Self; 4] = [Self::Config, Self::Keyring, Self::Command, Self::Env];

    fn cycle(self, forward: bool) -> Self {
        let at = Self::ORDER.iter().position(|s| *s == self).unwrap_or(0);
        let next = if forward {
            (at + 1) % Self::ORDER.len()
        } else {
            (at + Self::ORDER.len() - 1) % Self::ORDER.len()
        };
        Self::ORDER[next]
    }

    /// The field holds the token itself, so it is masked.
    fn holds_the_token(self) -> bool {
        matches!(self, Self::Config | Self::Keyring)
    }
}

/// Keyring entries for the tokens the wizard stores there.
use crate::config::{
    GITLAB_KEYRING_ENTRY, JIRA_KEYRING_ENTRY, SLACK_COOKIE_KEYRING_ENTRY, SLACK_TOKEN_KEYRING_ENTRY,
};

struct ConnectForm {
    host: Input,
    email: Input,
    storage: Storage,
    secret: Input,
    focus: Field,
    error: Option<String>,
    /// Board id found in a pasted board URL, preselected in the next step.
    board_hint: Option<u64>,
}

struct BoardPicker {
    all: Vec<Board>,
    filter: Input,
    cursor: usize,
    loading: bool,
    error: Option<String>,
}

impl BoardPicker {
    fn filtered(&self) -> Vec<&Board> {
        let needle = self.filter.value().to_lowercase();
        self.all
            .iter()
            .filter(|b| {
                needle.is_empty()
                    || b.name.to_lowercase().contains(&needle)
                    || b.id.to_string() == needle
                    || b.location
                        .as_ref()
                        .and_then(|l| l.project_key.as_deref())
                        .is_some_and(|k| k.to_lowercase().contains(&needle))
            })
            .collect()
    }
}

struct TeamForm {
    input: Input,
    board_id: Option<u64>,
    /// Names of the chosen board's active sprints, to show what will match.
    sprints: Vec<String>,
    loading: bool,
    error: Option<String>,
}

impl TeamForm {
    fn matches(&self) -> Vec<&str> {
        let team = self.input.value().trim();
        if team.is_empty() {
            return vec![];
        }
        let team = team.to_lowercase();
        self.sprints
            .iter()
            .filter(|s| s.to_lowercase().contains(&team))
            .map(String::as_str)
            .collect()
    }
}

struct BacklogPicker {
    /// Inactive sprints of the board; the list shows "no backlog" first.
    sprints: Vec<String>,
    cursor: usize,
    loading: bool,
    error: Option<String>,
}

impl BacklogPicker {
    /// Index into the displayed list ("no backlog" + sprints) that best fits
    /// the team: "<team> Backlog", else any sprint with the team and
    /// "backlog" in its name, else "no backlog".
    fn suggestion(&self, team: &str) -> usize {
        let team = team.trim().to_lowercase();
        if team.is_empty() {
            return 0;
        }
        let exact = format!("{team} backlog");
        let lower: Vec<String> = self
            .sprints
            .iter()
            .map(|s| s.trim().to_lowercase())
            .collect();
        lower
            .iter()
            .position(|s| *s == exact)
            .or_else(|| {
                lower
                    .iter()
                    .position(|s| s.contains(&team) && s.contains("backlog"))
            })
            .map_or(0, |i| i + 1)
    }
}

struct RepoForm {
    path: Input,
    error: Option<String>,
}

enum Event {
    Connected(Result<(JiraClient, String), String>),
    Boards(Result<Vec<Board>, String>),
    Sprints(Result<Vec<String>, String>),
    GitlabConnected(Result<String, String>),
    /// Who and in which workspace.
    SlackConnected(Result<(String, String), String>),
    FutureSprints(Result<Vec<String>, String>),
}

enum Flow {
    Continue,
    Done,
    Quit,
}

struct Wizard {
    steps: Vec<Step>,
    step: Step,
    connect: ConnectForm,
    boards: BoardPicker,
    team: TeamForm,
    backlog: BacklogPicker,
    repo: RepoForm,
    gitlab: GitlabForm,
    slack: SlackForm,
    client: Option<JiraClient>,
    signed_in_as: Option<String>,
    busy: Option<&'static str>,
    spinner: usize,
}

pub async fn run(doc: &mut ConfigDoc, missing: Missing) -> Result<Outcome> {
    let mut wizard = Wizard::new(doc, &missing);
    let (event_tx, mut events) = mpsc::unbounded_channel();
    if wizard.step == Step::Board {
        wizard.load_boards(&event_tx);
    }

    let (mut terminal, _guard) = tui::init()?;
    let (key_tx, mut keys) = mpsc::unbounded_channel();
    let input = InputTask::start(key_tx);
    let mut tick = tokio::time::interval(Duration::from_millis(120));

    let outcome = loop {
        // A failed draw means the terminal is gone; stop like a quit so the
        // shutdown below still runs.
        if terminal.draw(|frame| view::render(frame, &wizard)).is_err() {
            break Outcome::Quit;
        }
        let flow = tokio::select! {
            Some(msg) = keys.recv() => match msg {
                Msg::Key(key) => wizard.key(key, doc, &event_tx),
                Msg::Paste(text) => {
                    wizard.paste(&text);
                    Flow::Continue
                }
                Msg::Quit => Flow::Quit,
                _ => Flow::Continue,
            },
            Some(event) = events.recv() => wizard.event(event, doc, &event_tx),
            _ = tick.tick(), if wizard.animating() => {
                wizard.spinner = wizard.spinner.wrapping_add(1);
                Flow::Continue
            }
        };
        match flow {
            Flow::Continue => {}
            Flow::Done => break Outcome::Completed,
            Flow::Quit => break Outcome::Quit,
        }
    };
    input.stop().await;
    tui::shutdown(terminal);
    Ok(outcome)
}

impl Wizard {
    fn new(doc: &ConfigDoc, missing: &Missing) -> Self {
        let existing = doc.secret("jira", "token");
        let env_token_set = std::env::var_os(TOKEN_ENV).is_some_and(|v| !v.is_empty());
        let (storage, secret) = match existing {
            Some(SecretSource::Plain(token)) => (Storage::Config, token),
            Some(source @ SecretSource::Keyring { .. }) => (
                Storage::Keyring,
                source
                    .resolve()
                    .map(|t| secrecy::ExposeSecret::expose_secret(&t).to_owned())
                    .unwrap_or_default(),
            ),
            Some(SecretSource::Cmd { cmd }) => (Storage::Command, cmd),
            Some(SecretSource::Env { env }) => (Storage::Env, env),
            None if env_token_set => (Storage::Env, TOKEN_ENV.to_owned()),
            None => (Storage::Config, String::new()),
        };
        let connect = ConnectForm {
            host: Input::new(doc.str("jira", "host").unwrap_or_default().to_owned()),
            email: Input::new(doc.str("jira", "email").unwrap_or_default().to_owned()),
            storage,
            secret: Input::new(secret),
            focus: Field::Host,
            error: missing
                .connection
                .clone()
                .filter(|_| doc.str("jira", "host").is_some()),
            board_hint: None,
        };

        // Without working credentials there is no client to list boards with,
        // so the connection step is needed whenever the board is.
        let client = if missing.connection.is_none() {
            client_from_doc(doc)
        } else {
            None
        };
        let mut steps = Vec::new();
        if missing.connection.is_some() || (missing.board && client.is_none()) {
            steps.push(Step::Connect);
        }
        if missing.board {
            steps.push(Step::Board);
            // Asked with the board on a fresh setup; kept out of the way
            // afterwards, since it is optional (an empty value is a choice).
            if doc.str("jira", "team").is_none() {
                steps.push(Step::Team);
            }
            if doc.str("jira", "backlog_sprint").is_none() {
                steps.push(Step::Backlog);
            }
        }
        if missing.repos {
            steps.push(Step::Repo);
        }
        if missing.gitlab {
            steps.push(Step::Gitlab);
        }
        if missing.slack {
            steps.push(Step::Slack);
        }

        let mut wizard = Self {
            step: steps.first().copied().unwrap_or(Step::Repo),
            steps,
            connect,
            boards: BoardPicker {
                all: vec![],
                filter: Input::default(),
                cursor: 0,
                loading: false,
                error: None,
            },
            team: TeamForm {
                input: Input::default(),
                board_id: None,
                sprints: vec![],
                loading: false,
                error: None,
            },
            backlog: BacklogPicker {
                sprints: vec![],
                cursor: 0,
                loading: false,
                error: None,
            },
            repo: RepoForm {
                path: Input::default(),
                error: None,
            },
            gitlab: GitlabForm::new(
                doc.str("gitlab", "host")
                    .map(str::to_owned)
                    .filter(|h| !h.is_empty())
                    .or_else(|| gitlab::guess_host(&doc.repo_paths()))
                    .unwrap_or_default(),
                missing.gitlab && gitlab::glab_installed(),
            ),
            slack: SlackForm::default(),
            client,
            signed_in_as: None,
            busy: None,
            spinner: 0,
        };
        wizard.connect.focus = wizard.first_empty_field().unwrap_or(Field::Host);
        wizard
    }

    fn animating(&self) -> bool {
        self.busy.is_some() || self.boards.loading || self.team.loading || self.backlog.loading
    }

    fn step_number(&self) -> (usize, usize) {
        let index = self.steps.iter().position(|s| *s == self.step).unwrap_or(0);
        (index + 1, self.steps.len())
    }

    fn first_empty_field(&self) -> Option<Field> {
        let c = &self.connect;
        [
            (Field::Host, &c.host),
            (Field::Email, &c.email),
            (Field::Secret, &c.secret),
        ]
        .into_iter()
        .find(|(_, input)| input.value().trim().is_empty())
        .map(|(field, _)| field)
    }

    fn key(&mut self, key: KeyEvent, doc: &mut ConfigDoc, tx: &UnboundedSender<Event>) -> Flow {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Flow::Quit;
        }
        if key.code == KeyCode::Esc {
            return self.back();
        }
        if self.busy.is_some() {
            return Flow::Continue;
        }
        match self.step {
            Step::Connect => self.connect_key(key, tx),
            Step::Board => self.board_key(key, doc, tx),
            Step::Team => self.team_key(key, doc, tx),
            Step::Backlog => self.backlog_key(key, doc, tx),
            Step::Repo => self.repo_key(key, doc, tx),
            Step::Gitlab => self.gitlab_key(key, doc, tx),
            Step::Slack => self.slack_key(key, doc, tx),
        }
    }

    fn paste(&mut self, text: &str) {
        if self.busy.is_some() {
            return;
        }
        let input = match self.step {
            Step::Connect => match self.connect.focus {
                Field::Host => &mut self.connect.host,
                Field::Email => &mut self.connect.email,
                Field::Secret => &mut self.connect.secret,
                Field::Storage => return,
            },
            Step::Board => {
                self.boards.cursor = 0;
                &mut self.boards.filter
            }
            Step::Team => &mut self.team.input,
            Step::Backlog => return,
            Step::Repo => {
                self.repo.error = None;
                &mut self.repo.path
            }
            Step::Gitlab => match self.gitlab.focus {
                GitlabField::Host => &mut self.gitlab.host,
                GitlabField::Secret => &mut self.gitlab.secret,
                GitlabField::Storage => return,
            },
            Step::Slack => {
                self.slack.error = None;
                self.slack.input()
            }
        };
        ui::input::paste(input, text);
    }

    fn back(&mut self) -> Flow {
        let index = self.steps.iter().position(|s| *s == self.step).unwrap_or(0);
        if index == 0 {
            return Flow::Quit;
        }
        self.busy = None;
        self.step = self.steps[index - 1];
        Flow::Continue
    }

    fn advance(&mut self, tx: &UnboundedSender<Event>) -> Flow {
        let index = self.steps.iter().position(|s| *s == self.step).unwrap_or(0);
        match self.steps.get(index + 1) {
            Some(next) => {
                self.step = *next;
                if self.step == Step::Board && self.boards.all.is_empty() {
                    self.load_boards(tx);
                }
                if self.step == Step::Team {
                    self.load_sprints(tx);
                }
                if self.step == Step::Backlog {
                    self.load_future_sprints(tx);
                }
                Flow::Continue
            }
            None => Flow::Done,
        }
    }

    fn connect_key(&mut self, key: KeyEvent, tx: &UnboundedSender<Event>) -> Flow {
        let focus_index = FIELDS
            .iter()
            .position(|f| *f == self.connect.focus)
            .unwrap_or(0);
        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                self.connect.focus = FIELDS[(focus_index + 1) % FIELDS.len()];
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.connect.focus = FIELDS[(focus_index + FIELDS.len() - 1) % FIELDS.len()];
            }
            KeyCode::Enter => match self.first_empty_field() {
                Some(field) => {
                    self.connect.error = Some("Please fill in every field".into());
                    self.connect.focus = field;
                }
                None => self.submit_connection(tx),
            },
            _ if self.connect.focus == Field::Storage => match key.code {
                KeyCode::Left => self.connect.storage = self.connect.storage.cycle(false),
                KeyCode::Right | KeyCode::Char(' ') => {
                    self.connect.storage = self.connect.storage.cycle(true);
                }
                _ => {}
            },
            _ => {
                let input = match self.connect.focus {
                    Field::Host => &mut self.connect.host,
                    Field::Email => &mut self.connect.email,
                    Field::Secret => &mut self.connect.secret,
                    Field::Storage => unreachable!(),
                };
                if let Some(request) = ui::input::request(key) {
                    input.handle(request);
                }
            }
        }
        Flow::Continue
    }

    fn secret_source(&self) -> SecretSource {
        let value = self.connect.secret.value().trim().to_owned();
        match self.connect.storage {
            Storage::Config => SecretSource::Plain(value),
            Storage::Keyring => SecretSource::Keyring {
                keyring: JIRA_KEYRING_ENTRY.to_owned(),
            },
            Storage::Command => SecretSource::Cmd { cmd: value },
            Storage::Env => SecretSource::Env { env: value },
        }
    }

    fn submit_connection(&mut self, tx: &UnboundedSender<Event>) {
        let (host, board_hint) = match normalize_host(self.connect.host.value()) {
            Ok(parsed) => parsed,
            Err(err) => {
                self.connect.error = Some(err);
                self.connect.focus = Field::Host;
                return;
            }
        };
        self.connect.host = Input::new(host.clone());
        if board_hint.is_some() {
            self.connect.board_hint = board_hint;
        }
        // Into the keyring first: checking the credentials reads it back.
        if self.connect.storage == Storage::Keyring
            && let Err(err) =
                config::store_in_keyring(JIRA_KEYRING_ENTRY, self.connect.secret.value())
        {
            self.connect.error = Some(err.to_string());
            return;
        }
        self.connect.error = None;
        self.busy = Some("Checking your Jira credentials…");

        let email = self.connect.email.value().trim().to_owned();
        let source = self.secret_source();
        let tx = tx.clone();
        tokio::spawn(async move {
            let result = async {
                let token = source.resolve().map_err(|e| e.to_string())?;
                let client = JiraClient::new(&host, &email, token).map_err(|e| e.to_string())?;
                let me = client.myself().await.map_err(|e| e.to_string())?;
                Ok((client, me.display_name))
            }
            .await;
            let _ = tx.send(Event::Connected(result));
        });
    }

    fn load_boards(&mut self, tx: &UnboundedSender<Event>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.boards.loading = true;
        self.boards.error = None;
        let tx = tx.clone();
        tokio::spawn(async move {
            let result = client.boards().await.map_err(|e| e.to_string());
            let _ = tx.send(Event::Boards(result));
        });
    }

    fn load_sprints(&mut self, tx: &UnboundedSender<Event>) {
        let (Some(client), Some(board_id)) = (self.client.clone(), self.team.board_id) else {
            return;
        };
        self.team.loading = true;
        self.team.error = None;
        let tx = tx.clone();
        tokio::spawn(async move {
            let result = client
                .active_sprints(board_id)
                .await
                .map(|sprints| sprints.into_iter().map(|s| s.name).collect())
                .map_err(|e| e.to_string());
            let _ = tx.send(Event::Sprints(result));
        });
    }

    fn load_future_sprints(&mut self, tx: &UnboundedSender<Event>) {
        let (Some(client), Some(board_id)) = (self.client.clone(), self.team.board_id) else {
            return;
        };
        self.backlog.loading = true;
        self.backlog.error = None;
        let tx = tx.clone();
        tokio::spawn(async move {
            let result = client
                .future_sprints(board_id)
                .await
                .map(|sprints| sprints.into_iter().map(|s| s.name).collect())
                .map_err(|e| e.to_string());
            let _ = tx.send(Event::FutureSprints(result));
        });
    }

    fn event(&mut self, event: Event, doc: &mut ConfigDoc, tx: &UnboundedSender<Event>) -> Flow {
        log_event(&event);
        match event {
            Event::Connected(Err(error)) => {
                self.busy = None;
                self.connect.error = Some(error);
                Flow::Continue
            }
            Event::Connected(Ok((client, name))) => {
                self.busy = None;
                doc.set_str("jira", "host", self.connect.host.value());
                doc.set_str("jira", "email", self.connect.email.value().trim());
                doc.set_secret("jira", "token", &self.secret_source());
                if let Err(err) = doc.save() {
                    self.connect.error =
                        Some(format!("could not write {}: {err}", doc.path().display()));
                    return Flow::Continue;
                }
                self.client = Some(client);
                self.signed_in_as = Some(name);
                self.boards.all.clear();
                self.advance(tx)
            }
            Event::GitlabConnected(Err(error)) => {
                self.busy = None;
                self.gitlab.error = Some(error);
                Flow::Continue
            }
            Event::GitlabConnected(Ok(name)) => {
                self.busy = None;
                let (Some(host), Some(token)) = (
                    gitlab::normalize_host(self.gitlab.host.value()),
                    self.gitlab.secret_source(),
                ) else {
                    return Flow::Continue;
                };
                doc.set_str("gitlab", "host", &host);
                doc.set_secret("gitlab", "token", &token);
                if let Err(err) = doc.save() {
                    self.gitlab.error =
                        Some(format!("could not write {}: {err}", doc.path().display()));
                    return Flow::Continue;
                }
                self.signed_in_as = Some(name);
                self.advance(tx)
            }
            Event::SlackConnected(Err(error)) => {
                self.busy = None;
                self.slack.error = Some(error);
                Flow::Continue
            }
            Event::SlackConnected(Ok((name, team))) => {
                self.busy = None;
                doc.set_bool("slack", "enabled", true);
                doc.set_secret(
                    "slack",
                    "token",
                    &SecretSource::Keyring {
                        keyring: SLACK_TOKEN_KEYRING_ENTRY.to_owned(),
                    },
                );
                doc.set_secret(
                    "slack",
                    "cookie",
                    &SecretSource::Keyring {
                        keyring: SLACK_COOKIE_KEYRING_ENTRY.to_owned(),
                    },
                );
                if let Err(err) = doc.save() {
                    self.slack.error =
                        Some(format!("could not write {}: {err}", doc.path().display()));
                    return Flow::Continue;
                }
                self.signed_in_as = Some(format!("{name} ({team})"));
                self.advance(tx)
            }
            Event::Sprints(result) => {
                self.team.loading = false;
                match result {
                    Ok(sprints) => self.team.sprints = sprints,
                    Err(error) => self.team.error = Some(error),
                }
                Flow::Continue
            }
            Event::FutureSprints(result) => {
                self.backlog.loading = false;
                match result {
                    Ok(mut sprints) => {
                        // The team's own sprints first; there can be many teams.
                        let team = self.team.input.value().trim().to_lowercase();
                        sprints.sort_by_key(|s| {
                            (
                                team.is_empty() || !s.to_lowercase().contains(&team),
                                s.to_lowercase(),
                            )
                        });
                        self.backlog.sprints = sprints;
                        self.backlog.cursor = self.backlog.suggestion(self.team.input.value());
                    }
                    Err(error) => self.backlog.error = Some(error),
                }
                Flow::Continue
            }
            Event::Boards(Err(error)) => {
                self.boards.loading = false;
                self.boards.error = Some(error);
                Flow::Continue
            }
            Event::Boards(Ok(mut boards)) => {
                self.boards.loading = false;
                boards.sort_by_key(|b| b.name.to_lowercase());
                if boards.is_empty() {
                    self.boards.error = Some("This Jira account cannot see any boards".into());
                }
                let hint = self.connect.board_hint.or_else(|| {
                    doc.int("jira", "board_id")
                        .and_then(|id| u64::try_from(id).ok())
                });
                self.boards.cursor = hint
                    .and_then(|id| boards.iter().position(|b| b.id == id))
                    .unwrap_or(0);
                self.boards.all = boards;
                Flow::Continue
            }
        }
    }

    fn board_key(
        &mut self,
        key: KeyEvent,
        doc: &mut ConfigDoc,
        tx: &UnboundedSender<Event>,
    ) -> Flow {
        let count = self.boards.filtered().len();
        match key.code {
            KeyCode::Down | KeyCode::Tab if count > 0 => {
                self.boards.cursor = (self.boards.cursor + 1).min(count - 1);
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.boards.cursor = self.boards.cursor.saturating_sub(1)
            }
            KeyCode::PageDown if count > 0 => {
                self.boards.cursor = (self.boards.cursor + 10).min(count - 1);
            }
            KeyCode::PageUp => self.boards.cursor = self.boards.cursor.saturating_sub(10),
            KeyCode::Enter => {
                let Some(board) = self
                    .boards
                    .filtered()
                    .get(self.boards.cursor)
                    .map(|b| (*b).clone())
                else {
                    return Flow::Continue;
                };
                doc.set_int("jira", "board_id", board.id as i64);
                // Kanban boards have no sprints; filtering on one would show nothing.
                doc.set_bool("jira", "only_active_sprint", board.kind != "kanban");
                self.team.board_id = Some(board.id);
                if board.kind == "kanban" {
                    self.steps
                        .retain(|s| !matches!(s, Step::Team | Step::Backlog));
                }
                if let Err(err) = doc.save() {
                    self.boards.error =
                        Some(format!("could not write {}: {err}", doc.path().display()));
                    return Flow::Continue;
                }
                return self.advance(tx);
            }
            _ => {
                if let Some(request) = ui::input::request(key) {
                    self.boards.filter.handle(request);
                    self.boards.cursor = 0;
                }
            }
        }
        Flow::Continue
    }

    fn team_key(
        &mut self,
        key: KeyEvent,
        doc: &mut ConfigDoc,
        tx: &UnboundedSender<Event>,
    ) -> Flow {
        if key.code == KeyCode::Enter {
            doc.set_str("jira", "team", self.team.input.value().trim());
            if let Err(err) = doc.save() {
                self.team.error = Some(format!("could not write {}: {err}", doc.path().display()));
                return Flow::Continue;
            }
            return self.advance(tx);
        }
        if let Some(request) = ui::input::request(key) {
            self.team.input.handle(request);
        }
        Flow::Continue
    }

    fn backlog_key(
        &mut self,
        key: KeyEvent,
        doc: &mut ConfigDoc,
        tx: &UnboundedSender<Event>,
    ) -> Flow {
        let options = self.backlog.sprints.len() + 1;
        match key.code {
            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => {
                self.backlog.cursor = (self.backlog.cursor + 1).min(options - 1);
            }
            KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => {
                self.backlog.cursor = self.backlog.cursor.saturating_sub(1);
            }
            KeyCode::Enter if !self.backlog.loading => {
                let name = match self.backlog.cursor {
                    0 => String::new(),
                    i => self.backlog.sprints[i - 1].clone(),
                };
                doc.set_str("jira", "backlog_sprint", &name);
                if let Err(err) = doc.save() {
                    self.backlog.error =
                        Some(format!("could not write {}: {err}", doc.path().display()));
                    return Flow::Continue;
                }
                return self.advance(tx);
            }
            _ => {}
        }
        Flow::Continue
    }

    fn repo_key(
        &mut self,
        key: KeyEvent,
        doc: &mut ConfigDoc,
        tx: &UnboundedSender<Event>,
    ) -> Flow {
        match key.code {
            KeyCode::Tab => {
                if let Some(completed) = complete_dir(self.repo.path.value()) {
                    self.repo.path = Input::new(completed);
                }
            }
            KeyCode::Enter => {
                let typed = self.repo.path.value().trim().to_owned();
                if typed.is_empty() {
                    return self.advance(tx);
                }
                match check_repo_dir(&typed) {
                    Ok(path) => {
                        let name = repo_name(&path, &doc.repo_names());
                        doc.add_repo(&name, typed.trim_end_matches('/'));
                        if let Err(err) = doc.save() {
                            self.repo.error =
                                Some(format!("could not write {}: {err}", doc.path().display()));
                            return Flow::Continue;
                        }
                        if self.gitlab.host.value().is_empty()
                            && let Some(host) = gitlab::guess_host(&doc.repo_paths())
                        {
                            self.gitlab.host = Input::new(host);
                        }
                        return self.advance(tx);
                    }
                    Err(err) => self.repo.error = Some(err),
                }
            }
            _ => {
                if let Some(request) = ui::input::request(key) {
                    self.repo.path.handle(request);
                    self.repo.error = None;
                }
            }
        }
        Flow::Continue
    }
    fn gitlab_key(
        &mut self,
        key: KeyEvent,
        doc: &mut ConfigDoc,
        tx: &UnboundedSender<Event>,
    ) -> Flow {
        let form = &mut self.gitlab;
        let index = GITLAB_FIELDS
            .iter()
            .position(|f| *f == form.focus)
            .unwrap_or(0);
        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                form.focus = GITLAB_FIELDS[(index + 1) % GITLAB_FIELDS.len()]
            }
            KeyCode::BackTab | KeyCode::Up => {
                form.focus = GITLAB_FIELDS[(index + GITLAB_FIELDS.len() - 1) % GITLAB_FIELDS.len()];
            }
            KeyCode::Enter => {
                if form.host.value().trim().is_empty() {
                    // An empty host is remembered as "GitLab off".
                    doc.set_str("gitlab", "host", "");
                    if let Err(err) = doc.save() {
                        form.error =
                            Some(format!("could not write {}: {err}", doc.path().display()));
                        return Flow::Continue;
                    }
                    return self.advance(tx);
                }
                let Some(host) = gitlab::normalize_host(form.host.value()) else {
                    form.error = Some(format!("{:?} is not a valid address", form.host.value()));
                    form.focus = GitlabField::Host;
                    return Flow::Continue;
                };
                let Some(source) = form.secret_source() else {
                    form.error = Some("Fill in where the token comes from".into());
                    form.focus = GitlabField::Secret;
                    return Flow::Continue;
                };
                if form.storage == Storage::Keyring
                    && let Err(err) =
                        config::store_in_keyring(GITLAB_KEYRING_ENTRY, form.secret.value())
                {
                    form.error = Some(err.to_string());
                    return Flow::Continue;
                }
                form.host = Input::new(host.clone());
                form.error = None;
                self.busy = Some("Checking your GitLab token…");
                let tx = tx.clone();
                tokio::spawn(async move {
                    let result = async {
                        let token = source.resolve().map_err(|e| e.to_string())?;
                        let client = crate::gitlab::GitlabClient::new(&host, token)
                            .map_err(|e| e.to_string())?;
                        let me = crate::gitlab::current_user(&client)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(me.name)
                    }
                    .await;
                    let _ = tx.send(Event::GitlabConnected(result));
                });
            }
            _ if form.focus == GitlabField::Storage => match key.code {
                KeyCode::Left => form.storage = form.storage.cycle(false),
                KeyCode::Right | KeyCode::Char(' ') => form.storage = form.storage.cycle(true),
                _ => {}
            },
            _ => {
                let input = match form.focus {
                    GitlabField::Host => &mut form.host,
                    _ => &mut form.secret,
                };
                if let Some(request) = ui::input::request(key) {
                    input.handle(request);
                    form.error = None;
                }
            }
        }
        Flow::Continue
    }
}

impl Wizard {
    fn slack_key(
        &mut self,
        key: KeyEvent,
        doc: &mut ConfigDoc,
        tx: &UnboundedSender<Event>,
    ) -> Flow {
        let form = &mut self.slack;
        let index = SLACK_FIELDS
            .iter()
            .position(|f| *f == form.focus)
            .unwrap_or(0);
        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                form.focus = SLACK_FIELDS[(index + 1) % SLACK_FIELDS.len()];
            }
            KeyCode::BackTab | KeyCode::Up => {
                form.focus = SLACK_FIELDS[(index + SLACK_FIELDS.len() - 1) % SLACK_FIELDS.len()];
            }
            KeyCode::Enter if form.is_empty() => {
                // Remembered as "Slack off", so the step is not asked again.
                doc.set_bool("slack", "enabled", false);
                if let Err(err) = doc.save() {
                    form.error = Some(format!("could not write {}: {err}", doc.path().display()));
                    return Flow::Continue;
                }
                return self.advance(tx);
            }
            KeyCode::Enter => {
                if let Some(field) = form.first_empty() {
                    form.error = Some("Fill in both, or leave both empty to skip".into());
                    form.focus = field;
                    return Flow::Continue;
                }
                // Into the keyring first: the check reads them back from there.
                let stored =
                    config::store_in_keyring(SLACK_TOKEN_KEYRING_ENTRY, form.token.value())
                        .and_then(|()| {
                            config::store_in_keyring(
                                SLACK_COOKIE_KEYRING_ENTRY,
                                form.cookie.value(),
                            )
                        });
                if let Err(err) = stored {
                    form.error = Some(err.to_string());
                    return Flow::Continue;
                }
                form.error = None;
                self.busy = Some("Checking your Slack login…");
                let tx = tx.clone();
                tokio::spawn(async move {
                    let result = async {
                        let config = crate::config::SlackConfig {
                            enabled: true,
                            token: Some(SecretSource::Keyring {
                                keyring: SLACK_TOKEN_KEYRING_ENTRY.to_owned(),
                            }),
                            cookie: Some(SecretSource::Keyring {
                                keyring: SLACK_COOKIE_KEYRING_ENTRY.to_owned(),
                            }),
                            groups: Vec::new(),
                        };
                        let client = crate::slack::client(&config)?
                            .ok_or_else(|| "Slack is not set up".to_owned())?;
                        let me = crate::slack::auth_test(&client)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok((me.user, me.team))
                    }
                    .await;
                    let _ = tx.send(Event::SlackConnected(result));
                });
            }
            _ => {
                if let Some(request) = ui::input::request(key) {
                    form.input().handle(request);
                    form.error = None;
                }
            }
        }
        Flow::Continue
    }
}

/// The wizard shows these on screen; the log keeps them for later.
fn log_event(event: &Event) {
    match event {
        Event::Connected(Ok((_, name))) => tracing::info!(%name, "setup: signed in to Jira"),
        Event::Connected(Err(err)) => tracing::warn!(%err, "setup: Jira sign-in failed"),
        Event::GitlabConnected(Ok(name)) => tracing::info!(%name, "setup: signed in to GitLab"),
        Event::GitlabConnected(Err(err)) => tracing::warn!(%err, "setup: GitLab sign-in failed"),
        Event::SlackConnected(Ok((name, team))) => {
            tracing::info!(%name, %team, "setup: signed in to Slack");
        }
        Event::SlackConnected(Err(err)) => tracing::warn!(%err, "setup: Slack sign-in failed"),
        Event::Boards(Ok(boards)) => tracing::debug!(count = boards.len(), "setup: boards loaded"),
        Event::Boards(Err(err)) => tracing::warn!(%err, "setup: could not load boards"),
        Event::Sprints(Ok(sprints)) => {
            tracing::debug!(count = sprints.len(), "setup: active sprints loaded");
        }
        Event::Sprints(Err(err)) => tracing::warn!(%err, "setup: could not load active sprints"),
        Event::FutureSprints(Ok(sprints)) => {
            tracing::debug!(count = sprints.len(), "setup: future sprints loaded");
        }
        Event::FutureSprints(Err(err)) => {
            tracing::warn!(%err, "setup: could not load future sprints");
        }
    }
}

fn client_from_doc(doc: &ConfigDoc) -> Option<JiraClient> {
    let token = doc.secret("jira", "token")?.resolve().ok()?;
    JiraClient::new(doc.str("jira", "host")?, doc.str("jira", "email")?, token).ok()
}

/// Accepts `acme`, `acme.atlassian.net`, a full URL, or a pasted board URL.
/// Returns the site root and, for a board URL, the board id.
fn normalize_host(input: &str) -> Result<(String, Option<u64>), String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter your Jira site, e.g. yourcompany.atlassian.net".into());
    }
    let with_scheme = if input.contains("://") {
        input.to_owned()
    } else if input.contains('.') || input.contains(':') {
        format!("https://{input}")
    } else {
        format!("https://{input}.atlassian.net")
    };
    let url = reqwest::Url::parse(&with_scheme)
        .map_err(|_| format!("{input:?} is not a valid address"))?;
    let host = url
        .host_str()
        .ok_or_else(|| format!("{input:?} has no host name"))?;
    let root = match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    };
    let segments: Vec<&str> = url
        .path_segments()
        .map(Iterator::collect)
        .unwrap_or_default();
    let board = segments
        .windows(2)
        .find(|w| w[0] == "boards")
        .and_then(|w| w[1].parse().ok());
    Ok((root, board))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_site_input() {
        let ok = |s: &str| normalize_host(s).unwrap();
        assert_eq!(ok("acme"), ("https://acme.atlassian.net".into(), None));
        assert_eq!(
            ok("acme.atlassian.net/"),
            ("https://acme.atlassian.net".into(), None)
        );
        assert_eq!(
            ok(
                "https://acme.atlassian.net/jira/software/projects/KAN/boards/12?selectedIssue=KAN-1"
            ),
            ("https://acme.atlassian.net".into(), Some(12))
        );
        assert_eq!(
            ok("http://127.0.0.1:8080"),
            ("http://127.0.0.1:8080".into(), None)
        );
        assert!(normalize_host("  ").is_err());
    }

    fn render(wizard: &Wizard, width: u16, height: u16) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| view::render(frame, wizard)).unwrap();
        terminal.backend().to_string()
    }

    fn fresh_wizard() -> Wizard {
        let tmp = tempfile::TempDir::new().unwrap();
        let doc = ConfigDoc::open(&tmp.path().join("config.toml")).unwrap();
        let missing = doc.missing();
        Wizard::new(&doc, &missing)
    }

    #[test]
    fn fresh_install_asks_for_everything() {
        let wizard = fresh_wizard();
        assert_eq!(
            wizard.steps,
            [
                Step::Connect,
                Step::Board,
                Step::Team,
                Step::Backlog,
                Step::Repo,
                Step::Gitlab,
                Step::Slack
            ]
        );
        assert_eq!(wizard.connect.focus, Field::Host);
        assert_eq!(
            wizard.connect.error, None,
            "no error before the user typed anything"
        );
    }

    #[test]
    fn connect_step_fits_a_narrow_terminal() {
        insta::assert_snapshot!(render(&fresh_wizard(), 64, 24));
    }

    #[test]
    fn board_step_lists_and_filters_boards() {
        let mut wizard = fresh_wizard();
        wizard.step = Step::Board;
        wizard.signed_in_as = Some("Ada".into());
        let board = |id, name: &str, kind: &str, key: &str| Board {
            id,
            name: name.into(),
            kind: kind.into(),
            location: Some(crate::jira::dto::BoardLocation {
                project_key: Some(key.into()),
            }),
        };
        wizard.boards.all = vec![
            board(1, "KAN board", "kanban", "KAN"),
            board(7, "Platform", "scrum", "PLAT"),
        ];
        wizard.boards.filter = Input::new("plat".into());
        assert_eq!(wizard.boards.filtered().len(), 1);
        insta::assert_snapshot!(render(&wizard, 80, 22));
    }

    #[test]
    fn paste_goes_into_the_focused_field_without_newlines() {
        let mut wizard = fresh_wizard();
        wizard.connect.focus = Field::Secret;
        wizard.paste("ATATT3x-token\r\n");
        assert_eq!(wizard.connect.secret.value(), "ATATT3x-token");
        assert_eq!(wizard.connect.host.value(), "");

        wizard.connect.focus = Field::Storage;
        wizard.paste("ignored");
        assert_eq!(wizard.connect.secret.value(), "ATATT3x-token");
    }

    #[test]
    fn team_step_shows_matching_sprints() {
        let mut wizard = fresh_wizard();
        wizard.step = Step::Team;
        wizard.team.sprints = vec!["Otter Sprint 42".into(), "Birch Sprint 42".into()];
        wizard.team.input = Input::new("OTTER".into());
        assert_eq!(wizard.team.matches(), ["Otter Sprint 42"]);
        insta::assert_snapshot!(render(&wizard, 80, 22));
    }

    #[test]
    fn backlog_step_suggests_the_teams_backlog_sprint() {
        let mut wizard = fresh_wizard();
        wizard.step = Step::Backlog;
        wizard.team.input = Input::new("otter".into());
        wizard.backlog.sprints = vec![
            "Otter 177".into(),
            "Otter Backlog".into(),
            "Birch Backlog".into(),
        ];
        assert_eq!(wizard.backlog.suggestion("otter"), 2);
        assert_eq!(wizard.backlog.suggestion("OTTER"), 2);
        assert_eq!(wizard.backlog.suggestion("forest"), 0);
        assert_eq!(wizard.backlog.suggestion(""), 0);
        wizard.backlog.cursor = 2;
        insta::assert_snapshot!(render(&wizard, 80, 22));
    }

    #[test]
    fn gitlab_step_defaults_to_the_glab_token() {
        let mut wizard = fresh_wizard();
        wizard.step = Step::Gitlab;
        wizard.gitlab = GitlabForm::new("https://git.example.com".into(), true);
        insta::assert_snapshot!(render(&wizard, 80, 22));
    }

    #[test]
    fn slack_step_explains_where_the_login_comes_from() {
        let mut wizard = fresh_wizard();
        wizard.step = Step::Slack;
        insta::assert_snapshot!(render(&wizard, 80, 26));
    }

    #[tokio::test]
    async fn slack_step_skips_when_left_empty_and_asks_for_both() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        let mut doc = ConfigDoc::open(&path).unwrap();
        let mut wizard = Wizard::new(&doc, &Missing::slack_only());
        assert_eq!(wizard.steps, [Step::Slack]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let enter = KeyEvent::from(KeyCode::Enter);

        wizard.slack.token = Input::new("xoxc-1".into());
        assert!(matches!(wizard.key(enter, &mut doc, &tx), Flow::Continue));
        assert_eq!(wizard.slack.focus, slack::SlackField::Cookie);
        assert!(wizard.slack.error.is_some());

        wizard.slack.token = Input::default();
        assert!(matches!(wizard.key(enter, &mut doc, &tx), Flow::Done));
        assert!(!doc.missing().slack);
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("[slack]\nenabled = false"), "{saved}");
    }

    #[test]
    fn storage_cycles_both_ways() {
        assert_eq!(Storage::Config.cycle(true), Storage::Keyring);
        assert_eq!(Storage::Keyring.cycle(true), Storage::Command);
        assert_eq!(Storage::Config.cycle(false), Storage::Env);
        assert_eq!(Storage::Env.cycle(true), Storage::Config);
        assert!(
            Storage::Keyring.holds_the_token(),
            "masked like a pasted token"
        );
    }
}
