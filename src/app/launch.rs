//! Update logic for starting Claude Code (or only a worktree) for whatever
//! is focused: a ticket, a merge request, a review thread or a failed job.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tui_input::Input;

use super::claude_task;
use super::cmd::Cmd;
use super::keymap::ModalAction;
use super::msg::LaunchEvent;
use super::state::{
    Choice, ClaudeChoices, ClaudePane, LaunchProgress, Modal, Notice, PickField, PromptField, Side,
    State, TextField, View,
};
use super::textarea::TextArea;
use crate::claude::Intent;
use crate::claude::task::{EFFORTS, Subject, Task};
use crate::config::{RepoConfig, RepoMatch};
use crate::domain::IssueKey;
use crate::domain::repo::candidates;
use crate::paths::{check_repo_dir, complete_dir, repo_name};
use crate::ui;

/// `Alt-c` and `Alt-Shift-c` (`edit`): Claude on what is focused, with
/// the view in front staying there.
pub fn start_staying(state: &mut State, edit: bool) -> Vec<Cmd> {
    let task = claude_task::current(state);
    begin_staying(state, task, edit)
}

pub(super) fn begin_staying(state: &mut State, task: Result<Task, String>, edit: bool) -> Vec<Cmd> {
    let task = match task {
        Ok(task) => Task { stay: true, ..task },
        Err(message) => {
            state.notice = Some(Notice::info(message));
            return vec![];
        }
    };
    if edit {
        return vec![Cmd::LoadPrompt(Box::new(task))];
    }
    begin(state, task, Intent::Claude { resume: false })
}

/// `c`, `C` (`edit`: the prompt opens for editing first) and `w`.
pub fn start(state: &mut State, intent: Intent, edit: bool) -> Vec<Cmd> {
    let task = match intent {
        Intent::Claude { .. } => claude_task::current(state),
        // A worktree is for a ticket, wherever it is opened from.
        Intent::WorktreeOnly | Intent::Chat => match state.selected_key().cloned() {
            Some(key) => claude_task::ticket(state, &key),
            None => Err("No ticket selected".to_owned()),
        },
    };
    let task = match task {
        Ok(task) => task,
        Err(message) => {
            state.notice = Some(Notice::info(message));
            return vec![];
        }
    };
    if edit {
        return vec![Cmd::LoadPrompt(Box::new(task))];
    }
    begin(state, task, intent)
}

/// The prompt to edit, and the directory field filled with where the
/// item's last session ran, which `c` would use again.
pub fn prompt_loaded(state: &mut State, task: Box<Task>, text: String) -> Vec<Cmd> {
    let suggested = state
        .sessions
        .for_item(&task.key)
        .first()
        .map(|s| s.cwd.display().to_string())
        .unwrap_or_default();
    state.modal = Some(Modal::Prompt {
        task,
        editor: TextArea::new(&text),
        dir: TextField(Input::new(suggested.clone())),
        suggested,
        choices: ClaudeChoices::default(),
        field: PromptField::Prompt,
    });
    vec![]
}

impl ClaudeChoices {
    /// What `task` asks for already, as picked in `C`'s editor before.
    pub fn of(task: &Task, models: &[String]) -> Self {
        let model = task
            .model
            .as_ref()
            .and_then(|m| models.iter().position(|o| o == m));
        let effort = task
            .effort
            .as_ref()
            .and_then(|e| EFFORTS.iter().position(|o| o == e));
        Self {
            model: model.map_or(0, |i| i + 1),
            effort: effort.map_or(0, |i| i + 1),
        }
    }

    /// Moves `which` along its options, wrapping, for `←`/`→` (also
    /// `h`/`l`, space, `↑`/`↓`, `j`/`k`). Returns whether `code` was one.
    pub fn key(&mut self, which: Choice, code: KeyCode, models: &[String]) -> bool {
        let (choice, count) = match which {
            Choice::Model => (&mut self.model, models.len() + 1),
            Choice::Effort => (&mut self.effort, EFFORTS.len() + 1),
        };
        match code {
            KeyCode::Right | KeyCode::Char('l' | ' ') | KeyCode::Down | KeyCode::Char('j') => {
                *choice = (*choice + 1) % count
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Up | KeyCode::Char('k') => {
                *choice = (*choice + count - 1) % count
            }
            _ => return false,
        }
        true
    }

    pub fn apply(self, task: &mut Task, models: &[String]) {
        task.model = self
            .model
            .checked_sub(1)
            .and_then(|i| models.get(i))
            .cloned();
        task.effort = self
            .effort
            .checked_sub(1)
            .and_then(|i| EFFORTS.get(i))
            .map(|e| (*e).to_owned());
    }
}

/// Keys of the prompt editor: Ctrl-S starts Claude with the edited
/// prompt, Esc drops it, Ctrl-D empties the field with the keys. Tab goes
/// on to the directory, the model and the effort (in the directory it
/// completes a path first), Shift-Tab back; `←`/`→` change a choice.
pub fn prompt_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::Prompt {
        editor,
        dir,
        field,
        choices,
        ..
    }) = &mut state.modal
    else {
        return vec![];
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let next = |field: PromptField| match field {
        PromptField::Prompt => PromptField::Directory,
        PromptField::Directory => PromptField::Choice(Choice::Model),
        PromptField::Choice(Choice::Model) => PromptField::Choice(Choice::Effort),
        PromptField::Choice(Choice::Effort) => PromptField::Prompt,
    };
    let previous = |field: PromptField| match field {
        PromptField::Prompt => PromptField::Choice(Choice::Effort),
        PromptField::Directory => PromptField::Prompt,
        PromptField::Choice(Choice::Model) => PromptField::Directory,
        PromptField::Choice(Choice::Effort) => PromptField::Choice(Choice::Model),
    };
    match (key.code, *field) {
        (KeyCode::Esc, _) => state.modal = None,
        (KeyCode::Char('c'), _) if ctrl => state.modal = None,
        (KeyCode::Char('s'), _) if ctrl => return start_edited(state),
        (KeyCode::Char('d'), PromptField::Prompt) if ctrl => *editor = TextArea::new(""),
        (KeyCode::Char('d'), PromptField::Directory) if ctrl => dir.0 = Input::default(),
        (KeyCode::BackTab, _) => *field = previous(*field),
        (KeyCode::Tab, PromptField::Directory) => match complete_dir(dir.0.value()) {
            Some(completed) if completed != dir.0.value() => dir.0 = Input::new(completed),
            _ => *field = next(*field),
        },
        (KeyCode::Tab, _) => *field = next(*field),
        (KeyCode::Enter, PromptField::Directory | PromptField::Choice(_)) => {
            *field = PromptField::Prompt
        }
        (code, PromptField::Choice(which)) => {
            choices.key(which, code, &state.claude_models);
        }
        (_, PromptField::Directory) => {
            if let Some(request) = ui::input::request(key) {
                dir.0.handle(request);
            }
        }
        (_, PromptField::Prompt) => {
            editor.handle(key);
        }
    }
    vec![]
}

fn start_edited(state: &mut State) -> Vec<Cmd> {
    let Some(Modal::Prompt {
        mut task,
        editor,
        dir,
        suggested,
        choices,
        field,
    }) = state.modal.take()
    else {
        return vec![];
    };
    let prompt = editor.text().trim().to_owned();
    if prompt.is_empty() {
        state.notice = Some(Notice::info("The prompt is empty"));
        state.modal = Some(Modal::Prompt {
            task,
            editor,
            dir,
            suggested,
            choices,
            field,
        });
        return vec![];
    }
    task.prompt = Some(prompt);
    choices.apply(&mut task, &state.claude_models);
    let typed = dir.0.value().trim();
    if !typed.is_empty() && typed != suggested.trim() {
        let typed = match typed.trim_end_matches('/') {
            "" => "/",
            path => path,
        };
        task.cwd = Some(crate::config::expand_tilde(typed));
    }
    begin(state, *task, Intent::Claude { resume: false })
}

pub fn prompt_paste(state: &mut State, text: &str) {
    match &mut state.modal {
        Some(Modal::Prompt {
            dir,
            field: PromptField::Directory,
            ..
        }) => ui::input::paste(&mut dir.0, text),
        Some(Modal::Prompt { editor, .. }) => editor.insert_str(text),
        _ => {}
    }
}

pub(super) fn begin(state: &mut State, task: Task, intent: Intent) -> Vec<Cmd> {
    // A session is tied to the directory it ran in: one picked anew is new.
    if matches!(intent, Intent::Claude { .. })
        && task.cwd.is_none()
        && task.resumable()
        && state.sessions.resumable(&task.key, task.kind).is_some()
    {
        state.modal = Some(Modal::ResumeOrNew {
            task: Box::new(task),
        });
        return vec![];
    }
    choose_repo(state, task, intent)
}

pub(super) fn choose_repo(state: &mut State, task: Task, intent: Intent) -> Vec<Cmd> {
    if state.repos.is_empty() {
        state.modal = Some(Modal::AddRepo {
            task: Box::new(task),
            input: TextField::default(),
            error: None,
            intent,
        });
        return vec![];
    }
    // A directory picked with `C`: the repo it is in, else the default
    // one, only to name the session by and give Claude its context.
    if let Some(cwd) = &task.cwd {
        let repo = state
            .repos
            .iter()
            .find(|r| cwd.starts_with(r.path()))
            .or_else(|| {
                state
                    .repos
                    .iter()
                    .find(|r| cwd.iter().any(|part| part == r.name.as_str()))
            })
            .or_else(|| state.repos.iter().find(|r| r.default))
            .unwrap_or(&state.repos[0])
            .name
            .clone();
        tracing::debug!(key = %task.key, cwd = %cwd.display(), %repo, "Claude in a directory picked with C");
        return launch(state, task, repo, intent);
    }
    // Work that was started before keeps its repo. Chats about nothing
    // share a key, so each asks; the last one's repo comes first.
    let last_chat = (task.subject == Subject::Unlinked)
        .then(|| {
            state
                .sessions
                .for_item(&task.key)
                .first()
                .map(|s| s.repo.clone())
        })
        .flatten();
    if task.subject != Subject::Unlinked
        && let Some(session) = state.sessions.for_item(&task.key).first()
        && state.repos.iter().any(|r| r.name == session.repo)
    {
        let repo = session.repo.clone();
        return launch(state, task, repo, intent);
    }
    let options = match &task.subject {
        Subject::Ticket { issue, mrs, .. } => {
            let mr_repos: Vec<String> = mrs
                .iter()
                .filter_map(|mr| repo_of_project(state, &mr.project))
                .collect();
            candidates(issue, &state.repos, &mr_repos)
        }
        // The repo whose origin is the merge request's project; any other
        // would not have its branch.
        Subject::MergeRequest { mr, .. } => match repo_of_project(state, &mr.project) {
            Some(name) => state
                .repos
                .iter()
                .position(|r| r.name == name)
                .into_iter()
                .collect(),
            None => (0..state.repos.len()).collect(),
        },
        Subject::Unlinked => {
            let mut all: Vec<usize> = (0..state.repos.len()).collect();
            all.sort_by_key(|i| {
                let repo = &state.repos[*i];
                (last_chat.as_ref() != Some(&repo.name), !repo.default)
            });
            all
        }
    };
    // A chat about nothing asks even with one repo, so another directory
    // can be typed.
    if let [only] = options.as_slice()
        && task.subject != Subject::Unlinked
    {
        let repo = state.repos[*only].name.clone();
        return launch(state, task, repo, intent);
    }
    tracing::debug!(key = %task.key, likely = options.len(), "no single repo for this work; asking");
    // The likely ones first, then the rest, in case the guess is wrong.
    let mut options = options;
    let rest: Vec<usize> = (0..state.repos.len())
        .filter(|i| !options.contains(i))
        .collect();
    options.extend(rest);
    let choices = ClaudeChoices::of(&task, &state.claude_models);
    state.modal = Some(Modal::PickRepo {
        task: Box::new(task),
        options,
        cursor: 0,
        intent,
        dir: TextField::default(),
        error: None,
        choices,
        field: PickField::Place,
    });
    vec![]
}

fn launch(state: &mut State, task: Task, repo: String, intent: Intent) -> Vec<Cmd> {
    // Nothing covers the view while it starts, so the key can be pressed
    // again before there is a session to offer resuming.
    if task.stay && !state.starting.insert(task.label.clone()) {
        state.notice = Some(Notice::info(format!(
            "Claude is already starting for {}",
            task.label
        )));
        return vec![];
    }
    let verb = match intent {
        Intent::Claude { resume: true } => Some("Resuming Claude for"),
        Intent::Claude { resume: false } => Some("Starting Claude for"),
        Intent::WorktreeOnly => Some("Preparing a worktree for"),
        // A chat prepares in the background, so its input stays usable;
        // its title shows the progress.
        Intent::Chat => None,
    };
    if let Some(verb) = verb.filter(|_| task.stay) {
        state.notice = Some(Notice::info(format!("{verb} {} in {repo}", task.label)));
    } else if let Some(verb) = verb {
        state.modal = Some(Modal::Launch(LaunchProgress {
            title: format!("{verb} {} in {repo}", task.label),
            lines: vec![],
            error: None,
        }));
    }
    let previous = match intent {
        Intent::Claude { resume: true } | Intent::Chat => state
            .sessions
            .resumable(&task.key, task.kind)
            .cloned()
            .map(Box::new),
        _ => None,
    };
    vec![Cmd::Launch {
        task: Box::new(task),
        repo,
        intent,
        previous,
    }]
}

/// The configured repo that checks out GitLab `project`: the one whose
/// `origin` it is, or, when origins were not read, the one named like the
/// project's last part.
pub(super) fn repo_of_project(state: &State, project: &str) -> Option<String> {
    if let Some(name) = state.repo_projects.get(project) {
        return Some(name.clone());
    }
    let last = project.rsplit('/').next()?;
    state
        .repos
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(last))
        .map(|r| r.name.clone())
}

/// Text entry for the "which repo?" prompt shown when no repos are configured.
pub fn add_repo_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::AddRepo {
        task,
        input,
        error,
        intent,
    }) = &mut state.modal
    else {
        return vec![];
    };
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    match key.code {
        KeyCode::Esc => {
            state.modal = None;
            super::chat::launch_ended(state, None);
        }
        _ if ctrl_c => {
            state.modal = None;
            super::chat::launch_ended(state, None);
        }
        KeyCode::Tab => {
            if let Some(completed) = complete_dir(input.0.value()) {
                input.0 = Input::new(completed);
            }
        }
        KeyCode::Enter => {
            let typed = input.0.value().trim().trim_end_matches('/').to_owned();
            match check_repo_dir(&typed) {
                Err(err) => *error = Some(err),
                Ok(path) => {
                    let (task, intent) = ((**task).clone(), *intent);
                    let existing: Vec<String> =
                        state.repos.iter().map(|r| r.name.clone()).collect();
                    let repo = RepoConfig {
                        name: repo_name(&path, &existing),
                        path: typed,
                        matches: RepoMatch::default(),
                        default: true,
                        strategy: None,
                        post_worktree: vec![],
                        aliases: vec![],
                    };
                    let name = repo.name.clone();
                    state.repos.push(repo.clone());
                    // AddRepo must run before Launch, which looks the repo up by name.
                    let mut cmds = vec![Cmd::AddRepo(Box::new(repo))];
                    cmds.extend(launch(state, task, name, intent));
                    return cmds;
                }
            }
        }
        _ => {
            if let Some(request) = ui::input::request(key) {
                input.0.handle(request);
                *error = None;
            }
        }
    }
    vec![]
}

/// Keys of the repo picker. On the directory row below the repos, keys
/// type the path (Tab completes it, `↑` goes back to the repos); on a repo,
/// they choose as in any modal. Tab goes on to the model and the effort,
/// changed with `←`/`→` as in `C`'s editor; Enter starts from anywhere.
pub fn pick_repo_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::PickRepo {
        options,
        cursor,
        dir,
        error,
        intent,
        choices,
        field,
        ..
    }) = &mut state.modal
    else {
        return vec![];
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let typing = *field == PickField::Place && *cursor == options.len();
    // A worktree alone starts no Claude to pick for.
    let picks = *intent != Intent::WorktreeOnly;
    let next = |field: PickField| match field {
        PickField::Place => PickField::Choice(Choice::Model),
        PickField::Choice(Choice::Model) => PickField::Choice(Choice::Effort),
        PickField::Choice(Choice::Effort) => PickField::Place,
    };
    let previous = |field: PickField| match field {
        PickField::Place => PickField::Choice(Choice::Effort),
        PickField::Choice(Choice::Model) => PickField::Place,
        PickField::Choice(Choice::Effort) => PickField::Choice(Choice::Model),
    };
    match (key.code, *field) {
        (KeyCode::Esc, _) => return modal_key(state, ModalAction::Cancel),
        (KeyCode::Char('c'), _) if ctrl => return modal_key(state, ModalAction::Cancel),
        (KeyCode::Enter, _) => return modal_key(state, ModalAction::Confirm),
        (KeyCode::Tab, _) if typing => match complete_dir(dir.0.value()) {
            Some(completed) if completed != dir.0.value() => {
                dir.0 = Input::new(completed);
                *error = None;
            }
            _ if picks => *field = next(*field),
            _ => {}
        },
        (KeyCode::Tab, _) if picks => *field = next(*field),
        (KeyCode::BackTab, _) if picks => *field = previous(*field),
        (code, PickField::Choice(which)) => {
            choices.key(which, code, &state.claude_models);
        }
        (KeyCode::Up, _) if typing => return modal_key(state, ModalAction::Up),
        (KeyCode::Down, _) if typing => return modal_key(state, ModalAction::Down),
        _ if typing => {
            if let Some(request) = ui::input::request(key) {
                dir.0.handle(request);
                *error = None;
            }
        }
        _ => {
            return super::keymap::modal_action(key)
                .map(|action| modal_key(state, action))
                .unwrap_or_default();
        }
    }
    vec![]
}

pub fn pick_repo_paste(state: &mut State, text: &str) {
    if let Some(Modal::PickRepo {
        options,
        cursor,
        dir,
        error,
        ..
    }) = &mut state.modal
        && *cursor == options.len()
    {
        ui::input::paste(&mut dir.0, text);
        *error = None;
    }
}

/// The typed directory as Claude's working directory, or why it cannot be.
fn typed_dir(typed: &str) -> Result<std::path::PathBuf, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Type a directory".to_owned());
    }
    let path = crate::config::expand_tilde(match typed.trim_end_matches('/') {
        "" => "/",
        path => path,
    });
    if path.is_dir() {
        Ok(path)
    } else {
        Err(format!("{} is not a directory", path.display()))
    }
}

pub fn modal_key(state: &mut State, action: ModalAction) -> Vec<Cmd> {
    let Some(modal) = state.modal.take() else {
        return vec![];
    };
    match (modal, action) {
        (
            Modal::PickRepo {
                mut task,
                options,
                cursor,
                intent,
                dir,
                error,
                choices,
                field,
            },
            action,
        ) => match action {
            ModalAction::Confirm if cursor == options.len() => match typed_dir(dir.0.value()) {
                Ok(path) => {
                    choices.apply(&mut task, &state.claude_models);
                    tracing::debug!(key = %task.key, cwd = %path.display(), "Claude in a typed directory");
                    task.cwd = Some(path);
                    choose_repo(state, *task, intent)
                }
                Err(error) => {
                    state.modal = Some(Modal::PickRepo {
                        task,
                        options,
                        cursor,
                        intent,
                        dir,
                        error: Some(error),
                        choices,
                        field,
                    });
                    vec![]
                }
            },
            ModalAction::Confirm => {
                choices.apply(&mut task, &state.claude_models);
                let repo = state.repos[options[cursor]].name.clone();
                launch(state, *task, repo, intent)
            }
            ModalAction::Cancel => {
                super::chat::launch_ended(state, None);
                vec![]
            }
            ModalAction::Up | ModalAction::Down => {
                let len = options.len() + 1;
                let cursor = if action == ModalAction::Up {
                    (cursor + len - 1) % len
                } else {
                    (cursor + 1) % len
                };
                state.modal = Some(Modal::PickRepo {
                    task,
                    options,
                    cursor,
                    intent,
                    dir,
                    error,
                    choices,
                    field,
                });
                vec![]
            }
            _ => {
                state.modal = Some(Modal::PickRepo {
                    task,
                    options,
                    cursor,
                    intent,
                    dir,
                    error,
                    choices,
                    field,
                });
                vec![]
            }
        },
        (Modal::ResumeOrNew { task }, ModalAction::Resume | ModalAction::Confirm) => {
            choose_repo(state, *task, Intent::Claude { resume: true })
        }
        (Modal::ResumeOrNew { task }, ModalAction::New) => {
            choose_repo(state, *task, Intent::Claude { resume: false })
        }
        (Modal::ResumeOrNew { .. }, ModalAction::Cancel) => vec![],
        (Modal::Launch(progress), ModalAction::Cancel) => {
            super::chat::launch_ended(state, None);
            if progress.error.is_none() {
                vec![Cmd::CancelLaunch]
            } else {
                vec![]
            }
        }
        (Modal::Launch(progress), ModalAction::Confirm) if progress.error.is_some() => vec![],
        (modal, _) => {
            state.modal = Some(modal);
            vec![]
        }
    }
}

/// A launch the user stayed where they were for: it says how it goes in
/// notices, and leaves the view and any modal opened meanwhile alone.
pub fn staying_event(state: &mut State, label: &str, event: LaunchEvent) -> Vec<Cmd> {
    match event {
        LaunchEvent::Log(_) => vec![],
        LaunchEvent::Failed(error) => {
            state.starting.remove(label);
            state.notice = Some(Notice::error(format!(
                "Could not start Claude for {label}: {error}"
            )));
            vec![]
        }
        LaunchEvent::Ready {
            spec,
            session,
            warnings,
        } => {
            state.sessions.insert((*session).clone());
            if !warnings.is_empty() {
                state.notice = Some(Notice::error(warnings.join("; ")));
            }
            vec![
                Cmd::SaveSession(session),
                Cmd::StartClaudeStaying {
                    label: label.to_owned(),
                    spec,
                },
            ]
        }
        LaunchEvent::Running { .. } => {
            state.starting.remove(label);
            state.notice = Some(Notice::info(format!(
                "Claude is already running for {label}"
            )));
            vec![]
        }
        LaunchEvent::Started { key, session_id } => {
            state.starting.remove(label);
            // What went wrong on the way stays readable.
            if !state.notice.as_ref().is_some_and(|n| n.error) {
                state.notice = Some(Notice::info(format!("Claude started for {label}")));
            }
            started(state, &key, session_id)
        }
        LaunchEvent::ChatReady { .. }
        | LaunchEvent::WorktreeReady { .. }
        | LaunchEvent::Focused { .. } => {
            state.starting.remove(label);
            tracing::debug!(%label, "a launch that stays in view ended as another kind");
            vec![]
        }
    }
}

/// Claude runs on Kanso's tmux server as `session_id`.
fn started(state: &mut State, key: &IssueKey, session_id: String) -> Vec<Cmd> {
    state.tmux_live.insert(session_id.clone());
    let mut cmds = match state.sessions.get_mut(&session_id) {
        Some(session) => {
            session.tmux_target = Some(session_id.clone());
            session.last_used_at = jiff::Timestamp::now();
            vec![Cmd::SaveSession(Box::new(session.clone()))]
        }
        None => {
            tracing::debug!(%key, session = %session_id, "started in tmux, not a session Kanso keeps (a claude attach)");
            vec![]
        }
    };
    // The view says it is starting, unless the user went elsewhere
    // meanwhile; now there is something to show.
    if state.claude_view.pane.session_id() == Some(&session_id) {
        cmds.push(Cmd::Attach(session_id));
    }
    cmds
}

pub fn event(state: &mut State, event: LaunchEvent) -> Vec<Cmd> {
    match event {
        LaunchEvent::Log(line) => {
            if let Some(Modal::Launch(progress)) = &mut state.modal {
                progress.push(line);
            } else {
                super::chat::progress(state, line);
            }
            vec![]
        }
        LaunchEvent::Failed(error) => {
            super::chat::launch_ended(state, Some(&error));
            // A session that was starting in the Claude view is not coming.
            if matches!(state.claude_view.pane, ClaudePane::Opening { .. }) {
                state.claude_view.pane = ClaudePane::List;
            }
            match &mut state.modal {
                Some(Modal::Launch(progress)) => progress.error = Some(error),
                _ => state.notice = Some(Notice::error(error)),
            }
            vec![]
        }
        LaunchEvent::ChatReady {
            spec,
            session,
            warnings,
        } => {
            state.sessions.insert((*session).clone());
            if !warnings.is_empty() {
                state.notice = Some(Notice::error(warnings.join("; ")));
            }
            let mut cmds = vec![Cmd::SaveSession(session.clone())];
            cmds.extend(super::chat::ready(state, spec, &session));
            cmds
        }
        LaunchEvent::Ready {
            spec,
            session,
            warnings,
        } => {
            state.modal = None;
            state.sessions.insert((*session).clone());
            if !warnings.is_empty() {
                state.notice = Some(Notice::error(warnings.join("; ")));
            }
            // The Claude view says it is starting until tmux has it.
            state.view = View::Claude;
            super::claude_view::select(state, &session.session_id);
            state.claude_view.pane = ClaudePane::Opening {
                session_id: session.session_id.clone(),
                side: Side::Session,
            };
            vec![Cmd::SaveSession(session), Cmd::StartClaude(spec)]
        }
        LaunchEvent::WorktreeReady {
            key,
            path,
            warnings,
        } => {
            state.modal = None;
            let mut text = format!("{key}: worktree ready at {}", path.display());
            if !warnings.is_empty() {
                text.push_str(&format!(" ({})", warnings.join("; ")));
            }
            state.notice = Some(Notice::info(text));
            vec![]
        }
        LaunchEvent::Focused { key } => {
            state.modal = None;
            state.notice = Some(Notice::info(format!(
                "Switched to the running Claude session for {key}"
            )));
            vec![]
        }
        LaunchEvent::Running { session_id } => {
            state.modal = None;
            super::claude_view::show_session(state, &session_id)
        }
        LaunchEvent::Started { key, session_id } => {
            state.modal = None;
            started(state, &key, session_id)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use jiff::Timestamp;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::claude::launch::LaunchSpec;
    use crate::config::{RepoConfig, RepoMatch};
    use crate::domain::board::tests::{issue, layout};
    use crate::domain::{ClaudeSession, Me, Scope};
    use crate::jira::JiraSnapshot;

    fn repo(name: &str) -> RepoConfig {
        RepoConfig {
            name: name.into(),
            path: format!("/code/{name}"),
            matches: RepoMatch::default(),
            default: false,
            strategy: None,
            post_worktree: vec![],
            aliases: vec![],
        }
    }

    fn state(repos: &[&str]) -> State {
        let mut state = State::new(Scope::All);
        state.repos = repos.iter().map(|r| repo(r)).collect();
        state.apply_snapshot(JiraSnapshot {
            me: Me {
                account_id: "me".into(),
                display_name: "Me".into(),
            },
            layout: layout(),
            issues: vec![issue("KAN-1", "1", 0)],
            sprints: vec![],
            backlog: None,
            mr_links: Default::default(),
        });
        state
    }

    fn session() -> ClaudeSession {
        ClaudeSession {
            key: "KAN-1".into(),
            repo: "web".into(),
            cwd: PathBuf::from("/code/web.worktrees/KAN-1"),
            branch: Some("KAN-1".into()),
            session_id: "uuid".into(),
            tmux_target: None,
            created_at: Timestamp::UNIX_EPOCH,
            last_used_at: Timestamp::UNIX_EPOCH,
            kind: None,
            label: "KAN-1".into(),
            finished_at: None,
        }
    }

    fn launched_repo(cmds: &[Cmd]) -> Option<(&str, Intent, bool)> {
        match cmds {
            [
                Cmd::Launch {
                    repo,
                    intent,
                    previous,
                    ..
                },
            ] => Some((repo.as_str(), *intent, previous.is_some())),
            _ => None,
        }
    }

    fn type_text(state: &mut State, text: &str) {
        for c in text.chars() {
            add_repo_key(state, KeyEvent::from(KeyCode::Char(c)));
        }
    }

    #[test]
    fn a_new_chat_can_open_in_a_typed_directory() {
        use crate::app::msg::Msg;
        use crate::app::update::update;

        let base = std::env::temp_dir().join(format!("kanso-typed-dir-{}", std::process::id()));
        std::fs::create_dir_all(base.join("notes-site")).unwrap();
        let mut state = state(&["api"]);
        state.view = View::Claude;
        let key = |state: &mut State, code| update(state, Msg::Key(KeyEvent::from(code)));

        // One repo, still asked: the directory row is below it.
        key(&mut state, KeyCode::Enter);
        key(&mut state, KeyCode::Down);
        for c in format!("{}/notes-s", base.display()).chars() {
            key(&mut state, KeyCode::Char(c));
        }
        key(&mut state, KeyCode::Tab);
        let Some(Modal::PickRepo { dir, cursor: 1, .. }) = &state.modal else {
            panic!("typing a directory: {:?}", state.modal);
        };
        assert_eq!(dir.0.value(), format!("{}/notes-site/", base.display()));

        // A path that is not a directory is refused, and says why.
        key(&mut state, KeyCode::Char('x'));
        assert!(key(&mut state, KeyCode::Enter).is_empty());
        assert!(matches!(
            &state.modal,
            Some(Modal::PickRepo { error: Some(_), .. })
        ));
        key(&mut state, KeyCode::Backspace);

        // Tab with nothing left to complete goes on to the model and the
        // effort, picked as in C's editor.
        key(&mut state, KeyCode::Tab);
        key(&mut state, KeyCode::Right);
        key(&mut state, KeyCode::Char('l'));
        key(&mut state, KeyCode::Tab);
        key(&mut state, KeyCode::Left);
        let Some(Modal::PickRepo { choices, field, .. }) = &state.modal else {
            panic!("still picking: {:?}", state.modal);
        };
        assert_eq!(*field, PickField::Choice(Choice::Effort));
        assert_eq!(
            *choices,
            ClaudeChoices {
                model: 2,
                effort: 5
            }
        );

        let cmds = key(&mut state, KeyCode::Enter);
        let [Cmd::Launch { task, repo, .. }] = cmds.as_slice() else {
            panic!("launches: {cmds:?}");
        };
        assert_eq!(task.cwd.as_deref(), Some(base.join("notes-site").as_path()));
        assert_eq!(task.model.as_deref(), Some("opus"));
        assert_eq!(task.effort.as_deref(), Some("max"));
        assert_eq!(repo, "api", "named by the default repo");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn new_chat_starts_about_nothing_or_about_what_is_picked() {
        use crate::app::msg::Msg;
        use crate::app::palette::{Kind, Purpose, results};
        use crate::app::update::update;
        use crate::claude::prompt::PromptKind;

        let mut state = state(&["api", "shop"]);
        state.repos[1].default = true;
        state.view = View::Claude;
        let press = |code, modifiers| Msg::Key(KeyEvent::new(code, modifiers));

        // On New chat, the top row: any repo, the default first.
        update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        let Some(Modal::PickRepo { task, options, .. }) = &state.modal else {
            panic!("asks which repo: {:?}", state.modal);
        };
        assert_eq!(task.subject, Subject::Unlinked);
        assert_eq!(task.kind, PromptKind::Chat);
        assert_eq!(options, &[1, 0]);
        let cmds = update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            launched_repo(&cmds),
            Some(("shop", Intent::Claude { resume: false }, false))
        );

        // Shift+Enter: a search of the tickets and merge requests only.
        state.modal = None;
        update(&mut state, press(KeyCode::Enter, KeyModifiers::SHIFT));
        assert!(matches!(&state.modal, Some(Modal::Palette(p)) if p.purpose == Purpose::LinkChat));
        let listed = results(&state, "");
        assert!(!listed.is_empty());
        assert!(listed.iter().all(|entry| entry.kind == Kind::Ticket));
        assert!(results(&state, "quit").is_empty(), "no commands");
        for c in "kan-1".chars() {
            update(&mut state, press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        let cmds = update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(
                cmds.as_slice(),
                [Cmd::Launch { task, repo, previous: None, .. }]
                    if task.kind == PromptKind::Chat
                        && task.label == "chat KAN-1"
                        && matches!(task.subject, Subject::Ticket { .. })
                        && repo == "shop"
            ),
            "{cmds:?}"
        );
    }

    #[test]
    fn no_repos_prompts_for_one_then_launches_in_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo_dir = tmp.path().join("shop");
        std::fs::create_dir_all(repo_dir.join(".git")).unwrap();

        let mut state = state(&[]);
        assert!(start(&mut state, Intent::Claude { resume: false }, false).is_empty());
        assert!(matches!(state.modal, Some(Modal::AddRepo { .. })));

        type_text(&mut state, &tmp.path().display().to_string());
        assert!(add_repo_key(&mut state, KeyEvent::from(KeyCode::Enter)).is_empty());
        assert!(
            matches!(&state.modal, Some(Modal::AddRepo { error: Some(e), .. }) if e.contains("not a git repository"))
        );

        type_text(&mut state, "/shop");
        let cmds = add_repo_key(&mut state, KeyEvent::from(KeyCode::Enter));
        match cmds.as_slice() {
            [Cmd::AddRepo(repo), Cmd::Launch { repo: name, .. }] => {
                assert_eq!(repo.name, "shop");
                assert_eq!(name, "shop");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(state.repos.len(), 1);
        assert!(matches!(state.modal, Some(Modal::Launch(_))));
    }

    #[test]
    fn single_candidate_launches_directly() {
        let mut state = state(&["api"]);
        let cmds = start(&mut state, Intent::Claude { resume: false }, false);
        assert_eq!(
            launched_repo(&cmds),
            Some(("api", Intent::Claude { resume: false }, false))
        );
        assert!(matches!(state.modal, Some(Modal::Launch(_))));
    }

    #[test]
    fn several_candidates_open_a_picker() {
        let mut state = state(&["api", "web"]);
        assert!(start(&mut state, Intent::WorktreeOnly, false).is_empty());
        assert!(matches!(state.modal, Some(Modal::PickRepo { .. })));

        modal_key(&mut state, ModalAction::Down);
        let cmds = modal_key(&mut state, ModalAction::Confirm);
        assert_eq!(
            launched_repo(&cmds),
            Some(("web", Intent::WorktreeOnly, false))
        );
    }

    #[test]
    fn a_ticket_opens_in_the_repo_its_merge_request_or_summary_names() {
        let ticket = |state: &State| claude_task::ticket(state, &"KAN-1".into()).unwrap();
        let mut state = state(&["web", "api", "shop"]);

        let mut task = ticket(&state);
        if let Subject::Ticket { mrs, .. } = &mut task.subject {
            mrs.push(crate::domain::link::tests::mr(3, "KAN-1", "Fix it"));
        }
        let cmds = choose_repo(&mut state, task, Intent::WorktreeOnly);
        assert_eq!(
            launched_repo(&cmds),
            Some(("api", Intent::WorktreeOnly, false)),
            "group/api is api's, even before origins are read"
        );

        let mut task = ticket(&state);
        if let Subject::Ticket { issue, .. } = &mut task.subject {
            issue.summary = "shop: show the cart".into();
        }
        let cmds = choose_repo(&mut state, task, Intent::WorktreeOnly);
        assert_eq!(
            launched_repo(&cmds),
            Some(("shop", Intent::WorktreeOnly, false))
        );

        let mut task = ticket(&state);
        if let Subject::Ticket { issue, .. } = &mut task.subject {
            issue.components = vec!["Shop".into(), "Api".into()];
        }
        assert!(choose_repo(&mut state, task, Intent::WorktreeOnly).is_empty());
        assert!(
            matches!(&state.modal, Some(Modal::PickRepo { options, .. }) if options == &[1, 2, 0]),
            "the likely ones first, then the rest: {:?}",
            state.modal
        );
    }

    #[test]
    fn existing_session_asks_resume_or_new_and_keeps_its_repo() {
        let mut state = state(&["api", "web"]);
        state.sessions.insert(session());

        assert!(start(&mut state, Intent::Claude { resume: false }, false).is_empty());
        let asked = state.modal.clone();
        assert!(matches!(&asked, Some(Modal::ResumeOrNew { task }) if task.key.0 == "KAN-1"));
        let cmds = modal_key(&mut state, ModalAction::Resume);
        assert_eq!(
            launched_repo(&cmds),
            Some(("web", Intent::Claude { resume: true }, true))
        );

        state.modal = asked;
        let cmds = modal_key(&mut state, ModalAction::New);
        assert_eq!(
            launched_repo(&cmds),
            Some(("web", Intent::Claude { resume: false }, false))
        );
    }

    #[test]
    fn alt_c_starts_claude_and_stays_on_the_view() {
        use crate::app::msg::Msg;
        use crate::app::update::update;

        let alt_c = || Msg::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT));
        let mut state = state(&["api"]);
        state.view = View::Board;
        let cmds = update(&mut state, alt_c());
        let [Cmd::Launch { task, .. }] = cmds.as_slice() else {
            panic!("launches: {cmds:?}");
        };
        assert!(task.stay);
        assert_eq!(state.modal, None, "the board stays usable");
        let label = task.label.clone();
        assert!(update(&mut state, alt_c()).is_empty(), "already starting");

        // A modal opened while it prepares is left alone.
        state.modal = Some(Modal::Help);
        let mut answer = |event| {
            let label = label.clone();
            update(&mut state, Msg::LaunchStaying { label, event })
        };
        let cmds = answer(LaunchEvent::Ready {
            spec: Box::new(LaunchSpec {
                key: "KAN-1".into(),
                session_id: "uuid".into(),
                program: "claude".into(),
                args: vec![],
                cwd: "/code".into(),
                env: vec![],
            }),
            session: Box::new(session()),
            warnings: vec![],
        });
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveSession(_), Cmd::StartClaudeStaying { .. }]
        ));
        let cmds = answer(LaunchEvent::Started {
            key: "KAN-1".into(),
            session_id: "uuid".into(),
        });
        assert!(matches!(cmds.as_slice(), [Cmd::SaveSession(_)]), "{cmds:?}");
        assert_eq!(state.view, View::Board);
        assert_eq!(state.claude_view.pane, ClaudePane::List);
        assert_eq!(state.modal, Some(Modal::Help));
        assert!(state.tmux_live.contains("uuid"));

        // With a session there, it asks as `c` does, and still stays; also
        // from the ticket's menu.
        state.modal = None;
        update(&mut state, Msg::Key(KeyEvent::from(KeyCode::Enter)));
        assert!(matches!(state.modal, Some(Modal::Actions(_))));
        update(&mut state, alt_c());
        assert!(matches!(&state.modal, Some(Modal::ResumeOrNew { task }) if task.stay));
        let cmds = modal_key(&mut state, ModalAction::Resume);
        assert!(matches!(cmds.as_slice(), [Cmd::Launch { task, .. }] if task.stay));
        update(
            &mut state,
            Msg::LaunchStaying {
                label,
                event: LaunchEvent::Failed("no git".into()),
            },
        );
        assert!(state.notice.as_ref().is_some_and(|n| n.error));
        assert!(state.starting.is_empty(), "it can be tried again");
    }

    #[test]
    fn alt_shift_c_edits_the_prompt_and_stays() {
        let mut state = state(&["api"]);
        state.view = View::Board;
        let cmds = start_staying(&mut state, true);
        let [Cmd::LoadPrompt(task)] = cmds.as_slice() else {
            panic!("loads the prompt: {cmds:?}");
        };
        prompt_loaded(&mut state, task.clone(), "Plan it".into());
        let cmds = prompt_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        );
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Launch { task, .. }] if task.stay && task.prompt.as_deref() == Some("Plan it")
        ));
        assert_eq!(state.modal, None);
    }

    #[test]
    fn cancelling_a_running_launch_aborts_it() {
        let mut state = state(&["api"]);
        start(&mut state, Intent::WorktreeOnly, false);
        event(&mut state, LaunchEvent::Log("$ git fetch".into()));
        match &state.modal {
            Some(Modal::Launch(p)) => assert_eq!(p.lines, ["$ git fetch"]),
            other => panic!("unexpected modal {other:?}"),
        }
        assert!(matches!(
            modal_key(&mut state, ModalAction::Cancel).as_slice(),
            [Cmd::CancelLaunch]
        ));
        assert_eq!(state.modal, None);
    }

    #[test]
    fn failure_stays_on_screen_until_dismissed() {
        let mut state = state(&["api"]);
        start(&mut state, Intent::WorktreeOnly, false);
        event(&mut state, LaunchEvent::Failed("not a git repo".into()));
        assert!(modal_key(&mut state, ModalAction::Down).is_empty());
        assert!(state.modal.is_some());
        assert!(modal_key(&mut state, ModalAction::Confirm).is_empty());
        assert_eq!(state.modal, None);
    }

    #[test]
    fn claude_starts_on_kansos_tmux_and_shows_in_the_claude_view() {
        use crate::app::state::{ClaudePane, Side, View};

        let spec = LaunchSpec {
            key: "KAN-1".into(),
            session_id: "uuid".into(),
            program: "claude".into(),
            args: vec![],
            cwd: "/code".into(),
            env: vec![],
        };
        let mut state = state(&["api"]);
        let cmds = event(
            &mut state,
            LaunchEvent::Ready {
                spec: Box::new(spec),
                session: Box::new(session()),
                warnings: vec![],
            },
        );
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveSession(_), Cmd::StartClaude(spec)] if spec.session_id == "uuid"
        ));
        assert_eq!(state.view, View::Claude);
        assert_eq!(
            state.claude_view.pane,
            ClaudePane::Opening {
                session_id: "uuid".into(),
                side: Side::Session,
            },
            "it says it is starting"
        );

        let cmds = event(
            &mut state,
            LaunchEvent::Started {
                key: "KAN-1".into(),
                session_id: "uuid".into(),
            },
        );
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveSession(s), Cmd::Attach(id)]
                if s.tmux_target.as_deref() == Some("uuid") && id == "uuid"
        ));
        assert!(
            state.item_running(&"KAN-1".into()),
            "the board's ◆ lights up"
        );
    }
}
