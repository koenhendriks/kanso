//! The keys of each screen, in one place: the status bar shows as many as
//! fit, most used first, and the `?` overlay shows them all.

use crate::app::state::{Focus, ItemView, MrPane, SettingsFocus, TicketPane};

/// A key, or keys, and what it does there. An empty key is a hint without
/// one, such as "type to filter".
pub type Key = (&'static str, &'static str);

pub fn keys(focus: Focus) -> &'static [Key] {
    match focus {
        Focus::Filter => &[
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
        Focus::Board => &[
            ("⏎", "menu"),
            ("/", "filter"),
            ("H/L", "move"),
            ("c/C", "claude"),
            ("O", "mr"),
            ("w", "worktree"),
            ("o", "browser"),
            ("p", "preview"),
            ("m", "scope"),
            ("S", "team/all"),
            ("u/b", "fold"),
            ("r", "refresh"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Ticket(TicketPane::Ticket) => &[
            ("j/k", "scroll"),
            ("l", "threads"),
            ("a", "chat"),
            ("c/C", "claude"),
            ("w", "worktree"),
            ("o", "browser"),
            ("O", "mr"),
            ("esc", "back"),
            ("?", "help"),
        ],
        Focus::Ticket(TicketPane::Picking { .. }) => &[
            ("j/k", "pick"),
            ("⏎", "open"),
            ("c/C", "claude"),
            ("o", "browser"),
            ("h", "back"),
            ("?", "help"),
        ],
        Focus::Ticket(TicketPane::Item(item)) | Focus::Mr(MrPane::Item(item)) => match item {
            ItemView::Thread { .. } => &[
                ("j/k", "scroll"),
                ("c/C", "claude"),
                ("o", "browser"),
                ("h", "back"),
                ("?", "help"),
            ],
            ItemView::Job { .. } => &[
                ("k/j", "scroll"),
                ("g/G", "start/end"),
                ("c/C", "claude"),
                ("o", "browser"),
                ("h", "back"),
                ("?", "help"),
            ],
        },
        Focus::Mr(MrPane::List) => &[
            ("j/k", "move"),
            ("⏎", "panel"),
            ("a", "chat"),
            ("c/C", "claude"),
            ("d", "desc"),
            ("t", "threads"),
            ("\\", "ticket"),
            ("p", "by project"),
            ("o", "browser"),
            ("r", "refresh"),
            ("q", "quit"),
            ("?", "help"),
        ],
        Focus::Mr(MrPane::Panel { .. }) => &[
            ("j/k", "move"),
            ("⏎", "fold/open"),
            ("a", "chat"),
            ("c/C", "claude"),
            ("d", "desc"),
            ("t", "threads"),
            ("\\", "ticket"),
            ("o", "browser"),
            ("h", "back"),
            ("?", "help"),
        ],
        Focus::Settings(SettingsFocus::List) => &[
            ("j/k", "move"),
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
        Focus::Settings(SettingsFocus::Boards) => &[
            ("j/k", "move"),
            ("⏎", "pick"),
            ("e", "type the id"),
            ("esc", "cancel"),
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
    ("alt+1/2/3", "board / merge requests / settings"),
    ("g/G", "first / last"),
    ("ctrl-d/u", "half a page down / up"),
    ("ctrl-z", "suspend, like a shell job"),
    ("ctrl-c", "quit"),
    ("?", "this help"),
];

/// The status bar's line: ` ⏎ menu  / filter  …`.
pub fn hint_line(focus: Focus) -> String {
    let parts: Vec<String> = keys(focus)
        .iter()
        .map(|(key, what)| {
            if key.is_empty() {
                (*what).to_owned()
            } else {
                format!("{key} {what}")
            }
        })
        .collect();
    format!(" {}", parts.join("  "))
}
