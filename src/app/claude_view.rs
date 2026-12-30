//! The Claude view (Alt+4): the Claude sessions Kanso started, running ones
//! first, and one of them shown in the view itself. `rows` is pure; the
//! rest moves the cursor, opens sessions and passes keys to the one shown.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jiff::{SignedDuration, Timestamp};

use super::cmd::Cmd;
use super::keymap::Action;
use super::msg::TermEvent;
use super::state::{ClaudePane, ListFilter, LocalIndex, Notice, Others, Side, State, View};
use crate::claude::Intent;
use crate::domain::local_session::{self, Found, Indexed, LocalSessions};
use crate::domain::{ClaudeSession, IssueKey, MrId, OtherSession};
use crate::term::keys;

/// Rows `PageUp` / `PageDown` and `Ctrl-d` / `Ctrl-u` move.
const PAGE: usize = 5;

/// How long ended sessions stay listed, to be continued.
const RECENT: SignedDuration = SignedDuration::from_hours(14 * 24);

/// How long the index of sessions on this PC is used before the view,
/// shown again, reads the transcripts that changed.
const INDEX_FRESH: SignedDuration = SignedDuration::from_secs(60);

/// The most sessions on this PC one search lists; its title counts all.
const FOUND_MAX: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    New,
    Running,
    Recent,
    /// Unfinished and idle for longer than `RECENT`: only while filtering,
    /// so an old chat can still be found.
    Older,
    Others,
    Finished,
    /// Sessions on this PC the `/` search found in their transcripts.
    Found,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Self::New => "New chat",
            Self::Running => "Running",
            Self::Recent => "Recent",
            Self::Older => "Older",
            Self::Others => "Not started by Kanso",
            Self::Finished => "Finished",
            Self::Found => "Other sessions on this PC",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row<'a> {
    /// `⏎` starts a chat about nothing, shift-`⏎` one linked to a ticket
    /// or merge request.
    NewChat,
    Session {
        section: Section,
        session: &'a ClaudeSession,
    },
    /// Folds and unfolds the sessions Kanso did not start.
    OthersTitle {
        count: usize,
    },
    Other(&'a OtherSession),
    /// Folds and unfolds the finished sessions.
    FinishedTitle {
        count: usize,
    },
    Found {
        session: &'a Indexed,
        found: &'a Found,
    },
    /// The transcripts are still being read, the first time.
    Indexing,
}

impl Row<'_> {
    pub fn section(&self) -> Section {
        match self {
            Self::NewChat => Section::New,
            Self::Session { section, .. } => *section,
            Self::OthersTitle { .. } | Self::Other(_) => Section::Others,
            Self::FinishedTitle { .. } => Section::Finished,
            Self::Found { .. } | Self::Indexing => Section::Found,
        }
    }

    /// The same for as long as the row is listed.
    pub fn id(&self) -> String {
        match self {
            Self::NewChat => "new".to_owned(),
            Self::Session { session, .. } => session.session_id.clone(),
            Self::OthersTitle { .. } => "others".to_owned(),
            Self::Other(other) => format!("other:{}", other.pid),
            Self::FinishedTitle { .. } => "finished".to_owned(),
            Self::Found { session, .. } => format!("found:{}", session.session.id),
            Self::Indexing => "indexing".to_owned(),
        }
    }
}

/// Every row, section after section: New chat, running sessions, the ones that
/// ended in the last two weeks, newest first, the sessions Kanso did not
/// start, then the finished ones, latest finished first; the last two
/// only their title while folded.
///
/// The `/` filter leaves the sessions that match, and opens the folded
/// sections, so a match is never hidden in one; New chat is not a match.
/// It also finds the sessions left out for being old.
pub fn rows(state: &State, now: Timestamp) -> Vec<Row<'_>> {
    let mut filter = state.claude_view.filter.matcher();
    let filtering = filter.is_some();
    let mut matches = |text: String| filter.as_mut().is_none_or(|f| f.matches_text(&text));
    let mut running = Vec::new();
    let mut recent = Vec::new();
    let mut older = Vec::new();
    let mut finished = Vec::new();
    let others: Vec<&OtherSession> = state
        .other_sessions
        .iter()
        .filter(|other| matches(other_text(other)))
        .collect();
    for session in state
        .sessions
        .iter()
        .filter(|session| matches(session_text(state, session)))
    {
        if session.finished_at.is_some() {
            finished.push(session);
        } else if state.session_running(session) {
            running.push(session);
        } else if session.last_used_at >= now - RECENT {
            recent.push(session);
        } else if filtering {
            older.push(session);
        }
    }
    for list in [&mut running, &mut recent, &mut older] {
        list.sort_by(|a, b| {
            b.last_used_at
                .cmp(&a.last_used_at)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
    }
    finished.sort_by(|a, b| {
        b.finished_at
            .cmp(&a.finished_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    let mut rows: Vec<Row> = (!filtering).then_some(Row::NewChat).into_iter().collect();
    rows.extend(
        running
            .into_iter()
            .map(|session| Row::Session {
                section: Section::Running,
                session,
            })
            .chain(recent.into_iter().map(|session| Row::Session {
                section: Section::Recent,
                session,
            }))
            .chain(older.into_iter().map(|session| Row::Session {
                section: Section::Older,
                session,
            })),
    );
    let fold = state.claude_view.others;
    if fold != Others::Hidden && !others.is_empty() {
        rows.push(Row::OthersTitle {
            count: others.len(),
        });
        if fold == Others::Open || filtering {
            rows.extend(others.into_iter().map(Row::Other));
        }
    }
    if !finished.is_empty() {
        rows.push(Row::FinishedTitle {
            count: finished.len(),
        });
        if state.claude_view.finished_open || filtering {
            rows.extend(finished.into_iter().map(|session| Row::Session {
                section: Section::Finished,
                session,
            }));
        }
    }
    if filtering && fold != Others::Hidden {
        match state.local_sessions.sessions() {
            Some(index) => rows.extend(state.claude_view.found.iter().take(FOUND_MAX).filter_map(
                |found| {
                    index
                        .get(&found.id)
                        .map(|session| Row::Found { session, found })
                },
            )),
            None if matches!(state.local_sessions, LocalIndex::Reading(_)) => {
                rows.push(Row::Indexing);
            }
            None => {}
        }
    }
    rows
}

/// The Claude view shown: the transcripts on this PC are read for its
/// search, again when they were read over a minute ago, so a session
/// started meanwhile can be found.
pub fn shown(state: &mut State) -> Vec<Cmd> {
    if state.claude_view.others == Others::Hidden {
        return vec![];
    }
    let kept = match &state.local_sessions {
        LocalIndex::Reading(_) => return vec![],
        LocalIndex::Read { at, .. } if Timestamp::now() < *at + INDEX_FRESH => return vec![],
        LocalIndex::Read { sessions, .. } => Some(sessions.clone()),
        LocalIndex::NotRead => None,
    };
    state.local_sessions = LocalIndex::Reading(kept);
    vec![Cmd::IndexLocalSessions]
}

pub fn indexed(state: &mut State, sessions: std::sync::Arc<LocalSessions>) {
    state.local_sessions = LocalIndex::Read {
        sessions,
        at: Timestamp::now(),
    };
    refind(state);
    if state.view == View::Claude {
        state.dirty = true;
    }
}

/// Searches the sessions on this PC for the `/` query, leaving out those
/// the view lists already: Kanso's own and those running elsewhere.
pub fn refind(state: &mut State) {
    let query = state.claude_view.filter.query().trim();
    let found = match state.local_sessions.sessions() {
        Some(index) if !query.is_empty() && state.claude_view.others != Others::Hidden => {
            let running: Vec<&str> = state
                .other_sessions
                .iter()
                .filter_map(|other| other.session_id.as_deref())
                .collect();
            let listed = |s: &&Indexed| {
                state.sessions.get(&s.session.id).is_some()
                    || running.contains(&s.session.id.as_str())
            };
            local_session::search(
                index.sessions.iter().filter(|s| !listed(s)),
                query,
                state.claude_view.deep,
            )
        }
        _ => vec![],
    };
    state.claude_view.found = found;
}

/// `ctrl-d` while typing the `/` query: Claude's replies are searched
/// too, or no longer.
pub fn toggle_deep(state: &mut State) {
    state.claude_view.deep = !state.claude_view.deep;
    refind(state);
    reselect(state);
}

/// A session found on this PC: one running or kept in the background
/// opens with `claude attach`; any other is continued in the background
/// first, in the folder it ran in, as Claude only resumes it there.
pub fn open_found(state: &mut State, id: &str) -> Vec<Cmd> {
    let Some(index) = state.local_sessions.sessions() else {
        return vec![];
    };
    let Some(found) = index.get(id) else {
        return vec![];
    };
    let name = format!("attach-{id}");
    if state.tmux_live.contains(&name) {
        return show_tmux(state, &name);
    }
    let Some(cwd) = found
        .session
        .cwd
        .as_deref()
        .map(std::path::PathBuf::from)
        .filter(|cwd| cwd.is_dir())
    else {
        state.notice = Some(Notice::error(format!(
            "{} no longer exists; Claude continues a session only in the folder it ran in",
            found.session.cwd.as_deref().unwrap_or("Its folder")
        )));
        return vec![];
    };
    let cmd = match index.jobs.get(id) {
        Some(short) => {
            tracing::info!(session = %id, %short, "opening a session from this PC with claude attach");
            Cmd::AttachBackground {
                name: name.clone(),
                id: short.clone(),
                cwd,
            }
        }
        None => {
            tracing::info!(session = %id, "continuing a session from this PC in the background");
            Cmd::ResumeBackground {
                name: name.clone(),
                session_id: id.to_owned(),
                cwd,
            }
        }
    };
    state.claude_view.pane = ClaudePane::Opening {
        session_id: name,
        side: Side::Session,
    };
    vec![cmd]
}

/// What the `/` filter looks through: what the row shows, where the
/// session works, and the ticket or merge requests its item is linked to,
/// so a ticket's key finds the chats about its merge requests too.
fn session_text(state: &State, session: &ClaudeSession) -> String {
    let mut text = format!(
        "{} {} {} {} {} {}",
        session.key,
        session.label,
        session.doing(),
        item_title(state, &session.key).unwrap_or_default(),
        session.repo,
        session.branch.as_deref().unwrap_or("")
    );
    for key in linked_keys(state, &session.key) {
        text.push(' ');
        text.push_str(&key);
    }
    text
}

pub fn linked_keys(state: &State, key: &IssueKey) -> Vec<String> {
    if key.0.contains('!') {
        return state
            .ticket_of(&MrId(key.0.clone()))
            .map(|ticket| ticket.0.clone())
            .into_iter()
            .collect();
    }
    item_keys(state, key)
        .into_iter()
        .skip(1)
        .map(|mr| mr.0)
        .collect()
}

fn other_text(other: &OtherSession) -> String {
    format!(
        "{} {} {} {}",
        other.cwd.display(),
        other.branch.as_deref().unwrap_or(""),
        other.ticket.as_ref().map_or("", |key| key.0.as_str()),
        other.tty.as_deref().unwrap_or("")
    )
}

/// After the filter changed: the cursor stays on its row while that still
/// shows, else goes to the first match, so `⏎` opens what is under it.
pub fn reselect(state: &mut State) {
    let rows = rows(state, Timestamp::now());
    let view = &state.claude_view;
    if view
        .selected
        .as_ref()
        .is_some_and(|id| rows.iter().any(|row| row.id() == *id))
    {
        return;
    }
    let first = rows.first().map(Row::id);
    state.claude_view.selected = first;
    state.claude_view.row = 0;
}

/// The row of the selected one: the one with the remembered id, or the
/// remembered row when it is gone.
pub fn cursor(state: &State, rows: &[Row]) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let view = &state.claude_view;
    view.selected
        .as_ref()
        .and_then(|id| rows.iter().position(|row| row.id() == *id))
        .or(Some(view.row.min(rows.len() - 1)))
}

/// What the item a session is about is called: the ticket's summary or
/// the merge request's title, when Kanso has it.
pub fn item_title(state: &State, key: &IssueKey) -> Option<String> {
    if key.0.contains('!') {
        return state
            .gitlab
            .get(&MrId(key.0.clone()))
            .map(|mr| mr.title.clone());
    }
    state.issue(key).map(|issue| issue.summary.clone())
}

/// The keys whose sessions belong to an item: a ticket's own and those of
/// its merge requests, or a merge request's.
pub fn item_keys(state: &State, key: &IssueKey) -> Vec<IssueKey> {
    let mut keys = vec![key.clone()];
    keys.extend(
        state
            .gitlab
            .links
            .get(key)
            .into_iter()
            .flatten()
            .map(|id| IssueKey(id.0.clone())),
    );
    keys
}

/// `s` on an item: the Claude view with every session listed and the
/// cursor on the item's. Its latest session running on Kanso's tmux
/// server opens beside the list with the keys; without one, the list has
/// them, and a session that is open stays open.
pub fn show_item(state: &mut State, key: IssueKey) -> Vec<Cmd> {
    let keys = item_keys(state, &key);
    let mut sessions: Vec<&ClaudeSession> = state
        .sessions
        .iter()
        .filter(|s| keys.contains(&s.key))
        .collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s.last_used_at));
    let Some(latest) = sessions.first() else {
        state.notice = Some(Notice::info(format!(
            "{key} has no Claude sessions yet; c starts one"
        )));
        return vec![];
    };
    let latest = (*latest).clone();
    let running = sessions
        .iter()
        .find(|s| s.finished_at.is_none() && s.in_kanso_tmux() && state.session_running(s))
        .map(|s| s.session_id.clone());
    match running {
        // Claude gets the keys.
        Some(id) => show_session(state, &id),
        None => {
            state.view = View::Claude;
            select(state, &latest.session_id);
            if latest.finished_at.is_some() {
                state.claude_view.finished_open = true;
            }
            state.claude_view.pane.focus(Side::Sidebar);
            vec![]
        }
    }
}

/// Shows a session running on Kanso's tmux server in the view, beside the
/// list, with the keys going to it.
pub fn show_session(state: &mut State, session_id: &str) -> Vec<Cmd> {
    state.view = View::Claude;
    select(state, session_id);
    show_tmux(state, session_id)
}

/// Shows tmux session `name` of Kanso's server beside the list.
fn show_tmux(state: &mut State, name: &str) -> Vec<Cmd> {
    if state.claude_view.pane.session_id() == Some(name) {
        state.claude_view.pane.focus(Side::Session);
        return vec![];
    }
    state.claude_view.pane = ClaudePane::Opening {
        session_id: name.to_owned(),
        side: Side::Session,
    };
    vec![Cmd::Attach(name.to_owned())]
}

/// A session Kanso did not start. A background one (`claude --bg`) opens
/// in the view through `claude attach`, in a session of Kanso's tmux
/// server, and keeps running when that ends; another runs in a terminal
/// Kanso cannot show.
pub fn open_other(state: &mut State, other: &OtherSession) -> Vec<Cmd> {
    let Some(name) = other.attach_name() else {
        state.notice = Some(Notice::info(match &other.tty {
            Some(tty) => format!(
                "Started outside Kanso, in the terminal on {tty}; only background sessions (claude --bg) open here"
            ),
            None => "Started outside Kanso; Kanso cannot show it".to_owned(),
        }));
        return vec![];
    };
    if state.tmux_live.contains(&name) {
        return show_tmux(state, &name);
    }
    let Some(id) = other.attach_id() else {
        return vec![];
    };
    tracing::info!(%id, pid = other.pid, "opening a background session with claude attach");
    state.claude_view.pane = ClaudePane::Opening {
        session_id: name.clone(),
        side: Side::Session,
    };
    vec![Cmd::AttachBackground {
        name,
        id,
        cwd: other.cwd.clone(),
    }]
}

/// The label of what the view shows in tmux session `name`: a session
/// Kanso started, or a background one opened with `claude attach`.
pub fn shown_label(state: &State, name: &str) -> String {
    if let Some(session) = state.sessions.get(name) {
        return session.label.clone();
    }
    state
        .other_sessions
        .iter()
        .find(|other| other.attach_name().as_deref() == Some(name))
        .and_then(|other| {
            other
                .name
                .clone()
                .or_else(|| other.ticket.as_ref().map(|k| k.0.clone()))
        })
        .or_else(|| {
            let id = name.strip_prefix("attach-")?;
            Some(state.local_sessions.sessions()?.get(id)?.title.clone())
        })
        .unwrap_or_else(|| "the session".to_owned())
}

/// Ctrl-] goes from the open session to the list beside it and back.
/// It sends 0x1d, which crossterm reads as Ctrl-5 unless the terminal
/// reports keys in full.
pub fn is_switch_key(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char(']' | '5'))
}

/// The cursor on session `id`, dropping the `/` filter when that hides it.
pub fn select(state: &mut State, id: &str) {
    if state.claude_view.filter != ListFilter::Off
        && !rows(state, Timestamp::now())
            .iter()
            .any(|row| row.id() == id)
    {
        tracing::debug!(
            session = id,
            "Claude view filter dropped: it hid the one shown"
        );
        state.claude_view.filter = ListFilter::Off;
    }
    state.claude_view.selected = Some(id.to_owned());
}

/// The keys to the open session again, from the list beside it.
pub fn focus_session(state: &mut State) -> Vec<Cmd> {
    if let Some(id) = state.claude_view.pane.session_id() {
        let id = id.to_owned();
        select(state, &id);
    }
    state.claude_view.pane.focus(Side::Session);
    vec![]
}

/// `⏎`, or the dashboard's "Claude is done": the session shown, wherever
/// it is. A finished one is not finished any more.
pub fn open(state: &mut State, session_id: &str) -> Vec<Cmd> {
    let mut cmds = match state.sessions.get_mut(session_id) {
        Some(session) if session.finished_at.is_some() => {
            session.finished_at = None;
            vec![Cmd::SaveSession(Box::new(session.clone()))]
        }
        _ => vec![],
    };
    cmds.extend(show_or_resume(state, session_id));
    cmds
}

fn show_or_resume(state: &mut State, session_id: &str) -> Vec<Cmd> {
    let Some(session) = state.sessions.get(session_id).cloned() else {
        tracing::debug!(session = session_id, "opened a session Kanso does not know");
        return vec![];
    };
    let running = state.session_running(&session);
    match (&session.tmux_target, running) {
        (Some(_), true) if session.in_kanso_tmux() => show_session(state, session_id),
        // Started before the Claude view, in a window of the user's tmux.
        (Some(target), true) => {
            state.notice = Some(Notice::info(format!(
                "{} runs in your tmux window {target}; once it ends, it continues here",
                session.label
            )));
            vec![Cmd::FocusTmux(target.clone())]
        }
        _ => {
            state.view = View::Claude;
            select(state, session_id);
            state.claude_view.pane = ClaudePane::Opening {
                session_id: session_id.to_owned(),
                side: Side::Session,
            };
            vec![Cmd::ResumeClaude(Box::new(session))]
        }
    }
}

/// The Claude sessions running on this machine, less the ones Kanso
/// started: those name a session id Kanso keeps.
pub fn processes(state: &mut State, found: Vec<OtherSession>) {
    let others: Vec<OtherSession> = found
        .into_iter()
        .filter(|other| {
            other
                .session_id
                .as_deref()
                .is_none_or(|id| state.sessions.get(id).is_none())
        })
        .collect();
    if others != state.other_sessions {
        tracing::debug!(count = others.len(), "Claude sessions outside Kanso");
        state.other_sessions = others;
        refind(state);
        if state.view == View::Claude {
            state.dirty = true;
        }
    }
}

/// `x`: a finished session not finished any more, and any other marked
/// finished. One running on Kanso's tmux server is stopped too, after a
/// second `x` (`confirmed` names the session the first was on); its
/// transcript stays, so `⏎` can still continue it.
pub(super) fn finish(
    state: &mut State,
    session: &ClaudeSession,
    confirmed: Option<&str>,
) -> Vec<Cmd> {
    let id = session.session_id.clone();
    let label = session.label.clone();
    let mut cmds = Vec::new();
    if session.finished_at.is_none() && state.session_running(session) && session.in_kanso_tmux() {
        if confirmed != Some(id.as_str()) {
            state.claude_view.confirm_stop = Some(id);
            state.notice = Some(Notice::info(format!(
                "Claude is running for {label}: x again stops it and marks it finished"
            )));
            return vec![];
        }
        if state.claude_view.pane.session_id() == Some(id.as_str()) {
            state.claude_view.pane = ClaudePane::List;
            cmds.push(Cmd::Detach);
        }
        state.tmux_live.remove(&id);
        cmds.push(Cmd::StopClaude(id.clone()));
    }
    let Some(stored) = state.sessions.get_mut(&id) else {
        return cmds;
    };
    let text = if stored.finished_at.take().is_some() {
        format!("{label} is not finished any more")
    } else {
        stored.finished_at = Some(Timestamp::now());
        if state.session_running(session) {
            format!("Finished {label}; it still runs in your tmux window")
        } else {
            format!("Finished {label}")
        }
    };
    let saved = state.sessions.get(&id).cloned();
    cmds.extend(saved.map(|s| Cmd::SaveSession(Box::new(s))));
    tracing::info!(session = %id, text, "Claude session marked");
    state.notice = Some(Notice::info(text));
    cmds
}

/// The list over the whole view again; the session keeps running.
fn close_session(state: &mut State) -> Vec<Cmd> {
    if state.claude_view.pane == ClaudePane::List {
        return vec![];
    }
    state.claude_view.pane = ClaudePane::List;
    vec![Cmd::Detach]
}

pub fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    if action == Action::Quit {
        state.quit = true;
        return vec![];
    }
    // From the list beside an open session.
    match action {
        Action::Back => return close_session(state),
        Action::Right => return focus_session(state),
        Action::LinkChat => return super::palette::open_link(state),
        _ => {}
    }
    let now = Timestamp::now();
    let rows = rows(state, now);
    let Some(row) = cursor(state, &rows) else {
        return vec![];
    };
    let last = rows.len() - 1;
    let ids: Vec<String> = rows.iter().map(Row::id).collect();
    let picked = rows[row].clone();
    let other = match &picked {
        Row::Other(other) => Some((*other).clone()),
        _ => None,
    };
    let session = match &picked {
        Row::Session { session, .. } => Some((*session).clone()),
        _ => None,
    };
    let found = match &picked {
        Row::Found { session, .. } => Some(session.session.id.clone()),
        _ => None,
    };
    let title = match &picked {
        Row::OthersTitle { .. } | Row::FinishedTitle { .. } => Some(picked.section()),
        _ => None,
    };
    let new_chat = picked == Row::NewChat;
    let confirm = state.claude_view.confirm_stop.take();
    let go = |state: &mut State, row: usize| {
        state.claude_view.row = row;
        state.claude_view.selected = Some(ids[row].clone());
    };
    match action {
        Action::Up => go(state, row.saturating_sub(1)),
        Action::Down => go(state, (row + 1).min(last)),
        Action::HalfPageUp => go(state, row.saturating_sub(PAGE)),
        Action::HalfPageDown => go(state, (row + PAGE).min(last)),
        Action::Top => go(state, 0),
        Action::Bottom => go(state, last),
        Action::Open | Action::Claude | Action::ClaudeEdit if new_chat => {
            let edit = action == Action::ClaudeEdit;
            return super::launch::start(state, Intent::Claude { resume: false }, edit);
        }
        Action::ClaudeStay | Action::ClaudeEditStay if new_chat => {
            return super::launch::start_staying(state, action == Action::ClaudeEditStay);
        }
        Action::Open
        | Action::Claude
        | Action::ClaudeEdit
        | Action::ClaudeStay
        | Action::ClaudeEditStay => {
            if let Some(session) = session {
                return open(state, &session.session_id);
            }
            if let Some(other) = other {
                return open_other(state, &other);
            }
            if let Some(id) = found {
                return open_found(state, &id);
            }
            match title {
                Some(Section::Finished) => {
                    state.claude_view.finished_open = !state.claude_view.finished_open;
                }
                Some(_) => {
                    state.claude_view.others = match state.claude_view.others {
                        Others::Open => Others::Folded,
                        Others::Folded | Others::Hidden => Others::Open,
                    };
                }
                None => {}
            }
        }
        Action::Finish => {
            if let Some(session) = session {
                // Where the cursor goes when the session leaves its section.
                state.claude_view.row = row;
                return finish(state, &session, confirm.as_deref());
            }
        }
        Action::GoToTicket => {
            let ticket = match (&session, &other) {
                (Some(session), _) if session.key.0.contains('!') => {
                    state.ticket_of(&MrId(session.key.0.clone())).cloned()
                }
                (Some(session), _) if session.key.is_chat() => None,
                (Some(session), _) => Some(session.key.clone()),
                (None, Some(other)) => other.ticket.clone(),
                (None, None) => None,
            };
            return match ticket {
                Some(key) => super::update::open_ticket(state, &key),
                None => {
                    state.notice = Some(Notice::info("No ticket is linked to this session"));
                    vec![]
                }
            };
        }
        _ => {}
    }
    vec![]
}

/// Keys while a session has them: all go to Claude, except Ctrl-] (to the
/// list beside it) and Alt+number (handled by the caller).
pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    if is_switch_key(key) {
        state.claude_view.pane.focus(Side::Sidebar);
        return vec![];
    }
    match &state.claude_view.pane {
        ClaudePane::Shown { screen, .. } => {
            // `←` at the start of Claude's input opens its agents view; here
            // it goes to the list instead, as Ctrl-] does. Anywhere else in
            // the input it still moves the cursor.
            if key.code == KeyCode::Left
                && key.modifiers.is_empty()
                && at_input_start(screen.lock().screen())
            {
                state.claude_view.pane.focus(Side::Sidebar);
                return vec![];
            }
            let application_cursor = screen.lock().screen().application_cursor();
            let bytes = keys::bytes(key, application_cursor);
            if bytes.is_empty() {
                return vec![];
            }
            vec![Cmd::TermInput(bytes)]
        }
        ClaudePane::Opening { .. } | ClaudePane::List => vec![],
    }
}

/// Whether the cursor is right after Claude's prompt marker (`❯ `, `> ` in
/// older versions), with nothing typed before it on its row; a suggestion
/// Claude shows after the cursor does not count.
fn at_input_start(screen: &tui_term::vt100::Screen) -> bool {
    let (row, col) = screen.cursor_position();
    let before = screen.contents_between(row, 0, row, col);
    matches!(before.trim(), "❯" | ">")
}

pub fn paste(state: &mut State, text: &str) -> Vec<Cmd> {
    match &state.claude_view.pane {
        ClaudePane::Shown { screen, .. } => {
            let bracketed = screen.lock().screen().bracketed_paste();
            vec![Cmd::TermInput(keys::paste(text, bracketed))]
        }
        _ => vec![],
    }
}

pub fn event(state: &mut State, event: TermEvent) -> Vec<Cmd> {
    match event {
        TermEvent::Attached { session_id, screen } => {
            match &state.claude_view.pane {
                ClaudePane::Opening {
                    session_id: opening,
                    side,
                } if *opening == session_id => {
                    state.claude_view.pane = ClaudePane::Shown {
                        session_id,
                        screen,
                        side: *side,
                    };
                    state.dirty = true;
                }
                // Something else was asked for meanwhile.
                _ => {
                    tracing::debug!(session = %session_id, "shown after it was left");
                    return vec![Cmd::Detach];
                }
            }
        }
        TermEvent::Output => {
            if state.view == View::Claude {
                state.dirty = true;
            }
        }
        TermEvent::Closed { session_id } => {
            state.tmux_live.remove(&session_id);
            if state.claude_view.pane.session_id() == Some(&session_id) {
                state.claude_view.pane = ClaudePane::List;
                let label = shown_label(state, &session_id);
                // Only the `claude attach` ended; the session runs on.
                let text = if state.sessions.get(&session_id).is_some() {
                    format!("Claude for {label} ended")
                } else {
                    format!("Left {label}; it keeps running in the background")
                };
                state.notice = Some(Notice::info(text));
                state.dirty = true;
            }
        }
        TermEvent::Failed { session_id, error } => {
            if state.claude_view.pane.session_id() == Some(&session_id) {
                state.claude_view.pane = ClaudePane::List;
            }
            state.notice = Some(Notice::error(format!("Could not show Claude: {error}")));
            state.dirty = true;
        }
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use jiff::{SignedDuration, Timestamp};

    use super::*;
    use crate::app::msg::Msg;
    use crate::app::state::{ClaudeFocus, Focus};
    use crate::app::update::update;
    use crate::claude::prompt::PromptKind;
    use crate::domain::Scope;
    use crate::domain::session::tests::session;
    use crate::term::embed::Screen;

    fn hours_ago(now: Timestamp, hours: i64) -> i64 {
        (now - SignedDuration::from_hours(hours)).as_second()
    }

    /// Two running sessions, one that ended yesterday and one from weeks ago.
    fn state(now: Timestamp) -> State {
        let mut state = State::new(Scope::All);
        let mut work = session("KAN-1", "work", Some(PromptKind::Ticket), hours_ago(now, 2));
        work.tmux_target = Some("work".into());
        let mut job = session(
            "api!4",
            "job",
            Some(PromptKind::FailedJob),
            hours_ago(now, 1),
        );
        job.tmux_target = Some("job".into());
        let ended = session(
            "KAN-1",
            "ended",
            Some(PromptKind::Ticket),
            hours_ago(now, 30),
        );
        let old = session("KAN-2", "old", None, hours_ago(now, 24 * 20));
        for s in [work, job, ended, old] {
            state.sessions.insert(s);
        }
        state
            .tmux_live
            .extend(["work".to_owned(), "job".to_owned()]);
        state.view = View::Claude;
        state
    }

    fn ids(rows: &[Row]) -> Vec<String> {
        rows.iter().map(Row::id).collect()
    }

    fn press(code: KeyCode, modifiers: KeyModifiers) -> Msg {
        Msg::Key(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn capital_o_goes_to_the_sessions_merge_request() {
        let now = Timestamp::now();
        let mut state = state(now);
        let key = |c: char| press(KeyCode::Char(c), KeyModifiers::NONE);

        // KAN-1 has no merge request Kanso knows.
        state.claude_view.selected = Some("work".into());
        update(&mut state, key('O'));
        assert_eq!(state.view, View::Claude);
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("No merge request"))
        );

        // The job session works on api!4; y copies its link, O shows it.
        let mut job_mr = crate::domain::link::tests::mr(4, "KAN-4-fix", "Fix the export");
        job_mr.id = MrId("api!4".into());
        state.gitlab.mrs.insert(job_mr.id.clone(), job_mr);
        state.claude_view.selected = Some("job".into());
        let cmds = update(&mut state, key('y'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::CopyLink { title, .. }] if title == "Fix the export"
        ));
        update(&mut state, key('O'));
        assert_eq!(state.view, View::MergeRequests);
        assert_eq!(
            state.gitlab.pinned,
            Some((MrId("api!4".into()), IssueKey("api!4".into())))
        );
    }

    #[test]
    fn a_background_session_started_elsewhere_opens_with_claude_attach() {
        let now = Timestamp::now();
        let mut state = state(now);
        let other = |pid: u32, background: bool| OtherSession {
            pid,
            cwd: "/code/api".into(),
            session_id: Some(format!("id{pid}")),
            branch: None,
            ticket: None,
            tty: Some(format!("/dev/pts/{pid}")),
            name: Some(format!("work {pid}")),
            background,
            job: Some(format!("j{pid}")),
        };
        state.other_sessions = vec![other(12, true), other(14, false)];
        state.claude_view.others = Others::Open;
        let enter = press(KeyCode::Enter, KeyModifiers::NONE);

        state.claude_view.selected = Some("other:12".into());
        let cmds = update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::AttachBackground { name, id, cwd }]
                if name == "attach-id12" && id == "j12" && cwd.as_path() == std::path::Path::new("/code/api")
        ));
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Session));
        assert_eq!(shown_label(&state, "attach-id12"), "work 12");

        // Started: shown, and when `claude attach` ends the session runs on.
        let cmds = update(
            &mut state,
            Msg::Launch(crate::app::msg::LaunchEvent::Started {
                key: "attach-id12".into(),
                session_id: "attach-id12".into(),
            }),
        );
        assert!(matches!(cmds.as_slice(), [Cmd::Attach(name)] if name == "attach-id12"));
        update(
            &mut state,
            Msg::Terminal(TermEvent::Closed {
                session_id: "attach-id12".into(),
            }),
        );
        assert_eq!(state.claude_view.pane, ClaudePane::List);
        assert_eq!(
            state.notice.as_ref().map(|n| n.text.as_str()),
            Some("Left work 12; it keeps running in the background")
        );

        // One in a terminal of its own cannot be shown.
        state.claude_view.selected = Some("other:14".into());
        let cmds = update(&mut state, enter);
        assert!(cmds.is_empty());
        assert_eq!(state.claude_view.pane, ClaudePane::List);
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("/dev/pts/14"))
        );
    }

    #[test]
    fn slash_filters_the_sessions_and_opens_folded_matches() {
        let now = Timestamp::now();
        let mut state = state(now);
        let mut done = session("KAN-9", "done", Some(PromptKind::Ticket), hours_ago(now, 3));
        done.finished_at = Some(now);
        state.sessions.insert(done);
        let text = |c: char| press(KeyCode::Char(c), KeyModifiers::NONE);

        update(&mut state, text('/'));
        assert_eq!(state.focus(), Focus::Filter(View::Claude));
        for c in "kan".chars() {
            update(&mut state, text(c));
        }
        assert_eq!(
            ids(&rows(&state, now)),
            ["work", "ended", "old", "finished", "done"],
            "the job session is about api!4; the old one and the finished one show"
        );
        assert!(!state.claude_view.finished_open, "its fold is kept");

        update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::List));
        update(&mut state, press(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(state.claude_view.filter, ListFilter::Off);
        assert_eq!(
            ids(&rows(&state, now)),
            ["new", "job", "work", "ended", "finished"]
        );

        // A ticket's key finds the chats about its merge requests, and the
        // chat about the merge request finds the ticket's.
        state
            .gitlab
            .links
            .insert("KAN-7".into(), vec![MrId("api!4".into())]);
        state.claude_view.filter = ListFilter::Applied("kan-7".into());
        assert_eq!(ids(&rows(&state, now)), ["job"]);
        state
            .gitlab
            .links
            .insert("KAN-2".into(), vec![MrId("api!9".into())]);
        state.claude_view.filter = ListFilter::Applied("api!9".into());
        let found = rows(&state, now);
        assert_eq!(ids(&found), ["old"]);
        assert_eq!(found[0].section(), Section::Older);

        // Showing a session the filter hides drops the filter.
        state.claude_view.filter = ListFilter::Applied("kan-1".into());
        select(&mut state, "job");
        assert_eq!(state.claude_view.filter, ListFilter::Off);
    }

    #[test]
    fn claude_counts_split_running_sessions_into_working_and_waiting() {
        use crate::claude::transcript::Activity;
        let now = Timestamp::now();
        let mut state = state(now);
        // Two sessions run (work, job); each works until its transcript says
        // otherwise. Sessions that are not running do not count.
        assert_eq!(state.claude_counts(), (2, 0));
        state
            .claude
            .insert("work".into(), Activity::Waiting { since: Some(now) });
        assert_eq!(state.claude_counts(), (1, 1), "one waits for me");
        state.claude.insert("job".into(), Activity::Working);
        assert_eq!(state.claude_counts(), (1, 1));
    }

    #[test]
    fn running_sessions_come_first_then_the_last_two_weeks() {
        let now = Timestamp::now();
        let state = state(now);
        let rows = rows(&state, now);
        assert_eq!(
            ids(&rows),
            ["new", "job", "work", "ended"],
            "older ones drop off"
        );
        assert_eq!(rows[3].section(), Section::Recent);
    }

    #[test]
    fn enter_shows_a_running_session_and_resumes_an_ended_one() {
        let mut state = state(Timestamp::now());
        update(&mut state, press(KeyCode::Char('j'), KeyModifiers::NONE));
        let cmds = update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(cmds.as_slice(), [Cmd::Attach(id)] if id == "job"));
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Session));

        state.claude_view.pane = ClaudePane::List;
        update(&mut state, press(KeyCode::Char('G'), KeyModifiers::SHIFT));
        let cmds = update(&mut state, press(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::ResumeClaude(session)] if session.session_id == "ended"
        ));
    }

    #[test]
    fn a_shown_session_gets_every_key_but_ctrl_bracket_and_alt_number() {
        let mut state = state(Timestamp::now());
        state.claude_view.pane = shown("job");
        let cmds = update(&mut state, press(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(matches!(cmds.as_slice(), [Cmd::TermInput(bytes)] if bytes == b"q"));
        assert!(!state.quit, "q is Claude's");

        update(&mut state, press(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(
            state.view,
            View::Dashboard,
            "alt+number still switches views"
        );
        update(&mut state, press(KeyCode::Char('4'), KeyModifiers::ALT));
        assert_eq!(
            state.focus(),
            Focus::Claude(ClaudeFocus::Session),
            "still shown"
        );

        // How crossterm reads the byte Ctrl-] sends.
        let ctrl_bracket = || press(KeyCode::Char('5'), KeyModifiers::CONTROL);
        assert!(
            update(&mut state, ctrl_bracket()).is_empty(),
            "still attached"
        );
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Sidebar));
        update(&mut state, ctrl_bracket());
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Session));
    }

    fn shown(session_id: &str) -> ClaudePane {
        ClaudePane::Shown {
            session_id: session_id.into(),
            screen: Screen::new((80, 24)),
            side: Side::Session,
        }
    }

    #[test]
    fn ctrl_click_opens_the_link_and_a_plain_click_is_claudes() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut state = state(Timestamp::now());
        state.claude_view.pane = shown("job");
        state.claude_view.session_rect = Some((30, 1, 80, 24));
        let ClaudePane::Shown { screen, .. } = &state.claude_view.pane else {
            unreachable!()
        };
        screen.lock().process(b"\x1b[?1003h\x1b[?1006h");
        let mut mouse = |kind, modifiers| {
            let event = MouseEvent {
                kind,
                column: 35,
                row: 4,
                modifiers,
            };
            update(&mut state, Msg::Mouse(event))
        };
        let (down, up) = (
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        );
        assert!(matches!(
            mouse(down, KeyModifiers::CONTROL).as_slice(),
            [Cmd::OpenTermLink { column: 5, row: 3 }]
        ));
        assert!(mouse(up, KeyModifiers::CONTROL).is_empty());
        assert!(matches!(
            mouse(down, KeyModifiers::NONE).as_slice(),
            [Cmd::TermInput(bytes)] if bytes == b"\x1b[<0;6;4M"
        ));
    }

    #[test]
    fn left_at_the_start_of_claudes_input_goes_to_the_list() {
        let mut state = state(Timestamp::now());
        state.claude_view.pane = shown("job");
        let ClaudePane::Shown { screen, .. } = &state.claude_view.pane else {
            unreachable!()
        };
        let screen = screen.clone();
        let left = || press(KeyCode::Left, KeyModifiers::NONE);

        // Typed text: `←` moves Claude's cursor.
        screen
            .lock()
            .process("\x1b[2J\x1b[20;1H❯ fix the export".as_bytes());
        let cmds = update(&mut state, left());
        assert!(matches!(cmds.as_slice(), [Cmd::TermInput(_)]));
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Session));

        // Nothing typed, a suggestion shown after the cursor: the list.
        screen
            .lock()
            .process("\x1b[2J\x1b[20;1H❯ draft a reply\x1b[20;3H".as_bytes());
        assert!(update(&mut state, left()).is_empty());
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Sidebar));
    }

    #[test]
    fn the_list_beside_an_open_session_opens_another_or_closes_it() {
        let mut state = state(Timestamp::now());
        state.claude_view.pane = shown("job");
        state.claude_view.selected = Some("job".into());
        update(&mut state, press(KeyCode::Char('5'), KeyModifiers::CONTROL));

        update(&mut state, press(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(state.claude_view.selected.as_deref(), Some("work"));
        assert_eq!(
            state.claude_view.pane.session_id(),
            Some("job"),
            "moving does not switch sessions"
        );
        let cmds = update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(cmds.as_slice(), [Cmd::Attach(id)] if id == "work"));
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Session));

        state.claude_view.pane = shown("work");
        update(&mut state, press(KeyCode::Char('5'), KeyModifiers::CONTROL));
        assert!(
            update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE)).is_empty(),
            "the open one only gets the keys back"
        );
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Session));

        update(&mut state, press(KeyCode::Char('5'), KeyModifiers::CONTROL));
        let cmds = update(&mut state, press(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(cmds.as_slice(), [Cmd::Detach]));
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::List));
    }

    #[test]
    fn slash_beside_an_open_session_finds_an_old_chat_and_enter_opens_it() {
        let mut state = state(Timestamp::now());
        state.claude_view.pane = shown("job");
        state.claude_view.selected = Some("job".into());
        update(&mut state, press(KeyCode::Char('5'), KeyModifiers::CONTROL));
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Sidebar));

        update(&mut state, press(KeyCode::Char('/'), KeyModifiers::NONE));
        assert_eq!(state.focus(), Focus::Filter(View::Claude));
        for c in "kan-2".chars() {
            update(&mut state, press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Sidebar));
        assert_eq!(state.claude_view.selected.as_deref(), Some("old"));
        let cmds = update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            cmds.iter()
                .any(|cmd| matches!(cmd, Cmd::ResumeClaude(s) if s.session_id == "old")),
            "{cmds:?}"
        );
    }

    #[test]
    fn x_finishes_a_session_stopping_a_running_one_after_asking() {
        let now = Timestamp::now();
        let mut state = state(now);
        state.claude_view.selected = Some("job".into());
        state.claude_view.pane = shown("job");
        update(&mut state, press(KeyCode::Char('5'), KeyModifiers::CONTROL));

        let x = || press(KeyCode::Char('x'), KeyModifiers::NONE);
        assert!(
            update(&mut state, x()).is_empty(),
            "a running one asks first"
        );
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("x again"))
        );
        update(&mut state, press(KeyCode::Char('j'), KeyModifiers::NONE));
        update(&mut state, press(KeyCode::Char('k'), KeyModifiers::NONE));
        assert!(
            update(&mut state, x()).is_empty(),
            "another key in between asks again"
        );

        let cmds = update(&mut state, x());
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Detach, Cmd::StopClaude(id), Cmd::SaveSession(s)]
                if id == "job" && s.finished_at.is_some()
        ));
        assert_eq!(state.claude_view.pane, ClaudePane::List);
        assert_eq!(
            ids(&rows(&state, now)),
            ["new", "work", "ended", "finished"],
            "folded under its own title"
        );
        assert!(
            state
                .sessions
                .resumable(&"api!4".into(), PromptKind::FailedJob)
                .is_none(),
            "c starts afresh"
        );

        // An ended one is marked at once.
        state.claude_view.selected = Some("ended".into());
        let cmds = update(&mut state, x());
        assert!(matches!(cmds.as_slice(), [Cmd::SaveSession(s)] if s.session_id == "ended"));

        state.claude_view.selected = Some("finished".into());
        update(&mut state, press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            ids(&rows(&state, now)),
            ["new", "work", "finished", "ended", "job"],
            "the latest finished first"
        );
        state.claude_view.selected = Some("ended".into());
        let cmds = update(&mut state, x());
        assert!(matches!(cmds.as_slice(), [Cmd::SaveSession(s)] if s.finished_at.is_none()));
        assert_eq!(
            ids(&rows(&state, now)),
            ["new", "work", "ended", "finished", "job"]
        );
    }

    #[test]
    fn sessions_started_elsewhere_fold_under_their_own_title() {
        use crate::app::state::Others;

        let now = Timestamp::now();
        let mut state = state(now);
        let other = |pid: u32, id: Option<&str>| OtherSession {
            pid,
            cwd: "/code/api".into(),
            session_id: id.map(str::to_owned),
            branch: Some("KAN-9-spike".into()),
            ticket: Some("KAN-9".into()),
            tty: Some("/dev/pts/4".into()),
            name: None,
            background: false,
            job: None,
        };
        processes(
            &mut state,
            vec![
                other(7, Some("work")),
                other(8, Some("theirs")),
                other(9, None),
            ],
        );
        assert_eq!(
            state
                .other_sessions
                .iter()
                .map(|o| o.pid)
                .collect::<Vec<_>>(),
            [8, 9],
            "Kanso's own session is not someone else's"
        );

        assert_eq!(
            ids(&rows(&state, now)),
            ["new", "job", "work", "ended", "others"],
            "folded at first"
        );
        state.claude_view.selected = Some("others".into());
        act(&mut state, Action::Open);
        assert_eq!(
            ids(&rows(&state, now)),
            [
                "new", "job", "work", "ended", "others", "other:8", "other:9"
            ]
        );
        state.claude_view.selected = Some("other:8".into());
        act(&mut state, Action::Open);
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("/dev/pts/4"))
        );

        state.claude_view.others = Others::Hidden;
        assert_eq!(ids(&rows(&state, now)), ["new", "job", "work", "ended"]);
    }

    #[test]
    fn a_session_renamed_in_claude_code_takes_that_name() {
        let mut state = state(Timestamp::now());
        let titles = |pairs: &[(&str, &str)]| {
            Msg::ClaudeTitles(
                pairs
                    .iter()
                    .map(|(id, title)| ((*id).to_owned(), (*title).to_owned()))
                    .collect(),
            )
        };
        let cmds = update(
            &mut state,
            titles(&[("job", "Export spike"), ("work", "KAN-1"), ("gone", "x")]),
        );
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveSession(s)] if s.session_id == "job" && s.label == "Export spike"
        ));
        assert_eq!(state.sessions.get("job").unwrap().label, "Export spike");
        assert!(
            update(&mut state, titles(&[("job", "Export spike")])).is_empty(),
            "saved once"
        );
    }

    #[test]
    fn claude_ending_brings_back_the_list() {
        let mut state = state(Timestamp::now());
        state.claude_view.pane = shown("job");
        update(
            &mut state,
            Msg::Terminal(TermEvent::Closed {
                session_id: "job".into(),
            }),
        );
        assert_eq!(state.claude_view.pane, ClaudePane::List);
        assert!(!state.tmux_live.contains("job"));
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text == "Claude for api!4 ended")
        );
    }

    fn on_this_pc(state: &mut State) {
        use crate::domain::local_session::tests::local;

        let tmp = std::env::temp_dir();
        let cwd = tmp.to_string_lossy().into_owned();
        let sessions = vec![
            local("work", "Export invoices", &cwd, "export the invoices", ""),
            local("bg", "Export orders", &cwd, "", ""),
            local("asked", "Payments", &cwd, "export the refunds too", ""),
            local("answered", "Search", &cwd, "", "the export runs nightly"),
            local("gone", "Export archive", "/no/such/folder", "", ""),
        ];
        indexed(
            state,
            std::sync::Arc::new(LocalSessions::new(
                sessions.into_iter().map(Indexed::new).collect(),
                std::collections::HashMap::from([("bg".to_owned(), "bg-short".to_owned())]),
            )),
        );
    }

    fn type_query(state: &mut State, query: &str) {
        update(state, press(KeyCode::Char('/'), KeyModifiers::NONE));
        for c in query.chars() {
            update(state, press(KeyCode::Char(c), KeyModifiers::NONE));
        }
    }

    fn found_ids(state: &State) -> Vec<String> {
        rows(state, Timestamp::now())
            .iter()
            .filter(|row| row.section() == Section::Found)
            .map(Row::id)
            .collect()
    }

    #[test]
    fn the_search_finds_sessions_on_this_pc_and_deep_search_their_chat() {
        let mut state = state(Timestamp::now());
        on_this_pc(&mut state);
        assert!(found_ids(&state).is_empty(), "only while searching");

        type_query(&mut state, "export");
        assert_eq!(
            found_ids(&state),
            ["found:bg", "found:gone", "found:asked"],
            "by title, then by prompt; Kanso's own session is listed as its own"
        );

        update(&mut state, press(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(state.claude_view.deep);
        assert_eq!(
            found_ids(&state),
            ["found:bg", "found:gone", "found:asked", "found:answered"],
            "deep search looks through Claude's replies too"
        );
        assert_eq!(
            state.list_filter().map(ListFilter::query),
            Some("export"),
            "ctrl-d is not typed"
        );

        update(&mut state, press(KeyCode::Esc, KeyModifiers::NONE));
        assert!(found_ids(&state).is_empty());
    }

    #[test]
    fn a_session_found_on_this_pc_opens_in_the_background() {
        let mut state = state(Timestamp::now());
        on_this_pc(&mut state);
        let tmp = std::env::temp_dir();

        let cmds = open_found(&mut state, "bg");
        assert!(
            matches!(
                cmds.as_slice(),
                [Cmd::AttachBackground { name, id, cwd }]
                    if name == "attach-bg" && id == "bg-short" && *cwd == tmp
            ),
            "a background job is attached to by its short id"
        );
        assert_eq!(shown_label(&state, "attach-bg"), "Export orders");

        let cmds = open_found(&mut state, "asked");
        assert!(
            matches!(
                cmds.as_slice(),
                [Cmd::ResumeBackground { name, session_id, cwd }]
                    if name == "attach-asked" && session_id == "asked" && *cwd == tmp
            ),
            "any other is continued in the background first"
        );
        assert_eq!(state.focus(), Focus::Claude(ClaudeFocus::Session));

        state.claude_view.pane = ClaudePane::List;
        assert!(open_found(&mut state, "gone").is_empty());
        assert_eq!(state.claude_view.pane, ClaudePane::List);
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.starts_with("/no/such/folder no longer exists"))
        );
    }

    #[test]
    fn the_transcripts_are_read_when_the_view_shows_and_not_again_at_once() {
        let mut state = state(Timestamp::now());
        assert!(matches!(
            super::shown(&mut state).as_slice(),
            [Cmd::IndexLocalSessions]
        ));
        assert!(super::shown(&mut state).is_empty(), "already reading");
        type_query(&mut state, "export");
        assert_eq!(found_ids(&state), ["indexing"]);
        on_this_pc(&mut state);
        assert!(super::shown(&mut state).is_empty(), "read a moment ago");
        assert_eq!(found_ids(&state).len(), 3);

        state.claude_view.others = Others::Hidden;
        assert!(
            found_ids(&state).is_empty(),
            "nothing outside Kanso is listed"
        );
    }
}
