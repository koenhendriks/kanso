use std::collections::{BTreeMap, HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::state::{Mode, View};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// `Ctrl-c`: Claude, without leaving this view for the Claude view.
    ClaudeStay,
    /// `Ctrl-Shift-c`: the same, with the prompt opened for editing first.
    ClaudeEditStay,
    Worktree,
    OpenInBrowser,
    OpenMr,
    /// The link to the selected item, as rich text: its title linking to it.
    CopyLink,
    /// The address of the ticket in view.
    CopyTicketLink,
    /// Assign the merge request in view to me (GitLab).
    AssignMrToMe,
    /// Add me as a reviewer of the merge request in view (GitLab).
    ReviewMr,
    Menu,
    MoveMenu,
    /// `H` / `L`: the ticket to the previous / next board column, or the
    /// Outlook view to the previous / next week.
    StepLeft,
    StepRight,
    /// `t` in the Outlook view: jump back to this week.
    Today,
    /// `p` in the Outlook view: look at a colleague's calendar.
    Colleague,
    /// `w` in the Outlook view: the week grid or the agenda.
    Layout,
    /// `J`: join the online meeting selected in the Outlook view, or on the
    /// Dashboard the one under way or next.
    JoinMeeting,
    /// `/`: start typing the board filter.
    Filter,
    /// `a`: chat with Claude about the ticket or merge request.
    Chat,
    /// `?`: all keys of this screen.
    Help,
    /// `Ctrl-z`: back to the shell until `fg`.
    Suspend,
    GroupByProject,
    /// `P`: the All scope with a lane per assignee.
    ByPerson,
    GoToTicket,
    /// The Sentry issue a ticket or merge request is linked to.
    GoToSentry,
    JumpDescription,
    JumpThreads,
    /// Alt+number: the view at that position in `View::ALL`.
    SwitchView(usize),
    /// `[` / `]`: the view left or right of this one.
    PreviousView,
    NextView,
    /// `alt-left` / `alt-right`: back and forward through where you have
    /// been (`app::history`).
    GoBack,
    GoForward,
    /// `S` on the Dashboard: write today's summary again.
    RegenerateSummary,
    /// `z` on the Dashboard: the summary down to its headline, or back.
    FoldSummary,
    /// `Tab` on the Dashboard: the keys to the summary's references, or back.
    FocusSummary,
    /// `M`: write a comment on the ticket in view.
    Comment,
    /// In an open review thread: write a reply (`r`) or resolve it (`x`).
    Reply,
    Resolve,
    /// Move a mail conversation to the archive folder.
    Archive,
    /// Mark a mail conversation read, or unread when it is read.
    ToggleRead,
    /// Flag a mail conversation, or take its flag off.
    ToggleFlag,
    /// Accept, tentatively accept or decline a meeting.
    Respond,
    /// Settings: back to the default value.
    Reset,
    /// Settings: write the changes to the config file.
    Save,
    /// Settings: sign in to Jira and GitLab with the values entered.
    Test,
    /// Settings: drop the unsaved changes.
    Discard,
    /// `i`: keep a ticket or merge request off the lists until Settings
    /// brings it back.
    Ignore,
    /// `s`: the Claude view with the sessions of the focused item.
    Sessions,
    /// `x` in the Claude view: mark a session finished, stopping it when
    /// it runs, or not finished any more.
    Finish,
    /// Ctrl+K: search everything and act on it.
    Palette,
    /// `v`: approve the merge request in view or request changes on it.
    Verdict,
    /// Shift+Enter in the Claude view: a new chat, linked to a ticket or
    /// merge request picked from a search.
    LinkChat,
    /// `f`: the ticket or merge request in view, to someone on Slack.
    Share,
    /// `F`: the same, with the message opened for editing first.
    ShareEdit,
    /// `m` in the Slack view: write a message in the open conversation.
    Write,
    /// `a` in the Slack list: put the conversation in a group.
    Group,
    /// `x` in the Slack list: take it out of its group, or remove the group.
    Ungroup,
    /// `u` in the Slack view: the conversation, message or thread unread.
    MarkUnread,
    /// `e` on a Slack message of mine: change it.
    Edit,
    /// `d` on a Slack message of mine: delete it, once confirmed.
    Delete,
}

impl Action {
    /// The names `[keys]` in the config binds keys to.
    pub const NAMED: &[(&str, Action)] = &[
        ("quit", Action::Quit),
        ("left", Action::Left),
        ("right", Action::Right),
        ("up", Action::Up),
        ("down", Action::Down),
        ("top", Action::Top),
        ("bottom", Action::Bottom),
        ("half_page_down", Action::HalfPageDown),
        ("half_page_up", Action::HalfPageUp),
        ("open", Action::Open),
        ("back", Action::Back),
        ("preview", Action::TogglePreview),
        ("scope", Action::ToggleScope),
        ("team", Action::ToggleTeam),
        ("unassigned", Action::ToggleUnassigned),
        ("backlog", Action::ToggleBacklog),
        ("refresh", Action::Refresh),
        ("claude", Action::Claude),
        ("claude_edit", Action::ClaudeEdit),
        ("claude_stay", Action::ClaudeStay),
        ("claude_edit_stay", Action::ClaudeEditStay),
        ("worktree", Action::Worktree),
        ("browser", Action::OpenInBrowser),
        ("open_mr", Action::OpenMr),
        ("copy_link", Action::CopyLink),
        ("copy_ticket_link", Action::CopyTicketLink),
        ("assign_mr_to_me", Action::AssignMrToMe),
        ("review_mr", Action::ReviewMr),
        ("menu", Action::Menu),
        ("move_menu", Action::MoveMenu),
        ("step_left", Action::StepLeft),
        ("step_right", Action::StepRight),
        ("today", Action::Today),
        ("layout", Action::Layout),
        ("colleague", Action::Colleague),
        ("join", Action::JoinMeeting),
        ("filter", Action::Filter),
        ("chat", Action::Chat),
        ("help", Action::Help),
        ("suspend", Action::Suspend),
        ("group_by_project", Action::GroupByProject),
        ("previous_view", Action::PreviousView),
        ("go_back", Action::GoBack),
        ("go_forward", Action::GoForward),
        ("regenerate_summary", Action::RegenerateSummary),
        ("fold_summary", Action::FoldSummary),
        ("focus_summary", Action::FocusSummary),
        ("comment", Action::Comment),
        ("reply", Action::Reply),
        ("resolve", Action::Resolve),
        ("archive", Action::Archive),
        ("toggle_read", Action::ToggleRead),
        ("toggle_flag", Action::ToggleFlag),
        ("respond", Action::Respond),
        ("next_view", Action::NextView),
        ("by_person", Action::ByPerson),
        ("ticket", Action::GoToTicket),
        ("sentry", Action::GoToSentry),
        ("description", Action::JumpDescription),
        ("threads", Action::JumpThreads),
        ("reset", Action::Reset),
        ("save", Action::Save),
        ("test", Action::Test),
        ("discard", Action::Discard),
        ("ignore", Action::Ignore),
        ("sessions", Action::Sessions),
        ("finish", Action::Finish),
        ("palette", Action::Palette),
        ("verdict", Action::Verdict),
        ("link_chat", Action::LinkChat),
        ("share", Action::Share),
        ("share_edit", Action::ShareEdit),
        ("write", Action::Write),
        ("group", Action::Group),
        ("ungroup", Action::Ungroup),
        ("mark_unread", Action::MarkUnread),
        ("edit", Action::Edit),
        ("delete", Action::Delete),
    ];
}

/// A key as `[keys]` writes it, without the Shift a capital letter brings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl Chord {
    fn of(key: KeyEvent) -> Self {
        let mut modifiers = key.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT);
        if !matches!(key.code, KeyCode::Char(_)) {
            modifiers |= key.modifiers & KeyModifiers::SHIFT;
        }
        Self {
            code: capital(key),
            modifiers,
        }
    }

    /// `x`, `X`, `ctrl-x`, `alt-x`, `shift-enter`, `enter`, `esc`, `tab`, `space`,
    /// `backspace`, `delete`, `home`, `end`, `pageup`, `pagedown`, the
    /// arrows by name and `f1` to `f12`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut modifiers = KeyModifiers::NONE;
        let mut rest = text.trim();
        loop {
            if let Some(after) = rest.strip_prefix("ctrl-") {
                modifiers |= KeyModifiers::CONTROL;
                rest = after;
            } else if let Some(after) = rest.strip_prefix("alt-") {
                modifiers |= KeyModifiers::ALT;
                rest = after;
            } else if let Some(after) = rest.strip_prefix("shift-") {
                modifiers |= KeyModifiers::SHIFT;
                rest = after;
            } else {
                break;
            }
        }
        let mut chars = rest.chars();
        let code = match (chars.next(), chars.next()) {
            (Some(c), None) => KeyCode::Char(c),
            _ => match rest.to_lowercase().as_str() {
                "enter" => KeyCode::Enter,
                "esc" => KeyCode::Esc,
                "tab" => KeyCode::Tab,
                "space" => KeyCode::Char(' '),
                "backspace" => KeyCode::Backspace,
                "delete" | "del" => KeyCode::Delete,
                "home" => KeyCode::Home,
                "end" => KeyCode::End,
                "pageup" | "pgup" => KeyCode::PageUp,
                "pagedown" | "pgdn" => KeyCode::PageDown,
                "up" => KeyCode::Up,
                "down" => KeyCode::Down,
                "left" => KeyCode::Left,
                "right" => KeyCode::Right,
                name => {
                    let number: u8 = name.strip_prefix('f')?.parse().ok()?;
                    (1..=12).contains(&number).then_some(KeyCode::F(number))?
                }
            },
        };
        Some(Self::of(KeyEvent::new(code, modifiers)))
    }

    /// As the status bar and `?` show it.
    pub fn label(self, ascii: bool) -> String {
        let key = match self.code {
            KeyCode::Char(' ') => "space".to_owned(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Enter if ascii => "enter".to_owned(),
            KeyCode::Enter => "⏎".to_owned(),
            KeyCode::Esc => "esc".to_owned(),
            KeyCode::Tab => "tab".to_owned(),
            KeyCode::Backspace => "backspace".to_owned(),
            KeyCode::Delete => "del".to_owned(),
            KeyCode::Home => "home".to_owned(),
            KeyCode::End => "end".to_owned(),
            KeyCode::PageUp => "pgup".to_owned(),
            KeyCode::PageDown => "pgdn".to_owned(),
            KeyCode::Up => "up".to_owned(),
            KeyCode::Down => "down".to_owned(),
            KeyCode::Left => "left".to_owned(),
            KeyCode::Right => "right".to_owned(),
            KeyCode::F(n) => format!("f{n}"),
            other => format!("{other:?}").to_lowercase(),
        };
        let mut label = String::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            label.push_str("ctrl-");
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            label.push_str("alt-");
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            label.push_str("shift-");
        }
        label + &key
    }
}

/// With Ctrl held, terminals send Shift and a letter as the capital or as
/// the small letter with Shift beside it; this is the capital for both.
fn capital(key: KeyEvent) -> KeyCode {
    match key.code {
        KeyCode::Char(c) if key.modifiers.contains(KeyModifiers::SHIFT) => {
            KeyCode::Char(c.to_ascii_uppercase())
        }
        code => code,
    }
}

/// The keys with the config's `[keys]` applied: a key bound there does its
/// action on every screen, and the action's own keys stop doing it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keymap {
    bound: HashMap<Chord, Action>,
    /// Per moved action, the key it moved to.
    moved: HashMap<Action, Chord>,
}

impl Keymap {
    pub fn new(keys: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut keymap = Self::default();
        let mut taken: HashSet<Chord> = HashSet::new();
        for (name, key) in keys {
            let action = Action::NAMED
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, action)| *action)
                .ok_or_else(|| format!("keys.{name}: no such action"))?;
            let chord = Chord::parse(key)
                .ok_or_else(|| format!("keys.{name}: {key:?} is not a key Kanso knows"))?;
            if chord.modifiers.contains(KeyModifiers::ALT)
                && matches!(chord.code, KeyCode::Char(c) if c.is_ascii_digit())
            {
                return Err(format!("keys.{name}: alt and a number switch views"));
            }
            if !taken.insert(chord) {
                return Err(format!("keys.{name}: {key:?} is bound twice"));
            }
            keymap.bound.insert(chord, action);
            keymap.moved.insert(action, chord);
        }
        Ok(keymap)
    }

    pub fn action(&self, view: View, mode: Mode, key: KeyEvent) -> Option<Action> {
        if let Some(action) = self.bound.get(&Chord::of(key)) {
            return Some(*action);
        }
        action(view, mode, key).filter(|action| !self.moved.contains_key(action))
    }

    /// The keys of an open review thread, which go before the screen's own
    /// (`r` is refresh elsewhere).
    pub fn thread_action(&self, key: KeyEvent) -> Option<Action> {
        if let Some(action @ (Action::Reply | Action::Resolve)) = self.bound.get(&Chord::of(key)) {
            return Some(*action);
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        let action = match key.code {
            KeyCode::Char('r') => Action::Reply,
            KeyCode::Char('x') => Action::Resolve,
            _ => return None,
        };
        (!self.moved.contains_key(&action)).then_some(action)
    }

    /// The key `action` was moved to, if `[keys]` moved it.
    pub fn moved(&self, action: Action) -> Option<Chord> {
        self.moved.get(&action).copied()
    }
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
        && let Some(number) = c.to_digit(10)
    {
        return Some(SwitchView(number as usize));
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        match key.code {
            KeyCode::Left => return Some(GoBack),
            KeyCode::Right => return Some(GoForward),
            _ => {}
        }
    }

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        if capital(key) == KeyCode::Char('C') {
            return Some(ClaudeEditStay);
        }
        return match key.code {
            KeyCode::Char('c') => Some(ClaudeStay),
            KeyCode::Char('z') => Some(Suspend),
            KeyCode::Char('d') => Some(HalfPageDown),
            KeyCode::Char('u') => Some(HalfPageUp),
            KeyCode::Char('k') => Some(Palette),
            _ => None,
        };
    }

    match key.code {
        KeyCode::Char('[') => return Some(PreviousView),
        KeyCode::Char(']') => return Some(NextView),
        _ => {}
    }

    if view == View::Dashboard {
        return match key.code {
            KeyCode::Char('J') => Some(JoinMeeting),
            KeyCode::Char('S') => Some(RegenerateSummary),
            KeyCode::Char('z') => Some(FoldSummary),
            KeyCode::Tab | KeyCode::BackTab => Some(FocusSummary),
            KeyCode::Char('h') | KeyCode::Left => Some(Left),
            KeyCode::Char('l') | KeyCode::Right => Some(Right),
            KeyCode::Char('M') => Some(Comment),
            KeyCode::Char('E') => Some(GoToSentry),
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('r') => Some(Refresh),
            KeyCode::Char('j') | KeyCode::Down => Some(Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('o') => Some(OpenInBrowser),
            KeyCode::Char('y') => Some(CopyLink),
            KeyCode::Char('Y') => Some(CopyTicketLink),
            KeyCode::Char('O') => Some(OpenMr),
            KeyCode::Char('A') => Some(AssignMrToMe),
            KeyCode::Char('R') => Some(ReviewMr),
            KeyCode::Char('p') => Some(GroupByProject),
            KeyCode::Char('i') => Some(Ignore),
            KeyCode::Char('s') => Some(Sessions),
            KeyCode::Char('v') => Some(Verdict),
            KeyCode::Char('f') => Some(Share),
            KeyCode::Char('F') => Some(ShareEdit),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('/') => Some(Filter),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('?') => Some(Help),
            _ => None,
        };
    }

    if view == View::Notifications {
        return match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('j') | KeyCode::Down => Some(Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('O') => Some(OpenMr),
            KeyCode::Char('A') => Some(AssignMrToMe),
            KeyCode::Char('R') => Some(ReviewMr),
            KeyCode::Char('v') => Some(Verdict),
            KeyCode::Char('y') => Some(CopyLink),
            KeyCode::Char('Y') => Some(CopyTicketLink),
            KeyCode::Char('f') => Some(Share),
            KeyCode::Char('F') => Some(ShareEdit),
            KeyCode::Char('/') => Some(Filter),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('?') => Some(Help),
            _ => None,
        };
    }

    // The list; a shown session takes its keys before the keymap does.
    if view == View::Claude {
        return match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('j') | KeyCode::Down => Some(Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => Some(LinkChat),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('\\') => Some(GoToTicket),
            KeyCode::Char('E') => Some(GoToSentry),
            KeyCode::Char('O') => Some(OpenMr),
            KeyCode::Char('A') => Some(AssignMrToMe),
            KeyCode::Char('R') => Some(ReviewMr),
            KeyCode::Char('y') => Some(CopyLink),
            KeyCode::Char('Y') => Some(CopyTicketLink),
            KeyCode::Char('f') => Some(Share),
            KeyCode::Char('F') => Some(ShareEdit),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => Some(Right),
            KeyCode::Char('x') => Some(Finish),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('/') => Some(Filter),
            KeyCode::Char('?') => Some(Help),
            _ => None,
        };
    }

    if view == View::Slack {
        return match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('j') | KeyCode::Down => Some(Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => Some(Right),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::BackTab => Some(Left),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('m') => Some(Write),
            KeyCode::Char('a') => Some(Group),
            KeyCode::Char('x') => Some(Ungroup),
            KeyCode::Char('u') => Some(MarkUnread),
            KeyCode::Char('e') => Some(Edit),
            KeyCode::Char('d') => Some(Delete),
            KeyCode::Char('r') => Some(Reply),
            KeyCode::Char('R') => Some(Refresh),
            KeyCode::Char('o') => Some(OpenInBrowser),
            KeyCode::Char('y') => Some(CopyLink),
            KeyCode::Char('Y') => Some(CopyTicketLink),
            KeyCode::Char('\\') => Some(GoToTicket),
            KeyCode::Char('E') => Some(GoToSentry),
            KeyCode::Char('O') => Some(OpenMr),
            KeyCode::Char('f') => Some(Share),
            KeyCode::Char('F') => Some(ShareEdit),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('/') => Some(Filter),
            KeyCode::Char('?') => Some(Help),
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
            KeyCode::Char('/') => Some(Filter),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('?') => Some(Help),
            _ => None,
        };
    }

    if view == View::Outlook {
        return match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('r') => Some(Refresh),
            KeyCode::Char('j') | KeyCode::Down => Some(Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Char('H') => Some(StepLeft),
            KeyCode::Char('L') => Some(StepRight),
            // Across days in the grid; in the agenda they open and close.
            KeyCode::Char('h') | KeyCode::Left => Some(Left),
            KeyCode::Char('l') | KeyCode::Right => Some(Right),
            KeyCode::Char('t') => Some(Today),
            KeyCode::Char('w') => Some(Layout),
            KeyCode::Char('p') => Some(Colleague),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('o') => Some(OpenInBrowser),
            KeyCode::Char('J') => Some(JoinMeeting),
            KeyCode::Char('x') => Some(Respond),
            KeyCode::Char('/') => Some(Filter),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('?') => Some(Help),
            _ => None,
        };
    }

    if view == View::Mail {
        return match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('r') => Some(Refresh),
            KeyCode::Char('j') | KeyCode::Down => Some(Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => Some(Right),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::BackTab => Some(Left),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('o') => Some(OpenInBrowser),
            KeyCode::Char('x') => Some(Archive),
            KeyCode::Char('u') => Some(ToggleRead),
            KeyCode::Char('!') => Some(ToggleFlag),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('/') => Some(Filter),
            KeyCode::Char('?') => Some(Help),
            _ => None,
        };
    }

    if view == View::Sentry {
        return match key.code {
            KeyCode::Char('q') => Some(Quit),
            KeyCode::Char('r') => Some(Refresh),
            KeyCode::Char('j') | KeyCode::Down => Some(Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Up),
            KeyCode::Char('g') | KeyCode::Home => Some(Top),
            KeyCode::Char('G') | KeyCode::End => Some(Bottom),
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => Some(Right),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::BackTab => Some(Left),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('o') => Some(OpenInBrowser),
            KeyCode::Char('y') => Some(CopyLink),
            KeyCode::Char('Y') => Some(CopyTicketLink),
            KeyCode::Char('\\') => Some(GoToTicket),
            KeyCode::Char('O') => Some(OpenMr),
            KeyCode::Char('A') => Some(AssignMrToMe),
            KeyCode::Char('R') => Some(ReviewMr),
            KeyCode::Char('M') => Some(Comment),
            KeyCode::Char('x') => Some(Resolve),
            KeyCode::Char('f') => Some(Share),
            KeyCode::Char('F') => Some(ShareEdit),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('/') => Some(Filter),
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
            KeyCode::PageDown => Some(HalfPageDown),
            KeyCode::PageUp => Some(HalfPageUp),
            KeyCode::Enter => Some(Open),
            KeyCode::Char('o') => Some(OpenInBrowser),
            KeyCode::Char('y') => Some(CopyLink),
            KeyCode::Char('Y') => Some(CopyTicketLink),
            KeyCode::Char('A') => Some(AssignMrToMe),
            KeyCode::Char('R') => Some(ReviewMr),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => Some(Right),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::BackTab => Some(Left),
            KeyCode::Esc => Some(Back),
            KeyCode::Char('p') => Some(GroupByProject),
            KeyCode::Char('\\') => Some(GoToTicket),
            KeyCode::Char('E') => Some(GoToSentry),
            KeyCode::Char('M') => Some(Comment),
            KeyCode::Char('d') => Some(JumpDescription),
            KeyCode::Char('t') => Some(JumpThreads),
            KeyCode::Char('i') => Some(Ignore),
            KeyCode::Char('s') => Some(Sessions),
            KeyCode::Char('v') => Some(Verdict),
            KeyCode::Char('f') => Some(Share),
            KeyCode::Char('F') => Some(ShareEdit),
            KeyCode::Char('c') => Some(Claude),
            KeyCode::Char('C') => Some(ClaudeEdit),
            KeyCode::Char('a') => Some(Chat),
            KeyCode::Char('/') => Some(Filter),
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
        KeyCode::Char('A') => Some(AssignMrToMe),
        KeyCode::Char('R') => Some(ReviewMr),
        KeyCode::Char('s') => Some(Sessions),
        KeyCode::Char('v') => Some(Verdict),
        KeyCode::Char('f') => Some(Share),
        KeyCode::Char('F') => Some(ShareEdit),
        KeyCode::Char('M') => Some(Comment),
        KeyCode::Char('E') => Some(GoToSentry),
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
            KeyCode::Char('P') => Some(ByPerson),
            KeyCode::Char('S') => Some(ToggleTeam),
            KeyCode::Char('u') => Some(ToggleUnassigned),
            KeyCode::Char('b') => Some(ToggleBacklog),
            KeyCode::Char('i') => Some(Ignore),
            KeyCode::Char('Y') => Some(CopyTicketLink),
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
            KeyCode::Char('y') => Some(CopyLink),
            KeyCode::Char('Y') => Some(CopyTicketLink),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn keymap(pairs: &[(&str, &str)]) -> Result<Keymap, String> {
        Keymap::new(
            &pairs
                .iter()
                .map(|(a, k)| ((*a).to_owned(), (*k).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn a_moved_action_answers_to_its_new_key_only() {
        let keymap = keymap(&[("refresh", "R"), ("down", "n")]).unwrap();
        let board = |key| keymap.action(View::Board, Mode::Board, key);
        // A capital arrives with Shift, which `[keys]` leaves unwritten.
        assert_eq!(
            board(press(KeyCode::Char('R'), KeyModifiers::SHIFT)),
            Some(Action::Refresh)
        );
        assert_eq!(board(press(KeyCode::Char('r'), KeyModifiers::NONE)), None);
        assert_eq!(
            board(press(KeyCode::Char('n'), KeyModifiers::NONE)),
            Some(Action::Down)
        );
        assert_eq!(board(press(KeyCode::Char('j'), KeyModifiers::NONE)), None);
        assert_eq!(
            board(press(KeyCode::Down, KeyModifiers::NONE)),
            None,
            "the arrow was one of its keys too"
        );
        assert_eq!(
            board(press(KeyCode::Char('k'), KeyModifiers::NONE)),
            Some(Action::Up),
            "what was not moved stays"
        );
        let settings = keymap.action(
            View::Settings,
            Mode::Board,
            press(KeyCode::Char('n'), KeyModifiers::NONE),
        );
        assert_eq!(settings, Some(Action::Down), "on every screen");
    }

    #[test]
    fn ctrl_shift_c_arrives_as_either_letter() {
        let both = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        let on_board = |keymap: &Keymap, key| keymap.action(View::Board, Mode::Board, key);
        let plain = Keymap::default();
        assert_eq!(
            on_board(&plain, press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(Action::ClaudeStay)
        );
        for key in [
            press(KeyCode::Char('c'), both),
            press(KeyCode::Char('C'), both),
        ] {
            assert_eq!(on_board(&plain, key), Some(Action::ClaudeEditStay));
            for written in ["ctrl-shift-c", "ctrl-C"] {
                let moved = keymap(&[("refresh", written)]).unwrap();
                assert_eq!(on_board(&moved, key), Some(Action::Refresh), "{written}");
            }
        }
        let quits = keymap(&[("quit", "ctrl-c")]).unwrap();
        assert_eq!(
            on_board(&quits, press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(Action::Quit)
        );
    }

    #[test]
    fn keys_are_written_as_the_help_shows_them() {
        for text in [
            "x", "X", "ctrl-x", "alt-x", "enter", "esc", "f5", "pagedown", "space",
        ] {
            let chord = Chord::parse(text).unwrap();
            assert_eq!(Chord::parse(&chord.label(true)), Some(chord), "{text}");
        }
        assert_eq!(Chord::parse("f13"), None);
        assert_eq!(Chord::parse("hyper-x"), None);
    }

    #[test]
    fn conflicts_and_unknown_names_are_refused() {
        assert!(
            keymap(&[("refresh", "R"), ("chat", "R")])
                .unwrap_err()
                .contains("twice")
        );
        assert!(
            keymap(&[("reload", "R")])
                .unwrap_err()
                .contains("no such action")
        );
        assert!(
            keymap(&[("help", "alt-2")])
                .unwrap_err()
                .contains("switch views")
        );
    }
}
