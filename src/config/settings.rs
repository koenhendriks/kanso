//! What the settings screen can change, and how its text turns into config.
//! Changes are written with `toml_edit`, key by key, so the rest of the
//! file, comments included, stays as it was.

use super::secret::SecretSource;
use super::{Config, ConfigDoc, RepoConfig, WorktreeStrategy};
use crate::domain::notify::EventKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Toggle,
    Choice(&'static [&'static str]),
    /// Comma-separated.
    List,
    /// `env:NAME`, `cmd:COMMAND`, `keyring:ENTRY`, or the token itself.
    Secret,
    /// Whether this kind is in `[notifications] events`.
    Event(EventKind),
    /// A notification sound: one of Kanso's or the user's by name, a file,
    /// or `off`; picked from a list.
    Sound,
    /// 0 to 100.
    Volume,
    /// A kind's own sound and volume, in `[notifications.sounds]` and
    /// `[notifications.volumes]`; changed beside the kind's row, so they
    /// have none of their own.
    EventSound(EventKind),
    EventVolume(EventKind),
    /// Whether a kind plays a sound at all, in `[notifications.play]`.
    EventPlay(EventKind),
}

impl Kind {
    /// Whether the field has a row in the settings list.
    pub fn listed(self) -> bool {
        !matches!(
            self,
            Self::EventSound(_) | Self::EventVolume(_) | Self::EventPlay(_)
        )
    }
}

/// When a change takes effect: what is read per use applies right away,
/// what is set up at startup (clients, sync loops, the theme) on restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applies {
    Now,
    Restart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub section: &'static str,
    pub table: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    /// What applies while the key is not set.
    pub default: &'static str,
    pub help: &'static str,
    pub applies: Applies,
}

const fn field(
    section: &'static str,
    (table, key): (&'static str, &'static str),
    label: &'static str,
    kind: Kind,
    default: &'static str,
    help: &'static str,
    applies: Applies,
) -> Field {
    Field {
        section,
        table,
        key,
        label,
        kind,
        default,
        help,
        applies,
    }
}

const fn event(kind: EventKind, label: &'static str, help: &'static str) -> Field {
    field(
        "Notifications",
        ("notifications", "events"),
        label,
        Kind::Event(kind),
        "on",
        help,
        Applies::Now,
    )
}

use Applies::{Now, Restart};

/// Every field: the listed ones, then each notification kind's sound (on
/// or not, which, how loud).
pub static FIELDS: std::sync::LazyLock<Vec<Field>> = std::sync::LazyLock::new(|| {
    let mut fields = LISTED.to_vec();
    for kind in EventKind::ALL {
        fields.push(field(
            "Notifications",
            ("notifications.play", event_name(kind)),
            "Play",
            Kind::EventPlay(kind),
            "true",
            "Whether this notification plays a sound",
            Now,
        ));
        fields.push(field(
            "Notifications",
            ("notifications.sounds", event_name(kind)),
            "Sound",
            Kind::EventSound(kind),
            "",
            "This notification's own sound; unset plays the one for all",
            Now,
        ));
        fields.push(field(
            "Notifications",
            ("notifications.volumes", event_name(kind)),
            "Volume",
            Kind::EventVolume(kind),
            "",
            "This notification's own volume, 0 to 100; unset uses the one for all",
            Now,
        ));
    }
    fields
});

/// The index in `FIELDS` of the field of `kind`.
pub fn index_of(kind: Kind) -> usize {
    FIELDS
        .iter()
        .position(|field| field.kind == kind)
        .expect("every kind used has a field")
}

const LISTED: &[Field] = &[
    field(
        "Jira",
        ("jira", "host"),
        "Site",
        Kind::Text,
        "",
        "Your Jira site, e.g. https://example.atlassian.net",
        Restart,
    ),
    field(
        "Jira",
        ("jira", "email"),
        "Email",
        Kind::Text,
        "",
        "The email you sign in to Jira with",
        Restart,
    ),
    field(
        "Jira",
        ("jira", "token"),
        "Token",
        Kind::Secret,
        "",
        "env:NAME, cmd:COMMAND, keyring:ENTRY, or the API token itself",
        Restart,
    ),
    field(
        "Jira",
        ("jira", "board_id"),
        "Board",
        Kind::Number,
        "",
        "The board Kanso shows; ⏎ picks it from the boards Jira lists",
        Restart,
    ),
    field(
        "Jira",
        ("jira", "team"),
        "Team",
        Kind::Text,
        "none",
        "Active sprints whose name contains this are shown; empty shows all",
        Restart,
    ),
    field(
        "Jira",
        ("jira", "backlog_sprint"),
        "Backlog sprint",
        Kind::Text,
        "<team> Backlog",
        "The inactive sprint shown as the backlog lane; empty turns it off",
        Restart,
    ),
    field(
        "Jira",
        ("jira", "only_active_sprint"),
        "Active sprints only",
        Kind::Toggle,
        "true",
        "On sprint boards, only tickets in active sprints",
        Restart,
    ),
    field(
        "Jira",
        ("jira", "jql_extra"),
        "Extra JQL",
        Kind::Text,
        "",
        "Added to the board's query, e.g. component = API",
        Restart,
    ),
    field(
        "GitLab",
        ("gitlab", "host"),
        "Site",
        Kind::Text,
        "",
        "Your GitLab, e.g. https://gitlab.com; empty turns GitLab off",
        Restart,
    ),
    field(
        "GitLab",
        ("gitlab", "token"),
        "Token",
        Kind::Secret,
        "",
        "env:NAME, cmd:COMMAND, keyring:ENTRY, or the token itself",
        Restart,
    ),
    field(
        "GitLab",
        ("gitlab", "projects"),
        "Extra projects",
        Kind::List,
        "",
        "Projects to watch besides your repos' origins, e.g. group/api, group/web",
        Restart,
    ),
    field(
        "Slack",
        ("slack", "enabled"),
        "On",
        Kind::Toggle,
        "true",
        "Send tickets and merge requests to Slack with f and F",
        Restart,
    ),
    field(
        "Slack",
        ("slack", "token"),
        "Token",
        Kind::Secret,
        "",
        "The xoxc- token of your Slack login in the browser; kanso slack login sets it",
        Restart,
    ),
    field(
        "Slack",
        ("slack", "cookie"),
        "Cookie d",
        Kind::Secret,
        "",
        "The d cookie of the same login; the token only works with it",
        Restart,
    ),
    field(
        "Sentry",
        ("sentry", "enabled"),
        "On",
        Kind::Toggle,
        "true",
        "The Sentry view, through the sentry CLI and its own sign-in (sentry auth login)",
        Restart,
    ),
    field(
        "Sentry",
        ("sentry", "target"),
        "Organization",
        Kind::Text,
        "",
        "org/ for all its projects or org/project; empty for the one the CLI is signed in to",
        Restart,
    ),
    field(
        "Sentry",
        ("sentry", "query"),
        "Search",
        Kind::Text,
        "is:unresolved",
        "In Sentry's search syntax, e.g. is:unresolved level:error",
        Restart,
    ),
    field(
        "Sentry",
        ("sentry", "limit"),
        "Issues",
        Kind::Number,
        "100",
        "How many issues to list, the latest seen first",
        Restart,
    ),
    field(
        "Calendar",
        ("outlook", "enabled"),
        "On",
        Kind::Toggle,
        "false",
        "The Calendar view: your Outlook calendar and meeting reminders; kanso mail login turns it on",
        Restart,
    ),
    field(
        "Calendar",
        ("outlook", "source"),
        "Calendar from",
        Kind::Choice(&["auto", "ews", "feed"]),
        "auto",
        "auto reads over Exchange with the mail sign-in (attendees, x answers) and falls back to the feed",
        Restart,
    ),
    field(
        "Calendar",
        ("outlook", "remind_minutes"),
        "Remind",
        Kind::Number,
        "5",
        "Minutes before a meeting its reminder shows; 0 for none",
        Restart,
    ),
    field(
        "Mail",
        ("mail", "enabled"),
        "On",
        Kind::Toggle,
        "false",
        "The Mail view, over IMAP with your own sign-in; kanso mail login signs in and turns it on",
        Restart,
    ),
    field(
        "Mail",
        ("mail", "archive"),
        "Archive to",
        Kind::Text,
        "",
        "The folder x moves mail to; empty for the server's archive folder, else Archive",
        Restart,
    ),
    field(
        "Mail",
        ("mail", "limit"),
        "Messages",
        Kind::Number,
        "200",
        "How many of the newest inbox messages to list",
        Restart,
    ),
    field(
        "Mail",
        ("mail", "remote_images"),
        "Web pictures",
        Kind::Toggle,
        "true",
        "Show pictures mail loads from the web; off keeps tracking pixels from telling senders you read it",
        Restart,
    ),
    field(
        "Worktree",
        ("worktree", "strategy"),
        "Strategy",
        Kind::Choice(&["worktree", "checkout", "none"]),
        "worktree",
        "A worktree per ticket, a branch in the repo itself, or neither",
        Now,
    ),
    field(
        "Worktree",
        ("worktree", "root"),
        "Root",
        Kind::Text,
        "<repo>.worktrees",
        "Where worktrees go; empty puts them next to the repo",
        Now,
    ),
    field(
        "Worktree",
        ("worktree", "branch_template"),
        "Branch name",
        Kind::Text,
        "{key}-{slug}",
        "{key} and {slug} are filled in",
        Now,
    ),
    field(
        "Claude",
        ("claude", "binary"),
        "Program",
        Kind::Text,
        "claude",
        "The Claude Code command",
        Now,
    ),
    field(
        "Claude",
        ("claude", "extra_args"),
        "Extra arguments",
        Kind::List,
        "",
        "Passed to every claude command, e.g. --model, opus",
        Now,
    ),
    field(
        "Claude",
        ("claude", "models"),
        "Models to pick",
        Kind::List,
        "fable, opus, sonnet, haiku",
        "What C offers for --model, after Claude's own default",
        Restart,
    ),
    field(
        "Claude",
        ("claude", "context_budget_chars"),
        "Context size",
        Kind::Number,
        "12000",
        "Characters of ticket and merge request context Claude gets",
        Now,
    ),
    field(
        "Daily summary",
        ("summary", "enabled"),
        "On",
        Kind::Toggle,
        "true",
        "What to focus on today, at the top of the Dashboard, written by Claude once a day",
        Restart,
    ),
    field(
        "Daily summary",
        ("summary", "model"),
        "Model",
        Kind::Text,
        "opus",
        "The Claude model that writes it: opus, sonnet, fable, haiku or a full model name",
        Now,
    ),
    field(
        "Daily summary",
        ("summary", "effort"),
        "Effort",
        Kind::Choice(&["low", "medium", "high", "xhigh", "max"]),
        "medium",
        "How hard it thinks; higher takes longer",
        Now,
    ),
    field(
        "Sync",
        ("sync", "jira_interval_secs"),
        "Jira every",
        Kind::Number,
        "60",
        "Seconds between Jira syncs",
        Restart,
    ),
    field(
        "Sync",
        ("sync", "gitlab_interval_secs"),
        "GitLab every",
        Kind::Number,
        "30",
        "Seconds between GitLab syncs, at least 5",
        Restart,
    ),
    field(
        "Sync",
        ("sync", "gitlab_active_interval_secs"),
        "While a pipeline runs",
        Kind::Number,
        "10",
        "Seconds between GitLab syncs while a pipeline you watch runs",
        Restart,
    ),
    field(
        "Sync",
        ("sync", "sentry_interval_secs"),
        "Sentry every",
        Kind::Number,
        "300",
        "Seconds between Sentry listings, at least 60",
        Restart,
    ),
    field(
        "Sync",
        ("sync", "mail_interval_secs"),
        "Mail every",
        Kind::Number,
        "120",
        "Seconds between inbox listings, at least 30",
        Restart,
    ),
    field(
        "Notifications",
        ("notifications", "enabled"),
        "Enabled",
        Kind::Toggle,
        "true",
        "Desktop notifications about your work",
        Now,
    ),
    field(
        "Notifications",
        ("notifications", "sound"),
        "Sound",
        Kind::Sound,
        "default",
        "Played with each notification: one of Kanso's, one of yours in sounds/ beside the config, a file, or off",
        Now,
    ),
    field(
        "Notifications",
        ("notifications", "volume"),
        "Volume",
        Kind::Volume,
        "100",
        "0 to 100, for each notification without its own (⏎ on a notification sets that)",
        Now,
    ),
    event(
        EventKind::PipelineFailed,
        "Pipeline failed",
        "A pipeline of your merge request failed",
    ),
    event(
        EventKind::PipelinePassed,
        "Pipeline passed",
        "A pipeline of your merge request passed after running",
    ),
    event(
        EventKind::MrApproved,
        "Approved",
        "Someone approved your merge request",
    ),
    event(
        EventKind::NewThread,
        "New thread",
        "Your merge request got new unresolved threads",
    ),
    event(
        EventKind::ReviewRequested,
        "Review asked",
        "Someone asked for your review",
    ),
    event(
        EventKind::AssignedToMe,
        "Assigned to you",
        "Someone else assigned a ticket to you",
    ),
    event(
        EventKind::StatusChangedByOther,
        "Moved by someone",
        "Someone else moved one of your tickets",
    ),
    event(
        EventKind::ClaudeDone,
        "Claude is done",
        "A Claude session in tmux finished and waits for you",
    ),
    event(
        EventKind::AwaitingReply,
        "Reply wanted",
        "Threads on your merge request wait for your reply",
    ),
    event(
        EventKind::Conflicts,
        "Conflicts",
        "Your merge request has conflicts",
    ),
    event(
        EventKind::ReadyToMerge,
        "Ready to merge",
        "Your merge request is approved and green",
    ),
    event(
        EventKind::DraftReady,
        "Draft is green",
        "Your draft merge request has a green pipeline",
    ),
    event(
        EventKind::TeamReview,
        "Team review",
        "A teammate's merge request needs approval",
    ),
    event(
        EventKind::NoMergeRequest,
        "No merge request",
        "A ticket of yours is in progress without a merge request",
    ),
    event(
        EventKind::Meeting,
        "Meeting soon",
        "A meeting in your Outlook calendar starts soon",
    ),
    field(
        "Interface",
        ("ui", "default_scope"),
        "Board shows",
        Kind::Choice(&["mine-unassigned", "mine", "all"]),
        "mine-unassigned",
        "Which tickets the board starts with (m cycles)",
        Restart,
    ),
    field(
        "Interface",
        ("ui", "theme"),
        "Colors",
        Kind::Choice(&["auto", "terminal"]),
        "auto",
        "auto: the Omarchy theme when there is one, else the terminal's",
        Restart,
    ),
    field(
        "Interface",
        ("ui", "ascii"),
        "ASCII only",
        Kind::Toggle,
        "false",
        "Plain ASCII borders, arrows and marks, for fonts without them",
        Restart,
    ),
    field(
        "Interface",
        ("ui", "other_claude_sessions"),
        "Other Claude sessions",
        Kind::Choice(&["folded", "open", "hidden"]),
        "folded",
        "Claude sessions Kanso did not start, in the Claude view: folded under their title, open, or not listed",
        Restart,
    ),
    field(
        "Interface",
        ("ui", "tray"),
        "Tray icon",
        Kind::Toggle,
        "true",
        "An icon in the desktop's tray: a click brings Kanso up, its menu restarts or quits it",
        Restart,
    ),
    field(
        "Interface",
        ("ui", "quit_to_tray"),
        "q hides to the tray",
        Kind::Toggle,
        "true",
        "With the tray icon, q closes the terminal and Kanso keeps running behind the icon; Quit Kanso in its menu quits",
        Restart,
    ),
    field(
        "Interface",
        ("ui", "start_at_login"),
        "Start at login",
        Kind::Toggle,
        "false",
        "Kanso starts when you log in, so it has synced and written the day's summary by the time you open it",
        Now,
    ),
    field(
        "Interface",
        ("ui", "start_minimized"),
        "Start in the tray",
        Kind::Toggle,
        "true",
        "Started at login, Kanso runs behind the tray icon without a window; kanso or the icon shows it. Off opens it in a terminal",
        Now,
    ),
];

/// What the settings can change of one `[[repos]]` entry. Changes are
/// written right away, key by key, like adding or removing the repo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepoField {
    Aliases,
    Projects,
    Components,
    Labels,
    Default,
    Strategy,
    Setup,
}

/// `Strategy` cycles through these; the first leaves the key out.
const STRATEGIES: [Option<WorktreeStrategy>; 4] = [
    None,
    Some(WorktreeStrategy::Worktree),
    Some(WorktreeStrategy::Checkout),
    Some(WorktreeStrategy::None),
];

impl RepoField {
    pub const ALL: [Self; 7] = [
        Self::Aliases,
        Self::Projects,
        Self::Components,
        Self::Labels,
        Self::Default,
        Self::Strategy,
        Self::Setup,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Aliases => "Aliases",
            Self::Projects => "Jira projects",
            Self::Components => "Components",
            Self::Labels => "Labels",
            Self::Default => "Default",
            Self::Strategy => "Strategy",
            Self::Setup => "Setup",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::Aliases => {
                "Other names tickets use for it, e.g. rf: a summary, component or label saying one opens it here"
            }
            Self::Projects => "Tickets of these Jira projects open here, e.g. ORB",
            Self::Components => "Tickets with one of these components open here",
            Self::Labels => "Tickets with one of these labels open here",
            Self::Default => "Offered when nothing about a ticket names a repo",
            Self::Strategy => "Overrides Worktree strategy for this repo",
            Self::Setup => "Commands run in a new worktree, separated by ;",
        }
    }

    /// Typed with values Jira lists to pick from.
    pub fn listed_by_jira(self) -> bool {
        matches!(self, Self::Projects | Self::Components | Self::Labels)
    }

    /// Typed as text; the rest change on `⏎`.
    pub fn typed(self) -> bool {
        !matches!(self, Self::Default | Self::Strategy)
    }

    fn list(self, repo: &RepoConfig) -> &[String] {
        match self {
            Self::Aliases => &repo.aliases,
            Self::Projects => &repo.matches.projects,
            Self::Components => &repo.matches.components,
            Self::Labels => &repo.matches.labels,
            Self::Setup => &repo.post_worktree,
            Self::Default | Self::Strategy => &[],
        }
    }

    fn separator(self) -> char {
        if self == Self::Setup { ';' } else { ',' }
    }

    /// The value as the settings show it, also as the text that edits it;
    /// empty when not set.
    pub fn text(self, repo: &RepoConfig) -> String {
        match self {
            Self::Default => if repo.default { "on" } else { "off" }.to_owned(),
            Self::Strategy => repo
                .strategy
                .map(strategy_name)
                .unwrap_or_default()
                .to_owned(),
            _ => self.list(repo).join(&format!("{} ", self.separator())),
        }
    }

    /// `repo` with `text` typed for this field, or, for a toggle or choice,
    /// moved on to its next value. `None` for `text` clears the field.
    pub fn change(self, repo: &mut RepoConfig, text: Option<&str>) {
        let items = || -> Vec<String> {
            let mut items: Vec<String> = Vec::new();
            for item in text
                .unwrap_or_default()
                .split(self.separator())
                .map(str::trim)
            {
                if !item.is_empty() && !items.iter().any(|i| i.eq_ignore_ascii_case(item)) {
                    items.push(item.to_owned());
                }
            }
            items
        };
        match self {
            Self::Aliases => repo.aliases = items(),
            Self::Projects => repo.matches.projects = items(),
            Self::Components => repo.matches.components = items(),
            Self::Labels => repo.matches.labels = items(),
            Self::Setup => repo.post_worktree = items(),
            Self::Default => repo.default = text.is_some() && !repo.default,
            Self::Strategy => {
                repo.strategy = match text {
                    None => None,
                    Some(_) => {
                        let at = STRATEGIES.iter().position(|s| *s == repo.strategy);
                        STRATEGIES[at.map_or(0, |at| (at + 1) % STRATEGIES.len())]
                    }
                };
            }
        }
    }

    /// The `[[repos]]` key it is written to, inside `match` for the rules.
    pub fn key(self) -> (Option<&'static str>, &'static str) {
        match self {
            Self::Aliases => (None, "aliases"),
            Self::Projects => (Some("match"), "projects"),
            Self::Components => (Some("match"), "components"),
            Self::Labels => (Some("match"), "labels"),
            Self::Default => (None, "default"),
            Self::Strategy => (None, "strategy"),
            Self::Setup => (None, "post_worktree"),
        }
    }

    /// The value to write, `None` to leave the key out.
    pub fn value(self, repo: &RepoConfig) -> Option<toml_edit::Value> {
        match self {
            Self::Default => repo.default.then(|| true.into()),
            Self::Strategy => repo.strategy.map(|s| strategy_name(s).into()),
            _ => {
                let list = self.list(repo);
                (!list.is_empty())
                    .then(|| toml_edit::Value::Array(list.iter().map(String::as_str).collect()))
            }
        }
    }
}

pub fn strategy_name(strategy: WorktreeStrategy) -> &'static str {
    match strategy {
        WorktreeStrategy::Worktree => "worktree",
        WorktreeStrategy::Checkout => "checkout",
        WorktreeStrategy::None => "none",
    }
}

/// The config file's text per field; `None` where the default applies.
pub fn read(doc: &ConfigDoc) -> Vec<Option<String>> {
    let events = doc.text("notifications", "events");
    FIELDS
        .iter()
        .map(|field| match field.kind {
            Kind::Secret => doc.secret(field.table, field.key).map(|s| secret_text(&s)),
            Kind::Event(kind) => events.as_ref().map(|list| {
                let on = list.split(',').any(|e| e.trim() == event_name(kind));
                if on { "on" } else { "off" }.to_owned()
            }),
            _ => doc.text(field.table, field.key),
        })
        .collect()
}

/// Writes `changes` (field index, new text or `None` for the default)
/// into `doc` and returns the config it now makes, if that is valid.
pub fn apply(doc: &mut ConfigDoc, changes: &[(usize, Option<String>)]) -> Result<Config, String> {
    let mut events_changed = false;
    for (index, change) in changes {
        let field = FIELDS.get(*index).ok_or("no such setting")?;
        let (table, key) = (field.table, field.key);
        if let Kind::Event(_) = field.kind {
            events_changed = true;
            continue;
        }
        let Some(text) = change else {
            doc.remove(table, key);
            continue;
        };
        let text = text.trim();
        match field.kind {
            Kind::Text => doc.set_str(table, key, text),
            Kind::Number => {
                let number: i64 = text
                    .parse()
                    .map_err(|_| format!("{}: {text:?} is not a whole number", field.label))?;
                doc.set_int(table, key, number);
            }
            Kind::Toggle | Kind::EventPlay(_) => doc.set_bool(table, key, text == "true"),
            Kind::Sound | Kind::EventSound(_) => {
                if text.is_empty() {
                    return Err(format!("{}: a sound's name, a file, or off", field.label));
                }
                doc.set_str(table, key, text);
            }
            Kind::Volume | Kind::EventVolume(_) => {
                let volume = text
                    .trim_end_matches('%')
                    .parse::<u8>()
                    .ok()
                    .filter(|v| *v <= 100)
                    .ok_or_else(|| format!("{}: 0 to 100, not {text:?}", field.label))?;
                doc.set_int(table, key, i64::from(volume));
            }
            Kind::Choice(options) => {
                if !options.contains(&text) {
                    return Err(format!("{}: one of {}", field.label, options.join(", ")));
                }
                doc.set_str(table, key, text);
            }
            Kind::List => {
                let items: Vec<String> = text
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                doc.set_list(table, key, &items);
            }
            Kind::Secret => doc.set_secret(table, key, &parse_secret(text)),
            Kind::Event(_) => {}
        }
    }
    if events_changed {
        // The list as it would be with every event change applied.
        let current = read(doc);
        let on: Vec<String> = FIELDS
            .iter()
            .enumerate()
            .filter_map(|(index, field)| match field.kind {
                Kind::Event(kind) => {
                    let text = changes
                        .iter()
                        .find(|(i, _)| *i == index)
                        .map(|(_, change)| change.clone().unwrap_or_else(|| "on".into()))
                        .or_else(|| current[index].clone())
                        .unwrap_or_else(|| "on".into());
                    (text == "on").then(|| event_name(kind).to_owned())
                }
                _ => None,
            })
            .collect();
        doc.set_list("notifications", "events", &on);
    }
    doc.to_config().map_err(|e| e.to_string())
}

/// How a secret source shows, also as the text that edits it. A token in
/// the file itself is not shown.
pub fn secret_text(source: &SecretSource) -> String {
    match source {
        SecretSource::Env { env } => format!("env:{env}"),
        SecretSource::Cmd { cmd } => format!("cmd:{cmd}"),
        SecretSource::Keyring { keyring } => format!("keyring:{keyring}"),
        SecretSource::Plain(_) => HIDDEN.to_owned(),
    }
}

/// Shown for a token kept in the config file itself.
pub const HIDDEN: &str = "(in this file, hidden)";

/// Where a token typed in plain for `field` is kept instead of the file.
pub fn keyring_entry(field: &Field) -> Option<&'static str> {
    match (field.kind, field.table) {
        (Kind::Secret, "jira") => Some(super::JIRA_KEYRING_ENTRY),
        (Kind::Secret, "gitlab") => Some(super::GITLAB_KEYRING_ENTRY),
        _ => None,
    }
}

/// A token typed as itself, not as where to find it.
pub fn is_plain_secret(text: &str) -> bool {
    matches!(parse_secret(text), SecretSource::Plain(_))
}

fn parse_secret(text: &str) -> SecretSource {
    let text = text.trim();
    if let Some(env) = text.strip_prefix("env:") {
        SecretSource::Env {
            env: env.trim().to_owned(),
        }
    } else if let Some(cmd) = text.strip_prefix("cmd:") {
        SecretSource::Cmd {
            cmd: cmd.trim().to_owned(),
        }
    } else if let Some(keyring) = text.strip_prefix("keyring:") {
        SecretSource::Keyring {
            keyring: keyring.trim().to_owned(),
        }
    } else {
        SecretSource::Plain(text.to_owned())
    }
}

pub const fn event_name(kind: EventKind) -> &'static str {
    match kind {
        EventKind::PipelineFailed => "pipeline_failed",
        EventKind::PipelinePassed => "pipeline_passed",
        EventKind::MrApproved => "mr_approved",
        EventKind::NewThread => "new_thread",
        EventKind::ReviewRequested => "review_requested",
        EventKind::AssignedToMe => "assigned_to_me",
        EventKind::StatusChangedByOther => "status_changed_by_other",
        EventKind::ClaudeDone => "claude_done",
        EventKind::AwaitingReply => "awaiting_reply",
        EventKind::Conflicts => "conflicts",
        EventKind::ReadyToMerge => "ready_to_merge",
        EventKind::DraftReady => "draft_ready",
        EventKind::TeamReview => "team_review",
        EventKind::NoMergeRequest => "no_merge_request",
        EventKind::Meeting => "meeting",
    }
}

/// Labels of the changed fields that apply only after a restart.
pub fn on_restart(changes: &[(usize, Option<String>)]) -> Vec<&'static str> {
    let mut labels = Vec::new();
    for (index, _) in changes {
        if let Some(field) = FIELDS.get(*index)
            && field.applies == Applies::Restart
            && !labels.contains(&field.label)
        {
            labels.push(field.label);
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"# My Kanso config
[jira]
host = "https://example.atlassian.net" # the site
email = "me@example.com"
token = { cmd = "pass show jira" }
# Feature Teams
board_id = 42

[sync]
# slower, the VPN is slow
jira_interval_secs = 120
"#;

    fn doc() -> (tempfile::TempDir, ConfigDoc) {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, FILE).unwrap();
        let doc = ConfigDoc::open(&path).unwrap();
        (dir, doc)
    }

    fn index(table: &str, key: &str, label: &str) -> usize {
        FIELDS
            .iter()
            .position(|f| f.table == table && f.key == key && f.label == label)
            .unwrap()
    }

    #[test]
    fn reads_what_is_set_and_leaves_the_rest_to_defaults() {
        let (_dir, doc) = doc();
        let values = read(&doc);
        assert_eq!(
            values[index("jira", "token", "Token")].as_deref(),
            Some("cmd:pass show jira")
        );
        assert_eq!(
            values[index("jira", "board_id", "Board")].as_deref(),
            Some("42")
        );
        assert_eq!(
            values[index("sync", "jira_interval_secs", "Jira every")].as_deref(),
            Some("120")
        );
        assert_eq!(values[index("worktree", "strategy", "Strategy")], None);
        assert_eq!(
            values[index("notifications", "events", "Pipeline failed")],
            None
        );
    }

    #[test]
    fn changes_keep_the_comments_and_untouched_keys() {
        let (_dir, mut doc) = doc();
        let config = apply(
            &mut doc,
            &[
                (index("sync", "jira_interval_secs", "Jira every"), None),
                (
                    index("worktree", "strategy", "Strategy"),
                    Some("checkout".into()),
                ),
                (
                    index("claude", "extra_args", "Extra arguments"),
                    Some("--model, opus".into()),
                ),
                (
                    index("jira", "token", "Token"),
                    Some("keyring:jira-token".into()),
                ),
                (index("jira", "board_id", "Board"), Some("43".into())),
                (
                    index("notifications", "events", "Pipeline passed"),
                    Some("off".into()),
                ),
            ],
        )
        .unwrap();
        assert_eq!(config.sync.jira_interval_secs, 60, "back to the default");
        assert_eq!(config.claude.extra_args, ["--model", "opus"]);
        assert!(
            !config
                .notifications
                .events
                .contains(&EventKind::PipelinePassed)
        );
        assert_eq!(config.notifications.events.len(), EventKind::ALL.len() - 1);
        doc.save().unwrap();
        let text = std::fs::read_to_string(doc.path()).unwrap();
        assert!(text.starts_with(
            "# My Kanso config\n[jira]\nhost = \"https://example.atlassian.net\" # the site\n"
        ));
        assert!(
            text.contains("# Feature Teams\nboard_id = 43\n"),
            "a changed value keeps its comment: {text}"
        );
        assert!(
            !text.contains("jira_interval_secs"),
            "a reset key is left out, with the comment about it"
        );
        assert!(text.contains(r#"token = { keyring = "jira-token" }"#));
        assert!(text.contains(r#"strategy = "checkout""#));
    }

    #[test]
    fn a_notifications_own_sound_and_volume_go_in_tables_of_their_own() {
        let (_dir, mut doc) = doc();
        let meeting_sound = index_of(Kind::EventSound(EventKind::Meeting));
        let meeting_volume = index_of(Kind::EventVolume(EventKind::Meeting));
        let config = apply(
            &mut doc,
            &[
                (index_of(Kind::Sound), Some("reverb".into())),
                (index_of(Kind::Volume), Some("70".into())),
                (meeting_sound, Some("~/Music/gong.ogg".into())),
                (meeting_volume, Some("100".into())),
            ],
        )
        .unwrap();
        let notifications = &config.notifications;
        assert_eq!(
            notifications.sound(EventKind::Meeting),
            ("~/Music/gong.ogg", 100)
        );
        assert_eq!(notifications.sound(EventKind::Conflicts), ("reverb", 70));
        doc.save().unwrap();
        let text = std::fs::read_to_string(doc.path()).unwrap();
        assert!(
            text.contains("[notifications.sounds]\nmeeting = \"~/Music/gong.ogg\""),
            "{text}"
        );
        let values = read(&doc);
        assert_eq!(values[meeting_volume].as_deref(), Some("100"));

        assert!(
            apply(&mut doc, &[(meeting_volume, Some("120".into()))])
                .unwrap_err()
                .contains("0 to 100")
        );
        // Back to the ones for all: the tables go with their last key.
        apply(&mut doc, &[(meeting_sound, None), (meeting_volume, None)]).unwrap();
        doc.save().unwrap();
        let text = std::fs::read_to_string(doc.path()).unwrap();
        assert!(!text.contains("[notifications.sounds]"), "{text}");
        assert!(!text.contains("[notifications.volumes]"), "{text}");
    }

    #[test]
    fn a_notification_can_be_kept_quiet_and_keep_its_sound() {
        let (_dir, mut doc) = doc();
        let meeting_sound = index_of(Kind::EventSound(EventKind::Meeting));
        let meeting_play = index_of(Kind::EventPlay(EventKind::Meeting));
        let config = apply(
            &mut doc,
            &[
                (meeting_sound, Some("pling".into())),
                (meeting_play, Some("false".into())),
            ],
        )
        .unwrap();
        let notifications = &config.notifications;
        assert_eq!(
            notifications.sound(EventKind::Meeting),
            (crate::sound::OFF, 0)
        );
        assert_eq!(notifications.sound(EventKind::Conflicts).0, "default");
        doc.save().unwrap();
        let text = std::fs::read_to_string(doc.path()).unwrap();
        assert!(
            text.contains("[notifications.play]\nmeeting = false"),
            "{text}"
        );
        assert_eq!(read(&doc)[meeting_play].as_deref(), Some("false"));

        let config = apply(&mut doc, &[(meeting_play, None)]).unwrap();
        assert_eq!(config.notifications.sound(EventKind::Meeting).0, "pling");
    }

    #[test]
    fn invalid_changes_are_refused_before_anything_is_written() {
        let (_dir, mut doc) = doc();
        let board = index("jira", "board_id", "Board");
        assert!(
            apply(&mut doc, &[(board, Some("forty".into()))])
                .unwrap_err()
                .contains("whole number")
        );
        let site = index("jira", "host", "Site");
        assert!(
            apply(&mut doc, &[(site, Some("example.atlassian.net".into()))])
                .unwrap_err()
                .contains("https://")
        );
        let strategy = index("worktree", "strategy", "Strategy");
        assert!(
            apply(&mut doc, &[(strategy, Some("window".into()))])
                .unwrap_err()
                .contains("one of")
        );
        assert_eq!(std::fs::read_to_string(doc.path()).unwrap(), FILE);
    }

    #[test]
    fn secrets_are_typed_with_a_prefix_and_a_pasted_token_is_hidden() {
        assert!(
            matches!(parse_secret("env:KANSO_TOKEN"), SecretSource::Env { env } if env == "KANSO_TOKEN")
        );
        assert!(
            matches!(parse_secret("keyring: jira-token"), SecretSource::Keyring { keyring } if keyring == "jira-token")
        );
        assert!(matches!(parse_secret("ATATT3x"), SecretSource::Plain(t) if t == "ATATT3x"));
        assert_eq!(secret_text(&SecretSource::Plain("ATATT3x".into())), HIDDEN);
        assert!(is_plain_secret("ATATT3x") && !is_plain_secret("cmd:pass jira"));
        let token = &FIELDS[index("gitlab", "token", "Token")];
        assert_eq!(keyring_entry(token), Some("gitlab-token"));
        assert_eq!(
            keyring_entry(&FIELDS[index("jira", "email", "Email")]),
            None
        );
    }

    #[test]
    fn repo_fields_are_typed_as_lists_and_toggled() {
        let mut repo: RepoConfig = toml::from_str(
            "name = \"riverfront\"\npath = \"~/Code/riverfront\"\nmatch = { components = [\"Shop\"] }",
        )
        .unwrap();
        assert_eq!(RepoField::Components.text(&repo), "Shop");
        RepoField::Aliases.change(&mut repo, Some(" rf, front ,, RF "));
        assert_eq!(repo.aliases, ["rf", "front"], "trimmed, once each");
        assert_eq!(RepoField::Aliases.text(&repo), "rf, front");
        RepoField::Setup.change(
            &mut repo,
            Some("cp ../.env .env; composer install, quietly"),
        );
        assert_eq!(
            repo.post_worktree,
            ["cp ../.env .env", "composer install, quietly"]
        );
        assert_eq!(
            RepoField::Setup.text(&repo),
            "cp ../.env .env; composer install, quietly"
        );

        assert_eq!(RepoField::Default.text(&repo), "off");
        RepoField::Default.change(&mut repo, Some(""));
        assert!(repo.default);
        RepoField::Default.change(&mut repo, None);
        assert!(!repo.default, "cleared");

        assert_eq!(RepoField::Strategy.text(&repo), "");
        RepoField::Strategy.change(&mut repo, Some(""));
        assert_eq!(RepoField::Strategy.text(&repo), "worktree");
        RepoField::Strategy.change(&mut repo, Some(""));
        RepoField::Strategy.change(&mut repo, Some(""));
        RepoField::Strategy.change(&mut repo, Some(""));
        assert_eq!(repo.strategy, None, "round to the Worktree setting");
        RepoField::Components.change(&mut repo, None);
        assert!(repo.matches.components.is_empty());
        assert!(RepoField::Components.value(&repo).is_none());
    }

    #[test]
    fn every_event_kind_has_a_field() {
        for kind in EventKind::ALL {
            assert!(
                FIELDS.iter().any(|f| f.kind == Kind::Event(kind)),
                "{kind:?}"
            );
        }
    }
}
