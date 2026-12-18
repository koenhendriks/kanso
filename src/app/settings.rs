//! The settings screen (Alt+3): the config file's values, changed one at a
//! time and written together with `s`. See `config::settings` for the
//! fields and how their text becomes config.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::keymap::Action;
use super::msg::SettingsEvent;
use super::state::{
    EventField, Loadable, MatchValue, Notice, SettingsPane, SettingsRow, SettingsView, SoundPicker,
    State, TextField, View,
};
use super::textarea::TextArea;
use crate::config::settings::{FIELDS, HIDDEN, Kind, RepoField, index_of};
use crate::config::{RepoConfig, RepoMatch, expand_tilde};
use crate::domain::ignored::Target;
use crate::domain::notify::EventKind;
use crate::paths::{check_repo_dir, complete_dir, complete_path, repo_name};
use crate::sound;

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
            SettingsRow::TestNotification => {
                return vec![Cmd::TestNotification {
                    title: "Kanso".into(),
                    body: "A test notification, with the sound for all".into(),
                    sound: sound_for_all(settings),
                    volume: volume_for_all(settings),
                }];
            }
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
            SettingsRow::AddRepo | SettingsRow::Ignored | SettingsRow::TestNotification => {}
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
        Kind::Event(kind) => {
            settings.pane = SettingsPane::Event {
                kind,
                field: EventField::Show,
            };
        }
        Kind::Sound => return open_sounds(settings, index),
        // Changed in their notification's pane, having no row of their own.
        Kind::EventSound(_) | Kind::EventVolume(_) | Kind::EventPlay(_) => {}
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
        Kind::Text | Kind::Number | Kind::List | Kind::Secret | Kind::Volume => {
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

/// The sound every notification plays without one of its own.
pub fn sound_for_all(settings: &SettingsView) -> String {
    settings
        .value(index_of(Kind::Sound))
        .filter(|s| !s.is_empty())
        .unwrap_or(sound::DEFAULT)
        .to_owned()
}

pub fn volume_for_all(settings: &SettingsView) -> u8 {
    settings
        .value(index_of(Kind::Volume))
        .and_then(|v| v.trim_end_matches('%').parse().ok())
        .unwrap_or(100)
}

/// A notification's own sound or volume, when it has one.
pub fn own_sound(settings: &SettingsView, kind: EventKind) -> Option<&str> {
    settings
        .value(index_of(Kind::EventSound(kind)))
        .filter(|s| !s.is_empty())
}

pub fn own_volume(settings: &SettingsView, kind: EventKind) -> Option<u8> {
    settings
        .value(index_of(Kind::EventVolume(kind)))
        .and_then(|v| v.parse().ok())
}

pub fn plays(settings: &SettingsView, kind: EventKind) -> bool {
    settings.value(index_of(Kind::EventPlay(kind))) != Some("false")
}

/// The sound a notification of `kind` plays as the settings stand, and at
/// what volume.
pub fn sound_of(settings: &SettingsView, kind: EventKind) -> (String, u8) {
    if !plays(settings, kind) {
        return (crate::sound::OFF.to_owned(), 0);
    }
    (
        own_sound(settings, kind).map_or_else(|| sound_for_all(settings), str::to_owned),
        own_volume(settings, kind).unwrap_or_else(|| volume_for_all(settings)),
    )
}

/// The list of sounds for field `index`: "the one for all" first for a
/// notification's own, then off, Kanso's, the user's, and a row to type a
/// file in, where the cursor starts when the value is a file.
fn open_sounds(settings: &mut SettingsView, index: usize) -> Vec<Cmd> {
    let own = matches!(FIELDS[index].kind, Kind::EventSound(_));
    let mut options: Vec<String> = Vec::new();
    if own {
        options.push(String::new());
    }
    options.push(sound::OFF.to_owned());
    for name in sound::BUNDLED
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .chain(settings.user_sounds.iter().cloned())
    {
        if !options.contains(&name) {
            options.push(name);
        }
    }
    let current = settings.value(index).map(str::to_owned).unwrap_or_else(|| {
        if own {
            String::new()
        } else {
            sound::DEFAULT.to_owned()
        }
    });
    let (cursor, path) = match options.iter().position(|o| *o == current) {
        Some(at) => (at, String::new()),
        None => (options.len(), current),
    };
    settings.pane = SettingsPane::Sound(Box::new(SoundPicker {
        field: index,
        options,
        cursor,
        path: TextField(tui_input::Input::new(path)),
        error: None,
    }));
    vec![]
}

/// Where picking a sound returns to: its notification's pane, or the list.
fn back_from_sounds(field: usize) -> SettingsPane {
    match FIELDS[field].kind {
        Kind::EventSound(kind) => SettingsPane::Event {
            kind,
            field: EventField::Sound,
        },
        _ => SettingsPane::List,
    }
}

/// Plays `value` as field `field` would: "the one for all" is that sound,
/// at the volume the field's notification has.
fn play(settings: &SettingsView, field: usize, value: &str) -> Cmd {
    let (sound, volume) = match FIELDS[field].kind {
        Kind::EventSound(kind) => {
            let volume = sound_of(settings, kind).1;
            match value {
                "" => (sound_for_all(settings), volume),
                value => (value.to_owned(), volume),
            }
        }
        _ => (value.to_owned(), volume_for_all(settings)),
    };
    Cmd::PlaySound { sound, volume }
}

/// Keys of a notification's pane: `j`/`k` move, `⏎` flips whether it shows
/// or picks its sound, `←`/`→` change its volume, `x` goes back to the one
/// for all, `p` plays it.
fn event_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Loadable::Ready(settings) = &mut state.settings else {
        return vec![];
    };
    let SettingsPane::Event { kind, field } = &mut settings.pane else {
        return vec![];
    };
    let (kind, at) = (
        *kind,
        EventField::ALL.iter().position(|f| f == field).unwrap_or(0),
    );
    let last = EventField::ALL.len() - 1;
    let show = index_of(Kind::Event(kind));
    let volume_field = index_of(Kind::EventVolume(kind));
    match (key.code, *field) {
        (KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab, _) => {
            *field = EventField::ALL[(at + 1).min(last)];
        }
        (KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab, _) => {
            *field = EventField::ALL[at.saturating_sub(1)];
        }
        (KeyCode::Enter | KeyCode::Char(' '), EventField::Show) => {
            let on = settings.value(show).unwrap_or("on") == "on";
            settings.set(show, Some(if on { "off" } else { "on" }.to_owned()));
        }
        (KeyCode::Enter | KeyCode::Char(' '), EventField::Play) => {
            let play = index_of(Kind::EventPlay(kind));
            // Back on is the default, so the key leaves the file.
            let next = plays(settings, kind).then(|| "false".to_owned());
            settings.set(play, next);
        }
        (KeyCode::Enter | KeyCode::Char(' '), EventField::Sound) => {
            return open_sounds(settings, index_of(Kind::EventSound(kind)));
        }
        (
            KeyCode::Left | KeyCode::Right | KeyCode::Char('h' | 'l' | '-' | '+'),
            EventField::Volume,
        ) => {
            let louder = matches!(key.code, KeyCode::Right | KeyCode::Char('l' | '+'));
            let now = sound_of(settings, kind).1;
            // In tens, from wherever it is.
            let next = if louder {
                (now / 10 * 10 + 10).min(100)
            } else {
                now.saturating_sub(1) / 10 * 10
            };
            settings.set(volume_field, Some(next.to_string()));
        }
        (KeyCode::Char('x') | KeyCode::Delete | KeyCode::Backspace, field) => {
            let index = match field {
                EventField::Show => show,
                EventField::Play => index_of(Kind::EventPlay(kind)),
                EventField::Sound => index_of(Kind::EventSound(kind)),
                EventField::Volume => volume_field,
            };
            settings.set(index, None);
        }
        (KeyCode::Char('p'), _) => {
            let (sound, volume) = sound_of(settings, kind);
            let field = &FIELDS[show];
            return vec![Cmd::TestNotification {
                title: field.label.to_owned(),
                body: format!("A test: {}", field.help),
                sound,
                volume,
            }];
        }
        _ => {}
    }
    vec![]
}

/// Keys of the sound list: moving plays the sound under the cursor, `⏎`
/// picks it. On the last row a file's path is typed, `tab` completing it.
fn sound_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Loadable::Ready(settings) = &mut state.settings else {
        return vec![];
    };
    let SettingsPane::Sound(picker) = &mut settings.pane else {
        return vec![];
    };
    let count = picker.options.len();
    let typing = picker.cursor == count;
    let field = picker.field;
    let moved =
        |picker: &SoundPicker, settings: &SettingsView| match picker.options.get(picker.cursor) {
            Some(value) => vec![play(settings, field, value)],
            None => vec![],
        };
    match key.code {
        KeyCode::Down | KeyCode::Tab if !typing => {
            picker.cursor += 1;
        }
        KeyCode::Char('j') if !typing => picker.cursor += 1,
        KeyCode::Up | KeyCode::BackTab => {
            picker.cursor = picker.cursor.saturating_sub(1);
        }
        KeyCode::Char('k') if !typing => picker.cursor = picker.cursor.saturating_sub(1),
        KeyCode::Char('g') | KeyCode::Home if !typing => picker.cursor = 0,
        KeyCode::Char('G') | KeyCode::End if !typing => picker.cursor = count,
        KeyCode::Char('p') if !typing => {}
        KeyCode::Tab => {
            if let Some(completed) = complete_path(picker.path.0.value()) {
                picker.path.0 = tui_input::Input::new(completed);
                picker.error = None;
            }
            return vec![];
        }
        KeyCode::Enter if typing => {
            let typed = picker.path.0.value().trim().to_owned();
            if !expand_tilde(&typed).is_file() || typed.is_empty() {
                picker.error = Some(if typed.is_empty() {
                    "Type the path of a sound file".to_owned()
                } else {
                    format!("{typed} is not a file")
                });
                return vec![];
            }
            settings.set(field, Some(typed));
            settings.pane = back_from_sounds(field);
            return vec![];
        }
        KeyCode::Enter => {
            let value = picker.options[picker.cursor].clone();
            settings.set(field, (!value.is_empty()).then_some(value));
            settings.pane = back_from_sounds(field);
            return vec![];
        }
        _ if typing => {
            if let Some(request) = crate::ui::input::request(key) {
                picker.path.0.handle(request);
                picker.error = None;
            }
            return vec![];
        }
        _ => return vec![],
    }
    picker.cursor = picker.cursor.min(count);
    let SettingsPane::Sound(picker) = &settings.pane else {
        return vec![];
    };
    moved(picker, settings)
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
            SettingsPane::Sound(picker) => back_from_sounds(picker.field),
            _ => SettingsPane::List,
        };
        return vec![];
    }
    match &settings.pane {
        SettingsPane::Event { .. } => return event_key(state, key),
        SettingsPane::Sound(_) => return sound_key(state, key),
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
            let text = field.text(repo);
            // Ends in a separator, so the next one is typed straight away.
            let text = match text.is_empty() || !field.listed_by_jira() {
                true => text,
                false => format!("{text}, "),
            };
            let mut cmds = vec![];
            if field.listed_by_jira() {
                let key = match_key(&state.repos, &state.issues, &name, field);
                let have = settings.match_values.get(&key);
                if !matches!(have, Some(Loadable::Ready(_) | Loadable::Loading)) {
                    settings.match_values.insert(key.clone(), Loadable::Loading);
                    cmds.push(Cmd::FetchMatchValues {
                        field,
                        projects: key.1,
                    });
                }
            }
            settings.pane = SettingsPane::RepoEdit {
                input: TextField(tui_input::Input::new(text)),
                name,
                field,
                pick: None,
            };
            return cmds;
        }
        KeyCode::Char('x') | KeyCode::Delete | KeyCode::Backspace => {
            let (name, field) = (name.clone(), *field);
            return change_repo(state, &name, field, None);
        }
        _ => {}
    }
    vec![]
}

/// Keys while typing a repo's setting. Where Jira lists values, `↑`/`↓`
/// choose among those matching the word being typed and `tab` or `⏎` puts
/// the chosen one in its place. Without a choice, `⏎` does that for the
/// first one while a word not listed is half typed, and otherwise keeps
/// what is typed.
fn repo_edit_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let found = suggestions(state).map(|values| match values {
        Loadable::Ready(list) => list.into_iter().map(|v| v.value.clone()).collect(),
        _ => vec![],
    });
    let known = match_values(state).is_some_and(|values| {
        let typed = typed_word(current_text(state).unwrap_or_default());
        values.iter().any(|v| v.value.eq_ignore_ascii_case(typed))
    });
    let Loadable::Ready(settings) = &mut state.settings else {
        return vec![];
    };
    let SettingsPane::RepoEdit {
        name,
        field,
        input,
        pick,
    } = &mut settings.pane
    else {
        return vec![];
    };
    let found: Vec<String> = found.unwrap_or_default();
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let typing = !typed_word(input.0.value()).is_empty();
    let shown = highlighted(*pick, input.0.value(), found.len());
    let complete = |input: &mut TextField, value: &str| {
        let text = input.0.value();
        let head = match text.rfind(',') {
            Some(at) => format!("{}, ", text[..at].trim_end()),
            None => String::new(),
        };
        input.0 = tui_input::Input::new(format!("{head}{value}, "));
    };
    match key.code {
        KeyCode::Down if !found.is_empty() => {
            *pick = Some(shown.map_or(0, |at| (at + 1).min(found.len() - 1)));
        }
        KeyCode::Char('n') if ctrl && !found.is_empty() => {
            *pick = Some(shown.map_or(0, |at| (at + 1).min(found.len() - 1)));
        }
        // Above the first, nothing is chosen again, so `⏎` keeps the list.
        KeyCode::Up => *pick = shown.and_then(|at| at.checked_sub(1)),
        KeyCode::Char('p') if ctrl => *pick = shown.and_then(|at| at.checked_sub(1)),
        KeyCode::Tab => {
            if let Some(value) = found.get(shown.unwrap_or(0)) {
                complete(input, value);
                *pick = None;
            }
        }
        KeyCode::Enter => {
            let chosen = pick.is_some() || (typing && !known);
            if chosen && let Some(value) = shown.and_then(|at| found.get(at)) {
                complete(input, value);
                *pick = None;
                return vec![];
            }
            let (name, field, text) = (name.clone(), *field, input.0.value().to_owned());
            settings.pane = SettingsPane::Repo {
                name: name.clone(),
                field,
            };
            return change_repo(state, &name, field, Some(&text));
        }
        _ => {
            if let Some(request) = crate::ui::input::request(key) {
                input.0.handle(request);
                *pick = None;
            }
        }
    }
    vec![]
}

/// The suggestion `tab` and `⏎` take, of `count` matching `text`: the one
/// the arrows chose, else the first while a word is being typed. None
/// before either, so `⏎` then keeps what is typed.
pub fn highlighted(pick: Option<usize>, text: &str, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match pick {
        Some(at) => Some(at.min(count - 1)),
        None if !typed_word(text).is_empty() => Some(0),
        None => None,
    }
}

/// The word being typed: what follows the last comma.
fn typed_word(text: &str) -> &str {
    text.rsplit(',').next().unwrap_or_default().trim()
}

fn current_text(state: &State) -> Option<&str> {
    match &state.settings {
        Loadable::Ready(SettingsView {
            pane: SettingsPane::RepoEdit { input, .. },
            ..
        }) => Some(input.0.value()),
        _ => None,
    }
}

/// The key `SettingsView::match_values` keeps a field's values under: the
/// field, and for components the projects they come from. Those are the
/// repo's own Jira projects, else the ones the board's tickets are in,
/// most tickets first.
pub fn match_key(
    repos: &[RepoConfig],
    issues: &std::collections::HashMap<crate::domain::IssueKey, crate::domain::Issue>,
    name: &str,
    field: RepoField,
) -> (RepoField, Vec<String>) {
    if field != RepoField::Components {
        return (field, vec![]);
    }
    if let Some(repo) = repos.iter().find(|r| r.name == name)
        && !repo.matches.projects.is_empty()
    {
        return (field, repo.matches.projects.clone());
    }
    let mut counts: Vec<(String, usize)> = Vec::new();
    for key in issues.keys() {
        let project = key.0.split('-').next().unwrap_or_default();
        match counts.iter_mut().find(|(p, _)| p == project) {
            Some((_, n)) => *n += 1,
            None => counts.push((project.to_owned(), 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    (field, counts.into_iter().map(|(p, _)| p).collect())
}

/// Everything Jira listed for the field being typed, if it is one.
fn match_values(state: &State) -> Option<&[MatchValue]> {
    let Loadable::Ready(settings) = &state.settings else {
        return None;
    };
    let SettingsPane::RepoEdit { name, field, .. } = &settings.pane else {
        return None;
    };
    let key = match_key(&state.repos, &state.issues, name, *field);
    match settings.match_values.get(&key) {
        Some(Loadable::Ready(values)) => Some(values),
        _ => None,
    }
}

/// What can be picked while typing a field Jira lists values for: those
/// matching the word being typed and not typed already, starting with the
/// word at the start of the value, then anywhere in it or in its detail.
/// `None` when no such field is being typed.
pub fn suggestions(state: &State) -> Option<Loadable<Vec<&MatchValue>>> {
    let Loadable::Ready(settings) = &state.settings else {
        return None;
    };
    let SettingsPane::RepoEdit {
        name, field, input, ..
    } = &settings.pane
    else {
        return None;
    };
    if !field.listed_by_jira() {
        return None;
    }
    let key = match_key(&state.repos, &state.issues, name, *field);
    let values = match settings.match_values.get(&key) {
        Some(Loadable::Ready(values)) => values,
        Some(Loadable::Failed(error)) => return Some(Loadable::Failed(error.clone())),
        _ => return Some(Loadable::Loading),
    };
    Some(Loadable::Ready(matching(values, input.0.value())))
}

fn matching<'a>(values: &'a [MatchValue], text: &str) -> Vec<&'a MatchValue> {
    let typed: Vec<String> = text
        .split(',')
        .map(|word| word.trim().to_lowercase())
        .collect();
    let (word, done) = typed.split_last().expect("split gives one at least");
    let open: Vec<&MatchValue> = values
        .iter()
        .filter(|v| !done.contains(&v.value.to_lowercase()))
        .collect();
    let rank = |v: &MatchValue| {
        let value = v.value.to_lowercase();
        if value.starts_with(word.as_str()) {
            Some(0)
        } else if value.contains(word.as_str()) {
            Some(1)
        } else if v.detail.to_lowercase().contains(word.as_str()) {
            Some(2)
        } else {
            None
        }
    };
    let mut found: Vec<(usize, &MatchValue)> = open
        .into_iter()
        .filter_map(|v| rank(v).map(|r| (r, v)))
        .collect();
    // Stable: within a rank, the order they were kept in.
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, v)| v).collect()
}

/// What Jira listed, with how many board tickets have each, those first.
/// Values the board has that Jira did not list are added.
fn ranked(
    field: RepoField,
    listed: Vec<(String, String)>,
    issues: &std::collections::HashMap<crate::domain::IssueKey, crate::domain::Issue>,
) -> Vec<MatchValue> {
    let mut values: Vec<MatchValue> = Vec::new();
    let mut add = |value: &str, detail: &str, on_board: usize| match values
        .iter_mut()
        .find(|v| v.value.eq_ignore_ascii_case(value))
    {
        Some(known) => {
            known.on_board += on_board;
            if known.detail.is_empty() {
                known.detail = detail.to_owned();
            }
        }
        None => values.push(MatchValue {
            value: value.to_owned(),
            detail: detail.to_owned(),
            on_board,
        }),
    };
    for (value, detail) in &listed {
        add(value, detail, 0);
    }
    for issue in issues.values() {
        match field {
            RepoField::Projects => add(issue.key.0.split('-').next().unwrap_or_default(), "", 1),
            RepoField::Components => issue.components.iter().for_each(|c| add(c, "", 1)),
            RepoField::Labels => issue.labels.iter().for_each(|l| add(l, "", 1)),
            _ => {}
        }
    }
    values.sort_by(|a, b| {
        b.on_board
            .cmp(&a.on_board)
            .then_with(|| a.value.to_lowercase().cmp(&b.value.to_lowercase()))
    });
    values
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
            SettingsPane::RepoEdit { input, pick, .. } => {
                crate::ui::input::paste(&mut input.0, text);
                *pick = None;
            }
            SettingsPane::Sound(picker) if picker.cursor == picker.options.len() => {
                crate::ui::input::paste(&mut picker.path.0, text);
                picker.error = None;
            }
            SettingsPane::Sound(_) | SettingsPane::Event { .. } => {}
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
                    let off = turned_off(&saved.file);
                    let summary_off = is_off(&saved.file, "summary");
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
                    turn_off(state, &off);
                    if summary_off && state.summary.on().is_some() {
                        tracing::info!("the daily summary turned off in the settings");
                        state.summary = super::state::Summary::Off;
                    }
                }
                Err(error) => state.notice = Some(Notice::error(format!("Not saved: {error}"))),
            }
        }
        SettingsEvent::Sounds(names) => match &mut state.settings {
            Loadable::Ready(settings) => settings.user_sounds = names,
            _ => tracing::debug!("sounds listed without a settings screen"),
        },
        SettingsEvent::Played(Ok(())) => {}
        SettingsEvent::Played(Err(error)) => state.notice = Some(Notice::error(error)),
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
        SettingsEvent::MatchValues {
            field,
            projects,
            result,
        } => {
            let value = match result {
                Ok(listed) => Loadable::Ready(ranked(field, listed, &state.issues)),
                Err(error) => Loadable::Failed(error),
            };
            match &mut state.settings {
                Loadable::Ready(settings) => {
                    settings.match_values.insert((field, projects), value);
                }
                _ => tracing::debug!(?field, "Jira values arrived without a settings screen"),
            }
        }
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

/// The views of what `file` turns off, among Slack, Outlook, Sentry and
/// Mail. Turning one on needs a restart, which makes its client.
fn turned_off(file: &[Option<String>]) -> Vec<View> {
    [
        ("slack", View::Slack),
        ("outlook", View::Outlook),
        ("sentry", View::Sentry),
        ("mail", View::Mail),
    ]
    .into_iter()
    .filter(|(table, _)| is_off(file, table))
    .map(|(_, view)| view)
    .collect()
}

/// `enabled = false` under `[table]` in the file.
fn is_off(file: &[Option<String>], table: &str) -> bool {
    FIELDS
        .iter()
        .position(|f| f.table == table && f.key == "enabled")
        .and_then(|i| file.get(i)?.as_deref())
        == Some("false")
}

/// Leaves what was turned off at once: its view goes from the tabs and its
/// items from the palette and the other views, as after a restart.
fn turn_off(state: &mut State, views: &[View]) {
    for view in views {
        if !state.shows(*view) {
            continue;
        }
        tracing::info!(?view, "turned off in the settings");
        match view {
            View::Slack => state.slack = super::state::Slack::Off,
            View::Outlook => state.outlook = super::state::Outlook::Off,
            View::Sentry => state.sentry = super::state::Sentry::Off,
            View::Mail => state.mail = super::state::Mail::Off,
            _ => {}
        }
    }
}
