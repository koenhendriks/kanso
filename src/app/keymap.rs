use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::state::{Mode, View};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Quit,
    Left,
    Right,
    Up,
    Down,
    Top,
    Bottom,
    HalfPageDown,
    HalfPageUp,
    Open,
    Back,
    TogglePreview,
    ToggleScope,
    ToggleTeam,
    ToggleUnassigned,
    ToggleBacklog,
    Refresh,
    Claude,
    /// `C`: Claude, with the prompt opened for editing first.
    ClaudeEdit,
    Worktree,
    OpenInBrowser,
    OpenMr,
    Menu,
    MoveMenu,
    /// `H` / `L`: the ticket to the previous / next board column.
    StepLeft,
    StepRight,
    /// `/`: start typing the board filter.
    Filter,
    /// `a`: chat with Claude about the ticket or merge request.
    Chat,
    /// `?`: all keys of this screen.
    Help,
    /// `Ctrl-z`: back to the shell until `fg`.
    Suspend,
    GroupByProject,
    GoToTicket,
    JumpDescription,
    JumpThreads,
    /// Alt+number: the view at that position in `View::ALL`.
    SwitchView(usize),
    /// Settings: back to the default value.
    Reset,
    /// Settings: write the changes to the config file.
    Save,
    /// Settings: sign in to Jira and GitLab with the values entered.
    Test,
    /// Settings: drop the unsaved changes.
    Discard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalAction {
    Up,
    Down,
    Confirm,
    Cancel,
    Resume,
    New,
}

pub fn modal_action(key: KeyEvent) -> Option<ModalAction> {
    use ModalAction::*;
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return Some(Cancel);
    }
    match key.code {
        KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => Some(Down),
        KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => Some(Up),
        KeyCode::Enter => Some(Confirm),
        KeyCode::Esc | KeyCode::Char('q') => Some(Cancel),
        KeyCode::Char('r') => Some(Resume),
        KeyCode::Char('n') => Some(New),
        _ => None,
    }
}

pub fn action(view: View, mode: Mode, key: KeyEvent) -> Option<Action> {
    use Action::*;

    if key.modifiers.contains(KeyModifiers::ALT)
        && let KeyCode::Char(c) = key.code
        && let Some(number) = c.to_digit(10).filter(|n| *n > 0)
    {
        return Some(SwitchView(number as usize));
    }

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        return match key.code {
            KeyCode::Char('c') => Some(Quit),
            KeyCode::Char('z') => Some(Suspend),
            KeyCode::Char('d') => Some(HalfPageDown),
            KeyCode::Char('u') => Some(HalfPageUp),
            _ => None,
        };
    }

    if view == View::Settings {
        return match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => Some(Down),
            KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Enter | KeyCode::Char(' ') => Some(Open),
            KeyCode::Char('x') | KeyCode::Delete | KeyCode::Backspace => Some(Reset),
            KeyCode::Char('s') => Some(Save),
            KeyCode::Char('t') => Some(Test),
            KeyCode::Char('u') => Some(Discard),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('?') => Some(Help),
            _ => None,
        };
    }

    if view == View::MergeRequests {
        return match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('r') => Some(Refresh),
            KeyCode::Char('j') | KeyCode::Down => Some(Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('o') => Some(OpenInBrowser),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => Some(Right),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::BackTab => Some(Left),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('p') => Some(GroupByProject),
            KeyCode::Char('\\') => Some(GoToTicket),
            KeyCode::Char('d') => Some(JumpDescription),
            KeyCode::Char('t') => Some(JumpThreads),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('a') => Some(Chat),
            KeyCode::Char('?') => Some(Help),
            _ => None,
        };
    }

    let common = match key.code {
        KeyCode::Char('j') | KeyCode::Down => Some(Down),
        KeyCode::Char('k') | KeyCode::Up => Some(Up),
        KeyCode::Char('g') | KeyCode::Home => Some(Top),
        KeyCode::Char('G') | KeyCode::End => Some(Bottom),
        KeyCode::PageDown => Some(HalfPageDown),
        KeyCode::PageUp => Some(HalfPageUp),
        KeyCode::Char('r') => Some(Refresh),
        KeyCode::Char('c') => Some(Claude),
        KeyCode::Char('C') => Some(ClaudeEdit),
        KeyCode::Char('a') => Some(Chat),
        KeyCode::Char('?') => Some(Help),
        KeyCode::Char('w') => Some(Worktree),
        KeyCode::Char('o') => Some(OpenInBrowser),
        KeyCode::Char('O') => Some(OpenMr),
        _ => None,
    };
    if common.is_some() {
        return common;
    }

    match mode {
        Mode::Board => match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('h') | KeyCode::Left => Some(Left),
            KeyCode::Char('l') | KeyCode::Right => Some(Right),
            KeyCode::Enter => Some(Menu),
            KeyCode::Char('t') => Some(MoveMenu),
            KeyCode::Char('/') => Some(Filter),
            KeyCode::Char('H') => Some(StepLeft),
            KeyCode::Char('L') => Some(StepRight),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('p') => Some(TogglePreview),
            KeyCode::Char('m') => Some(ToggleScope),
            KeyCode::Char('S') => Some(ToggleTeam),
            KeyCode::Char('u') => Some(ToggleUnassigned),
            KeyCode::Char('b') => Some(ToggleBacklog),
            _ => None,
        },
        Mode::Detail => match key.code {
            KeyCode::Char('q')
            | KeyCode::Esc
            | KeyCode::Char('h')
            | KeyCode::Left
            | KeyCode::Backspace => Some(Back),
            // Into the review threads of the ticket's merge requests.
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => Some(Right),
            KeyCode::Enter => Some(Open),
            _ => None,
        },
    }
}
