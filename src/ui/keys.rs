//! The keys of each screen, in one place: the status bar shows as many as
//! fit, most used first, and the `?` overlay shows them all.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::keymap::{self, Action, Keymap};
use crate::app::state::{
    ClaudeFocus, Focus, ItemView, MailFocus, Mode, MrPane, OutlookFocus, SentryFocus,
    SettingsFocus, SlackFocus, TicketPane, View,
};

/// A key, or keys, and what it does there. An empty key is a hint without
/// one, such as "type to filter".
pub type Key = (&'static str, &'static str);

pub fn keys(focus: Focus) -> &'static [Key] {
    match focus {
        Focus::Filter(View::Claude) => &[
            ("", "type to search"),
            ("↑/↓", "move"),
            ("⏎", "keep"),
            ("ctrl-d", "deep search"),
            ("esc", "clear"),
        ],
        Focus::Filter(_) => &[
            ("", "type to filter"),
            ("↑/↓", "move"),
            ("⏎", "keep"),
            ("esc", "clear"),
        ],
        Focus::Ticket(TicketPane::Chat) | Focus::Mr(MrPane::Chat) => &[
            ("", "type a message"),
            ("⏎", "send"),
            ("pgup/pgdn", "scroll"),
            ("ctrl-o", "continue in Claude Code"),
            ("esc", "leave"),
        ],
        Focus::Notifications => &[
            ("j/k", "move"),
            ("⏎", "open"),
            ("/", "filter"),
            ("c/C", "claude"),
            ("O", "mr"),
            ("y", "copy link"),
            ("Y", "copy ticket link"),
            ("A", "assign me"),
            ("R", "review"),
            ("v", "verdict"),
            ("f/F", "slack"),
            ("[/]", "views"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Dashboard => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("⏎", "open"),
            ("c/C", "claude"),
            ("s", "sessions"),
            ("v", "verdict"),
            ("o", "browser"),
            ("y", "copy link"),
            ("Y", "copy ticket link"),
            ("M", "comment"),
            ("E", "sentry"),
            ("f/F", "slack"),
            ("O", "mr"),
            ("A", "assign me"),
            ("R", "review"),
            ("p", "by project"),
            ("i", "ignore"),
            ("J", "join meeting"),
            ("tab", "summary"),
            ("S", "summary again"),
            ("z", "fold summary"),
            ("[/]", "views"),
            ("r", "refresh"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Board => &[
            ("⏎", "menu"),
            ("/", "filter"),
            ("H/L", "move"),
            ("c/C", "claude"),
            ("s", "sessions"),
            ("O", "mr"),
            ("A", "assign me"),
            ("R", "review"),
            ("w", "worktree"),
            ("o", "browser"),
            ("v", "verdict"),
            ("p", "preview"),
            ("m", "scope"),
            ("P", "per person"),
            ("S", "team/all"),
            ("u/b", "fold"),
            ("i", "ignore"),
            ("Y", "copy ticket link"),
            ("M", "comment"),
            ("E", "sentry"),
            ("f/F", "slack"),
            ("r", "refresh"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Ticket(TicketPane::Ticket) => &[
            ("j/k", "scroll"),
            ("l", "sections"),
            ("a", "chat"),
            ("c/C", "claude"),
            ("s", "sessions"),
            ("w", "worktree"),
            ("o", "browser"),
            ("v", "verdict"),
            ("O", "mr"),
            ("y", "copy mr link"),
            ("A", "assign me"),
            ("R", "review"),
            ("Y", "copy ticket link"),
            ("M", "comment"),
            ("E", "sentry"),
            ("f/F", "slack"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Focus::Ticket(TicketPane::Picking { .. }) => &[
            ("j/k", "move"),
            ("⏎", "fold/open"),
            ("c/C", "claude"),
            ("v", "verdict"),
            ("o", "browser"),
            ("O", "mr"),
            ("y", "copy mr link"),
            ("A", "assign me"),
            ("R", "review"),
            ("Y", "copy ticket link"),
            ("M", "comment"),
            ("E", "sentry"),
            ("f/F", "slack"),
            ("h", "back"),
            ("?", "help"),
        ],
        Focus::Ticket(TicketPane::Item(item)) | Focus::Mr(MrPane::Item(item)) => match item {
            ItemView::Thread { .. } => &[
                ("r", "reply"),
                ("x", "resolve"),
                ("v", "verdict"),
                ("j/k", "scroll"),
                ("c/C", "claude"),
                ("o", "browser"),
                ("y", "copy mr link"),
                ("A", "assign me"),
                ("R", "review"),
                ("Y", "copy ticket link"),
                ("M", "comment"),
                ("E", "sentry"),
                ("f/F", "slack"),
                ("h", "back"),
                ("?", "help"),
            ],
            ItemView::Job { .. } => &[
                ("k/j", "scroll"),
                ("g/G", "start/end"),
                ("c/C", "claude"),
                ("v", "verdict"),
                ("o", "browser"),
                ("y", "copy mr link"),
                ("A", "assign me"),
                ("R", "review"),
                ("Y", "copy ticket link"),
                ("M", "comment"),
                ("E", "sentry"),
                ("f/F", "slack"),
                ("h", "back"),
                ("?", "help"),
            ],
        },
        Focus::Mr(MrPane::List) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("⏎", "panel"),
            ("a", "chat"),
            ("c/C", "claude"),
            ("s", "sessions"),
            ("v", "verdict"),
            ("d", "desc"),
            ("t", "threads"),
            ("\\", "ticket"),
            ("p", "by project"),
            ("o", "browser"),
            ("y", "copy link"),
            ("A", "assign me"),
            ("R", "review"),
            ("Y", "copy ticket link"),
            ("M", "comment"),
            ("E", "sentry"),
            ("f/F", "slack"),
            ("i", "ignore"),
            ("r", "refresh"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Mr(MrPane::Panel { .. }) => &[
            ("j/k", "move"),
            ("⏎", "fold/open"),
            ("a", "chat"),
            ("c/C", "claude"),
            ("s", "sessions"),
            ("v", "verdict"),
            ("d", "desc"),
            ("t", "threads"),
            ("\\", "ticket"),
            ("o", "browser"),
            ("y", "copy link"),
            ("A", "assign me"),
            ("R", "review"),
            ("Y", "copy ticket link"),
            ("M", "comment"),
            ("E", "sentry"),
            ("f/F", "slack"),
            ("i", "ignore"),
            ("h", "back"),
            ("?", "help"),
        ],
        Focus::Settings(SettingsFocus::List) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("⏎", "change"),
            ("x", "default"),
            ("s", "save"),
            ("t", "test"),
            ("u", "discard"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Settings(SettingsFocus::Editing) => {
            &[("", "type the value"), ("⏎", "keep"), ("esc", "cancel")]
        }
        Focus::Settings(SettingsFocus::Prompt) => &[
            ("", "edit the prompt"),
            ("ctrl-s", "save"),
            ("ctrl-r", "Kanso's own"),
            ("esc", "cancel"),
        ],
        Focus::Settings(SettingsFocus::Boards) => &[
            ("j/k", "move"),
            ("⏎", "pick"),
            ("e", "type the id"),
            ("esc", "cancel"),
        ],
        Focus::Claude(ClaudeFocus::List) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("⏎/c", "open"),
            ("shift-⏎", "linked chat"),
            ("x", "finish"),
            ("\\", "ticket"),
            ("O", "mr"),
            ("y", "copy mr link"),
            ("A", "assign me"),
            ("R", "review"),
            ("Y", "copy ticket link"),
            ("f/F", "slack"),
            ("[/]", "views"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Claude(ClaudeFocus::Session) => &[
            ("ctrl-]", "sessions"),
            ("ctrl-k", "palette"),
            ("alt+number", "views"),
            ("", "other keys go to Claude"),
        ],
        Focus::Claude(ClaudeFocus::Sidebar) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("⏎", "open"),
            ("shift-⏎", "linked chat"),
            ("ctrl-]/l", "back to Claude"),
            ("x", "finish"),
            ("esc", "close it"),
            ("\\", "ticket"),
            ("O", "mr"),
            ("y", "copy mr link"),
            ("A", "assign me"),
            ("R", "review"),
            ("Y", "copy ticket link"),
            ("f/F", "slack"),
            ("[/]", "views"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Settings(SettingsFocus::Ignored) => &[
            ("", "type to search"),
            ("↑/↓", "move"),
            ("⏎", "unignore"),
            ("esc", "back"),
        ],
        Focus::Settings(SettingsFocus::AddRepo) => &[
            ("", "type the path"),
            ("tab", "complete"),
            ("⏎", "add"),
            ("esc", "cancel"),
        ],
        Focus::Settings(SettingsFocus::RemoveRepo) => &[("⏎/y", "remove"), ("esc", "keep")],
        Focus::Settings(SettingsFocus::Search) => &[
            ("", "type to search"),
            ("↑/↓", "pick"),
            ("tab", "complete"),
            ("⏎", "complete/keep"),
            ("esc", "cancel"),
        ],
        Focus::Settings(SettingsFocus::Repo) => &[
            ("j/k", "move"),
            ("⏎", "change"),
            ("x", "clear"),
            ("esc", "back"),
        ],
        Focus::Settings(SettingsFocus::Event) => &[
            ("j/k", "move"),
            ("⏎", "change"),
            ("←/→", "volume"),
            ("p", "try"),
            ("x", "as for all"),
            ("esc", "back"),
        ],
        Focus::Settings(SettingsFocus::Sound) => {
            &[("j/k", "choose and play"), ("⏎", "pick"), ("esc", "back")]
        }
        Focus::Settings(SettingsFocus::SoundFile) => &[
            ("tab", "complete"),
            ("⏎", "pick"),
            ("↑", "sounds"),
            ("esc", "back"),
        ],
        Focus::Slack(SlackFocus::List) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("⏎", "open/fold"),
            ("m", "write"),
            ("a", "group"),
            ("x", "ungroup"),
            ("u", "mark unread"),
            ("c/C", "claude"),
            ("o", "browser"),
            ("R", "refresh"),
            ("[/]", "views"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Slack(SlackFocus::Conversation) => &[
            ("j/k", "move"),
            ("⏎", "actions"),
            ("l", "thread"),
            ("r", "reply"),
            ("m", "write"),
            ("e", "edit"),
            ("d", "delete"),
            ("u", "mark unread"),
            ("c/C", "claude"),
            ("\\", "ticket"),
            ("O", "mr"),
            ("o", "browser"),
            ("y", "copy link"),
            ("Y", "copy ticket link"),
            ("f/F", "slack"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Focus::Slack(SlackFocus::Thread) => &[
            ("j/k", "move"),
            ("⏎", "actions"),
            ("r", "reply"),
            ("e", "edit"),
            ("d", "delete"),
            ("u", "mark unread"),
            ("c/C", "claude"),
            ("\\", "ticket"),
            ("O", "mr"),
            ("o", "browser"),
            ("y", "copy link"),
            ("Y", "copy ticket link"),
            ("f/F", "slack"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Focus::Slack(SlackFocus::Image) => &[
            ("j/k", "next/previous"),
            ("c/C", "claude"),
            ("o", "browser"),
            ("y", "copy link"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Focus::Slack(SlackFocus::Writing) => &[
            ("", "type a message"),
            ("⏎", "send"),
            ("shift-⏎", "new line"),
            ("esc/↑", "messages"),
            ("ctrl-c", "clear"),
        ],
        Focus::Outlook(OutlookFocus::Grid) => &[
            ("h/l", "day"),
            ("j/k", "move"),
            ("⏎", "menu"),
            ("H/L", "week"),
            ("t", "this week"),
            ("w", "agenda"),
            ("p", "colleague"),
            ("esc", "my calendar"),
            ("J", "join"),
            ("x", "answer"),
            ("o", "outlook"),
            ("/", "filter"),
            ("r", "refresh"),
            ("[/]", "views"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Outlook(OutlookFocus::List) => &[
            ("j/k", "move"),
            ("⏎", "menu"),
            ("H/L", "week"),
            ("t", "this week"),
            ("w", "grid"),
            ("p", "colleague"),
            ("esc", "my calendar"),
            ("J", "join"),
            ("x", "answer"),
            ("o", "outlook"),
            ("/", "filter"),
            ("r", "refresh"),
            ("[/]", "views"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Outlook(OutlookFocus::Event) => &[
            ("j/k", "next/previous"),
            ("ctrl-d/u", "scroll"),
            ("⏎", "menu"),
            ("J", "join"),
            ("x", "answer"),
            ("o", "outlook"),
            ("H/L", "week"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Focus::Mail(MailFocus::List) => &[
            ("j/k", "move"),
            ("⏎", "open"),
            ("c/C", "claude"),
            ("x", "archive"),
            ("u", "read/unread"),
            ("!", "flag"),
            ("o", "outlook"),
            ("/", "filter"),
            ("r", "refresh"),
            ("[/]", "views"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Mail(MailFocus::Thread) => &[
            ("j/k", "scroll"),
            ("ctrl-d/u", "page"),
            ("c/C", "claude"),
            ("x", "archive"),
            ("u", "read/unread"),
            ("!", "flag"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Focus::Sentry(SentryFocus::List) => &[
            ("j/k", "move"),
            ("⏎", "details"),
            ("c/C", "claude"),
            ("o", "sentry"),
            ("y", "copy link"),
            ("x", "resolve/archive"),
            ("f/F", "slack"),
            ("\\", "ticket"),
            ("O", "mr"),
            ("Y", "copy ticket link"),
            ("M", "comment"),
            ("/", "filter"),
            ("r", "refresh"),
            ("[/]", "views"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Sentry(SentryFocus::Detail) => &[
            ("j/k", "scroll"),
            ("ctrl-d/u", "page"),
            ("c/C", "claude"),
            ("o", "sentry"),
            ("y", "copy link"),
            ("x", "resolve/archive"),
            ("f/F", "slack"),
            ("\\", "ticket"),
            ("O", "mr"),
            ("Y", "copy ticket link"),
            ("M", "comment"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Focus::Mr(MrPane::Image { .. }) => &[
            ("j/k", "next/previous"),
            ("c/C", "claude"),
            ("o", "browser"),
            ("esc", "back"),
            ("?", "help"),
        ],
    }
}

/// Keys that work on every screen, except while typing.
pub const EVERYWHERE: &[Key] = &[
    ("alt+number", "the view with that number in the tabs"),
    ("[/]", "previous / next view"),
    ("alt-left/right", "back / forward to where you were"),
    ("alt-c/C", "claude, as c/C, staying on this view"),
    ("g/G", "first / last"),
    ("ctrl-d/u", "half a page down / up"),
    ("ctrl-k", "search everything, act on it"),
    ("ctrl-z", "leave Kanso running; kanso brings it back"),
    ("ctrl-c", "quit"),
    ("?", "this help"),
];

/// The keys of the screen in view, without those of what is turned off
/// (`E` for Sentry, `f`/`F` for Slack, `J` for a meeting).
pub fn here(state: &crate::app::state::State) -> Vec<Key> {
    keys(state.focus())
        .iter()
        .copied()
        .filter(|(_, what)| match *what {
            "sentry" if !matches!(state.focus(), Focus::Sentry(_)) => state.shows(View::Sentry),
            "slack" => state.shows(View::Slack),
            "join meeting" => state.shows(View::Outlook),
            "my calendar" => state.outlook.on().is_some_and(|on| on.colleague.is_some()),
            "summary" | "summary again" | "fold summary" => state.summary.on().is_some(),
            _ => true,
        })
        .collect()
}

/// The status bar's line: ` ⏎ menu  / filter  …`.
pub fn hint_line(focus: Focus, list: &[Key], keymap: &Keymap) -> String {
    let parts: Vec<String> = shown(focus, list, keymap)
        .into_iter()
        .map(|(key, what)| {
            if key.is_empty() {
                what.to_owned()
            } else {
                format!("{key} {what}")
            }
        })
        .collect();
    format!(" {}", parts.join("  "))
}

/// `list` as it works on `focus` now: an action `[keys]` moved shows its
/// new key, and ASCII mode spells out ⏎.
pub fn shown(focus: Focus, list: &[Key], keymap: &Keymap) -> Vec<(String, &'static str)> {
    // Where the keys go through the keymap at all; typing takes them as text.
    let context = match focus {
        Focus::Filter(_)
        | Focus::Ticket(TicketPane::Chat)
        | Focus::Mr(MrPane::Chat)
        | Focus::Settings(
            SettingsFocus::Editing
            | SettingsFocus::Boards
            | SettingsFocus::Prompt
            | SettingsFocus::Ignored
            | SettingsFocus::AddRepo
            | SettingsFocus::RemoveRepo
            | SettingsFocus::Repo
            | SettingsFocus::Event
            | SettingsFocus::Sound
            | SettingsFocus::SoundFile
            | SettingsFocus::Search,
        )
        | Focus::Slack(SlackFocus::Writing)
        | Focus::Claude(ClaudeFocus::Session) => None,
        Focus::Slack(_) => Some((View::Slack, Mode::Board)),
        Focus::Claude(ClaudeFocus::List | ClaudeFocus::Sidebar) => {
            Some((View::Claude, Mode::Board))
        }
        Focus::Dashboard => Some((View::Dashboard, Mode::Board)),
        Focus::Notifications => Some((View::Notifications, Mode::Board)),
        Focus::Board => Some((View::Board, Mode::Board)),
        Focus::Ticket(_) => Some((View::Board, Mode::Detail)),
        Focus::Mr(_) => Some((View::MergeRequests, Mode::Board)),
        Focus::Settings(SettingsFocus::List) => Some((View::Settings, Mode::Board)),
        Focus::Outlook(_) => Some((View::Outlook, Mode::Board)),
        Focus::Sentry(_) => Some((View::Sentry, Mode::Board)),
        Focus::Mail(_) => Some((View::Mail, Mode::Board)),
    };
    let ascii = super::glyphs::ascii();
    list.iter()
        .map(|(key, what)| {
            // A thread's own keys go before the screen's, so `r` there is
            // reply and not the refresh the keymap would look it up as.
            let shown = match *what {
                "reply" => keymap.moved(Action::Reply).map(|c| c.label(ascii)),
                "resolve" => keymap.moved(Action::Resolve).map(|c| c.label(ascii)),
                _ => None,
            };
            let key = shown.unwrap_or_else(|| label(key, context, keymap));
            (key, *what)
        })
        .collect()
}

fn label(key: &str, context: Option<(View, Mode)>, keymap: &Keymap) -> String {
    let ascii = super::glyphs::ascii();
    // In `ctrl-d/u` the ctrl holds for the `u` too.
    let held = ["ctrl-", "alt-"].into_iter().find(|m| key.starts_with(m));
    key.split('/')
        .enumerate()
        .map(|(index, part)| {
            let event = match (index, held) {
                (0, _) | (_, None) => hint_key(part),
                (_, Some(held)) => hint_key(&format!("{held}{part}")),
            };
            let moved = context
                .zip(event)
                .and_then(|((view, mode), event)| keymap::action(view, mode, event))
                .and_then(|action| keymap.moved(action));
            match moved {
                Some(chord) => chord.label(ascii),
                None if ascii && part == "⏎" => "enter".to_owned(),
                None if ascii && part == "shift-⏎" => "shift-enter".to_owned(),
                None => part.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// The key a hint names, for the ones `[keys]` can move.
fn hint_key(text: &str) -> Option<KeyEvent> {
    let (code, modifiers) = match text {
        "⏎" => (KeyCode::Enter, KeyModifiers::NONE),
        "shift-⏎" => (KeyCode::Enter, KeyModifiers::SHIFT),
        "esc" => (KeyCode::Esc, KeyModifiers::NONE),
        _ => match text.split_once('-') {
            Some(("ctrl", rest)) => (single(rest)?, KeyModifiers::CONTROL),
            Some(("alt", rest)) => (single(rest)?, KeyModifiers::ALT),
            _ => (single(text)?, KeyModifiers::NONE),
        },
    };
    Some(KeyEvent::new(code, modifiers))
}

fn single(text: &str) -> Option<KeyCode> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(KeyCode::Char(c)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn hints_follow_keys_the_config_moved() {
        let keymap = Keymap::new(&BTreeMap::from([
            ("refresh".to_owned(), "f5".to_owned()),
            ("claude".to_owned(), "ctrl-k".to_owned()),
            ("half_page_up".to_owned(), "b".to_owned()),
        ]))
        .unwrap();
        let line = hint_line(Focus::Board, keys(Focus::Board), &keymap);
        assert!(line.contains("f5 refresh"), "{line}");
        assert!(line.contains("ctrl-k/C claude"), "{line}");
        let everywhere = shown(Focus::Board, EVERYWHERE, &keymap);
        assert!(
            everywhere.iter().any(|(key, _)| key == "ctrl-d/b"),
            "{everywhere:?}"
        );
        let typing = hint_line(
            Focus::Filter(View::Board),
            keys(Focus::Filter(View::Board)),
            &keymap,
        );
        assert!(typing.contains("⏎ keep"), "{typing}");
    }
}
