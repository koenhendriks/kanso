//! The settings screen (Alt+3): the config file's values, changed one at a
//! time and written together with `s`. See `config::settings` for the
//! fields and how their text becomes config.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::keymap::Action;
use super::msg::SettingsEvent;
use super::state::{
    Loadable, Notice, SettingsPane, SettingsRow, SettingsView, State, TextField, View,
};
use super::textarea::TextArea;
use crate::config::settings::{FIELDS, HIDDEN, Kind, RepoField};
use crate::config::{RepoConfig, RepoMatch, expand_tilde};
use crate::domain::ignored::Target;
use crate::paths::{check_repo_dir, complete_dir, repo_name};

/// Rows `PageUp` / `PageDown` and `Ctrl-d` / `Ctrl-u` move.
const PAGE: usize = 10;

/// The screen came into view: read the file again, unless there are
/// changes in it that are not saved yet.
pub fn shown(state: &mut State) -> Vec<Cmd> {
    if let Loadable::Ready(settings) = &state.settings
        && !settings.changes.is_empty()
    {
        return vec![];
    }
    if !matches!(state.settings, Loadable::Ready(_)) {
        state.settings = Loadable::Loading;
    }
    vec![Cmd::LoadSettings]
}

/// Keeps unsaved changes from being lost to `q`: shows them instead.
pub fn stop_quit(state: &mut State) -> bool {
    let unsaved = matches!(&state.settings, Loadable::Ready(s) if !s.changes.is_empty());
    if unsaved {
        state.view = View::Settings;
        state.notice = Some(Notice::info(
            "Settings are not saved: s saves, u discards them",
        ));
    }
    unsaved
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    if action == Action::Quit {
        state.quit = true;
        return vec![];
    }
    let Loadable::Ready(settings) = &mut state.settings else {
        return vec![];
    };
    // Moves go through the rows the `/` filter leaves; with none left,
    // nothing is selected to change.
    let shown = settings.shown(&state.repos);
    let on_row = matches!(
        action,
        Action::Up
            | Action::Down
            | Action::HalfPageUp
            | Action::HalfPageDown
            | Action::Top
            | Action::Bottom
            | Action::Open
            | Action::Reset
    );
    if shown.is_empty() && on_row {
        return vec![];
    }
    let last = shown.len().saturating_sub(1);
    let at = shown
        .iter()
        .position(|&row| row == settings.cursor)
        .unwrap_or(0);
    let go = |settings: &mut SettingsView, to: usize| settings.cursor = shown[to];
    match action {
        Action::Up => go(settings, at.saturating_sub(1)),
        Action::Down => go(settings, (at + 1).min(last)),
        Action::HalfPageUp => go(settings, at.saturating_sub(PAGE)),
        Action::HalfPageDown => go(settings, (at + PAGE).min(last)),
        Action::Top => go(settings, 0),
        Action::Bottom => go(settings, last),
        Action::Open => match settings.cursor {
            SettingsRow::Field(index) => return change(settings, index),
            SettingsRow::Repo(index) => {
                if let Some(repo) = state.repos.get(index) {
                    settings.pane = SettingsPane::Repo {
                        name: repo.name.clone(),
                        field: RepoField::ALL[0],
                    };
                }
            }
            SettingsRow::AddRepo => {
                settings.pane = SettingsPane::AddRepo {
                    input: TextField::default(),
                    error: None,
                };
            }
            SettingsRow::Prompt(kind) => return vec![Cmd::ReadPrompt(kind)],
            SettingsRow::Ignored => {
                settings.pane = SettingsPane::Ignored {
                    query: TextField::default(),
                    cursor: 0,
                };
            }
        },
        // A prompt starts over from Kanso's own, which is only written once saved.
        Action::Reset => match settings.cursor {
            SettingsRow::Field(index) => settings.set(index, None),
            SettingsRow::Repo(index) => {
                if let Some(repo) = state.repos.get(index) {
                    settings.pane = SettingsPane::RemoveRepo {
                        name: repo.name.clone(),
                    };
                }
            }
            SettingsRow::Prompt(kind) => {
                settings.pane = SettingsPane::Prompt {
                    kind,
                    editor: TextArea::new(kind.default_text().trim_end()),
                };
            }
            SettingsRow::AddRepo | SettingsRow::Ignored => {}
        },
        Action::Discard => {
            if !settings.changes.is_empty() {
                settings.changes.clear();
                state.notice = Some(Notice::info("Changes discarded"));
            }
        }
        Action::Save => {
            if settings.changes.is_empty() {
                state.notice = Some(Notice::info("Nothing changed"));
                return vec![];
            }
            return vec![Cmd::SaveSettings(settings.change_list())];
        }
        Action::Test => {
            settings.test = Some(Loadable::Loading);
            return vec![Cmd::TestSettings(settings.change_list())];
        }
        _ => {}
    }
    vec![]
}

/// `⏎` on a field: a toggle flips, a choice moves to the next option, the
/// board is picked from a list, anything else is typed.
fn change(settings: &mut SettingsView, index: usize) -> Vec<Cmd> {
    let field = &FIELDS[index];
    let current = settings.value(index).unwrap_or(field.default).to_owned();
    match field.kind {
        Kind::Toggle => {
            let flipped = if current == "true" { "false" } else { "true" };
            settings.set(index, Some(flipped.to_owned()));
        }
        Kind::Event(_) => {
            let flipped = if current == "on" { "off" } else { "on" };
            settings.set(index, Some(flipped.to_owned()));
        }
        Kind::Choice(options) => {
            let next = options
                .iter()
                .position(|o| *o == current)
                .map_or(0, |i| (i + 1) % options.len());
            settings.set(index, Some(options[next].to_owned()));
        }
        Kind::Number if (field.table, field.key) == ("jira", "board_id") => {
            settings.pane = SettingsPane::Boards {
                boards: Loadable::Loading,
                cursor: 0,
            };
            return vec![Cmd::FetchBoards(settings.change_list())];
        }
        Kind::Text | Kind::Number | Kind::List | Kind::Secret => {
            // A token in the file is not shown, so it is typed anew.
            let text = settings
                .value(index)
                .filter(|text| *text != HIDDEN)
                .unwrap_or_default();
            settings.pane =
                SettingsPane::Editing(TextField(tui_input::Input::new(text.to_owned())));
        }
    }
    vec![]
}

/// Keys while typing a value or picking a board.
pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Loadable::Ready(settings) = &mut state.settings else {
        return vec![];
    };
    let cancel = key.code == KeyCode::Esc
        || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c'));
    if cancel {
        settings.pane = match std::mem::take(&mut settings.pane) {
            // Typing a repo's field goes back to its other fields.
            SettingsPane::RepoEdit { name, field, .. } => SettingsPane::Repo { name, field },
            _ => SettingsPane::List,
        };
        return vec![];
    }
    match &settings.pane {
        SettingsPane::Ignored { .. } => return ignored_key(state, key),
        SettingsPane::AddRepo { .. } => return add_repo_key(state, key),
        SettingsPane::RemoveRepo { .. } => return remove_repo_key(state, key),
        SettingsPane::Repo { .. } => return repo_key(state, key),
        SettingsPane::RepoEdit { .. } => return repo_edit_key(state, key),
        _ => {}
    }
    // Typing a value and picking a board change the field under the cursor.
    let field = match settings.cursor {
        SettingsRow::Field(index) => Some(index),
        _ => None,
    };
    match (&mut settings.pane, field) {
        (SettingsPane::Prompt { kind, editor }, _) => {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            match key.code {
                KeyCode::Char('s') if ctrl => {
                    let text = editor.text();
                    if text.trim().is_empty() {
                        state.notice = Some(Notice::info(
                            "The prompt is empty; ctrl-r brings back Kanso's own",
                        ));
                        return vec![];
                    }
                    let kind = *kind;
                    settings.pane = SettingsPane::List;
                    return vec![Cmd::SavePrompt { kind, text }];
                }
                KeyCode::Char('r') if ctrl => {
                    *editor = TextArea::new(kind.default_text().trim_end());
                }
                _ => {
                    editor.handle(key);
                }
            }
        }
        (SettingsPane::Editing(input), Some(index)) => {
            if key.code == KeyCode::Enter {
                let text = input.0.value().trim().to_owned();
                let field = &FIELDS[index];
                let kept_hidden = field.kind == Kind::Secret
                    && text.is_empty()
                    && settings.value(index) == Some(HIDDEN);
                // An empty number has no meaning but the default.
                let value = match field.kind {
                    Kind::Number if text.is_empty() => None,
                    _ => Some(text),
                };
                if !kept_hidden {
                    settings.set(index, value);
                }
                settings.pane = SettingsPane::List;
            } else if let Some(request) = crate::ui::input::request(key) {
                input.0.handle(request);
            }
        }
        (SettingsPane::Boards { boards, cursor }, Some(index)) => {
            let count = match boards {
                Loadable::Ready(list) => list.len(),
                _ => 0,
            };
            match key.code {
                KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => {
                    *cursor = (*cursor + 1).min(count.saturating_sub(1));
                }
                KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => {
                    *cursor = cursor.saturating_sub(1);
                }
                KeyCode::Char('g') | KeyCode::Home => *cursor = 0,
                KeyCode::Char('G') | KeyCode::End => *cursor = count.saturating_sub(1),
                KeyCode::Enter => {
                    if let Loadable::Ready(list) = boards
                        && let Some((id, _)) = list.get(*cursor)
                    {
                        let id = id.to_string();
                        settings.set(index, Some(id));
                    }
                    settings.pane = SettingsPane::List;
                }
                // The id itself, when the list is no help.
                KeyCode::Char('e') => {
                    let text = settings.value(index).unwrap_or_default().to_owned();
                    settings.pane = SettingsPane::Editing(TextField(tui_input::Input::new(text)));
                }
                _ => {}
            }
        }
        _ => {}
    }
    vec![]
}

/// Keys while typing the path of a repo to add: `tab` completes it, `⏎`
/// adds it once it is a git checkout not listed yet.
fn add_repo_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Loadable::Ready(SettingsView {
        pane: SettingsPane::AddRepo { input, error },
        ..
    }) = &mut state.settings
    else {
        return vec![];
    };
    match key.code {
        KeyCode::Tab => {
            if let Some(completed) = complete_dir(input.0.value()) {
                input.0 = tui_input::Input::new(completed);
            }
        }
        KeyCode::Enter => {
            let typed = input.0.value().trim().trim_end_matches('/').to_owned();
            let path = match check_repo_dir(&typed) {
                Ok(path) => path,
                Err(err) => {
                    *error = Some(err);
                    return vec![];
                }
            };
            if let Some(known) = state.repos.iter().find(|r| expand_tilde(&r.path) == path) {
                *error = Some(format!("{} is already listed as {}", typed, known.name));
                return vec![];
            }
            let names: Vec<String> = state.repos.iter().map(|r| r.name.clone()).collect();
            let repo = RepoConfig {
                name: repo_name(&path, &names),
                path: typed,
                matches: RepoMatch::default(),
                default: false,
                strategy: None,
                post_worktree: vec![],
                aliases: vec![],
            };
            tracing::info!(repo = %repo.name, path = %repo.path, "repo added in the settings");
            state.notice = Some(Notice::info(format!(
                "Added {}; its merge requests show after a restart",
                repo.name
            )));
            if let Loadable::Ready(settings) = &mut state.settings {
                settings.pane = SettingsPane::List;
            }
            state.repos.push(repo.clone());
            return vec![Cmd::AddRepo(Box::new(repo))];
        }
        _ => {
            if let Some(request) = crate::ui::input::request(key) {
                input.0.handle(request);
                *error = None;
            }
        }
    }
    vec![]
}

/// Keys on a repo's settings: the arrows (or `j`/`k`) move, `⏎` types a
/// list or flips a toggle, `x` clears one.
fn repo_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Loadable::Ready(settings) = &mut state.settings else {
        return vec![];
    };
    let SettingsPane::Repo { name, field } = &mut settings.pane else {
        return vec![];
    };
    let at = RepoField::ALL.iter().position(|f| f == field).unwrap_or(0);
    let last = RepoField::ALL.len() - 1;
    match key.code {
        KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => {
            *field = RepoField::ALL[(at + 1).min(last)];
        }
        KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => {
            *field = RepoField::ALL[at.saturating_sub(1)];
        }
        KeyCode::Char('g') | KeyCode::Home => *field = RepoField::ALL[0],
        KeyCode::Char('G') | KeyCode::End => *field = RepoField::ALL[last],
        KeyCode::Enter | KeyCode::Char(' ') => {
            let (name, field) = (name.clone(), *field);
            if !field.typed() {
                return change_repo(state, &name, field, Some(""));
            }
            let Some(repo) = state.repos.iter().find(|r| r.name == name) else {
                return vec![];
            };
            settings.pane = SettingsPane::RepoEdit {
                input: TextField(tui_input::Input::new(field.text(repo))),
                name,
                field,
            };
        }
        KeyCode::Char('x') | KeyCode::Delete | KeyCode::Backspace => {
            let (name, field) = (name.clone(), *field);
            return change_repo(state, &name, field, None);
        }
        _ => {}
    }
    vec![]
}

fn repo_edit_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Loadable::Ready(settings) = &mut state.settings else {
        return vec![];
    };
    let SettingsPane::RepoEdit { name, field, input } = &mut settings.pane else {
        return vec![];
    };
    if key.code != KeyCode::Enter {
        if let Some(request) = crate::ui::input::request(key) {
            input.0.handle(request);
        }
        return vec![];
    }
    let (name, field, text) = (name.clone(), *field, input.0.value().to_owned());
    settings.pane = SettingsPane::Repo {
        name: name.clone(),
        field,
    };
    change_repo(state, &name, field, Some(&text))
}

/// `field` of the repo named `name` changed as `RepoField::change` does,
/// and written when that changed anything.
fn change_repo(state: &mut State, name: &str, field: RepoField, text: Option<&str>) -> Vec<Cmd> {
    let Some(repo) = state.repos.iter_mut().find(|r| r.name == name) else {
        tracing::debug!(repo = %name, "setting for a repo no longer listed");
        return vec![];
    };
    let before = field.text(repo);
    field.change(repo, text);
    if field.text(repo) == before {
        return vec![];
    }
    state.notice = Some(Notice::info(format!("Saved {} of {name}", field.label())));
    vec![Cmd::UpdateRepo {
        repo: Box::new(repo.clone()),
        field,
    }]
}

/// `⏎` or `y` takes the repo out of the config, anything else keeps it.
fn remove_repo_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Loadable::Ready(settings) = &mut state.settings else {
        return vec![];
    };
    let SettingsPane::RemoveRepo { name } = std::mem::take(&mut settings.pane) else {
        return vec![];
    };
    if !matches!(key.code, KeyCode::Enter | KeyCode::Char('y')) {
        return vec![];
    }
    let Some(at) = state.repos.iter().position(|r| r.name == name) else {
        tracing::debug!(repo = %name, "repo to remove is no longer listed");
        return vec![];
    };
    state.repos.remove(at);
    // The cursor stays at the same height: on the next repo, or on adding one.
    if let SettingsRow::Repo(index) = settings.cursor
        && index >= state.repos.len()
    {
        settings.cursor = SettingsRow::AddRepo;
    }
    state.notice = Some(Notice::info(format!("Removed {name} from the config")));
    vec![Cmd::RemoveRepo(name)]
}

/// Keys in the ignored items: typing searches, the arrows move and `⏎`
/// brings the selected one back.
fn ignored_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Loadable::Ready(SettingsView {
        pane: SettingsPane::Ignored { query, cursor },
        ..
    }) = &state.settings
    else {
        return vec![];
    };
    let (text, row) = (query.0.value().to_owned(), *cursor);
    let matching: Vec<Target> = state
        .ignored_matching(&text)
        .into_iter()
        .map(|ignored| ignored.target.clone())
        .collect();
    let mut cmds = vec![];
    let row = match key.code {
        KeyCode::Down | KeyCode::Tab => row + 1,
        KeyCode::Up | KeyCode::BackTab => row.saturating_sub(1),
        KeyCode::Enter => match matching.get(row) {
            Some(target) => {
                cmds = super::ignore::unignore(state, target.clone());
                row
            }
            None => row,
        },
        _ => {
            if let Loadable::Ready(SettingsView {
                pane: SettingsPane::Ignored { query, .. },
                ..
            }) = &mut state.settings
                && let Some(request) = crate::ui::input::request(key)
            {
                query.0.handle(request);
            }
            0
        }
    };
    // The query or the list changed: stay within what still matches.
    let text = match &state.settings {
        Loadable::Ready(SettingsView {
            pane: SettingsPane::Ignored { query, .. },
            ..
        }) => query.0.value().to_owned(),
        _ => return cmds,
    };
    let count = state.ignored_matching(&text).len();
    if let Loadable::Ready(SettingsView {
        pane: SettingsPane::Ignored { cursor, .. },
        ..
    }) = &mut state.settings
    {
        *cursor = row.min(count.saturating_sub(1));
    }
    cmds
}

pub fn paste(state: &mut State, text: &str) {
    if state.view != View::Settings {
        return;
    }
    if let Loadable::Ready(settings) = &mut state.settings {
        match &mut settings.pane {
            SettingsPane::Editing(input) => crate::ui::input::paste(&mut input.0, text),
            SettingsPane::Prompt { editor, .. } => editor.insert_str(text),
            SettingsPane::Ignored { query, cursor } => {
                crate::ui::input::paste(&mut query.0, text);
                *cursor = 0;
            }
            SettingsPane::AddRepo { input, error } => {
                crate::ui::input::paste(&mut input.0, text);
                *error = None;
            }
            SettingsPane::RepoEdit { input, .. } => crate::ui::input::paste(&mut input.0, text),
            SettingsPane::List
            | SettingsPane::Boards { .. }
            | SettingsPane::RemoveRepo { .. }
            | SettingsPane::Repo { .. } => {}
        }
    }
}

pub fn event(state: &mut State, event: SettingsEvent) -> Vec<Cmd> {
    match event {
        SettingsEvent::Loaded(Ok(file)) => match &mut state.settings {
            // Changes made meanwhile stay; the file underneath is the new one.
            Loadable::Ready(settings) => settings.file = file,
            other => *other = Loadable::Ready(SettingsView::new(file)),
        },
        SettingsEvent::Loaded(Err(error)) => match &state.settings {
            Loadable::Ready(_) => state.notice = Some(Notice::error(error)),
            _ => state.settings = Loadable::Failed(error),
        },
        SettingsEvent::Saved(result) => {
            let Loadable::Ready(settings) = &mut state.settings else {
                tracing::debug!("settings saved while the screen was not loaded");
                return vec![];
            };
            match result {
                Ok(saved) => {
                    settings.file = saved.file;
                    settings.changes.clear();
                    state.notice = Some(Notice::info(if saved.on_restart.is_empty() {
                        "Saved".to_owned()
                    } else {
                        format!(
                            "Saved; {} apply after a restart",
                            saved.on_restart.join(", ")
                        )
                    }));
                }
                Err(error) => state.notice = Some(Notice::error(format!("Not saved: {error}"))),
            }
        }
        SettingsEvent::Tested(result) => match &mut state.settings {
            Loadable::Ready(settings) => {
                settings.test = Some(match result {
                    Ok(checks) => Loadable::Ready(checks),
                    Err(error) => Loadable::Failed(error),
                });
            }
            _ => tracing::debug!("connection test result without a settings screen"),
        },
        SettingsEvent::Boards(result) => match &mut state.settings {
            Loadable::Ready(SettingsView {
                pane: SettingsPane::Boards { boards, cursor },
                file,
                changes,
                cursor: SettingsRow::Field(field),
                ..
            }) => {
                *boards = match result {
                    Ok(list) => {
                        // Start on the board set now.
                        let current = match changes.get(field) {
                            Some(change) => change.as_deref(),
                            None => file.get(*field).and_then(Option::as_deref),
                        };
                        *cursor = list
                            .iter()
                            .position(|(id, _)| Some(id.to_string().as_str()) == current)
                            .unwrap_or(0);
                        Loadable::Ready(list)
                    }
                    Err(error) => Loadable::Failed(error),
                };
            }
            _ => tracing::debug!("boards arrived after the picker closed"),
        },
        SettingsEvent::PromptRead { kind, result } => match (&mut state.settings, result) {
            // Only while the cursor is still on it and nothing else is open.
            (Loadable::Ready(settings), Ok(text))
                if settings.pane == SettingsPane::List
                    && settings.cursor == SettingsRow::Prompt(kind) =>
            {
                settings.pane = SettingsPane::Prompt {
                    kind,
                    editor: TextArea::new(text.trim_end()),
                };
            }
            (_, Err(error)) => state.notice = Some(Notice::error(error)),
            _ => tracing::debug!(file = kind.file_name(), "prompt read after moving on"),
        },
        SettingsEvent::PromptSaved { kind, result } => {
            state.notice = Some(match result {
                Ok(()) => Notice::info(format!("Saved prompts/{}", kind.file_name())),
                Err(error) => Notice::error(error),
            });
        }
    }
    vec![]
}
