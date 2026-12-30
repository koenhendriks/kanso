use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::chat;
use super::claude_view;
use super::cmd::Cmd;
use super::create;
use super::dashboard;
use super::history;
use super::ignore;
use super::keymap::{self, Action};
use super::launch;
use super::mail_view;
use super::menu;
use super::msg::{GitlabEvent, Msg, SyncEvent};
use super::notifications_view;
use super::outlook_view;
use super::palette;
use super::review;
use super::sentry_view;
use super::settings;
use super::share;
use super::slack_view;
use super::state::{
    ClaudeFocus, ClaudePane, DetailState, Direction, Focus, ItemView, LaneKind, ListFilter,
    Loadable, MERGED_PAGE, MailPane, Modal, Mode, MrPane, Notice, OutlookPane, PanelRow,
    PanelSection, ReviewItem, Selection, SentryPane, SettingsFocus, SlackFocus, SlackPane, State,
    TextField, TicketPane, TicketRow, View,
};
use super::thread;
use crate::claude::Intent;
use crate::domain::Scope;
use crate::domain::ignored::Target;
use crate::domain::link::ticket_keys;
use crate::domain::mr::MrRole;
use crate::domain::mr::ReviewThread;
use crate::domain::notify;
use crate::domain::{Issue, IssueKey, MergeRequest, MrId, MrState};
use crate::singleton::Window;

const BOARD_PAGE: usize = 5;
const DETAIL_PAGE: u16 = 10;
/// Cap on extra side panel scrolling; the view clamps to what it draws.
const PANEL_SCROLL_MAX: u16 = 2000;
/// Lines the detail view renders above the description (title, meta, spacing).
const DETAIL_HEADER_LINES: usize = 6;

pub fn update(state: &mut State, msg: Msg) -> Vec<Cmd> {
    let before = state.notice.clone();
    // What can change the dashboard's items.
    let changes_dashboard = matches!(
        msg,
        Msg::Sync(_) | Msg::Gitlab(_) | Msg::MrDetail { .. } | Msg::ClaudeActivity(_)
    );
    // What can open a thread, or bring its details.
    let may_open_thread = matches!(msg, Msg::Key(_) | Msg::MrDetail { .. });
    // Only what you do takes you somewhere; a sync that changes the lists
    // under you is not a place to go back to.
    let navigates = matches!(msg, Msg::Key(_) | Msg::Mouse(_) | Msg::OpenNotification(_));
    if navigates && !state.history.started() {
        state.history.visit(history::Place::of(state));
    }
    // A sync that moves something under the cursor does not make it read.
    let reads = navigates
        || matches!(
            msg,
            Msg::Navigate(_)
                | Msg::Sent {
                    window: Window::Shown | Window::Active,
                    ..
                }
        );
    let mut cmds = handle(state, msg);
    if state.view != View::Outlook {
        super::colleague::leave(state);
    }
    if reads {
        cmds.extend(notifications_view::read_in_view(state));
    }
    if navigates {
        state.history.visit(history::Place::of(state));
    }
    if changes_dashboard {
        cmds.extend(dashboard::notify(state));
    }
    if may_open_thread {
        cmds.extend(fetch_thread_images(state));
    }
    // Notices vanish on the next key; the log keeps every error shown.
    if let Some(notice) = &state.notice
        && notice.error
        && state.notice != before
    {
        tracing::warn!(text = %notice.text, "error shown");
    }
    cmds
}

fn handle(state: &mut State, msg: Msg) -> Vec<Cmd> {
    match msg {
        Msg::Key(key) => {
            state.dirty = true;
            state.notice = None;
            if matches!(state.modal, Some(Modal::AddRepo { .. })) {
                return launch::add_repo_key(state, key);
            }
            if matches!(state.modal, Some(Modal::PickRepo { .. })) {
                return launch::pick_repo_key(state, key);
            }
            if matches!(state.modal, Some(Modal::Actions(_))) {
                return menu::key(state, key);
            }
            if matches!(state.modal, Some(Modal::Prompt { .. })) {
                return launch::prompt_key(state, key);
            }
            if matches!(state.modal, Some(Modal::Reply { .. })) {
                return thread::reply_key(state, key);
            }
            if matches!(state.modal, Some(Modal::Comment { .. })) {
                return super::comment::key(state, key);
            }
            if matches!(state.modal, Some(Modal::Palette(_))) {
                return palette::key(state, key);
            }
            if matches!(state.modal, Some(Modal::Verdict { .. })) {
                return review::key(state, key);
            }
            if matches!(state.modal, Some(Modal::SentryStatus { .. })) {
                return sentry_view::status_key(state, key);
            }
            if matches!(state.modal, Some(Modal::Rsvp(_))) {
                return outlook_view::rsvp_key(state, key);
            }
            if matches!(state.modal, Some(Modal::Send(_))) {
                return share::key(state, key);
            }
            if matches!(state.modal, Some(Modal::SlackGroup(_))) {
                return slack_view::group_key(state, key);
            }
            if matches!(state.modal, Some(Modal::SlackMenu(_))) {
                return slack_view::menu_key(state, key);
            }
            if matches!(state.modal, Some(Modal::Colleague(_))) {
                return super::colleague::key(state, key);
            }
            if matches!(state.modal, Some(Modal::MeetingMenu(_))) {
                return outlook_view::menu_key(state, key);
            }
            if matches!(state.modal, Some(Modal::SlackDelete(_))) {
                return slack_view::delete_key(state, key);
            }
            if state.modal == Some(Modal::Help) {
                state.modal = None;
                return vec![];
            }
            if state.modal.is_some() {
                return keymap::modal_action(key)
                    .map(|action| launch::modal_key(state, action))
                    .unwrap_or_default();
            }
            if matches!(state.focus(), Focus::Filter(_)) {
                return filter_key(state, key);
            }
            if matches!(
                state.focus(),
                Focus::Settings(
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
                        | SettingsFocus::Search
                )
            ) {
                return settings::key(state, key);
            }
            if matches!(
                state.focus(),
                Focus::Ticket(TicketPane::Chat) | Focus::Mr(MrPane::Chat)
            ) {
                return chat::key(state, key);
            }
            if state.focus() == Focus::Slack(SlackFocus::Writing) {
                return slack_view::write_key(state, key);
            }
            // A shown Claude session takes every key but Alt+number, which
            // still switches views, and the palette's (Ctrl+K, so Claude
            // loses its kill-to-end-of-line). A palette key moved to a plain
            // letter stays Claude's, or it could not be typed.
            let alt_number = key.modifiers.contains(KeyModifiers::ALT)
                && matches!(key.code, KeyCode::Char(c) if c.is_ascii_digit());
            let palette = key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                && state.keymap.action(state.view, state.mode(), key) == Some(Action::Palette);
            if state.focus() == Focus::Claude(ClaudeFocus::Session) && !alt_number && !palette {
                return claude_view::key(state, key);
            }
            if state.focus() == Focus::Claude(ClaudeFocus::Sidebar)
                && claude_view::is_switch_key(key)
            {
                return claude_view::focus_session(state);
            }
            if thread::open(state).is_some()
                && let Some(action) = state.keymap.thread_action(key)
            {
                return thread::act(state, action);
            }
            // The merge request panel on the dashboard has the keys it has
            // in the Merge requests view.
            let view = if state.dashboard_panel_open() {
                View::MergeRequests
            } else {
                state.view
            };
            match state.keymap.action(view, state.mode(), key) {
                Some(action) => act(state, action),
                None => vec![],
            }
        }
        Msg::Paste(text)
            if state.modal.is_none() && state.focus() == Focus::Claude(ClaudeFocus::Session) =>
        {
            claude_view::paste(state, &text)
        }
        Msg::Terminal(event) => claude_view::event(state, event),
        Msg::IssueTypes { project, result } => {
            create::types(state, project, result);
            state.dirty = true;
            vec![]
        }
        Msg::IssueCreated(result) => {
            state.dirty = true;
            create::created(state, result)
        }
        Msg::PaletteFound {
            query,
            tickets,
            mrs,
        } => {
            palette::found(state, &query, tickets, mrs);
            state.dirty = true;
            vec![]
        }
        Msg::ClaudeProcesses(found) => {
            claude_view::processes(state, found);
            vec![]
        }
        Msg::Paste(text) => {
            if let Some(Modal::AddRepo { input, error, .. }) = &mut state.modal {
                crate::ui::input::paste(&mut input.0, &text);
                *error = None;
                state.dirty = true;
            }
            if matches!(state.modal, Some(Modal::Prompt { .. })) {
                launch::prompt_paste(state, &text);
                state.dirty = true;
            }
            if matches!(state.modal, Some(Modal::PickRepo { .. })) {
                launch::pick_repo_paste(state, &text);
                state.dirty = true;
            }
            if matches!(state.modal, Some(Modal::Comment { .. })) {
                super::comment::paste(state, &text);
                state.dirty = true;
            }
            if matches!(state.modal, Some(Modal::Reply { .. })) {
                thread::reply_paste(state, &text);
                state.dirty = true;
            }
            if matches!(state.modal, Some(Modal::Palette(_))) {
                state.dirty = true;
                return palette::paste(state, &text);
            }
            if matches!(state.modal, Some(Modal::Send(_))) {
                share::paste(state, &text);
                state.dirty = true;
            }
            if matches!(state.modal, Some(Modal::Colleague(_))) {
                state.dirty = true;
                return super::colleague::paste(state, &text);
            }
            if matches!(state.modal, Some(Modal::SlackGroup(_))) {
                slack_view::group_paste(state, &text);
                state.dirty = true;
            }
            if state.modal.is_none() {
                chat::paste(state, &text);
                settings::paste(state, &text);
                if state.focus() == Focus::Slack(SlackFocus::Writing) {
                    slack_view::write_paste(state, &text);
                    state.dirty = true;
                }
            }
            if state.modal.is_none() && matches!(state.focus(), Focus::Filter(_)) {
                change_filter(state, |filter| {
                    if let ListFilter::Typing(input) = filter {
                        crate::ui::input::paste(&mut input.0, &text);
                    }
                });
                state.dirty = true;
            }
            vec![]
        }
        Msg::Resize => {
            state.dirty = true;
            vec![]
        }
        // Nothing to draw again: it says what was just drawn.
        Msg::Drawn(drawn) => {
            state.gitlab.panel_rooms = drawn.panel_rooms;
            state.claude_view.session_rect = drawn.claude_session;
            if let Some(scroll) = drawn.slack_scroll
                && let Some(reading) = state.slack_view.pane.reading_mut()
            {
                reading.scroll = Some(scroll);
            }
            if let Some(scroll) = drawn.sentry_scroll
                && let SentryPane::Detail { .. } = state.sentry_view.pane
            {
                state.sentry_view.pane = SentryPane::Detail { scroll };
            }
            if let Some(scroll) = drawn.mail_scroll
                && let MailPane::Thread { .. } = state.mail_view.pane
            {
                state.mail_view.pane = MailPane::Thread { scroll };
            }
            if let Some(scroll) = drawn.outlook_scroll
                && let OutlookPane::Event { .. } = state.outlook_view.pane
            {
                state.outlook_view.pane = OutlookPane::Event { scroll };
            }
            vec![]
        }
        Msg::Mouse(mouse) => mouse_event(state, mouse),
        Msg::Tick => {
            if state.animating() {
                state.spinner = state.spinner.wrapping_add(1);
                state.dirty = true;
            }
            vec![]
        }
        Msg::LocalSessions(sessions) => {
            claude_view::indexed(state, sessions);
            vec![]
        }
        Msg::Navigate(by) => {
            state.dirty = true;
            state.modal = None;
            history::go(state, by)
        }
        Msg::Sent { sent, window } => {
            state.dirty = true;
            if window == Window::Active {
                notifications_view::tell(state, &sent);
            }
            notifications_view::sent(state, sent);
            vec![]
        }
        Msg::NotificationRead(id) => notifications_view::read(state, &id),
        Msg::OpenNotification(opens) => {
            tracing::info!(?opens, "notification clicked");
            state.dirty = true;
            state.modal = None;
            state.notice = None;
            notifications_view::open(state, &opens)
        }
        Msg::Quit => {
            state.quit = true;
            state.quit_to_tray = false;
            vec![]
        }
        Msg::QuitToTray(hides) => {
            state.quit_to_tray = hides;
            vec![]
        }
        Msg::Restart => {
            state.quit = true;
            state.restart = true;
            vec![]
        }
        Msg::Sync(event) => {
            state.dirty = true;
            sync(state, event)
        }
        Msg::Gitlab(event) => {
            state.dirty = true;
            gitlab_event(state, event)
        }
        Msg::Slack(event) => {
            state.dirty = true;
            slack_view::event(state, event)
        }
        Msg::Sentry(event) => {
            state.dirty = true;
            sentry_view::event(state, event)
        }
        Msg::Summary(super::msg::SummaryEvent::Tick) => {
            super::summary::tick(state, &jiff::ZonedDateTime::now())
        }
        Msg::Summary(super::msg::SummaryEvent::Done(result)) => {
            state.dirty = true;
            super::summary::done(state, result)
        }
        Msg::Mail(event) => {
            state.dirty = true;
            mail_view::event(state, event)
        }
        Msg::Outlook(event) => {
            // A new minute changes nothing off screen.
            state.dirty |= !matches!(event, super::msg::OutlookEvent::Minute)
                || matches!(state.view, View::Outlook | View::Dashboard);
            outlook_view::event(state, event)
        }
        Msg::MrDetail {
            id,
            updated_at,
            result,
        } => {
            state.dirty = true;
            match state.gitlab.get(&id).map(|mr| mr.updated_at) {
                Some(current) if current == updated_at => {
                    let detail = match result {
                        Ok(detail) => DetailState::Ready(detail),
                        Err(error) => DetailState::Failed(error),
                    };
                    state.gitlab.details.insert(id, (current, detail));
                }
                // It changed on GitLab while this was on its way; the sync
                // that noticed dropped these details, and the newer ones are
                // asked for when shown.
                Some(_) => {
                    tracing::debug!(%id, "dropping details of an older version");
                }
                None => {
                    // Gone from every list meanwhile; dropping the entry lets
                    // it be fetched again should it come back, instead of
                    // "loading" for good.
                    tracing::debug!(%id, "dropping details of a merge request no longer listed");
                    state.gitlab.details.remove(&id);
                }
            }
            fetch_images(state)
        }
        Msg::Image { src, result } => {
            state.dirty = true;
            state.gitlab.images.insert(
                src,
                match result {
                    Ok(image) => Loadable::Ready(image),
                    Err(error) => Loadable::Failed(error),
                },
            );
            vec![]
        }
        Msg::TicketImage { url, result } => {
            state.dirty = true;
            state.ticket_images.insert(
                url,
                match result {
                    Ok(image) => Loadable::Ready(image),
                    Err(error) => Loadable::Failed(error),
                },
            );
            vec![]
        }
        Msg::Issue { key, result } => {
            let loaded = result.is_ok();
            state.outside.insert(
                key.clone(),
                match result {
                    Ok(issue) => Loadable::Ready(*issue),
                    Err(error) => Loadable::Failed(error),
                },
            );
            state.dirty = true;
            if !loaded {
                return vec![];
            }
            state.relink();
            if state.opened() == Some(&key) {
                return fetch_details(state);
            }
            vec![]
        }
        Msg::CommentAdded { key, body, result } => {
            super::comment::added(state, key, body, result);
            vec![]
        }
        Msg::Comments {
            key,
            updated,
            result,
        } => {
            match state.comments.get_mut(&key) {
                Some((asked_for, comments)) if *asked_for == updated => {
                    *comments = match result {
                        Ok(loaded) => Loadable::Ready(loaded),
                        Err(error) => Loadable::Failed(error),
                    };
                    state.dirty = true;
                    // Comments can carry images of their own.
                    return fetch_ticket_images(state);
                }
                // A newer request replaced this one, or nobody waits.
                _ => tracing::debug!(%key, "dropping comments of an older request"),
            }
            vec![]
        }
        Msg::Transitions {
            key,
            status,
            result,
        } => {
            match state.transitions.get_mut(&key) {
                Some((asked_for, cached)) if *asked_for == status => {
                    *cached = match result {
                        Ok(list) => Loadable::Ready(list),
                        Err(error) => Loadable::Failed(error),
                    };
                    state.dirty = true;
                    menu::step_when_loaded(state, &key)
                }
                // The ticket moved meanwhile: these lead from where it was.
                _ => {
                    tracing::debug!(%key, %status, "dropping transitions of an older status");
                    vec![]
                }
            }
        }
        Msg::Merged { limit, result } => {
            let before = state.gitlab.selection();
            let gitlab = &mut state.gitlab;
            gitlab.merged_loading = false;
            match result {
                Ok((mrs, more)) => {
                    gitlab.merged = mrs;
                    gitlab.merged_more = more;
                    gitlab.merged_limit = limit;
                    if before == Some(Selection::LoadMore) {
                        // The row "load more" was on is now the first of the
                        // newly loaded ones, where the cursor stays.
                        gitlab.cursor = gitlab.cursor.min(gitlab.row_count().saturating_sub(1));
                    } else {
                        gitlab.reselect(before);
                    }
                }
                Err(error) => {
                    state.notice = Some(Notice::error(format!(
                        "Could not load merged merge requests: {error}"
                    )));
                }
            }
            state.dirty = true;
            fetch_shown_mr_detail(state)
        }
        Msg::Transitioned { key, to, result } => {
            menu::transitioned(state, key, to, result);
            state.dirty = true;
            vec![]
        }
        Msg::JobLog { job_id, result } => {
            state.gitlab.job_logs.insert(
                job_id,
                match result {
                    Ok(lines) => Loadable::Ready(lines),
                    Err(error) => Loadable::Failed(error),
                },
            );
            state.dirty = true;
            vec![]
        }
        Msg::Assigned { key, result } => {
            menu::assigned(state, key, result);
            state.dirty = true;
            vec![]
        }
        Msg::MrPeopleSet { id, role, result } => {
            state.dirty = true;
            let what = id.short().to_owned();
            match result {
                Ok(()) => {
                    state.notice = Some(Notice::info(format!("{what}: you are {}", role.done())))
                }
                Err(error) => {
                    // The optimistic change (made in `act`) was wrong; drop me
                    // from that role, and the next sync has the truth anyway.
                    if let Some(me) = state.gitlab.me.as_ref().map(|me| me.username.clone()) {
                        for mr in state.gitlab.all_mut(&id) {
                            mr.people_mut(role).retain(|u| u.username != me);
                        }
                    }
                    let verb = match role {
                        MrRole::Assignee => "assign",
                        MrRole::Reviewer => "add you as a reviewer to",
                    };
                    state.notice = Some(Notice::error(format!("Could not {verb} {what}: {error}")));
                }
            }
            vec![]
        }
        Msg::TakenIntoSprint {
            key,
            sprint,
            moved,
            assigned,
        } => {
            menu::taken(state, key, sprint, moved, assigned);
            state.dirty = true;
            vec![]
        }
        Msg::Launch(event) => {
            state.dirty = true;
            launch::event(state, event)
        }
        Msg::LaunchStaying { label, event } => {
            state.dirty = true;
            launch::staying_event(state, &label, event)
        }
        Msg::Chat { key, event } => {
            state.dirty = true;
            chat::event(state, key, event);
            vec![]
        }
        Msg::PromptLoaded { task, text } => {
            state.dirty = true;
            launch::prompt_loaded(state, task, text)
        }
        Msg::ThreadWritten {
            target,
            write,
            result,
        } => {
            state.dirty = true;
            thread::written(state, *target, write, result)
        }
        Msg::VerdictGiven {
            mr,
            label,
            verdict,
            result,
        } => {
            state.dirty = true;
            tracing::debug!(%mr, ok = result.is_ok(), "verdict answered");
            review::given(state, label, verdict, result)
        }
        Msg::Copied { what, result } => {
            state.notice = Some(match result {
                Ok(()) => Notice::info(format!("Copied {what}")),
                Err(error) => Notice::error(format!("Could not copy {what}: {error}")),
            });
            state.dirty = true;
            vec![]
        }
        Msg::Settings(event) => {
            state.dirty = true;
            settings::event(state, event)
        }
        Msg::Error(error) => {
            state.notice = Some(Notice::error(error));
            state.dirty = true;
            vec![]
        }
        Msg::Theme(_) => {
            state.dirty = true;
            vec![]
        }
        Msg::TmuxLive(live) => {
            if live != state.tmux_live {
                state.tmux_live = live;
                state.dirty = true;
            }
            // Comes every few seconds, which is how often the Claude
            // sessions are looked at too.
            let running: Vec<_> = state
                .sessions
                .iter()
                .filter(|s| state.session_running(s))
                .cloned()
                .collect();
            if running.is_empty() {
                if !state.claude.is_empty() {
                    state.claude.clear();
                    state.dirty = true;
                }
                state.dashboard.claude_checked = true;
                return vec![];
            }
            vec![Cmd::CheckClaude(running)]
        }
        Msg::ClaudeTitles(titles) => claude_titles(state, titles),
        Msg::ClaudeModels(models) => {
            for (id, model) in models {
                if state.session_models.get(&id) != Some(&model) {
                    state.session_models.insert(id, model);
                    state.dirty = true;
                }
            }
            vec![]
        }
        Msg::ClaudeActivity(activity) => {
            if activity != state.claude || !state.dashboard.claude_checked {
                dashboard::claude_checked(state, activity);
                state.dirty = true;
            }
            vec![]
        }
    }
}

/// A mouse event. While the Claude session has the keys it goes to Claude,
/// placed in its grid as the SGR sequence it reads; elsewhere the wheel
/// scrolls the focused list, as the arrow keys do.
fn mouse_event(state: &mut State, mouse: MouseEvent) -> Vec<Cmd> {
    // A modal (palette, menu, prompt) owns the screen; the mouse waits.
    if state.modal.is_some() {
        return vec![];
    }
    if state.focus() == Focus::Claude(ClaudeFocus::Session) {
        return forward_mouse_to_claude(state, mouse);
    }
    let action = match mouse.kind {
        MouseEventKind::ScrollUp => Action::Up,
        MouseEventKind::ScrollDown => Action::Down,
        _ => return vec![],
    };
    state.dirty = true;
    state.notice = None;
    act(state, action)
}

/// Translates a mouse event into the open Claude session's grid and encodes
/// it as the SGR mouse sequence Claude reads; `None` when the pointer is not
/// over Claude, Claude asked for no mouse, or the kind is not reported.
fn forward_mouse_to_claude(state: &mut State, mouse: MouseEvent) -> Vec<Cmd> {
    let Some((x, y, w, h)) = state.claude_view.session_rect else {
        return vec![];
    };
    if mouse.column < x || mouse.row < y || mouse.column >= x + w || mouse.row >= y + h {
        return vec![];
    }
    let ClaudePane::Shown { screen, .. } = &state.claude_view.pane else {
        return vec![];
    };
    // With the mouse captured the terminal no longer opens links itself.
    // The whole click stays here, so Claude never sees half of one.
    if mouse.modifiers.contains(KeyModifiers::CONTROL) {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                return vec![Cmd::OpenTermLink {
                    column: mouse.column - x,
                    row: mouse.row - y,
                }];
            }
            MouseEventKind::Up(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left) => {
                return vec![];
            }
            _ => {}
        }
    }
    let (mode, encoding) = {
        let parser = screen.lock();
        let screen = parser.screen();
        (
            screen.mouse_protocol_mode(),
            screen.mouse_protocol_encoding(),
        )
    };
    let col = mouse.column - x + 1;
    let row = mouse.row - y + 1;
    match crate::term::keys::mouse_sgr(mouse.kind, mode, encoding, col, row) {
        Some(bytes) => vec![Cmd::TermInput(bytes)],
        None => vec![],
    }
}

/// A session renamed in Claude Code (`/rename`) takes that name in Kanso.
fn claude_titles(state: &mut State, titles: HashMap<String, String>) -> Vec<Cmd> {
    let mut cmds = Vec::new();
    for (id, title) in titles {
        let Some(session) = state.sessions.get_mut(&id) else {
            tracing::debug!(session = %id, "title for a session Kanso no longer keeps");
            continue;
        };
        if session.label == title {
            continue;
        }
        tracing::info!(session = %id, from = %session.label, to = %title, "Claude session renamed");
        session.label = title;
        cmds.push(Cmd::SaveSession(Box::new(session.clone())));
        state.dirty = true;
    }
    cmds
}

pub(super) fn act(state: &mut State, action: Action) -> Vec<Cmd> {
    let switch = match action {
        Action::SwitchView(number) => Some(state.view_at(number)),
        Action::PreviousView => Some(Some(state.step_view(-1))),
        Action::NextView => Some(Some(state.step_view(1))),
        _ => None,
    };
    if let Some(view) = switch {
        if let Some(view) = view {
            state.view = view;
        }
        return shown(state);
    }
    match action {
        Action::GoBack => return history::go(state, -1),
        Action::GoForward => return history::go(state, 1),
        _ => {}
    }
    if action == Action::Quit && settings::stop_quit(state) {
        return vec![];
    }
    if action == Action::Palette {
        return palette::open(state);
    }
    // Lists only: in a panel or a detail `/` does nothing.
    if action == Action::Filter {
        start_filter(state);
        return vec![];
    }
    if action == Action::Back && drop_kept_filter(state) {
        return vec![];
    }
    // `O` and `y` work on the merge request in view, wherever it shows;
    // a ticket on the dashboard copies its own link (dashboard::act).
    if action == Action::OpenMr && state.view != View::MergeRequests {
        return open_mr_in_view(state);
    }
    if action == Action::Comment {
        return super::comment::open(state);
    }
    if action == Action::GoToSentry {
        return sentry_view::open_linked(state);
    }
    if action == Action::CopyTicketLink {
        let found = state
            .ticket_in_view()
            .and_then(|key| Some((state.ticket_url(&key)?, key)));
        return match found {
            Some((text, key)) => vec![Cmd::Copy {
                text,
                what: format!("the link to {key}"),
            }],
            None => {
                state.notice = Some(Notice::info("No ticket here"));
                vec![]
            }
        };
    }
    if action == Action::CopyLink && state.view == View::Sentry {
        return sentry_view::act(state, action);
    }
    // `y` in Slack copies the message's own link.
    if action == Action::CopyLink && state.view == View::Slack {
        return match slack_view::link_in_view(state) {
            Some(text) => vec![Cmd::Copy {
                text,
                what: "the link to the message".into(),
            }],
            None => {
                state.notice = Some(Notice::info("No message here"));
                vec![]
            }
        };
    }
    if action == Action::CopyLink && state.focus() != Focus::Dashboard {
        return match state.mr_in_view() {
            Some(mr) => vec![copy_mr_link(mr)],
            None => {
                state.notice = Some(Notice::info("No merge request here"));
                vec![]
            }
        };
    }
    if let Some(role) = match action {
        Action::AssignMrToMe => Some(MrRole::Assignee),
        Action::ReviewMr => Some(MrRole::Reviewer),
        _ => None,
    } {
        let id = state.mr_in_view().map(|mr| mr.id.clone());
        return match id {
            Some(id) => add_me_to_mr(state, &id, role),
            None => {
                state.notice = Some(Notice::info("No merge request here"));
                vec![]
            }
        };
    }
    if matches!(action, Action::Share | Action::ShareEdit) {
        return share::open(state, action == Action::ShareEdit);
    }
    // In the Claude view, `c` opens the selected session.
    if state.view == View::Claude && !matches!(action, Action::Help | Action::Suspend) {
        return claude_view::act(state, action);
    }
    // Claude works on whatever is focused, in every view (see claude_task).
    match action {
        Action::Claude => return launch::start(state, Intent::Claude { resume: false }, false),
        Action::ClaudeEdit => return launch::start(state, Intent::Claude { resume: false }, true),
        Action::ClaudeStay => return launch::start_staying(state, false),
        Action::ClaudeEditStay => return launch::start_staying(state, true),
        Action::Chat => return chat::open(state),
        Action::Verdict => return review::open(state),
        Action::Help => {
            state.modal = Some(Modal::Help);
            return vec![];
        }
        Action::Suspend => return vec![Cmd::Suspend],
        _ => {}
    }
    if state.view == View::Settings {
        return settings::act(state, action);
    }
    if state.view == View::Slack {
        return match action {
            // On a full-size image `q` goes back, as in the merge request view.
            Action::Quit if !matches!(state.slack_view.pane, SlackPane::Image { .. }) => {
                state.quit = true;
                vec![]
            }
            Action::GoToTicket => match slack_view::ticket_in_view(state) {
                Some(key) => open_ticket(state, &key),
                None => {
                    state.notice = Some(Notice::info("No ticket here"));
                    vec![]
                }
            },
            _ => slack_view::act(state, action),
        };
    }
    // Elsewhere `J` joins the meeting under way or next (Dashboard, palette).
    if action == Action::JoinMeeting && state.view != View::Outlook {
        return outlook_view::join_upcoming(state);
    }
    if state.view == View::Mail {
        return mail_view::act(state, action);
    }
    if state.view == View::Sentry {
        return match action {
            Action::GoToTicket => match state.ticket_in_view() {
                Some(key) => open_ticket(state, &key),
                None => {
                    state.notice = Some(Notice::info("No ticket mentions this issue"));
                    vec![]
                }
            },
            _ => sentry_view::act(state, action),
        };
    }
    if state.view == View::Notifications {
        return notifications_view::act(state, action);
    }
    if state.view == View::Outlook {
        return match action {
            Action::Quit => {
                state.quit = true;
                vec![]
            }
            _ => outlook_view::act(state, action),
        };
    }
    if state.view == View::Dashboard && state.dashboard_panel_open() {
        let cmds = mr_view(state, action);
        // Back out of the panel: the dashboard's list again.
        if !state.dashboard_panel_open() {
            state.dashboard.panel = None;
            state.gitlab.pane = MrPane::List;
        }
        return cmds;
    }
    if state.view == View::Dashboard {
        state.dashboard.panel = None;
        return dashboard::act(state, action);
    }
    if state.view == View::MergeRequests {
        return mr_view(state, action);
    }
    if state.mode() == Mode::Detail
        && let Some(cmds) = detail_threads(state, action)
    {
        return cmds;
    }
    match (state.mode(), action) {
        (_, Action::Quit) => state.quit = true,
        (_, Action::Refresh) => return vec![Cmd::Refresh],
        (_, Action::Worktree) => return launch::start(state, Intent::WorktreeOnly, false),
        (_, Action::Sessions) => {
            return match state.selected_key().cloned() {
                Some(key) => claude_view::show_item(state, key),
                None => vec![],
            };
        }
        (_, Action::OpenInBrowser) => {
            return state
                .selected_issue()
                .map(|issue| vec![Cmd::OpenUrl(issue.url.clone())])
                .unwrap_or_default();
        }

        (Mode::Board, Action::Left) => state.board.col = state.board.col.saturating_sub(1),
        (Mode::Board, Action::Right) => {
            state.board.col =
                (state.board.col + 1).min(state.board.columns.len().saturating_sub(1));
        }
        (Mode::Board, Action::Up) => move_row(state, |stop, _| stop.saturating_sub(1)),
        (Mode::Board, Action::Down) => move_row(state, |stop, last| (stop + 1).min(last)),
        (Mode::Board, Action::HalfPageUp) => {
            move_row(state, |stop, _| stop.saturating_sub(BOARD_PAGE))
        }
        (Mode::Board, Action::HalfPageDown) => {
            move_row(state, |stop, last| (stop + BOARD_PAGE).min(last))
        }
        (Mode::Board, Action::Top) => move_row(state, |_, _| 0),
        (Mode::Board, Action::Bottom) => move_row(state, |_, last| last),
        (Mode::Board, Action::Menu) if let Some(lane) = state.board.selected_lane() => {
            let id = lane.id.clone();
            return state.toggle_lane(&id);
        }
        (Mode::Board, Action::Open) => {
            if state.selected_issue().is_some() {
                state.open_detail(None);
                return fetch_details(state);
            }
        }
        (Mode::Board, Action::Menu) => return menu::open(state, false),
        (Mode::Board, Action::Ignore) => {
            return match state.selected_issue().map(|issue| issue.key.clone()) {
                Some(key) => ignore::ignore(state, Target::Ticket(key)),
                None => vec![],
            };
        }
        (Mode::Board, Action::MoveMenu) => return menu::open(state, true),
        (Mode::Board, Action::StepLeft) => return menu::step(state, Direction::Previous),
        (Mode::Board, Action::StepRight) => return menu::step(state, Direction::Next),
        // Esc drops a kept filter first (see act), then the preview.
        (Mode::Board, Action::Back) => state.preview = false,
        (Mode::Board, Action::TogglePreview) => state.preview = !state.preview,
        (Mode::Board, Action::ToggleScope) => {
            state.scope = state.scope.next();
            state.rebuild_board();
        }
        (Mode::Board, Action::ToggleUnassigned) => {
            if !state
                .board
                .lanes
                .iter()
                .any(|l| l.kind == LaneKind::Unassigned)
            {
                state.notice = Some(Notice::info(
                    "The unassigned lane is part of Mine + unassigned (m) and per person (P)",
                ));
                return vec![];
            }
            return state.toggle_lane("unassigned");
        }
        (Mode::Board, Action::ByPerson) => {
            if state.scope == Scope::All {
                state.lane_prefs.by_person = !state.lane_prefs.by_person;
            } else {
                state.scope = Scope::All;
                state.lane_prefs.by_person = true;
            }
            state.notice = Some(Notice::info(if state.lane_prefs.by_person {
                "All tickets, a lane per person"
            } else {
                "All tickets in one lane"
            }));
            state.rebuild_board();
            return vec![Cmd::SaveLanePrefs(state.lane_prefs.clone())];
        }
        (Mode::Board, Action::ToggleBacklog) => {
            if !state
                .board
                .lanes
                .iter()
                .any(|l| l.kind == LaneKind::Backlog)
            {
                state.notice = Some(Notice::info(
                    "No backlog lane: set team or backlog_sprint under [jira] in config.toml",
                ));
                return vec![];
            }
            return state.toggle_lane("backlog");
        }
        (Mode::Board, Action::ToggleTeam) => match &state.team {
            Some(team) => {
                state.team_only = !state.team_only;
                let text = if state.team_only {
                    format!("Showing {team} sprints")
                } else {
                    "Showing all active sprints".to_owned()
                };
                state.notice = Some(Notice::info(text));
                state.rebuild_board();
            }
            None => {
                state.notice = Some(Notice::info(
                    "No team set: add team = \"...\" under [jira] in config.toml",
                ));
            }
        },

        (Mode::Detail, Action::Back) => state.close_detail(),
        (Mode::Detail, Action::Up) => scroll_detail_back(state, 1),
        (Mode::Detail, Action::Down) => scroll_detail(state, 1),
        (Mode::Detail, Action::HalfPageUp) => scroll_detail_back(state, DETAIL_PAGE),
        (Mode::Detail, Action::HalfPageDown) => scroll_detail(state, DETAIL_PAGE),
        (Mode::Detail, Action::Top) => scroll_detail_back(state, u16::MAX),
        (Mode::Detail, Action::Bottom) => scroll_detail(state, u16::MAX),

        _ => {}
    }
    // Board navigation and the preview toggle land here; load the description's
    // images for whatever ticket is now shown.
    fetch_ticket_images(state)
}

/// Fetches review threads and failed jobs for the open merge requests of
/// the selected ticket that are not already loaded.
pub(super) fn fetch_details(state: &mut State) -> Vec<Cmd> {
    let mut cmds = fetch_mr_details(state);
    cmds.extend(fetch_comments(state, true));
    cmds.extend(fetch_ticket_images(state));
    cmds
}

/// Images in the shown ticket's description and loaded comments, fetched once
/// each. Only when the detail or the board's preview is on screen, since that
/// is where they show.
fn fetch_ticket_images(state: &mut State) -> Vec<Cmd> {
    if state.opened().is_none() && !state.preview {
        return vec![];
    }
    let Some(key) = state.selected_key().cloned() else {
        return vec![];
    };
    // Owned so the borrow of `state` ends before `ticket_images` is written.
    let bodies: Vec<String> = {
        let Some(issue) = state.issue(&key) else {
            return vec![];
        };
        let mut bodies = vec![issue.description_md.clone()];
        if let Some((_, Loadable::Ready(comments))) = state.comments.get(&key) {
            bodies.extend(comments.latest.iter().map(|c| c.body_md.clone()));
        }
        bodies
    };
    let mut cmds = Vec::new();
    for body in &bodies {
        for image in crate::domain::markdown::images_in(body) {
            let url = image.src;
            if url.starts_with("http") && !state.ticket_images.contains_key(&url) {
                state.ticket_images.insert(url.clone(), Loadable::Loading);
                cmds.push(Cmd::FetchTicketImage { url });
            }
        }
    }
    cmds
}

/// The selected ticket's comments, unless already loaded for its current
/// `updated` time. `retry_failed` is for opening the detail; syncs leave a
/// failed load alone until the ticket changes.
fn fetch_comments(state: &mut State, retry_failed: bool) -> Vec<Cmd> {
    let Some(issue) = state.selected_issue() else {
        return vec![];
    };
    let (key, updated) = (issue.key.clone(), issue.updated);
    let images = issue.image_attachments.clone();
    let current = match state.comments.get(&key) {
        Some((at, Loadable::Failed(_))) => *at == updated && !retry_failed,
        Some((at, _)) => *at == updated,
        None => false,
    };
    if current {
        return vec![];
    }
    state
        .comments
        .insert(key.clone(), (updated, Loadable::Loading));
    vec![Cmd::FetchComments {
        key,
        updated,
        images,
    }]
}

fn fetch_mr_details(state: &mut State) -> Vec<Cmd> {
    let Some(key) = state.selected_key().cloned() else {
        return vec![];
    };
    let wanted: Vec<MergeRequest> = state
        .linked_mrs(&key)
        .into_iter()
        .filter(|mr| mr.state == MrState::Opened && !state.gitlab.details.contains_key(&mr.id))
        .cloned()
        .collect();
    wanted
        .into_iter()
        .map(|mr| {
            state
                .gitlab
                .details
                .insert(mr.id.clone(), (mr.updated_at, DetailState::Loading));
            Cmd::FetchMrDetail(Box::new(mr))
        })
        .collect()
}

/// `p`, in the Merge requests view and on the dashboard alike: merge
/// requests grouped by project, or not, in both.
pub(super) fn group_by_project(state: &mut State) -> Vec<Cmd> {
    let before = state.gitlab.selection();
    state.gitlab.by_project = !state.gitlab.by_project;
    state.gitlab.reselect(before);
    state.lane_prefs.mrs_by_project = state.gitlab.by_project;
    vec![Cmd::SaveLanePrefs(state.lane_prefs.clone())]
}

/// `O`: the merge request in view, in the Merge requests view.
fn open_mr_in_view(state: &mut State) -> Vec<Cmd> {
    let Some(id) = state.mr_in_view().map(|mr| mr.id.clone()) else {
        state.notice = Some(Notice::info("No merge request here"));
        return vec![];
    };
    let ticket = state
        .ticket_of(&id)
        .cloned()
        .unwrap_or_else(|| IssueKey(id.0.clone()));
    state.dashboard.panel = None;
    show_mr(state, &ticket, id)
}

/// `y`: the merge request's title, linking to it.
/// `A`/`R`: add me to the merge request `id` as an assignee or a reviewer,
/// keeping whoever is there. Shows me in that role at once (every list that
/// holds it), before the write answers; `Msg::MrPeopleSet` undoes it on
/// failure.
pub(super) fn add_me_to_mr(state: &mut State, id: &MrId, role: MrRole) -> Vec<Cmd> {
    let Some(me_id) = state.gitlab.me_id else {
        state.notice = Some(Notice::info(
            "Who you are on GitLab is not known yet; try again after the next sync",
        ));
        return vec![];
    };
    let Some(me) = state.gitlab.me.clone() else {
        return vec![];
    };
    let Some(mr) = state.gitlab.get(id) else {
        return vec![];
    };
    let (project, iid) = (mr.project.clone(), mr.iid);
    if mr.has(role, &me.username) {
        let already = match role {
            MrRole::Assignee => "already assigned to you",
            MrRole::Reviewer => "already yours to review",
        };
        state.notice = Some(Notice::info(format!("{} is {already}", id.short())));
        return vec![];
    }
    // The whole list to set: the current ids plus mine, without repeats.
    let mut ids = mr.ids(role).to_vec();
    if !ids.contains(&me_id) {
        ids.push(me_id);
    }
    for mr in state.gitlab.all_mut(id) {
        mr.people_mut(role).push(me.clone());
        if !mr.ids(role).contains(&me_id) {
            match role {
                MrRole::Assignee => mr.assignee_ids.push(me_id),
                MrRole::Reviewer => mr.reviewer_ids.push(me_id),
            }
        }
    }
    vec![Cmd::SetMrPeople {
        id: id.clone(),
        project,
        iid,
        role,
        ids,
    }]
}

pub(super) fn copy_mr_link(mr: &crate::domain::MergeRequest) -> Cmd {
    let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
    Cmd::CopyLink {
        title: mr.title.clone(),
        url: mr.web_url.clone(),
        what: format!("the link to {project}{}", mr.reference()),
    }
}

fn mr_view(state: &mut State, action: Action) -> Vec<Cmd> {
    match action {
        Action::GroupByProject => return group_by_project(state),
        Action::Refresh => {
            let limit = state.gitlab.merged_limit.max(MERGED_PAGE);
            let mut cmds = vec![Cmd::Refresh];
            cmds.extend(fetch_merged(state, limit));
            return cmds;
        }
        Action::OpenInBrowser => {
            return state
                .gitlab
                .selected()
                .map(|mr| vec![Cmd::OpenUrl(mr.web_url.clone())])
                .unwrap_or_default();
        }
        Action::Ignore => {
            return match state.gitlab.selected().map(|mr| mr.id.clone()) {
                Some(id) => ignore::ignore(state, Target::Mr(id)),
                None => vec![],
            };
        }
        Action::Sessions => {
            return match state.gitlab.selected().map(|mr| IssueKey(mr.id.0.clone())) {
                Some(key) => claude_view::show_item(state, key),
                None => vec![],
            };
        }
        _ => {}
    }
    if action == Action::GoToTicket {
        return go_to_ticket(state);
    }
    let mut cmds = match (action, state.gitlab.pane) {
        (Action::JumpDescription, _) => jump_to(state, PanelSection::Description),
        (Action::JumpThreads, _) => jump_to(state, PanelSection::Threads),
        (_, pane) => mr_pane(state, pane, action),
    };
    cmds.extend(fetch_images(state));
    cmds
}

fn mr_pane(state: &mut State, pane: MrPane, action: Action) -> Vec<Cmd> {
    match pane {
        MrPane::List => mr_list(state, action),
        MrPane::Panel { cursor, scroll } => panel_step(state, cursor, scroll, action),
        // Keys in a chat go to `chat::key` before they get here.
        MrPane::Chat => vec![],
        MrPane::Image { index } => {
            image_step(state, index, action);
            vec![]
        }
        MrPane::Item(view) => {
            let step = {
                let items = state.gitlab.selected_items();
                item_step(&items, &state.gitlab.job_logs, view, action)
            };
            // Stepping back out of a thread or job lands on its row in the panel.
            state.gitlab.pane = match step {
                ItemStep::Stay(view) => MrPane::Item(view),
                ItemStep::Back(index) => panel_at(state, PanelRow::Item(index)),
                ItemStep::Gone => panel_at(state, PanelRow::Section(PanelSection::Threads)),
            };
            vec![]
        }
    }
}

/// An image shown full size: j/k step through the description's images,
/// anything that means back returns to its row in the panel.
fn image_step(state: &mut State, index: usize, action: Action) {
    let count = state.gitlab.selected_images().len();
    state.gitlab.pane = match action {
        Action::Down | Action::Right => MrPane::Image {
            index: (index + 1).min(count.saturating_sub(1)),
        },
        Action::Up => MrPane::Image {
            index: index.saturating_sub(1),
        },
        Action::Left | Action::Back | Action::Quit | Action::Open => {
            panel_at(state, PanelRow::Image(index))
        }
        _ => MrPane::Image { index },
    };
}

/// The images of the selected merge request's description, once that is
/// unfolded: until then nobody looks at them, so they are not fetched.
fn fetch_images(state: &mut State) -> Vec<Cmd> {
    let shown = state.view == View::MergeRequests || state.dashboard_panel_open();
    if !shown || state.gitlab.folds.folded(PanelSection::Description) {
        return vec![];
    }
    let Some(project) = state.gitlab.selected().map(|mr| mr.project.clone()) else {
        return vec![];
    };
    let mut cmds = Vec::new();
    for image in state.gitlab.selected_images() {
        if !state.gitlab.images.contains_key(&image.src) {
            state
                .gitlab
                .images
                .insert(image.src.clone(), Loadable::Loading);
            cmds.push(Cmd::FetchImage {
                project: project.clone(),
                src: image.src,
            });
        }
    }
    cmds
}

/// The images of the review thread open in the Merge requests view or the
/// ticket detail, fetched once like the description's.
fn fetch_thread_images(state: &mut State) -> Vec<Cmd> {
    let wanted: Vec<(String, String)> = {
        let open = match state.focus() {
            Focus::Mr(MrPane::Item(ItemView::Thread { index, .. })) => {
                state.gitlab.selected_items().get(index).copied()
            }
            Focus::Ticket(TicketPane::Item(ItemView::Thread { index, .. })) => state
                .selected_key()
                .and_then(|key| state.ticket_items(key).get(index).copied()),
            _ => None,
        };
        match open {
            Some(ReviewItem::Thread(mr, thread)) => thread
                .images()
                .into_iter()
                .filter(|image| !state.gitlab.images.contains_key(&image.src))
                .map(|image| (mr.project.clone(), image.src))
                .collect(),
            _ => vec![],
        }
    };
    wanted
        .into_iter()
        .map(|(project, src)| {
            state.gitlab.images.insert(src.clone(), Loadable::Loading);
            Cmd::FetchImage { project, src }
        })
        .collect()
}

/// The panel focused with the cursor on `row`, or on its first row when
/// that row is not shown.
fn panel_at(state: &State, row: PanelRow) -> MrPane {
    MrPane::Panel {
        cursor: state
            .gitlab
            .panel_rows()
            .iter()
            .position(|r| *r == row)
            .unwrap_or(0),
        scroll: 0,
    }
}

/// `d` and `t`: focus the panel on a section, unfolded.
fn jump_to(state: &mut State, section: PanelSection) -> Vec<Cmd> {
    if state.gitlab.selected().is_none() {
        return vec![];
    }
    let shown = state
        .gitlab
        .panel_rows()
        .contains(&PanelRow::Section(section));
    if !shown {
        let what = match section {
            PanelSection::Description => "no description",
            PanelSection::Threads => "no open review threads",
            PanelSection::Jobs => "no failed jobs",
        };
        let loading = state
            .gitlab
            .selected()
            .is_some_and(|mr| matches!(state.gitlab.detail(&mr.id), Some(DetailState::Loading)));
        state.notice = Some(Notice::info(if loading {
            "Still loading this merge request's details".to_owned()
        } else {
            format!("This merge request has {what}")
        }));
        return vec![];
    }
    state.gitlab.folds.set(section, false);
    state.gitlab.pane = panel_at(state, PanelRow::Section(section));
    vec![]
}

/// The side panel focused: j/k move between section headers and the
/// threads and jobs of unfolded sections; Enter folds a section or opens
/// a thread or job; Ctrl-d/u scroll for long descriptions.
fn panel_step(state: &mut State, cursor: usize, scroll: u16, action: Action) -> Vec<Cmd> {
    let rows = state.gitlab.panel_rows();
    let last = rows.len().saturating_sub(1);
    // Measured for other rows (a sync or fold since the last draw), the
    // rooms say nothing, and j/k only move.
    let room = |row: usize| {
        let rooms = &state.gitlab.panel_rooms;
        if rooms.len() == rows.len() {
            rooms.get(row).copied().unwrap_or(0)
        } else {
            0
        }
    };
    // j and k scroll through a row's content that does not fit (a long
    // description) before moving on; moving up starts at its end.
    let (cursor, scroll) = match action {
        Action::Down if scroll < room(cursor) => (cursor, scroll + 1),
        Action::Down if cursor < last => (cursor + 1, 0),
        Action::Down => (cursor, scroll),
        Action::Up if scroll > 0 => (cursor, (scroll - 1).min(room(cursor))),
        Action::Up => {
            let above = cursor.saturating_sub(1);
            if above == cursor {
                (cursor, 0)
            } else {
                (above, room(above))
            }
        }
        Action::Top => (0, 0),
        Action::Bottom => (last, room(last)),
        Action::HalfPageDown => (
            cursor,
            scroll.saturating_add(DETAIL_PAGE).min(PANEL_SCROLL_MAX),
        ),
        Action::HalfPageUp => (cursor, scroll.saturating_sub(DETAIL_PAGE)),
        Action::Left | Action::Back | Action::Quit => {
            state.gitlab.pane = MrPane::List;
            return vec![];
        }
        Action::Right | Action::Open => match rows.get(cursor) {
            Some(PanelRow::Section(section)) => {
                let folded = state.gitlab.folds.folded(*section);
                state.gitlab.folds.set(*section, !folded);
                state.gitlab.pane = panel_at(state, PanelRow::Section(*section));
                return vec![];
            }
            Some(PanelRow::Image(index)) => {
                state.gitlab.pane = MrPane::Image { index: *index };
                return vec![];
            }
            Some(PanelRow::Item(item)) => {
                let opened = {
                    let items = state.gitlab.selected_items();
                    open_item(&items, &state.gitlab.job_logs, *item)
                };
                let Some((view, fetch)) = opened else {
                    return vec![];
                };
                state.gitlab.pane = MrPane::Item(view);
                return fetch_job_log(state, fetch);
            }
            None => {
                let loading = state.gitlab.selected().is_some_and(|mr| {
                    matches!(
                        state.gitlab.detail(&mr.id),
                        None | Some(DetailState::Loading)
                    )
                });
                state.notice = Some(Notice::info(if loading {
                    "Still loading this merge request's details"
                } else {
                    "Nothing to open here"
                }));
                (cursor, scroll)
            }
        },
        _ => (cursor, scroll),
    };
    state.gitlab.pane = MrPane::Panel { cursor, scroll };
    vec![]
}

/// Where a key leaves an opened review thread or failed job. Each screen
/// decides where "back" lands: the panel row, or the ticket's picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemStep {
    Stay(ItemView),
    Back(usize),
    /// The item is no longer there, e.g. resolved since the last sync.
    Gone,
}

/// Opens review item `index`. A failed job whose log is not loaded yet
/// also returns what to fetch: logs are only fetched when opened, and a
/// failed fetch is retried.
fn open_item(
    items: &[ReviewItem],
    logs: &HashMap<u64, Loadable<Vec<String>>>,
    index: usize,
) -> Option<(ItemView, Option<(String, u64)>)> {
    match items.get(index)? {
        ReviewItem::Thread(..) => Some((ItemView::Thread { index, scroll: 0 }, None)),
        ReviewItem::Job(mr, job) => {
            let fetch = job
                .id
                .filter(|id| !matches!(logs.get(id), Some(Loadable::Ready(_) | Loadable::Loading)))
                .map(|id| (mr.project.clone(), id));
            Some((
                ItemView::Job {
                    index,
                    from_bottom: 0,
                },
                fetch,
            ))
        }
    }
}

/// One key in an opened thread or job, shared by the Merge requests view
/// and the ticket detail.
fn item_step(
    items: &[ReviewItem],
    logs: &HashMap<u64, Loadable<Vec<String>>>,
    view: ItemView,
    action: Action,
) -> ItemStep {
    match (view, items.get(view.index())) {
        (ItemView::Thread { index, scroll }, Some(ReviewItem::Thread(_, thread))) => {
            thread_step(thread, index, scroll, action)
        }
        (ItemView::Job { index, from_bottom }, Some(ReviewItem::Job(_, job))) => {
            let lines = match job.id.and_then(|id| logs.get(&id)) {
                Some(Loadable::Ready(lines)) => lines.len(),
                _ => 0,
            };
            job_step(lines, index, from_bottom, action)
        }
        _ => ItemStep::Gone,
    }
}

fn fetch_job_log(state: &mut State, fetch: Option<(String, u64)>) -> Vec<Cmd> {
    let Some((project, job_id)) = fetch else {
        return vec![];
    };
    state.gitlab.job_logs.insert(job_id, Loadable::Loading);
    vec![Cmd::FetchJobLog { project, job_id }]
}

/// A job log opened at its end; up scrolls back towards the start.
fn job_step(lines: usize, index: usize, from_bottom: u16, action: Action) -> ItemStep {
    let max = u16::try_from(lines).unwrap_or(u16::MAX);
    let from_bottom = match action {
        Action::Up => from_bottom.saturating_add(1),
        Action::Down => from_bottom.saturating_sub(1),
        Action::HalfPageUp => from_bottom.saturating_add(DETAIL_PAGE),
        Action::HalfPageDown => from_bottom.saturating_sub(DETAIL_PAGE),
        Action::Top => max,
        Action::Bottom => 0,
        Action::Left | Action::Back | Action::Quit => return ItemStep::Back(index),
        _ => from_bottom,
    };
    ItemStep::Stay(ItemView::Job {
        index,
        from_bottom: from_bottom.min(max),
    })
}

/// Thread navigation in the ticket detail, the same as in the Merge
/// requests view. `None` leaves the action to the normal detail keys.
fn detail_threads(state: &mut State, action: Action) -> Option<Vec<Cmd>> {
    let key = state.selected_key()?.clone();
    let navigation = matches!(
        action,
        Action::Down
            | Action::Up
            | Action::Top
            | Action::Bottom
            | Action::HalfPageDown
            | Action::HalfPageUp
            | Action::Right
            | Action::Left
            | Action::Open
            | Action::Back
            | Action::Quit
    );
    let current = state.detail.as_ref()?.pane;
    let (pane, fetch) = match current {
        // Onto the first review thread or failed job, or the first section.
        TicketPane::Ticket if matches!(action, Action::Right | Action::Open) => {
            let rows = state.ticket_rows(&key);
            let cursor = rows
                .iter()
                .position(|row| matches!(row, TicketRow::Item(_)))
                .unwrap_or(0);
            (TicketPane::Picking { cursor }, None)
        }
        TicketPane::Picking { cursor } if navigation => {
            let rows = state.ticket_rows(&key);
            match (rows.get(cursor), action) {
                (Some(TicketRow::Section(section)), Action::Right | Action::Open) => {
                    state.ticket_folds.toggle(*section);
                    (TicketPane::Picking { cursor }, None)
                }
                _ => {
                    let items = state.ticket_items(&key);
                    picking_step(&rows, &items, &state.gitlab.job_logs, cursor, action)
                }
            }
        }
        TicketPane::Item(view) if navigation => {
            let items = state.ticket_items(&key);
            let pane = match item_step(&items, &state.gitlab.job_logs, view, action) {
                ItemStep::Stay(view) => TicketPane::Item(view),
                ItemStep::Back(index) => {
                    let rows = state.ticket_rows(&key);
                    let cursor = rows
                        .iter()
                        .position(|row| *row == TicketRow::Item(index))
                        .unwrap_or(0);
                    TicketPane::Picking { cursor }
                }
                ItemStep::Gone => TicketPane::Ticket,
            };
            (pane, None)
        }
        _ => return None,
    };
    if let Some(detail) = &mut state.detail {
        detail.pane = pane;
    }
    Some(fetch_job_log(state, fetch))
}

/// Moving over the ticket detail's rows, or opening a review item.
fn picking_step(
    rows: &[TicketRow],
    items: &[ReviewItem],
    logs: &HashMap<u64, Loadable<Vec<String>>>,
    cursor: usize,
    action: Action,
) -> (TicketPane, Option<(String, u64)>) {
    let Some(last) = rows.len().checked_sub(1) else {
        return (TicketPane::Ticket, None);
    };
    let cursor = match action {
        Action::Down => (cursor + 1).min(last),
        Action::Up => cursor.saturating_sub(1),
        Action::Top => 0,
        Action::Bottom => last,
        Action::Right | Action::Open => {
            let opened = match rows.get(cursor.min(last)) {
                Some(TicketRow::Item(index)) => open_item(items, logs, *index),
                _ => None,
            };
            return match opened {
                Some((view, fetch)) => (TicketPane::Item(view), fetch),
                None => (TicketPane::Picking { cursor }, None),
            };
        }
        Action::Left | Action::Back | Action::Quit => return (TicketPane::Ticket, None),
        _ => cursor,
    };
    (TicketPane::Picking { cursor }, None)
}

fn thread_step(thread: &ReviewThread, index: usize, scroll: u16, action: Action) -> ItemStep {
    // Upper bound on the rendered lines, generous because Markdown adds
    // table borders, separators and wrapping; the view clamps what it draws.
    let lines = std::iter::once(thread.body.as_str())
        .chain(thread.replies.iter().map(|r| r.body.as_str()))
        .map(|body| body.lines().count() * 2 + body.len() / 40 + 4)
        .sum::<usize>()
        + thread.images().len() * 18
        + 2;
    let max = u16::try_from(lines).unwrap_or(u16::MAX);
    let scroll = match action {
        Action::Down => scroll.saturating_add(1),
        Action::Up => scroll.saturating_sub(1),
        Action::HalfPageDown => scroll.saturating_add(DETAIL_PAGE),
        Action::HalfPageUp => scroll.saturating_sub(DETAIL_PAGE),
        Action::Top => 0,
        Action::Bottom => max,
        Action::Left | Action::Back | Action::Quit => return ItemStep::Back(index),
        _ => scroll,
    };
    ItemStep::Stay(ItemView::Thread {
        index,
        scroll: scroll.min(max),
    })
}

fn fetch_merged(state: &mut State, limit: usize) -> Vec<Cmd> {
    if !state.gitlab.enabled || state.gitlab.merged_loading {
        return vec![];
    }
    state.gitlab.merged_loading = true;
    vec![Cmd::FetchMerged(limit)]
}

fn mr_list(state: &mut State, action: Action) -> Vec<Cmd> {
    let last = state.gitlab.row_count().saturating_sub(1);
    if action == Action::Open && state.gitlab.on_load_more() {
        let limit = state.gitlab.merged_limit.max(MERGED_PAGE) + MERGED_PAGE;
        return fetch_merged(state, limit);
    }
    if matches!(action, Action::Right | Action::Open) {
        if state.gitlab.selected().is_some() {
            state.gitlab.pane = MrPane::Panel {
                cursor: 0,
                scroll: 0,
            };
        }
        return vec![];
    }
    let gitlab = &mut state.gitlab;
    match action {
        Action::Quit => state.quit = true,
        Action::Down | Action::Up | Action::Top | Action::Bottom => {
            gitlab.cursor = match action {
                Action::Down => (gitlab.cursor + 1).min(last),
                Action::Up => gitlab.cursor.saturating_sub(1),
                Action::Top => 0,
                _ => last,
            };
            return fetch_selected_mr_detail(state);
        }
        Action::OpenInBrowser => {
            if let Some(mr) = gitlab.selected() {
                return vec![Cmd::OpenUrl(mr.web_url.clone())];
            }
        }
        _ => {}
    }
    vec![]
}

/// The selected merge request's ticket, opened on the board.
/// Opens the merge request's ticket in the detail. One the board does not
/// show is fetched from Jira now, the first time it is asked for.
/// What a view needs once it comes into view.
/// What a view needs fetched as it comes into view.
pub(super) fn shown(state: &mut State) -> Vec<Cmd> {
    match state.view {
        View::MergeRequests => {
            let mut cmds = fetch_selected_mr_detail(state);
            if state.gitlab.merged_limit == 0 {
                cmds.extend(fetch_merged(state, MERGED_PAGE));
            }
            cmds
        }
        View::Settings => settings::shown(state),
        View::Dashboard => dashboard::shown(state),
        View::Slack => slack_view::shown(state),
        View::Outlook => outlook_view::shown(state),
        View::Sentry => sentry_view::shown(state),
        View::Mail => mail_view::shown(state),
        View::Notifications => notifications_view::shown(state),
        View::Claude => claude_view::shown(state),
        View::Board => vec![],
    }
}

/// The merge request panel beside the dashboard's list, on `id`. One the
/// Merge requests view does not list opens in that view instead.
pub(super) fn open_mr_beside(state: &mut State, id: &MrId) -> Vec<Cmd> {
    state.gitlab.select_mr(id);
    if state.gitlab.selected().is_none_or(|mr| mr.id != *id) {
        tracing::debug!(%id, "not in the merge request list; opening the view");
        return open_mr(state, id);
    }
    state.gitlab.pane = MrPane::Panel {
        cursor: 0,
        scroll: 0,
    };
    state.dashboard.panel = Some(id.clone());
    let mut cmds = fetch_selected_mr_detail(state);
    cmds.extend(fetch_images(state));
    cmds
}

/// The Merge requests view with `id` selected.
pub(super) fn open_mr(state: &mut State, id: &MrId) -> Vec<Cmd> {
    state.view = View::MergeRequests;
    state.gitlab.pane = MrPane::List;
    state.gitlab.select_mr(id);
    shown(state)
}

fn go_to_ticket(state: &mut State) -> Vec<Cmd> {
    let Some(mr) = state.gitlab.selected() else {
        return vec![];
    };
    let key = state
        .ticket_of(&mr.id)
        .cloned()
        .or_else(|| ticket_keys(mr).into_iter().next());
    let Some(key) = key else {
        state.notice = Some(Notice::info("This merge request names no ticket"));
        return vec![];
    };
    open_ticket(state, &key)
}

/// The board with `key`'s detail open; fetched first when it is not on
/// the board.
pub(super) fn open_ticket(state: &mut State, key: &IssueKey) -> Vec<Cmd> {
    let key = key.clone();
    state.view = View::Board;
    if state.select(&key) {
        state.open_detail(None);
        return fetch_details(state);
    }
    state.open_detail(Some(key.clone()));
    let known = state.issues.contains_key(&key)
        || matches!(
            state.outside.get(&key),
            Some(Loadable::Ready(_) | Loadable::Loading)
        );
    if known {
        return fetch_details(state);
    }
    state.outside.insert(key.clone(), Loadable::Loading);
    vec![Cmd::FetchIssue(key)]
}

/// Switches to the Merge requests view with `id` selected, pinning it on
/// top when it is not in my own lists (e.g. a teammate's).
pub(super) fn show_mr(state: &mut State, ticket: &IssueKey, id: MrId) -> Vec<Cmd> {
    state.gitlab.pinned = Some((id.clone(), ticket.clone()));
    state.gitlab.pane = MrPane::List;
    state.gitlab.select_mr(&id);
    state.view = View::MergeRequests;
    fetch_selected_mr_detail(state)
}

/// A review thread or failed job of a merge request, opened in the Merge
/// requests view as its panel opens one; `index` counts the merge
/// request's threads, then its failed jobs.
pub(super) fn open_mr_item(state: &mut State, id: &MrId, index: usize) -> Vec<Cmd> {
    let ticket = state
        .ticket_of(id)
        .cloned()
        .unwrap_or_else(|| IssueKey(id.0.clone()));
    let mut cmds = show_mr(state, &ticket, id.clone());
    let opened = open_item(
        &state.gitlab.selected_items(),
        &state.gitlab.job_logs,
        index,
    );
    if let Some((view, fetch)) = opened {
        state.gitlab.pane = MrPane::Item(view);
        cmds.extend(fetch_job_log(state, fetch));
    }
    cmds
}

/// After the list changed under the cursor: a sync drops details of merge
/// requests that changed, and the cursor can land on a new one. The side
/// panel would otherwise say "loading" until the cursor moves.
fn fetch_shown_mr_detail(state: &mut State) -> Vec<Cmd> {
    if state.view != View::MergeRequests && !state.dashboard_panel_open() {
        return vec![];
    }
    let mut cmds = fetch_selected_mr_detail(state);
    cmds.extend(fetch_images(state));
    cmds
}

/// Review threads and failed jobs for the merge request selected in the
/// Merge requests view, unless already loaded.
fn fetch_selected_mr_detail(state: &mut State) -> Vec<Cmd> {
    let Some(mr) = state.gitlab.selected().cloned() else {
        return vec![];
    };
    if mr.partial || state.gitlab.details.contains_key(&mr.id) {
        return vec![];
    }
    state
        .gitlab
        .details
        .insert(mr.id.clone(), (mr.updated_at, DetailState::Loading));
    vec![Cmd::FetchMrDetail(Box::new(mr))]
}

fn gitlab_event(state: &mut State, event: GitlabEvent) -> Vec<Cmd> {
    let gitlab = &mut state.gitlab;
    match event {
        GitlabEvent::Started => gitlab.sync.in_flight = true,
        GitlabEvent::Failed { error, retry_in } => {
            gitlab.sync.in_flight = false;
            gitlab.sync.error = Some(format!("{error} (retry in {}s)", retry_in.as_secs()));
        }
        GitlabEvent::Finished { snapshot, at } => {
            gitlab.sync.in_flight = false;
            gitlab.sync.error = None;
            gitlab.sync.last_ok = Some(at);
            gitlab.sync.from_cache = false;
            let before = state.armed.gitlab.then(|| state.gitlab.mrs.clone());
            state.apply_gitlab((*snapshot).clone());
            state.armed.gitlab = true;
            let mut cmds = vec![Cmd::SaveGitlab { snapshot, at }];
            if let (Some(before), Some(me)) = (before, &state.gitlab.me) {
                let after: HashMap<MrId, MergeRequest> = state
                    .gitlab
                    .mrs
                    .iter()
                    .filter(|(id, _)| !state.gitlab.ignored.contains_key(id))
                    .map(|(id, mr)| (id.clone(), mr.clone()))
                    .collect();
                let changes = notify::gitlab_changes(&before, &after, &me.username);
                if !changes.is_empty() {
                    cmds.push(Cmd::Notify(changes));
                }
            }
            if state.view == View::Board && state.mode() == Mode::Detail {
                cmds.extend(fetch_mr_details(state));
            }
            cmds.extend(fetch_shown_mr_detail(state));
            cmds.extend(dashboard::fetch_details(state));
            return cmds;
        }
    }
    vec![]
}

/// Typing the `/` filter: the board follows every keystroke. Enter keeps
/// the query (Esc on the board clears it later), Esc drops it now, and the
/// arrow keys still move through the cards that match.
fn filter_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    match key.code {
        KeyCode::Esc => change_filter(state, |filter| *filter = ListFilter::Off),
        _ if ctrl_c => change_filter(state, |filter| *filter = ListFilter::Off),
        KeyCode::Char('d')
            if state.view == View::Claude && key.modifiers.contains(KeyModifiers::CONTROL) =>
        {
            claude_view::toggle_deep(state);
        }
        KeyCode::Enter => change_filter(state, |filter| {
            let query = filter.query().trim().to_owned();
            *filter = if query.is_empty() {
                ListFilter::Off
            } else {
                ListFilter::Applied(query)
            };
        }),
        KeyCode::Up | KeyCode::Down if state.view == View::Board => {
            if key.code == KeyCode::Up {
                move_row(state, |row, _| row.saturating_sub(1));
            } else {
                move_row(state, |row, last| (row + 1).min(last));
            }
        }
        KeyCode::Up => return act(state, Action::Up),
        KeyCode::Down => return act(state, Action::Down),
        _ => {
            if let Some(request) = crate::ui::input::request(key) {
                change_filter(state, |filter| {
                    if let ListFilter::Typing(input) = filter {
                        input.0.handle(request);
                    }
                });
            }
        }
    }
    vec![]
}

/// Changes the `/` filter of the list in view, then puts its cursor back
/// on what it was on, where that is still listed. The dashboard and the
/// Claude view keep theirs by id anyway, and find it again once it shows.
fn change_filter(state: &mut State, change: impl FnOnce(&mut ListFilter)) {
    let before = state.gitlab.selection();
    let Some(filter) = state.list_filter_mut() else {
        return;
    };
    change(filter);
    match state.view {
        View::Board => state.rebuild_board(),
        View::MergeRequests => state.gitlab.reselect(before),
        View::Settings => {
            if let Loadable::Ready(settings) = &mut state.settings {
                settings.keep_cursor_shown(&state.repos);
            }
        }
        View::Slack => slack_view::reselect(state),
        View::Outlook => outlook_view::reselect(state),
        View::Sentry => sentry_view::reselect(state),
        View::Mail => mail_view::reselect(state),
        View::Claude => {
            claude_view::refind(state);
            claude_view::reselect(state);
        }
        View::Dashboard | View::Notifications => {}
    }
}

/// `/` on a list: its filter to type, starting from the one it keeps.
fn start_filter(state: &mut State) {
    change_filter(state, |filter| {
        let query = filter.query().to_owned();
        *filter = ListFilter::Typing(TextField(tui_input::Input::new(query)));
    });
}

/// Esc on a list first drops the filter it keeps.
fn drop_kept_filter(state: &mut State) -> bool {
    if !matches!(state.list_filter(), Some(ListFilter::Applied(_))) {
        return false;
    }
    change_filter(state, |filter| *filter = ListFilter::Off);
    true
}

/// Moves the cursor among the column's stops (lane titles and cards);
/// `f` gets the current stop and the last one. In a column without cards
/// the cursor starts from the top.
fn move_row(state: &mut State, f: impl Fn(usize, usize) -> usize) {
    let stops = state.board.stops();
    let Some(last) = stops.len().checked_sub(1) else {
        return;
    };
    let target = match state.board.stop() {
        Some(current) => f(current, last),
        None => 0,
    };
    state.board.go(stops[target]);
}

fn scroll_detail(state: &mut State, by: u16) {
    let Some(issue) = state.selected_issue() else {
        return;
    };
    // An upper bound is enough: the view clamps what it actually draws.
    let mr_lines: usize = state
        .linked_mrs(&issue.key)
        .iter()
        .map(|mr| match state.gitlab.detail(&mr.id) {
            Some(DetailState::Ready(d)) => 3 + d.threads.len() + d.failed_jobs.len(),
            _ => 4,
        })
        .sum();
    let comment_lines: usize = match state.comments.get(&issue.key) {
        Some((_, Loadable::Ready(comments))) => {
            comments
                .latest
                .iter()
                // Heading, blank line, author, and wrapping room.
                .map(|c| 3 + c.body_md.lines().count() * 2)
                .sum::<usize>()
                + 2
        }
        _ => 3,
    };
    let max = issue.description_md.lines().count() + DETAIL_HEADER_LINES + mr_lines + comment_lines;
    let max = u16::try_from(max).unwrap_or(u16::MAX);
    if let Some(detail) = &mut state.detail {
        detail.scroll = detail.scroll.saturating_add(by).min(max);
    }
}

fn scroll_detail_back(state: &mut State, by: u16) {
    if let Some(detail) = &mut state.detail {
        detail.scroll = detail.scroll.saturating_sub(by);
    }
}

fn sync(state: &mut State, event: SyncEvent) -> Vec<Cmd> {
    match event {
        SyncEvent::Started => {
            state.sync.in_flight = true;
            vec![]
        }
        SyncEvent::Finished { snapshot, at } => {
            state.sync.in_flight = false;
            state.sync.error = None;
            state.sync.last_ok = Some(at);
            state.sync.from_cache = false;
            let before = state.armed.jira.then(|| state.issues.clone());
            // Moves and assignments made here are not news, also when this
            // sync is the one that confirms them.
            let own: HashSet<IssueKey> = state
                .pending_moves
                .keys()
                .chain(state.pending_assigns.keys())
                .chain(state.pending_sprints.keys())
                .cloned()
                .collect();
            state.apply_snapshot((*snapshot).clone());
            state.armed.jira = true;
            let changes = match (before, &state.me) {
                (Some(before), Some(me)) => {
                    let after: HashMap<IssueKey, Issue> = state
                        .issues
                        .iter()
                        .filter(|(key, _)| !state.ignored_tickets.contains_key(key))
                        .map(|(key, issue)| (key.clone(), issue.clone()))
                        .collect();
                    notify::jira_changes(&before, &after, me, &own)
                }
                _ => vec![],
            };
            // A ticket opened from outside the board stays open meanwhile.
            if state.mode() == Mode::Detail
                && state.opened().is_none()
                && state.selected_issue().is_none()
            {
                state.close_detail();
            }
            let mut cmds = vec![
                Cmd::SaveBoard { snapshot, at },
                Cmd::WatchMrs(state.gitlab.jira_referenced()),
            ];
            // A new comment changes the ticket's `updated` time.
            if state.mode() == Mode::Detail {
                cmds.extend(fetch_comments(state, false));
            }
            if !changes.is_empty() {
                cmds.push(Cmd::Notify(changes));
            }
            cmds
        }
        SyncEvent::Failed { error, retry_in } => {
            state.sync.in_flight = false;
            state.sync.error = Some(format!("{error} (retry in {}s)", retry_in.as_secs()));
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use jiff::Timestamp;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::app::msg::SettingsEvent;
    use crate::app::state::LaneKind;
    use crate::claude::prompt::PromptKind;
    use crate::domain::board::tests::{issue, layout};
    use crate::domain::{Issue, IssueKey, Me, Person, Scope, Sprint};
    use crate::jira::JiraSnapshot;

    fn key(c: char) -> Msg {
        Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn snapshot(issues: Vec<Issue>) -> Msg {
        Msg::Sync(SyncEvent::Finished {
            snapshot: Box::new(JiraSnapshot {
                me: Me {
                    account_id: "me".into(),
                    display_name: "Me".into(),
                },
                layout: layout(),
                issues,
                sprints: vec![],
                backlog: None,
                mr_links: Default::default(),
            }),
            at: Timestamp::UNIX_EPOCH,
        })
    }

    fn assigned_to(mut issue: Issue, account: &str) -> Issue {
        issue.assignee = Some(Person {
            account_id: account.into(),
            display_name: account.into(),
        });
        issue
    }

    fn board_state() -> State {
        let mut state = State::new(Scope::All);
        update(
            &mut state,
            snapshot(vec![
                issue("A-1", "1", 0),
                issue("A-2", "1", 1),
                issue("A-3", "1", 2),
                issue("B-1", "2", 3),
            ]),
        );
        state
    }

    fn selected(state: &State) -> Option<&str> {
        state.board.selected_key().map(|k| k.0.as_str())
    }

    fn ticket_pane(state: &State) -> TicketPane {
        state
            .detail
            .as_ref()
            .expect("the ticket detail is open")
            .pane
    }

    #[test]
    fn vim_keys_move_the_cursor_within_bounds() {
        let mut state = board_state();
        assert_eq!(selected(&state), Some("A-1"));

        for msg in [key('j'), key('j'), key('j')] {
            update(&mut state, msg);
        }
        assert_eq!(selected(&state), Some("A-3"));

        update(&mut state, key('l'));
        assert_eq!(selected(&state), Some("B-1"));
        update(&mut state, key('l'));
        update(&mut state, key('l'));
        assert_eq!(state.board.col, 2, "stops at the last column");
        assert_eq!(selected(&state), None, "Done column is empty");

        update(&mut state, key('h'));
        update(&mut state, key('h'));
        assert_eq!(selected(&state), Some("A-3"), "column remembers its row");
        update(&mut state, key('g'));
        assert_eq!(selected(&state), Some("A-1"));
        update(&mut state, key('G'));
        assert_eq!(selected(&state), Some("A-3"));
    }

    #[test]
    fn refresh_keeps_selection_on_the_same_ticket() {
        let mut state = board_state();
        update(&mut state, key('j'));
        assert_eq!(selected(&state), Some("A-2"));

        // A-2 moved to the second column and a new ticket was ranked first.
        update(
            &mut state,
            snapshot(vec![
                issue("A-0", "1", 0),
                issue("A-1", "1", 1),
                issue("A-2", "2", 2),
                issue("A-3", "1", 3),
                issue("B-1", "2", 4),
            ]),
        );
        assert_eq!(selected(&state), Some("A-2"));
        assert_eq!(state.board.col, 1);
    }

    #[test]
    fn refresh_that_removes_selected_ticket_clamps_row() {
        let mut state = board_state();
        update(&mut state, key('G'));
        update(
            &mut state,
            snapshot(vec![issue("A-1", "1", 0), issue("A-2", "1", 1)]),
        );
        assert_eq!(selected(&state), Some("A-2"));
    }

    #[test]
    fn scope_toggle_filters_on_assignee() {
        let mut state = State::new(Scope::Mine);
        update(
            &mut state,
            snapshot(vec![
                assigned_to(issue("A-1", "1", 0), "me"),
                assigned_to(issue("A-2", "1", 1), "someone-else"),
            ]),
        );
        assert_eq!(state.visible_issue_count(), 1);
        update(&mut state, key('m'));
        assert_eq!(state.scope, Scope::All);
        assert_eq!(state.visible_issue_count(), 2);
    }

    #[test]
    fn alt_arrows_go_back_and_forward_through_where_keys_took_you() {
        use super::super::history::Place;

        let back = || Msg::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        let forward = || Msg::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        let mut state = board_state();
        let selected = selected(&state).map(str::to_owned);
        update(&mut state, key('j'));
        update(&mut state, key('k'));
        // The menu's first item opens the ticket.
        update(&mut state, press(KeyCode::Enter));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.mode(), Mode::Detail);
        update(&mut state, alt('3'));
        update(&mut state, alt('9'));
        assert_eq!(state.view, View::Settings);

        update(&mut state, back());
        assert_eq!(state.view, View::MergeRequests);
        update(&mut state, back());
        assert_eq!(
            Place::of(&state),
            Place::Ticket(crate::domain::IssueKey(selected.clone().unwrap())),
            "the cursor moving on the board was no place"
        );
        update(&mut state, back());
        assert_eq!(Place::of(&state), Place::View(View::Board));
        update(&mut state, back());
        assert_eq!(
            Place::of(&state),
            Place::View(View::Board),
            "nothing before"
        );

        update(&mut state, forward());
        assert_eq!(state.mode(), Mode::Detail);
        update(&mut state, forward());
        assert_eq!(state.view, View::MergeRequests);

        // Going somewhere new drops what was ahead.
        update(&mut state, alt('1'));
        update(&mut state, forward());
        assert_eq!(state.view, View::Dashboard);
        update(&mut state, back());
        assert_eq!(state.view, View::MergeRequests);

        // `kanso forward`, from a mouse button: whatever has the keys.
        state.modal = Some(crate::app::state::Modal::Help);
        update(&mut state, Msg::Navigate(1));
        assert_eq!(state.view, View::Dashboard);
        assert!(state.modal.is_none());
    }

    #[test]
    fn enter_opens_detail_and_escape_returns() {
        let mut state = board_state();
        // Enter opens the action menu, whose first item is the detail view.
        for _ in 0..2 {
            update(
                &mut state,
                Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            );
        }
        assert_eq!(state.mode(), Mode::Detail);
        update(&mut state, key('q'));
        assert_eq!(state.mode(), Mode::Board);
        assert!(!state.quit, "q in detail goes back instead of quitting");
        update(&mut state, key('q'));
        assert!(state.quit);
    }

    #[test]
    fn sync_results_update_status_and_persist() {
        let mut state = State::new(Scope::All);
        update(&mut state, Msg::Sync(SyncEvent::Started));
        assert!(state.sync.in_flight);

        let cmds = update(&mut state, snapshot(vec![issue("A-1", "1", 0)]));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveBoard { .. }, Cmd::WatchMrs(_)]
        ));
        assert!(!state.sync.in_flight);

        update(
            &mut state,
            Msg::Sync(SyncEvent::Failed {
                error: "could not reach Jira".into(),
                retry_in: Duration::from_secs(30),
            }),
        );
        assert_eq!(
            state.sync.error.as_deref(),
            Some("could not reach Jira (retry in 30s)")
        );
        assert_eq!(
            state.board.selected_key(),
            Some(&IssueKey::from("A-1")),
            "board survives errors"
        );
    }

    #[test]
    fn r_requests_a_refresh() {
        let mut state = board_state();
        assert!(matches!(
            update(&mut state, key('r')).as_slice(),
            [Cmd::Refresh]
        ));
    }

    fn in_sprint(mut issue: Issue, id: u64, name: &str) -> Issue {
        issue.sprint = Some(Sprint {
            id,
            name: name.into(),
        });
        issue
    }

    fn sprint_board(team: Option<&str>) -> State {
        let mut state = State::new(Scope::All);
        state.team = team.map(str::to_owned);
        update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(JiraSnapshot {
                    me: Me {
                        account_id: "me".into(),
                        display_name: "Me".into(),
                    },
                    layout: layout(),
                    issues: vec![
                        in_sprint(issue("O-1", "1", 0), 1, "Otter Sprint 42"),
                        in_sprint(issue("O-2", "2", 1), 1, "Otter Sprint 42"),
                        in_sprint(issue("B-1", "1", 2), 2, "Birch Sprint 42"),
                    ],
                    sprints: vec![
                        Sprint {
                            id: 1,
                            name: "Otter Sprint 42".into(),
                        },
                        Sprint {
                            id: 2,
                            name: "Birch Sprint 42".into(),
                        },
                    ],
                    backlog: None,
                    mr_links: Default::default(),
                }),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        state
    }

    #[test]
    fn team_filter_shows_only_the_teams_sprint_and_toggles() {
        let mut state = sprint_board(Some("otter"));
        assert_eq!(state.visible_issue_count(), 2);
        assert_eq!(
            state.sprint_label(),
            Some(("Otter Sprint 42".into(), false))
        );

        update(&mut state, key('S'));
        assert_eq!(state.visible_issue_count(), 3);
        assert_eq!(state.sprint_label(), Some(("all sprints".into(), false)));
    }

    #[test]
    fn team_without_a_matching_sprint_shows_everything_with_a_warning() {
        let state = sprint_board(Some("forest"));
        assert_eq!(state.visible_issue_count(), 3);
        assert_eq!(
            state.sprint_label(),
            Some(("no active forest sprint, showing all sprints".into(), true))
        );
    }

    #[test]
    fn no_team_configured_shows_all_sprints() {
        let mut state = sprint_board(None);
        assert_eq!(state.visible_issue_count(), 3);
        update(&mut state, key('S'));
        assert_eq!(state.visible_issue_count(), 3);
        assert!(state.notice.is_some());
    }

    #[test]
    fn unassigned_lane_sits_below_my_tickets_and_j_crosses_its_title() {
        let mut state = State::new(Scope::MineAndUnassigned);
        let mut unassigned = issue("U-1", "1", 0);
        unassigned.assignee = None;
        update(
            &mut state,
            snapshot(vec![
                unassigned,
                assigned_to(issue("M-1", "1", 1), "me"),
                assigned_to(issue("X-1", "1", 2), "someone-else"),
            ]),
        );
        let column = &state.board.columns[0];
        assert_eq!(lane_kinds(&state), [LaneKind::Main, LaneKind::Unassigned]);
        assert_eq!(column.keys, [IssueKey::from("M-1"), "U-1".into()]);
        assert_eq!(column.lane_range(1), 1..2);

        assert_eq!(selected(&state), Some("M-1"));
        update(&mut state, key('j'));
        assert_eq!(selected(&state), None, "on the lane's title");
        assert_eq!(
            state.board.selected_lane().map(|l| l.id.as_str()),
            Some("unassigned")
        );
        update(&mut state, key('j'));
        assert_eq!(selected(&state), Some("U-1"));

        update(&mut state, key('m'));
        assert_eq!(state.scope, Scope::Mine);
        assert_eq!(lane_kinds(&state), [LaneKind::Main]);
        assert_eq!(state.visible_issue_count(), 1);
    }

    fn lane_kinds(state: &State) -> Vec<LaneKind> {
        state.board.lanes.iter().map(|l| l.kind).collect()
    }

    /// Mine + unassigned board with an active "Otter Sprint 42" and the
    /// inactive "Otter Backlog" sprint.
    fn board_with_backlog() -> State {
        let mut state = State::new(Scope::MineAndUnassigned);
        state.team = Some("otter".into());
        state.backlog_name = Some("otter backlog".into());
        let backlog = Sprint {
            id: 9,
            name: "Otter Backlog".into(),
        };
        let mut unassigned = in_sprint(issue("U-1", "1", 1), 1, "Otter Sprint 42");
        unassigned.assignee = None;
        let mut idea = in_sprint(issue("B-1", "1", 2), 9, "Otter Backlog");
        idea.assignee = None;
        update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(JiraSnapshot {
                    me: Me {
                        account_id: "me".into(),
                        display_name: "Me".into(),
                    },
                    layout: layout(),
                    issues: vec![
                        in_sprint(issue("M-1", "1", 0), 1, "Otter Sprint 42"),
                        unassigned,
                        idea,
                        in_sprint(issue("B-2", "2", 3), 9, "Otter Backlog"),
                    ],
                    sprints: vec![Sprint {
                        id: 1,
                        name: "Otter Sprint 42".into(),
                    }],
                    backlog: Some(backlog),
                    mr_links: Default::default(),
                }),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        state
    }

    #[test]
    fn backlog_sprint_gets_its_own_lane_below_unassigned() {
        let mut state = board_with_backlog();
        assert_eq!(
            lane_kinds(&state),
            [LaneKind::Main, LaneKind::Unassigned, LaneKind::Backlog]
        );
        let backlog = &state.board.lanes[2];
        assert_eq!(backlog.title, "Otter Backlog");
        assert_eq!(backlog.total, 2, "backlog shows tickets of every assignee");
        assert_eq!(
            state.board.columns[0].keys,
            [IssueKey::from("M-1"), "U-1".into(), "B-1".into()]
        );

        // Each lane's title is a stop on the way down.
        for _ in 0..4 {
            update(&mut state, key('j'));
        }
        assert_eq!(selected(&state), Some("B-1"));
    }

    fn press_key(code: KeyCode) -> Msg {
        Msg::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn enter_on_a_lane_title_folds_it_and_u_and_b_still_do() {
        let mut state = board_with_backlog();
        update(&mut state, key('G'));
        assert_eq!(selected(&state), Some("B-1"));
        update(&mut state, key('k'));
        assert_eq!(
            state.board.selected_lane().map(|l| l.id.as_str()),
            Some("backlog")
        );
        let cmds = update(&mut state, press_key(KeyCode::Enter));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveLanePrefs(p)] if p.backlog_collapsed
        ));
        assert!(state.modal.is_none(), "no menu on a title");
        assert_eq!(
            state.board.selected_lane().map(|l| l.id.as_str()),
            Some("backlog"),
            "the cursor stays on the folded lane"
        );
        assert_eq!(
            state.board.stops().last(),
            Some(&crate::app::state::BoardStop::Lane(2)),
            "a folded lane has no cards to go to"
        );
        update(&mut state, key('b'));
        assert!(!state.board.lanes[2].collapsed);

        update(&mut state, key('k'));
        update(&mut state, key('k'));
        assert_eq!(
            state.board.selected_lane().map(|l| l.id.as_str()),
            Some("unassigned")
        );
        update(&mut state, press_key(KeyCode::Enter));
        assert!(state.board.lanes[1].collapsed);
        update(&mut state, key('u'));
        assert!(!state.board.lanes[1].collapsed);
    }

    #[test]
    fn p_shows_a_lane_per_person_with_mine_first() {
        let mut state = State::new(Scope::MineAndUnassigned);
        update(
            &mut state,
            snapshot(vec![
                assigned_to(issue("A-1", "1", 0), "Zoe"),
                assigned_to(issue("A-2", "1", 1), "me"),
                assigned_to(issue("A-3", "1", 2), "Bram"),
                assigned_to(issue("A-4", "1", 3), "Zoe"),
                {
                    let mut free = issue("A-5", "1", 4);
                    free.assignee = None;
                    free
                },
            ]),
        );
        let cmds = update(&mut state, key('P'));
        assert_eq!(state.scope, Scope::All, "P switches to All");
        assert!(matches!(cmds.as_slice(), [Cmd::SaveLanePrefs(p)] if p.by_person));
        let lanes: Vec<(&str, usize)> = state
            .board
            .lanes
            .iter()
            .map(|l| (l.title.as_str(), l.total))
            .collect();
        assert_eq!(
            lanes,
            [("me", 1), ("Bram", 1), ("Zoe", 2), ("Unassigned", 1)]
        );
        assert_eq!(lane_kinds(&state)[0], LaneKind::Person);

        // The first person's title is the first stop.
        update(&mut state, key('g'));
        assert_eq!(
            state.board.selected_lane().map(|l| l.id.as_str()),
            Some("person:me")
        );
        update(&mut state, key('j'));
        update(&mut state, key('j'));
        update(&mut state, key('j'));
        assert_eq!(selected(&state), Some("A-3"));
        update(&mut state, key('j'));
        let cmds = update(&mut state, press_key(KeyCode::Enter));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveLanePrefs(p)] if p.collapsed_people == ["Zoe"]
        ));
        assert!(state.board.lanes[2].collapsed);

        // A sync keeps the cursor on the title and the lane folded.
        let again = snapshot(state.issues.values().cloned().collect());
        update(&mut state, again);
        assert_eq!(
            state.board.selected_lane().map(|l| l.id.as_str()),
            Some("person:Zoe")
        );
        assert!(state.board.lanes[2].collapsed);

        update(&mut state, key('P'));
        assert_eq!(lane_kinds(&state), [LaneKind::Main]);
        assert_eq!(selected(&state).is_some(), true, "back on a card");
    }

    #[test]
    fn lanes_collapse_individually_and_remember_it() {
        let mut state = board_with_backlog();
        let cmds = update(&mut state, key('u'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveLanePrefs(p)] if p.unassigned_collapsed && !p.backlog_collapsed
        ));
        assert_eq!(
            state.board.columns[0].keys,
            [IssueKey::from("M-1"), "B-1".into()]
        );
        assert_eq!(state.board.lanes[1].total, 1, "collapsed lanes still count");

        update(&mut state, key('b'));
        assert_eq!(state.board.columns[0].keys, [IssueKey::from("M-1")]);
        assert!(state.board.lanes[2].collapsed);

        update(&mut state, key('u'));
        assert_eq!(
            state.board.columns[0].keys,
            [IssueKey::from("M-1"), "U-1".into()]
        );
    }

    #[test]
    fn missing_backlog_sprint_is_flagged_on_the_lane() {
        let mut state = board_with_backlog();
        state.backlog = None;
        state.rebuild_board();
        let backlog = &state.board.lanes[2];
        assert_eq!(backlog.title, "otter backlog");
        assert!(backlog.warning.is_some());
    }

    fn alt(c: char) -> Msg {
        Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT))
    }

    fn ctrl(c: char) -> Msg {
        Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    /// A board and GitLab with one of each thing the dashboard lists.
    fn dashboard_state() -> State {
        use crate::domain::link::tests::mr;
        use crate::domain::{GitlabUser, PipelineStatus, StatusCategory};

        let in_progress = |key: &str, rank| {
            let mut issue = issue(key, "2", rank);
            issue.status.category = StatusCategory::InProgress;
            issue
        };
        let mut state = State::new(Scope::All);
        state.repos = vec![crate::config::RepoConfig {
            name: "api".into(),
            path: "/code/api".into(),
            matches: Default::default(),
            default: false,
            strategy: None,
            post_worktree: vec![],
            aliases: vec![],
        }];
        update(
            &mut state,
            snapshot(vec![
                in_progress("KAN-1", 0),
                in_progress("KAN-2", 1),
                issue("KAN-3", "1", 2),
            ]),
        );
        let theirs = |iid, author: &str| {
            let mut mr = mr(iid, &format!("work-{iid}"), &format!("Theirs {iid}"));
            mr.authored_by_me = false;
            mr.author = GitlabUser {
                username: author.to_lowercase(),
                name: author.into(),
            };
            mr
        };
        let mut threads = mr(1, "KAN-2-work", "Threads");
        threads.unresolved_threads = 2;
        let mut red = mr(2, "red", "Red");
        red.pipeline = Some(PipelineStatus::Failed);
        let mut green = mr(3, "green", "Green");
        green.approved = true;
        green.approvals_left = 0;
        green.pipeline = Some(PipelineStatus::Success);
        let mut draft = mr(4, "draft", "Draft");
        draft.draft = true;
        draft.pipeline = Some(PipelineStatus::Success);
        let mut old_draft = mr(5, "old", "Old draft");
        old_draft.draft = true;
        old_draft.pipeline = Some(PipelineStatus::Failed);
        let mut asked = theirs(6, "Bob");
        asked.review_requested = true;
        update(
            &mut state,
            gitlab_snapshot(vec![
                threads,
                red,
                green,
                draft,
                old_draft,
                asked,
                theirs(7, "Ann"),
            ]),
        );
        state
            .gitlab
            .team
            .insert(crate::domain::MrId::new("group/api", 7));
        // Set by hand after the sync: counted as seen, like the rest.
        let _ = crate::app::dashboard::notify(&mut state);
        state
    }

    fn dashboard_ids(state: &State) -> Vec<String> {
        crate::app::dashboard::items(state)
            .iter()
            .map(|item| item.id())
            .collect()
    }

    fn claude_waiting(state: &mut State, key: &str, since: i64) -> Vec<Cmd> {
        use crate::claude::transcript::Activity;
        update(
            state,
            Msg::ClaudeActivity(HashMap::from([(
                format!("session-{key}"),
                Activity::Waiting {
                    since: Some(Timestamp::from_second(since).unwrap()),
                },
            )])),
        )
    }

    fn with_claude_in_tmux(state: &mut State, key: &str) {
        state.sessions.insert(crate::domain::ClaudeSession {
            key: key.into(),
            repo: "api".into(),
            cwd: format!("/code/api.worktrees/{key}").into(),
            branch: None,
            session_id: format!("session-{key}"),
            tmux_target: Some("@1".into()),
            created_at: Timestamp::UNIX_EPOCH,
            last_used_at: Timestamp::UNIX_EPOCH,
            kind: None,
            label: key.into(),
            finished_at: None,
        });
        let cmds = update(state, Msg::TmuxLive(HashSet::from(["@1".to_owned()])));
        assert!(
            matches!(cmds.as_slice(), [Cmd::CheckClaude(sessions)] if sessions.len() == 1),
            "live sessions are looked at"
        );
    }

    #[test]
    fn a_ticket_claude_is_working_on_shows_as_in_progress() {
        let mut state = dashboard_state();
        // KAN-1 is mine and in progress (it is a "no merge request" ticket).
        with_claude_in_tmux(&mut state, "KAN-1");

        // A running session whose turn has not ended: in progress, and the
        // ticket no longer doubles as a plain in-progress one.
        let ids = dashboard_ids(&state);
        assert!(ids.contains(&"claude_working:KAN-1".to_owned()), "{ids:?}");
        assert!(
            !ids.contains(&"no_merge_request:KAN-1".to_owned()),
            "{ids:?}"
        );

        // When the turn ends it moves to "Claude is done".
        claude_waiting(&mut state, "KAN-1", 200);
        let ids = dashboard_ids(&state);
        assert!(
            ids.contains(&"claude_done:KAN-1:session-KAN-1".to_owned()),
            "{ids:?}"
        );
        assert!(
            !ids.iter().any(|id| id.starts_with("claude_working:")),
            "{ids:?}"
        );
    }

    #[test]
    fn finished_chats_are_listed_apart_by_the_name_they_have_now() {
        use crate::claude::transcript::Activity;

        let mut state = dashboard_state();
        with_claude_in_tmux(&mut state, "chat");
        let mut other = state.sessions.get("session-chat").unwrap().clone();
        other.session_id = "session-other".into();
        state.sessions.insert(other);
        let done = |since| Activity::Waiting {
            since: Some(Timestamp::from_second(since).unwrap()),
        };
        update(
            &mut state,
            Msg::ClaudeActivity(HashMap::from([
                ("session-chat".to_owned(), Activity::Working),
                ("session-other".to_owned(), done(100)),
            ])),
        );
        update(
            &mut state,
            Msg::ClaudeTitles(HashMap::from([(
                "session-chat".to_owned(),
                "Fix link copying".to_owned(),
            )])),
        );
        let cmds = update(
            &mut state,
            Msg::ClaudeActivity(HashMap::from([
                ("session-chat".to_owned(), done(200)),
                ("session-other".to_owned(), done(100)),
            ])),
        );
        let told: Vec<String> = cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Notify(list) => Some(list.iter().map(|n| n.title.clone())),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(told, ["Claude is done: Fix link copying"]);

        let entries = crate::app::dashboard::entries(&state);
        let sessions: Vec<&str> = entries.iter().filter_map(|e| e.done_session()).collect();
        assert_eq!(sessions, ["session-chat", "session-other"]);

        state.view = View::Dashboard;
        update(&mut state, key('/'));
        for c in "copying".chars() {
            update(&mut state, key(c));
        }
        assert_eq!(crate::app::dashboard::entries(&state).len(), 1);
    }

    #[test]
    fn the_dashboard_gathers_what_needs_me() {
        use crate::domain::mr::{MrDetail, ReviewThread, ThreadNote};

        let mut state = dashboard_state();
        with_claude_in_tmux(&mut state, "KAN-3");
        claude_waiting(&mut state, "KAN-3", 100);
        assert_eq!(
            dashboard_ids(&state),
            [
                "claude_done:KAN-3:session-KAN-3",
                "pipeline_failed:group/api!2",
                "open_threads:group/api!1",
                "ready_to_merge:group/api!3",
                "draft_ready:group/api!4",
                "review_asked:group/api!6",
                "team_review:group/api!7",
                "no_merge_request:KAN-1",
            ]
        );

        // Once the threads are loaded, only the one not answered by me counts.
        let thread = |replied_by: Option<&str>| ReviewThread {
            id: String::new(),
            author: "Ada".into(),
            location: None,
            body: "Why?".into(),
            created_at: None,
            replies: replied_by
                .map(|author| ThreadNote {
                    author: author.into(),
                    body: "Because".into(),
                    created_at: None,
                })
                .into_iter()
                .collect(),
        };
        let mr = state
            .gitlab
            .get(&crate::domain::MrId::new("group/api", 1))
            .unwrap()
            .clone();
        update(
            &mut state,
            Msg::MrDetail {
                id: mr.id.clone(),
                updated_at: mr.updated_at,
                result: Ok(MrDetail {
                    description: String::new(),
                    threads: vec![thread(None), thread(Some("Me"))],
                    failed_jobs: vec![],
                }),
            },
        );
        let items = crate::app::dashboard::items(&state);
        let reply = items
            .iter()
            .find(|item| item.id() == "awaiting_reply:group/api!1")
            .expect("the thread waiting for me");
        assert_eq!(reply.reason.text(), "a thread waits for your reply");
        assert!(
            !items
                .iter()
                .any(|item| item.id() == "open_threads:group/api!1")
        );
    }

    #[test]
    fn the_dashboard_opens_each_thing_where_it_lives_and_c_starts_the_right_claude() {
        let mut state = dashboard_state();
        with_claude_in_tmux(&mut state, "KAN-3");
        claude_waiting(&mut state, "KAN-3", 100);
        update(&mut state, alt('1'));
        assert_eq!(state.view, View::Dashboard);
        assert_eq!(state.focus(), Focus::Dashboard);

        // A finished Claude session opens where it runs: this one is in a
        // window of the user's tmux, started before the Claude view.
        let cmds = update(&mut state, Msg::Key(KeyEvent::from(KeyCode::Enter)));
        assert!(matches!(cmds.as_slice(), [Cmd::FocusTmux(target)] if target == "@1"));

        // One on Kanso's own tmux shows in the Claude view.
        let id = "session-KAN-3";
        if let Some(session) = state.sessions.get_mut(id) {
            session.tmux_target = Some(id.into());
        }
        update(&mut state, Msg::TmuxLive(HashSet::from([id.to_owned()])));
        claude_waiting(&mut state, "KAN-3", 100);
        let cmds = update(&mut state, Msg::Key(KeyEvent::from(KeyCode::Enter)));
        assert!(matches!(cmds.as_slice(), [Cmd::Attach(shown)] if shown == id));
        assert_eq!(state.view, View::Claude);
        update(&mut state, alt('1'));

        update(&mut state, key('j'));
        assert_eq!(
            claude_for(&state).0,
            PromptKind::Feedback,
            "my own merge request"
        );
        // The merge request opens in its panel beside the list, in place.
        let cmds = update(&mut state, Msg::Key(KeyEvent::from(KeyCode::Enter)));
        assert_eq!(state.view, View::Dashboard);
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(2));
        assert!(matches!(state.focus(), Focus::Mr(MrPane::Panel { .. })));
        assert!(matches!(cmds.as_slice(), [Cmd::FetchMrDetail(mr)] if mr.iid == 2));
        assert_eq!(
            claude_for(&state).0,
            PromptKind::Feedback,
            "c in the panel is about its merge request"
        );
        update(&mut state, key('h'));
        assert_eq!(state.focus(), Focus::Dashboard, "h goes back to the list");
        assert_eq!(state.dashboard.panel, None);
        update(&mut state, Msg::Key(KeyEvent::from(KeyCode::Enter)));
        update(&mut state, press_key(KeyCode::Esc));
        assert_eq!(state.focus(), Focus::Dashboard, "and so does esc");

        while crate::app::dashboard::selected(&state).map(|i| i.id())
            != Some("Reviews:group/api!6".into())
        {
            update(&mut state, key('j'));
        }
        assert_eq!(claude_for(&state).0, PromptKind::Review);

        update(&mut state, key('G'));
        assert_eq!(claude_for(&state).0, PromptKind::Ticket);
        update(&mut state, Msg::Key(KeyEvent::from(KeyCode::Enter)));
        assert_eq!(state.view, View::Board);
        assert_eq!(state.mode(), Mode::Detail);
        assert_eq!(selected(&state), Some("KAN-1"));
    }

    #[test]
    fn a_merge_request_with_several_reasons_is_one_entry() {
        use crate::app::dashboard::{Reason, entries};
        use crate::domain::PipelineStatus;

        let mut state = dashboard_state();
        let mut mrs: Vec<_> = state.gitlab.mrs.values().cloned().collect();
        let red = mrs.iter_mut().find(|mr| mr.iid == 2).unwrap();
        red.conflicts = true;
        red.unresolved_threads = 1;
        red.pipeline = Some(PipelineStatus::Failed);
        update(&mut state, gitlab_snapshot(mrs));

        let all = entries(&state);
        let red: Vec<_> = all
            .iter()
            .filter(|e| e.id() == "MyMrs:group/api!2")
            .collect();
        assert_eq!(red.len(), 1, "one entry for the merge request");
        assert_eq!(
            red[0].reasons,
            [
                Reason::PipelineFailed,
                Reason::OpenThreads { threads: 1 },
                Reason::Conflicts
            ]
        );
        assert_eq!(
            all[0].id(),
            "MyMrs:group/api!2",
            "its first reason puts it first"
        );

        // The cursor moves from merge request to merge request.
        update(&mut state, alt('1'));
        update(&mut state, key('j'));
        assert_eq!(
            crate::app::dashboard::selected(&state)
                .map(|e| e.id())
                .as_deref(),
            Some("MyMrs:group/api!1")
        );
    }

    #[test]
    fn p_groups_the_dashboard_by_project_like_the_merge_requests_view() {
        use crate::app::dashboard::{Section, entries, project};

        let mut state = dashboard_state();
        let mut mrs: Vec<_> = state.gitlab.mrs.values().cloned().collect();
        let red = mrs.iter_mut().find(|mr| mr.iid == 2).unwrap();
        red.project = "group/web".into();
        red.id = MrId::new("group/web", 2);
        update(&mut state, gitlab_snapshot(mrs));
        update(&mut state, alt('1'));

        let mine = |state: &State| -> Vec<(String, String)> {
            entries(state)
                .iter()
                .filter(|e| e.section == Section::MyMrs)
                .map(|e| (project(state, e).unwrap(), e.id()))
                .collect()
        };
        assert_eq!(
            mine(&state)[0].1,
            "MyMrs:group/web!2",
            "ungrouped: the failed pipeline first"
        );

        let cmds = update(&mut state, key('p'));
        assert!(matches!(cmds.as_slice(), [Cmd::SaveLanePrefs(p)] if p.mrs_by_project));
        assert!(
            state.gitlab.by_project,
            "the same setting as the Merge requests view"
        );
        let projects: Vec<String> = mine(&state).into_iter().map(|(p, _)| p).collect();
        let mut runs = projects.clone();
        runs.dedup();
        assert_eq!(
            runs,
            ["group/web", "group/api"],
            "together, the most pressing first"
        );
    }

    #[test]
    fn the_dashboard_keeps_its_selection_when_items_come_and_go() {
        let mut state = dashboard_state();
        update(&mut state, alt('1'));
        update(&mut state, key('j'));
        update(&mut state, key('j'));
        let before = crate::app::dashboard::selected(&state).map(|i| i.id());
        assert_eq!(before.as_deref(), Some("MyMrs:group/api!3"));

        with_claude_in_tmux(&mut state, "KAN-3");
        claude_waiting(&mut state, "KAN-3", 100);
        assert_eq!(
            crate::app::dashboard::selected(&state).map(|i| i.id()),
            before,
            "a new item above does not move the cursor off it"
        );
    }

    #[test]
    fn new_dashboard_items_notify_once_the_syncs_are_live() {
        use crate::domain::notify::EventKind;

        let notified = |cmds: &[Cmd]| -> Vec<EventKind> {
            cmds.iter()
                .filter_map(|cmd| match cmd {
                    Cmd::Notify(list) => Some(list.iter().map(|n| n.kind).collect::<Vec<_>>()),
                    _ => None,
                })
                .flatten()
                .collect()
        };
        // Both syncs are live by now; what is there already is not news.
        let mut state = dashboard_state();
        assert!(state.dashboard.seen.is_some());

        with_claude_in_tmux(&mut state, "KAN-3");
        let cmds = claude_waiting(&mut state, "KAN-3", 100);
        assert!(
            notified(&cmds).is_empty(),
            "sessions done before Kanso looked are not news"
        );
        update(
            &mut state,
            Msg::ClaudeActivity(HashMap::from([(
                "session-KAN-3".to_owned(),
                crate::claude::transcript::Activity::Working,
            )])),
        );
        let cmds = claude_waiting(&mut state, "KAN-3", 200);
        assert_eq!(notified(&cmds), [EventKind::ClaudeDone]);

        let mut mrs: Vec<_> = state.gitlab.mrs.values().cloned().collect();
        let mut conflicts = crate::domain::link::tests::mr(8, "late", "Late");
        conflicts.conflicts = true;
        mrs.push(conflicts);
        let cmds = update(&mut state, gitlab_snapshot(mrs));
        assert!(notified(&cmds).contains(&EventKind::Conflicts));
    }

    #[test]
    fn brackets_step_through_the_views_and_wrap_around() {
        let mut state = board_state();
        assert_eq!(state.view, View::Board);
        update(&mut state, key(']'));
        assert_eq!(state.view, View::MergeRequests);
        update(&mut state, key('['));
        update(&mut state, key('['));
        assert_eq!(state.view, View::Dashboard);
        update(&mut state, key('['));
        assert_eq!(state.view, View::Settings, "from the first to the last");
        update(&mut state, key(']'));
        assert_eq!(state.view, View::Dashboard);
    }

    #[test]
    fn alt_number_switches_views_and_board_keys_stay_on_the_board() {
        let mut state = board_state();
        update(&mut state, alt('3'));
        assert_eq!(state.view, View::MergeRequests);

        update(&mut state, key('j'));
        assert_eq!(
            selected(&state),
            Some("A-1"),
            "board keys do nothing in other views"
        );
        assert!(update(&mut state, key('c')).is_empty());

        update(&mut state, alt('2'));
        assert_eq!(state.view, View::Board);
        update(&mut state, key('j'));
        assert_eq!(selected(&state), Some("A-2"));
    }

    /// Alt+number for `view`, wherever it is among the tabs shown.
    fn to_view(state: &mut State, view: View) -> Vec<Cmd> {
        let number = state.view_number(view).expect("the view is turned on");
        update(
            state,
            alt(char::from_digit(number as u32, 10).expect("one digit")),
        )
    }

    #[test]
    fn views_are_numbered_in_tab_order_without_those_turned_off() {
        let mut state = board_state();
        let on = |state: &State| state.views();
        assert_eq!(
            on(&state),
            [
                View::Dashboard,
                View::Board,
                View::MergeRequests,
                View::Claude,
                View::Notifications,
                View::Settings
            ]
        );
        update(&mut state, alt('4'));
        assert_eq!(state.view, View::Claude, "alt+4 is the fourth tab shown");
        update(&mut state, alt('6'));
        assert_eq!(state.view, View::Claude, "no sixth tab");
        update(&mut state, alt('9'));
        assert_eq!(state.view, View::Settings, "alt+9 is always the settings");
        update(&mut state, key(']'));
        assert_eq!(state.view, View::Dashboard, "] wraps past what is off");

        // Set up but failing still shows, so its error can be read.
        state.sentry = crate::app::state::Sentry::Broken("no sentry CLI".into());
        assert_eq!(state.view_number(View::Sentry), Some(5));
        assert_eq!(state.view_number(View::Notifications), Some(6));
        assert_eq!(state.view_at(7), None);
        assert_eq!(state.view_number(View::Settings), Some(9));
        assert_eq!(state.view_at(0), None);

        // With every view on, the ninth tab would be Settings' 9: it is 0.
        state.slack = crate::app::state::Slack::Broken("signed out".into());
        state.outlook = crate::app::state::Outlook::Broken("signed out".into());
        state.mail = crate::app::state::Mail::Broken("signed out".into());
        assert_eq!(state.view_number(View::Mail), Some(8));
        assert_eq!(state.view_number(View::Notifications), Some(0));
        update(&mut state, alt('0'));
        assert_eq!(state.view, View::Notifications);
        update(&mut state, alt('9'));
        assert_eq!(state.view, View::Settings);
    }

    #[test]
    fn turning_a_service_off_in_the_settings_takes_its_view_away_at_once() {
        let mut state = settings_state();
        state.sentry = crate::app::state::Sentry::Broken("no sentry CLI".into());
        assert!(state.shows(View::Sentry));
        let mut file = settings(&state).file.clone();
        let enabled = crate::config::settings::FIELDS
            .iter()
            .position(|f| f.table == "sentry" && f.key == "enabled")
            .unwrap();
        file[enabled] = Some("false".into());
        update(
            &mut state,
            Msg::Settings(SettingsEvent::Saved(Ok(crate::app::msg::Saved {
                file,
                on_restart: vec!["On"],
            }))),
        );
        assert!(!state.shows(View::Sentry));
        assert!(!state.views().contains(&View::Sentry));
    }

    fn gitlab_snapshot(mrs: Vec<crate::domain::MergeRequest>) -> Msg {
        Msg::Gitlab(GitlabEvent::Finished {
            snapshot: Box::new(crate::gitlab::GitlabSnapshot {
                me: crate::domain::GitlabUser {
                    username: "me".into(),
                    name: "Me".into(),
                },
                me_id: Some(1),
                mrs,
                warnings: vec![],
            }),
            at: Timestamp::UNIX_EPOCH,
        })
    }

    fn jira_ref(id: &str, state: crate::domain::MrState) -> crate::domain::JiraMrRef {
        crate::domain::JiraMrRef {
            id: crate::domain::MrId(id.into()),
            title: "From Jira".into(),
            url: format!("https://git.example.com/{id}"),
            state,
            branch: "whatever".into(),
        }
    }

    #[test]
    fn m_comments_on_the_ticket_in_view_and_a_refused_comment_comes_back() {
        use crate::domain::{Comment, Comments};

        let mut state = kan_board();
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        update(&mut state, enter());
        update(&mut state, enter());
        let ticket = IssueKey::from("KAN-1");
        let updated = state.issues[&ticket].updated;
        update(
            &mut state,
            Msg::Comments {
                key: ticket.clone(),
                updated,
                result: Ok(Comments {
                    latest: vec![Comment {
                        author: "Ada".into(),
                        created: None,
                        body_md: "Can we ship this?".into(),
                    }],
                    total: 1,
                }),
            },
        );

        update(&mut state, key('M'));
        assert!(matches!(&state.modal, Some(Modal::Comment { key: k, .. }) if *k == ticket));
        for c in "Yes, **today**".chars() {
            update(&mut state, key(c));
        }
        let cmds = update(&mut state, ctrl('s'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::AddComment { key: k, body }] if *k == ticket && body == "Yes, **today**"
        ));
        assert_eq!(state.modal, None);
        let shown = |state: &State| match &state.comments[&ticket].1 {
            Loadable::Ready(comments) => comments
                .latest
                .iter()
                .map(|c| c.body_md.clone())
                .collect::<Vec<_>>(),
            other => panic!("comments: {other:?}"),
        };
        assert_eq!(shown(&state), ["Yes, **today**", "Can we ship this?"]);

        update(
            &mut state,
            Msg::CommentAdded {
                key: ticket.clone(),
                body: "Yes, **today**".into(),
                result: Err("403 Forbidden".into()),
            },
        );
        assert_eq!(shown(&state), ["Can we ship this?"]);
        assert!(matches!(
            &state.modal,
            Some(Modal::Comment { editor, .. }) if editor.text() == "Yes, **today**"
        ));
    }

    fn kan_board() -> State {
        let mut state = State::new(Scope::All);
        update(
            &mut state,
            snapshot(vec![
                issue("KAN-1", "1", 0),
                issue("KAN-2", "1", 1),
                issue("KAN-3", "1", 2),
            ]),
        );
        state
    }

    #[test]
    fn links_combine_branch_mentions_and_jira_development_panel() {
        use crate::domain::link::tests::mr;
        use crate::domain::{MrId, MrState};

        let mut state = kan_board();
        let mut with_links = JiraSnapshot {
            me: Me {
                account_id: "me".into(),
                display_name: "Me".into(),
            },
            layout: layout(),
            issues: vec![issue("KAN-1", "1", 0), issue("KAN-2", "1", 1)],
            sprints: vec![],
            backlog: None,
            mr_links: Default::default(),
        };
        with_links.mr_links.insert(
            "KAN-1".into(),
            vec![
                jira_ref("other/project!7", MrState::Opened),
                jira_ref("group/api!3", MrState::Opened),
            ],
        );
        let cmds = update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(with_links),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::WatchMrs(ids) if ids.len() == 2))
        );

        // GitLab knows group/api!3 (linked by Jira) and !4 (branch mentions A-1).
        update(
            &mut state,
            gitlab_snapshot(vec![
                mr(3, "unrelated", "Refactor"),
                mr(4, "KAN-1-export", "Export"),
            ]),
        );
        let linked: Vec<(String, bool)> = state
            .linked_mrs(&"KAN-1".into())
            .iter()
            .map(|mr| (mr.id.0.clone(), mr.partial))
            .collect();
        assert_eq!(
            linked,
            [
                ("group/api!4".to_owned(), false),
                ("group/api!3".to_owned(), false),
                ("other/project!7".to_owned(), true),
            ],
            "full GitLab data replaces Jira stubs; open and recent first"
        );
        assert!(state.linked_mrs(&"KAN-2".into()).is_empty());
        assert_eq!(
            state.ticket_of(&MrId("group/api!4".into())),
            Some(&"KAN-1".into())
        );
    }

    #[test]
    fn opening_a_ticket_fetches_review_threads_once() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        update(&mut state, enter()); // action menu
        let cmds = update(&mut state, enter()); // "Open details"
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::FetchMrDetail(mr), Cmd::FetchComments { key, .. }] if mr.iid == 4 && key.0 == "KAN-1"
        ));

        update(&mut state, key('q'));
        update(&mut state, enter());
        let again = update(&mut state, enter());
        assert!(again.is_empty(), "already loading or loaded");
    }

    #[test]
    fn a_ticket_off_the_board_is_fetched_when_asked_for() {
        use crate::domain::board::tests::issue;
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        let mut review = mr(9, "chore/bump", "Bump");
        review.mentions = vec!["OPS-7".into()];
        update(&mut state, gitlab_snapshot(vec![review]));
        update(&mut state, alt('3'));
        assert!(
            state.outside.is_empty(),
            "nothing is fetched before it is asked for"
        );

        let cmds = update(&mut state, key('\\'));
        assert!(matches!(cmds.as_slice(), [Cmd::FetchIssue(k)] if k.0 == "OPS-7"));
        assert_eq!(state.mode(), Mode::Detail);
        assert_eq!(state.selected_key(), Some(&IssueKey::from("OPS-7")));
        assert!(state.selected_issue().is_none(), "still loading");

        let cmds = update(
            &mut state,
            Msg::Issue {
                key: "OPS-7".into(),
                result: Ok(Box::new(issue("OPS-7", "1", 0))),
            },
        );
        assert_eq!(
            state.selected_issue().map(|i| i.key.0.as_str()),
            Some("OPS-7")
        );
        assert_eq!(
            state.linked_mrs(&"OPS-7".into()).len(),
            1,
            "the merge request links to the fetched ticket"
        );
        assert!(
            matches!(cmds.as_slice(), [Cmd::FetchComments { key, .. }] if key.0 == "OPS-7"),
            "its threads were requested when the merge request was selected; only its comments are new: {cmds:?}"
        );

        update(&mut state, key('q'));
        assert_eq!(state.mode(), Mode::Board);
        assert_eq!(state.opened(), None);
        assert_eq!(selected(&state), Some("KAN-1"), "the board cursor stayed");

        update(&mut state, alt('3'));
        assert!(
            update(&mut state, key('\\')).is_empty(),
            "fetched once, then kept"
        );
        assert!(state.selected_issue().is_some());
    }

    #[test]
    fn merge_request_view_jumps_to_the_linked_ticket() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        let mut review = mr(9, "KAN-3-fix", "Fix");
        review.authored_by_me = false;
        review.review_requested = true;
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-2-export", "Export"), review]),
        );
        update(&mut state, alt('3'));
        update(&mut state, key('j'));
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(9));

        // Enter focuses the side panel; \ goes to the ticket.
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert_eq!(state.view, View::MergeRequests);
        assert_eq!(
            state.gitlab.pane,
            MrPane::Panel {
                cursor: 0,
                scroll: 0
            }
        );
        let cmds = update(&mut state, key('\\'));
        assert_eq!(state.view, View::Board);
        assert_eq!(state.mode(), Mode::Detail);
        assert_eq!(selected(&state), Some("KAN-3"));
        assert!(
            matches!(cmds.as_slice(), [Cmd::FetchComments { key, .. }] if key.0 == "KAN-3"),
            "threads were already requested when the merge request was selected; only the comments are new: {cmds:?}"
        );
        assert!(
            state
                .gitlab
                .details
                .contains_key(&MrId::new("group/api", 9))
        );
    }

    #[test]
    fn open_merge_request_shows_it_in_the_merge_requests_view() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        let mut teammate = mr(55, "KAN-1-export", "Export by a teammate");
        teammate.authored_by_me = false;
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-2-fix", "Mine"), teammate]),
        );

        let cmds = update(&mut state, key('O'));
        assert_eq!(state.view, View::MergeRequests);
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(55));
        assert!(matches!(cmds.as_slice(), [Cmd::FetchMrDetail(mr)] if mr.iid == 55));
        let titles: Vec<String> = state
            .gitlab
            .sections()
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        assert_eq!(
            titles,
            [
                "Opened from KAN-1",
                "My merge requests",
                "Waiting for my review",
                "Waiting for update",
                "Approved by me",
                "Team, needs approval",
                "Recently merged"
            ],
            "a merge request that is not mine is pinned on top"
        );
        let cmds = update(&mut state, key('j'));
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(4));
        assert!(matches!(cmds.as_slice(), [Cmd::FetchMrDetail(mr)] if mr.iid == 4));
    }

    #[test]
    fn menu_item_opens_my_own_merge_request_in_place() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![
                mr(4, "KAN-2-fix", "Other"),
                mr(9, "KAN-1-export", "Export"),
            ]),
        );
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        update(&mut state, key('O'));
        assert_eq!(state.view, View::MergeRequests);
        assert_eq!(state.modal, None);
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(9));
        assert_eq!(
            state.gitlab.sections().len(),
            6,
            "no pinned section for my own"
        );
    }

    #[test]
    fn teammates_merge_requests_short_of_approvals_get_a_section() {
        use crate::domain::GitlabUser;
        use crate::domain::link::tests::mr;

        let mut state = State::new(Scope::All);
        update(
            &mut state,
            snapshot(vec![
                assigned_to(issue("KAN-1", "1", 0), "Ann"),
                assigned_to(issue("KAN-2", "1", 1), "me"),
                issue("KAN-3", "1", 2),
            ]),
        );
        let theirs = |iid, branch: &str, author: &str| {
            let mut mr = mr(iid, branch, "Work");
            mr.authored_by_me = false;
            mr.author = GitlabUser {
                username: author.to_lowercase(),
                name: author.into(),
            };
            mr
        };
        let mut draft = theirs(2, "KAN-1-draft", "Ann");
        draft.draft = true;
        let mut approved = theirs(3, "KAN-1-done", "Ann");
        approved.approved = true;
        approved.approvals_left = 0;
        let mut asked = theirs(6, "other-branch", "Ann");
        asked.review_requested = true;
        update(
            &mut state,
            gitlab_snapshot(vec![
                theirs(1, "KAN-1-export", "Bob"),
                draft,
                approved,
                theirs(4, "unrelated", "ann"),
                theirs(5, "unrelated", "Carol"),
                asked,
                mr(7, "KAN-2-mine", "Mine"),
            ]),
        );
        let team: Vec<u64> = state
            .gitlab
            .sections()
            .into_iter()
            .find(|(title, _)| title == crate::app::state::TEAM_SECTION)
            .map(|(_, mrs)| mrs.iter().map(|mr| mr.iid).collect())
            .unwrap();
        // 1 is on Ann's ticket, 4 is by Ann on another branch; 2 is a draft,
        // 3 approved, 5 by someone not on the board, 6 already asks me, 7 mine.
        assert_eq!(team, [4, 1]);

        update(&mut state, alt('3'));
        while state.gitlab.selected().map(|mr| mr.iid) != Some(1) {
            update(&mut state, key('j'));
        }
        assert_eq!(
            claude_for(&state).0,
            PromptKind::Review,
            "c reviews a teammate's merge request"
        );
    }

    #[test]
    fn merge_requests_i_approved_get_their_own_section() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        let review = |iid, approved_by: &[&str]| {
            let mut review = mr(iid, "KAN-3-fix", "Fix");
            review.authored_by_me = false;
            review.review_requested = true;
            review.approved_by = approved_by.iter().map(|u| (*u).to_owned()).collect();
            review
        };
        update(
            &mut state,
            gitlab_snapshot(vec![
                mr(1, "KAN-1-mine", "Mine"),
                review(2, &["someone-else"]),
                review(3, &["someone-else", "me"]),
            ]),
        );
        let sections: Vec<(String, Vec<u64>)> = state
            .gitlab
            .sections()
            .into_iter()
            .map(|(title, mrs)| (title, mrs.iter().map(|mr| mr.iid).collect()))
            .collect();
        assert_eq!(
            sections,
            [
                ("My merge requests".to_owned(), vec![1]),
                ("Waiting for my review".to_owned(), vec![2]),
                ("Waiting for update".to_owned(), vec![]),
                ("Approved by me".to_owned(), vec![3]),
                ("Team, needs approval".to_owned(), vec![]),
                ("Recently merged".to_owned(), vec![]),
            ]
        );

        update(&mut state, alt('3'));
        update(&mut state, key('G'));
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(3));
    }

    fn section_of(state: &State, iid: u64) -> String {
        state
            .gitlab
            .sections()
            .into_iter()
            .find(|(_, mrs)| mrs.iter().any(|mr| mr.iid == iid))
            .map(|(title, _)| title)
            .unwrap_or_default()
    }

    #[test]
    fn requesting_changes_moves_it_to_waiting_for_update_until_answered() {
        use crate::domain::link::tests::mr;
        use crate::domain::{MyReview, Verdict};

        let mut state = kan_board();
        let review = |iid, my_review| {
            let mut review = mr(iid, "KAN-3-fix", "Fix");
            review.authored_by_me = false;
            review.review_requested = true;
            review.my_review = my_review;
            review
        };
        update(
            &mut state,
            gitlab_snapshot(vec![
                review(2, MyReview::Open),
                review(3, MyReview::ChangesRequested),
                review(4, MyReview::ChangesAnswered),
            ]),
        );
        assert_eq!(section_of(&state, 2), "Waiting for my review");
        assert_eq!(section_of(&state, 3), "Waiting for update");
        assert_eq!(
            section_of(&state, 4),
            "Waiting for my review",
            "answered since: it waits on me again"
        );

        update(&mut state, alt('3'));
        while state.gitlab.selected().map(|mr| mr.iid) != Some(2) {
            update(&mut state, key('j'));
        }
        update(&mut state, key('v'));
        assert!(matches!(state.modal, Some(Modal::Verdict { .. })));
        let cmds = update(&mut state, key('x'));
        assert_eq!(state.modal, None);
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::GiveVerdict {
                iid: 2,
                verdict: Verdict::RequestChanges,
                ..
            }]
        ));
        assert_eq!(section_of(&state, 2), "Waiting for update");
        assert_eq!(
            state.gitlab.selected().map(|mr| mr.iid),
            Some(2),
            "the cursor follows it to its new section"
        );

        let cmds = update(
            &mut state,
            Msg::VerdictGiven {
                mr: crate::domain::MrId::new("group/app", 2),
                label: "app!2".to_owned(),
                verdict: Verdict::RequestChanges,
                result: Err("403 Forbidden".to_owned()),
            },
        );
        assert!(state.notice.as_ref().is_some_and(|n| n.error));
        assert!(
            matches!(cmds.as_slice(), [Cmd::Refresh]),
            "a refusal syncs to undo it"
        );
    }

    #[test]
    fn approving_moves_it_to_approved_by_me() {
        use crate::domain::link::tests::mr;
        use crate::domain::{MyReview, Verdict};

        let mut state = kan_board();
        let mut review = mr(2, "KAN-3-fix", "Fix");
        review.authored_by_me = false;
        review.review_requested = true;
        review.my_review = MyReview::ChangesAnswered;
        update(&mut state, gitlab_snapshot(vec![review]));
        update(&mut state, alt('3'));
        update(&mut state, key('v'));
        let cmds = update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::GiveVerdict {
                verdict: Verdict::Approve,
                ..
            }]
        ));
        assert_eq!(section_of(&state, 2), "Approved by me");
    }

    #[test]
    fn v_on_my_own_merge_request_says_why_not() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(1, "KAN-1-mine", "Mine")]),
        );
        update(&mut state, alt('3'));
        let cmds = update(&mut state, key('v'));
        assert!(cmds.is_empty());
        assert_eq!(state.modal, None);
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("your own"))
        );
    }

    /// The Merge requests view on !4 with its one thread open.
    fn thread_open() -> State {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{MrDetail, ReviewThread};

        let mut state = kan_board();
        let mut with_thread = mr(4, "KAN-1-export", "Export");
        with_thread.unresolved_threads = 1;
        update(&mut state, gitlab_snapshot(vec![with_thread]));
        update(&mut state, alt('3'));
        let id = MrId::new("group/api", 4);
        let updated = state.gitlab.mrs[&id].updated_at;
        state.gitlab.details.insert(
            id,
            (
                updated,
                DetailState::Ready(MrDetail {
                    description: String::new(),
                    threads: vec![ReviewThread {
                        id: "gid://gitlab/Discussion/abc".into(),
                        author: "Ada".into(),
                        location: None,
                        body: "Why?".into(),
                        created_at: None,
                        replies: vec![],
                    }],
                    failed_jobs: vec![],
                }),
            ),
        );
        state.gitlab.pane = MrPane::Item(ItemView::Thread {
            index: 0,
            scroll: 0,
        });
        state
    }

    fn the_thread(state: &State) -> Option<&crate::domain::mr::ReviewThread> {
        match state.gitlab.detail(&MrId::new("group/api", 4)) {
            Some(DetailState::Ready(detail)) => detail.threads.first(),
            _ => None,
        }
    }

    #[test]
    fn r_replies_to_the_open_thread_without_leaving_it() {
        let mut state = thread_open();
        assert!(
            update(&mut state, key('r')).is_empty(),
            "r is not refresh here"
        );
        assert!(matches!(state.modal, Some(Modal::Reply { .. })));
        for c in "Because".chars() {
            update(&mut state, key(c));
        }
        let cmds = update(&mut state, ctrl('s'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::WriteThread { write: thread::Write::Reply, body, target }]
                if body == "Because" && target.discussion == "gid://gitlab/Discussion/abc"
                    && target.iid == 4 && target.project == "group/api"
        ));
        assert_eq!(state.modal, None);
        assert!(
            matches!(
                state.focus(),
                Focus::Mr(MrPane::Item(ItemView::Thread { .. }))
            ),
            "still in the thread"
        );
        let replies = &the_thread(&state).unwrap().replies;
        assert_eq!(
            replies.last().map(|r| r.body.as_str()),
            Some("Because"),
            "shown at once"
        );

        let Cmd::WriteThread { target, .. } = &cmds[0] else {
            unreachable!()
        };
        let cmds = update(
            &mut state,
            Msg::ThreadWritten {
                target: target.clone(),
                write: thread::Write::Reply,
                result: Ok(()),
            },
        );
        assert!(matches!(cmds.as_slice(), [Cmd::FetchMrDetail(mr)] if mr.iid == 4));
        assert_eq!(
            state.notice.as_ref().map(|n| n.text.as_str()),
            Some("Replied to !4 · Ada")
        );

        // Outside a thread r is refresh again.
        update(&mut state, key('h'));
        update(&mut state, key('h'));
        assert!(matches!(
            update(&mut state, key('r')).as_slice(),
            [Cmd::Refresh, ..]
        ));
    }

    #[test]
    fn x_resolves_the_open_thread_and_goes_back_to_the_list() {
        let mut state = thread_open();
        let cmds = update(&mut state, key('x'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::WriteThread {
                write: thread::Write::Resolve,
                ..
            }]
        ));
        assert!(the_thread(&state).is_none(), "gone from the list at once");
        assert!(matches!(state.gitlab.pane, MrPane::Panel { .. }));
        assert_eq!(
            state.gitlab.mrs[&MrId::new("group/api", 4)].unresolved_threads,
            0
        );

        let Cmd::WriteThread { target, .. } = &cmds[0] else {
            unreachable!()
        };
        let cmds = update(
            &mut state,
            Msg::ThreadWritten {
                target: target.clone(),
                write: thread::Write::Resolve,
                result: Err("403 Forbidden".into()),
            },
        );
        assert!(state.notice.as_ref().is_some_and(|n| n.error));
        assert!(
            matches!(cmds.as_slice(), [Cmd::FetchMrDetail(_)]),
            "fetched again, which brings the thread back"
        );
    }

    #[test]
    fn an_opened_thread_fetches_its_images_once() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{MrDetail, ReviewThread};

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        update(&mut state, alt('3'));
        let id = MrId::new("group/api", 4);
        let updated = state.gitlab.mrs[&id].updated_at;
        state.gitlab.details.insert(
            id,
            (
                updated,
                DetailState::Ready(MrDetail {
                    description: String::new(),
                    threads: vec![ReviewThread {
                        id: String::new(),
                        author: "Ada".into(),
                        location: None,
                        body: "See:\n![shot](/uploads/abc/shot.png){width=900 height=362}".into(),
                        created_at: None,
                        replies: vec![],
                    }],
                    failed_jobs: vec![],
                }),
            ),
        );
        state.gitlab.pane = MrPane::Item(ItemView::Thread {
            index: 0,
            scroll: 0,
        });
        let cmds = update(&mut state, key('j'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::FetchImage { project, src }]
                if project == "group/api" && src == "/uploads/abc/shot.png"
        ));
        assert!(
            update(&mut state, key('j')).is_empty(),
            "not fetched again while it loads"
        );
    }

    #[test]
    fn navigate_into_review_threads_and_back() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{MrDetail, ReviewThread, ThreadNote};

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        update(&mut state, alt('3'));
        let thread = |author: &str, replies: usize| ReviewThread {
            id: String::new(),
            author: author.into(),
            location: None,
            body: "Why?".into(),
            created_at: None,
            replies: (0..replies)
                .map(|i| ThreadNote {
                    author: "Me".into(),
                    body: format!("Answer {i}"),
                    created_at: None,
                })
                .collect(),
        };
        let id = MrId::new("group/api", 4);
        let updated = state.gitlab.mrs[&id].updated_at;

        let panel = |cursor| MrPane::Panel { cursor, scroll: 0 };
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        // l focuses the panel; while the details load, l again explains.
        update(&mut state, key('l'));
        assert_eq!(state.gitlab.pane, panel(0));
        update(&mut state, key('l'));
        assert_eq!(state.gitlab.pane, panel(0));
        assert!(state.notice.is_some());
        update(&mut state, ctrl('d'));
        assert_eq!(
            state.gitlab.pane,
            MrPane::Panel {
                cursor: 0,
                scroll: DETAIL_PAGE
            },
            "ctrl-d scrolls the panel"
        );

        state.gitlab.details.insert(
            id,
            (
                updated,
                DetailState::Ready(MrDetail {
                    description: "Adds an export".into(),
                    threads: vec![thread("Ada", 2), thread("Grace", 0)],
                    failed_jobs: vec![],
                }),
            ),
        );
        assert_eq!(
            state.gitlab.panel_rows(),
            [
                PanelRow::Section(PanelSection::Description),
                PanelRow::Section(PanelSection::Threads),
            ],
            "description and threads start folded"
        );

        // Enter unfolds a section and keeps the cursor on its header.
        update(&mut state, key('j'));
        update(&mut state, enter());
        assert_eq!(state.gitlab.pane, panel(1));
        assert!(!state.gitlab.folds.threads);
        update(&mut state, key('j'));
        update(&mut state, key('j'));
        update(&mut state, key('j'));
        assert_eq!(state.gitlab.pane, panel(3), "stops at the last thread");

        update(&mut state, key('k'));
        update(&mut state, enter());
        assert_eq!(
            state.gitlab.pane,
            MrPane::Item(ItemView::Thread {
                index: 0,
                scroll: 0
            })
        );
        update(&mut state, key('j'));
        assert_eq!(
            state.gitlab.pane,
            MrPane::Item(ItemView::Thread {
                index: 0,
                scroll: 1
            })
        );

        update(&mut state, key('h'));
        assert_eq!(state.gitlab.pane, panel(2), "back on the thread's row");
        update(&mut state, key('q'));
        assert_eq!(state.gitlab.pane, MrPane::List);
        assert!(!state.quit, "q steps back out of a pane first");

        // Enter on an unfolded header folds it again.
        update(&mut state, key('t'));
        assert_eq!(state.gitlab.pane, panel(1));
        update(&mut state, enter());
        assert!(state.gitlab.folds.threads);

        update(&mut state, key('q'));
        update(&mut state, key('q'));
        assert!(state.quit);
    }

    #[test]
    fn d_and_t_jump_to_an_unfolded_section() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{MrDetail, ReviewThread};

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        update(&mut state, alt('3'));
        let id = MrId::new("group/api", 4);
        let updated = state.gitlab.mrs[&id].updated_at;

        update(&mut state, key('d'));
        assert_eq!(state.gitlab.pane, MrPane::List, "nothing to jump to yet");
        assert!(state.notice.is_some());

        state.gitlab.details.insert(
            id,
            (
                updated,
                DetailState::Ready(MrDetail {
                    description: "Adds an export".into(),
                    threads: vec![ReviewThread {
                        id: String::new(),
                        author: "Ada".into(),
                        location: None,
                        body: "Why?".into(),
                        created_at: None,
                        replies: vec![],
                    }],
                    failed_jobs: vec![],
                }),
            ),
        );

        update(&mut state, key('t'));
        assert_eq!(
            state.gitlab.pane,
            MrPane::Panel {
                cursor: 1,
                scroll: 0
            }
        );
        assert!(!state.gitlab.folds.threads);
        assert!(state.gitlab.folds.description, "only the target unfolds");

        update(&mut state, key('d'));
        assert_eq!(
            state.gitlab.pane,
            MrPane::Panel {
                cursor: 0,
                scroll: 0
            }
        );
        assert!(!state.gitlab.folds.description);
    }

    #[test]
    fn recently_merged_loads_on_open_and_more_on_request() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        state.gitlab.enabled = true;
        update(
            &mut state,
            gitlab_snapshot(vec![mr(1, "KAN-1-open", "Open")]),
        );
        let merged = |count: u64| {
            (100..100 + count)
                .map(|iid| {
                    let mut done = mr(iid, "KAN-2-done", "Done");
                    done.state = MrState::Merged;
                    done
                })
                .collect::<Vec<_>>()
        };

        let cmds = update(&mut state, alt('3'));
        assert!(cmds.iter().any(|c| matches!(c, Cmd::FetchMerged(5))));
        assert!(
            update(&mut state, alt('3'))
                .iter()
                .all(|c| !matches!(c, Cmd::FetchMerged(_))),
            "already loading"
        );
        update(
            &mut state,
            Msg::Merged {
                limit: 5,
                result: Ok((merged(5), true)),
            },
        );
        assert_eq!(
            state
                .gitlab
                .sections()
                .last()
                .map(|(t, mrs)| (t.as_str(), mrs.len())),
            Some(("Recently merged", 5))
        );
        assert!(
            update(&mut state, alt('3'))
                .iter()
                .all(|c| !matches!(c, Cmd::FetchMerged(_))),
            "fetched once on open, not on every visit"
        );

        // 1 open + 5 merged rows, then "load more".
        update(&mut state, key('G'));
        assert!(state.gitlab.on_load_more());
        let cmds = update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert!(matches!(cmds.as_slice(), [Cmd::FetchMerged(10)]));
        update(
            &mut state,
            Msg::Merged {
                limit: 10,
                result: Ok((merged(7), false)),
            },
        );
        assert_eq!(state.gitlab.merged.len(), 7);
        assert!(
            !state.gitlab.merged_more,
            "no load more once GitLab has no more"
        );
        assert_eq!(state.gitlab.cursor, 6, "cursor stays where load more was");

        let cmds = update(&mut state, key('r'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Refresh, Cmd::FetchMerged(10)]
        ));
    }

    #[test]
    fn p_groups_each_section_by_project_and_keeps_the_selection() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        let in_project = |iid, project: &str| {
            let mut m = mr(iid, "KAN-1-x", "x");
            m.project = project.into();
            m.id = MrId::new(project, iid);
            m
        };
        // Most recent first (mr() uses the iid as update time): 4, 3, 2, 1.
        update(
            &mut state,
            gitlab_snapshot(vec![
                in_project(1, "team/infra"),
                in_project(2, "team/riverfront"),
                in_project(3, "team/infra"),
                in_project(4, "team/riverfront"),
            ]),
        );
        update(&mut state, alt('3'));
        let order =
            |state: &State| -> Vec<u64> { state.gitlab.rows().iter().map(|mr| mr.iid).collect() };
        assert_eq!(order(&state), [4, 3, 2, 1]);
        update(&mut state, key('j'));
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(3));

        let cmds = update(&mut state, key('p'));
        assert_eq!(
            order(&state),
            [3, 1, 4, 2],
            "infra first, newest first within"
        );
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(3));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveLanePrefs(p)] if p.mrs_by_project
        ));

        update(&mut state, key('p'));
        assert_eq!(order(&state), [4, 3, 2, 1]);
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(3));
    }

    #[test]
    fn ticket_detail_navigates_threads_like_the_merge_request_pane() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{MrDetail, ReviewThread};

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        update(&mut state, enter()); // menu
        update(&mut state, enter()); // open details, starts loading threads
        assert_eq!(state.mode(), Mode::Detail);

        update(&mut state, key('l'));
        assert_eq!(
            ticket_pane(&state),
            TicketPane::Picking { cursor: 0 },
            "while the threads load, onto the Merge requests title"
        );
        update(&mut state, key('h'));

        let id = MrId::new("group/api", 4);
        let updated = state.gitlab.mrs[&id].updated_at;
        let thread = |author: &str| ReviewThread {
            id: String::new(),
            author: author.into(),
            location: None,
            body: "Why?".into(),
            created_at: None,
            replies: vec![],
        };
        state.gitlab.details.insert(
            id,
            (
                updated,
                DetailState::Ready(MrDetail {
                    description: String::new(),
                    threads: vec![thread("Ada"), thread("Grace")],
                    failed_jobs: vec![],
                }),
            ),
        );

        update(&mut state, key('l'));
        assert_eq!(
            ticket_pane(&state),
            TicketPane::Picking { cursor: 1 },
            "onto the first thread, under the Merge requests title"
        );
        update(&mut state, key('j'));
        update(&mut state, enter());
        assert_eq!(
            ticket_pane(&state),
            TicketPane::Item(ItemView::Thread {
                index: 1,
                scroll: 0
            })
        );

        // Other keys still work while in the threads, e.g. o opens Jira.
        assert!(matches!(
            update(&mut state, key('o')).as_slice(),
            [Cmd::OpenUrl(_)]
        ));

        update(&mut state, key('h'));
        assert_eq!(
            ticket_pane(&state),
            TicketPane::Picking { cursor: 2 },
            "back on the thread it came from"
        );

        // Enter on a section title folds it; its threads leave the rows.
        use crate::app::state::{TicketRow, TicketSection};
        let key_1 = IssueKey::from("KAN-1");
        update(&mut state, key('g'));
        update(&mut state, enter());
        assert!(state.ticket_folds.merge_requests);
        assert_eq!(
            state.ticket_rows(&key_1)[..2],
            [
                TicketRow::Section(TicketSection::MergeRequests),
                TicketRow::Section(TicketSection::Description)
            ]
        );
        update(&mut state, key('j'));
        update(&mut state, enter());
        assert!(state.ticket_folds.description);
        assert_eq!(ticket_pane(&state), TicketPane::Picking { cursor: 1 });
        update(&mut state, enter());
        update(&mut state, key('k'));
        update(&mut state, enter());
        assert_eq!(state.ticket_folds, Default::default(), "all unfolded again");
        assert_eq!(state.ticket_rows(&key_1)[1], TicketRow::Item(0));

        update(&mut state, key('h'));
        assert_eq!(ticket_pane(&state), TicketPane::Ticket);
        assert_eq!(state.mode(), Mode::Detail);
        update(&mut state, key('h'));
        assert_eq!(state.mode(), Mode::Board);
    }

    #[test]
    fn failed_job_logs_load_only_when_opened() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{FailedJob, MrDetail, ReviewThread};

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        update(&mut state, alt('3'));
        let id = MrId::new("group/api", 4);
        let updated = state.gitlab.mrs[&id].updated_at;
        state.gitlab.details.insert(
            id,
            (
                updated,
                DetailState::Ready(MrDetail {
                    description: String::new(),
                    threads: vec![ReviewThread {
                        id: String::new(),
                        author: "Ada".into(),
                        location: None,
                        body: "Why?".into(),
                        created_at: None,
                        replies: vec![],
                    }],
                    failed_jobs: vec![FailedJob {
                        id: Some(77),
                        name: "phpunit".into(),
                        stage: "test".into(),
                        web_url: None,
                    }],
                }),
            ),
        );
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        update(&mut state, enter()); // panel
        assert_eq!(
            state.gitlab.panel_rows(),
            [
                PanelRow::Section(PanelSection::Threads),
                PanelRow::Section(PanelSection::Jobs),
                PanelRow::Item(1),
            ],
            "threads start folded, failed jobs not"
        );
        update(&mut state, key('j'));
        let cmds = update(&mut state, key('j'));
        assert!(cmds.is_empty(), "selecting a job fetches nothing");
        assert!(state.gitlab.job_logs.is_empty());

        let cmds = update(&mut state, enter());
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::FetchJobLog { project, job_id: 77 }] if project == "group/api"
        ));
        assert_eq!(
            state.gitlab.pane,
            MrPane::Item(ItemView::Job {
                index: 1,
                from_bottom: 0
            })
        );

        update(
            &mut state,
            Msg::JobLog {
                job_id: 77,
                result: Ok((1..=50).map(|n| format!("line {n}")).collect()),
            },
        );
        update(&mut state, key('k'));
        update(&mut state, key('k'));
        assert_eq!(
            state.gitlab.pane,
            MrPane::Item(ItemView::Job {
                index: 1,
                from_bottom: 2
            }),
            "k scrolls up from the end"
        );

        update(&mut state, key('h'));
        assert_eq!(
            state.gitlab.pane,
            MrPane::Panel {
                cursor: 2,
                scroll: 0
            }
        );
        assert!(
            update(&mut state, enter()).is_empty(),
            "a loaded log is not fetched again"
        );
    }

    /// The task `c` would start, without starting it.
    fn claude_for(state: &State) -> (PromptKind, String) {
        let task = super::super::claude_task::current(state).expect("a task");
        (task.kind, task.label)
    }

    fn var<'a>(task: &'a crate::claude::task::Task, name: &str) -> &'a str {
        task.vars
            .iter()
            .find(|(n, _)| n == name)
            .map_or("", |(_, v)| v.as_str())
    }

    #[test]
    fn description_images_load_when_unfolded_and_open_full_size() {
        use std::sync::Arc;

        use crate::app::state::ImageData;
        use crate::domain::link::tests::mr;
        use crate::domain::mr::MrDetail;

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        update(&mut state, alt('3'));
        let id = MrId::new("group/api", 4);
        let version = state.gitlab.get(&id).unwrap().updated_at;
        let description = "Before\n\n![image](/uploads/a1/before.png)\n\nAfter\n\n![After](/uploads/b2/after.png){width=400}";
        let cmds = update(
            &mut state,
            Msg::MrDetail {
                id: id.clone(),
                updated_at: version,
                result: Ok(MrDetail {
                    description: description.into(),
                    threads: vec![],
                    failed_jobs: vec![],
                }),
            },
        );
        assert!(cmds.is_empty(), "a folded description fetches no images");

        let cmds = update(&mut state, key('d'));
        let fetched: Vec<&str> = cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::FetchImage { project, src } if project == "group/api" => Some(src.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(fetched, ["/uploads/a1/before.png", "/uploads/b2/after.png"]);
        assert!(
            update(&mut state, key('j')).is_empty(),
            "each image is fetched once"
        );
        assert_eq!(
            state.gitlab.panel_rows(),
            [
                PanelRow::Section(PanelSection::Description),
                PanelRow::Image(0),
                PanelRow::Image(1),
            ]
        );

        update(
            &mut state,
            Msg::Image {
                src: "/uploads/a1/before.png".into(),
                result: Ok(ImageData(Arc::new(image::DynamicImage::new_rgb8(4, 2)))),
            },
        );
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        update(&mut state, enter());
        assert_eq!(state.gitlab.pane, MrPane::Image { index: 0 });
        update(&mut state, key('j'));
        update(&mut state, key('j'));
        assert_eq!(
            state.gitlab.pane,
            MrPane::Image { index: 1 },
            "stops at the last"
        );
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        );
        assert_eq!(
            state.gitlab.pane,
            MrPane::Panel {
                cursor: 2,
                scroll: 0
            },
            "back on the image's row"
        );
    }

    /// Log lines written while `f` runs.
    fn logged(f: impl FnOnce()) -> String {
        use std::sync::{Arc, Mutex};

        #[derive(Clone, Default)]
        struct Buffer(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buffer = Buffer::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .finish();
        tracing::subscriber::with_default(subscriber, f);
        let bytes = buffer.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn every_error_shown_is_logged_once() {
        let mut state = kan_board();
        let log = logged(|| {
            update(&mut state, Msg::Error("could not save repo".into()));
            update(&mut state, Msg::Tick);
        });
        assert_eq!(log.matches("error shown").count(), 1, "{log}");
        assert!(log.contains("could not save repo"), "{log}");

        let log = logged(|| {
            update(
                &mut state,
                Msg::Transitioned {
                    key: "KAN-1".into(),
                    to: "Done".into(),
                    result: Ok(()),
                },
            );
        });
        assert!(!log.contains("error shown"), "infos are not errors: {log}");
    }

    #[test]
    fn notifications_start_after_the_first_live_sync() {
        use crate::domain::PipelineStatus;
        use crate::domain::link::tests::mr;
        use crate::domain::notify::EventKind;

        let notified = |cmds: &[Cmd]| -> Vec<EventKind> {
            cmds.iter()
                .filter_map(|c| match c {
                    Cmd::Notify(list) => Some(list.iter().map(|n| n.kind)),
                    _ => None,
                })
                .flatten()
                .collect()
        };
        let pipeline = |status| {
            let mut m = mr(4, "KAN-1-export", "Export");
            m.pipeline = Some(status);
            m
        };

        let mut state = kan_board();
        // Already failed when Kanso starts: that is the baseline, not news.
        let cmds = update(
            &mut state,
            gitlab_snapshot(vec![pipeline(PipelineStatus::Failed)]),
        );
        assert!(notified(&cmds).is_empty());
        update(
            &mut state,
            gitlab_snapshot(vec![pipeline(PipelineStatus::Running)]),
        );
        let cmds = update(
            &mut state,
            gitlab_snapshot(vec![pipeline(PipelineStatus::Failed)]),
        );
        assert_eq!(notified(&cmds), [EventKind::PipelineFailed]);

        // Jira: kan_board's sync was the first; someone moves my ticket.
        let mut moved = state.issues[&IssueKey::from("KAN-1")].clone();
        moved.assignee = Some(Person {
            account_id: "me".into(),
            display_name: "Me".into(),
        });
        let mut issues: Vec<Issue> = state.issues.values().cloned().collect();
        issues.retain(|i| i.key != moved.key);
        issues.push(moved.clone());
        update(&mut state, snapshot(issues.clone()));
        moved.status.id = "2".into();
        moved.status.name = "Doing".into();
        issues.retain(|i| i.key != moved.key);
        issues.push(moved);
        let cmds = update(&mut state, snapshot(issues));
        assert_eq!(notified(&cmds), [EventKind::StatusChangedByOther]);
    }

    #[test]
    fn late_answers_for_an_older_version_are_dropped() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::MrDetail;
        use crate::domain::{Comment, Comments};

        // Merge request details: the MR changes while they load.
        let mut state = kan_board();
        let version = |iid: u64, at: i64| {
            let mut m = mr(iid, "KAN-1-export", "Export");
            m.updated_at = Timestamp::from_second(at).unwrap();
            m
        };
        update(&mut state, gitlab_snapshot(vec![version(4, 10)]));
        update(&mut state, alt('3'));
        let cmds = update(&mut state, gitlab_snapshot(vec![version(4, 20)]));
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::FetchMrDetail(m) if m.updated_at.as_second() == 20)),
            "the newer version is asked for"
        );
        let id = MrId::new("group/api", 4);
        let answer = |at: i64, description: &str| Msg::MrDetail {
            id: id.clone(),
            updated_at: Timestamp::from_second(at).unwrap(),
            result: Ok(MrDetail {
                description: description.into(),
                ..MrDetail::default()
            }),
        };
        update(&mut state, answer(10, "old"));
        assert_eq!(state.gitlab.detail(&id), Some(&DetailState::Loading));
        update(&mut state, answer(20, "new"));
        assert!(matches!(
            state.gitlab.detail(&id),
            Some(DetailState::Ready(d)) if d.description == "new"
        ));

        // Comments: a new comment changes the ticket while they load.
        let mut state = kan_board();
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        let key = IssueKey::from("KAN-1");
        let first = state.issues[&key].updated;
        let mut changed = state.issues[&key].clone();
        changed.updated = Timestamp::from_second(first.as_second() + 60).unwrap();
        let later = changed.updated;
        let mut issues: Vec<Issue> = state.issues.values().cloned().collect();
        issues.retain(|i| i.key != key);
        issues.push(changed);
        let cmds = update(&mut state, snapshot(issues));
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::FetchComments { updated, .. } if *updated == later))
        );
        let comments = |at: Timestamp, body: &str| Msg::Comments {
            key: key.clone(),
            updated: at,
            result: Ok(Comments {
                latest: vec![Comment {
                    author: "Ada".into(),
                    created: None,
                    body_md: body.into(),
                }],
                total: 1,
            }),
        };
        update(&mut state, comments(later, "new"));
        update(&mut state, comments(first, "old, arriving last"));
        assert!(matches!(
            &state.comments[&key],
            (_, Loadable::Ready(c)) if c.latest[0].body_md == "new"
        ));
    }

    #[test]
    fn merged_ones_from_unwatched_projects_load_their_details() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::MrDetail;

        // Like cliff!2069: merged, in a project the sync does not watch, so
        // only the merged query knows it.
        let mut state = kan_board();
        update(&mut state, gitlab_snapshot(vec![]));
        let mut cliff = mr(2069, "refactor/panels", "Let containers render panels");
        cliff.project = "acmecorp/cliff".into();
        cliff.id = MrId::new("acmecorp/cliff", 2069);
        cliff.state = MrState::Merged;
        update(&mut state, alt('3'));
        let cmds = update(
            &mut state,
            Msg::Merged {
                limit: 5,
                result: Ok((vec![cliff], false)),
            },
        );
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(2069));
        assert!(matches!(cmds.as_slice(), [Cmd::FetchMrDetail(mr)] if mr.iid == 2069));

        let id = MrId::new("acmecorp/cliff", 2069);
        let version = state.gitlab.get(&id).unwrap().updated_at;
        update(
            &mut state,
            Msg::MrDetail {
                id: id.clone(),
                updated_at: version,
                result: Ok(MrDetail {
                    description: "Panels".into(),
                    ..MrDetail::default()
                }),
            },
        );
        assert!(matches!(
            state.gitlab.detail(&id),
            Some(DetailState::Ready(d)) if d.description == "Panels"
        ));

        let cmds = update(&mut state, gitlab_snapshot(vec![]));
        assert!(
            matches!(state.gitlab.detail(&id), Some(DetailState::Ready(_))),
            "a sync keeps the details of merged ones"
        );
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::FetchMrDetail(_))));
    }

    #[test]
    fn chatting_about_a_ticket() {
        use crate::app::msg::LaunchEvent;
        use crate::app::state::{ChatEntry, ChatStatus};
        use crate::claude::chat::ChatEvent;
        use crate::claude::launch::LaunchSpec;
        use crate::config::{RepoConfig, RepoMatch};
        use crate::domain::ClaudeSession;

        let mut state = kan_board();
        state.repos = vec![RepoConfig {
            name: "api".into(),
            path: "/code/api".into(),
            matches: RepoMatch::default(),
            default: false,
            strategy: None,
            post_worktree: vec![],
            aliases: vec![],
        }];
        let press = |state: &mut State, code: KeyCode, modifiers: KeyModifiers| {
            update(state, Msg::Key(KeyEvent::new(code, modifiers)))
        };
        let enter = |state: &mut State| press(state, KeyCode::Enter, KeyModifiers::NONE);
        let type_text = |state: &mut State, text: &str| {
            for c in text.chars() {
                update(state, key(c));
            }
        };
        let chat = |state: &State| state.chats[&IssueKey::from("KAN-1")].clone();

        // From the board, a opens the ticket with its chat.
        let cmds = update(&mut state, key('a'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Launch { intent: Intent::Chat, task, .. }] if task.key.0 == "KAN-1"
        ));
        assert_eq!(state.focus(), Focus::Ticket(TicketPane::Chat));
        assert_eq!(chat(&state).status, ChatStatus::Preparing);
        assert_eq!(state.modal, None, "preparing does not take the keyboard");

        // Typed while the worktree is prepared: queued, sent once it runs.
        type_text(&mut state, "Why?");
        assert!(enter(&mut state).is_empty());
        assert_eq!(chat(&state).queued, ["Why?"]);
        let session = ClaudeSession {
            key: "KAN-1".into(),
            repo: "api".into(),
            cwd: "/code/api.worktrees/KAN-1".into(),
            branch: Some("KAN-1".into()),
            session_id: "uuid".into(),
            tmux_target: None,
            created_at: Timestamp::UNIX_EPOCH,
            last_used_at: Timestamp::UNIX_EPOCH,
            kind: None,
            label: "KAN-1".into(),
            finished_at: None,
        };
        let spec = LaunchSpec {
            key: "KAN-1".into(),
            session_id: "s1".into(),
            program: "claude".into(),
            args: vec![],
            cwd: "/code/api.worktrees/KAN-1".into(),
            env: vec![],
        };
        let cmds = update(
            &mut state,
            Msg::Launch(LaunchEvent::ChatReady {
                spec: Box::new(spec),
                session: Box::new(session),
                warnings: vec![],
            }),
        );
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SaveSession(_), Cmd::StartChat(_), Cmd::ChatSend { text, .. }] if text == "Why?"
        ));
        assert_eq!(
            chat(&state).status,
            ChatStatus::Replying { thinking: false }
        );

        for event in [
            ChatEvent::Thinking,
            ChatEvent::TextDelta("Bec".into()),
            ChatEvent::Text("Because.".into()),
            ChatEvent::TurnDone { error: None },
        ] {
            update(
                &mut state,
                Msg::Chat {
                    key: "KAN-1".into(),
                    event,
                },
            );
        }
        let after = chat(&state);
        assert_eq!(after.status, ChatStatus::Ready);
        assert_eq!(
            after.entries,
            [
                ChatEntry::You("Why?".into()),
                ChatEntry::Claude("Because.".into()),
            ]
        );
        assert!(after.streaming.is_empty());

        // Esc leaves the chat running; a comes back to it.
        press(&mut state, KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(state.focus(), Focus::Ticket(TicketPane::Ticket));
        assert!(update(&mut state, key('a')).is_empty(), "no second process");
        assert_eq!(state.focus(), Focus::Ticket(TicketPane::Chat));

        // Ctrl-o: the chat ends and Claude Code resumes its session.
        let cmds = press(&mut state, KeyCode::Char('o'), KeyModifiers::CONTROL);
        assert!(matches!(
            cmds.as_slice(),
            [
                Cmd::ChatClose(key),
                Cmd::Launch { intent: Intent::Claude { resume: true }, previous: Some(_), .. }
            ] if key.0 == "KAN-1"
        ));
        assert!(!state.chats.contains_key(&IssueKey::from("KAN-1")));
    }

    #[test]
    fn no_chat_while_claude_code_runs_that_session_in_tmux() {
        use crate::domain::ClaudeSession;

        let mut state = kan_board();
        state.sessions.insert(ClaudeSession {
            key: "KAN-1".into(),
            repo: "api".into(),
            cwd: "/code".into(),
            branch: None,
            session_id: "uuid".into(),
            tmux_target: Some("@3".into()),
            created_at: Timestamp::UNIX_EPOCH,
            last_used_at: Timestamp::UNIX_EPOCH,
            kind: None,
            label: "KAN-1".into(),
            finished_at: None,
        });
        state.tmux_live.insert("@3".into());
        assert!(update(&mut state, key('a')).is_empty());
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("tmux"))
        );
        assert_eq!(state.focus(), Focus::Ticket(TicketPane::Ticket));
        assert!(state.chats.is_empty());
    }

    #[test]
    fn question_mark_shows_help_and_ctrl_z_suspends() {
        let mut state = kan_board();
        update(&mut state, key('?'));
        assert_eq!(state.modal, Some(Modal::Help));
        update(&mut state, key('j'));
        assert_eq!(state.modal, None, "any key closes it");
        assert_eq!(
            selected(&state),
            Some("KAN-1"),
            "without acting on the board"
        );

        update(&mut state, alt('3'));
        update(&mut state, key('?'));
        assert_eq!(
            state.modal,
            Some(Modal::Help),
            "in the Merge requests view too"
        );
        update(&mut state, key('q'));
        assert!(!state.quit);

        assert!(matches!(
            update(&mut state, ctrl('z')).as_slice(),
            [Cmd::Suspend]
        ));
    }

    #[test]
    fn slash_filters_the_board_as_you_type() {
        let mut state = kan_board();
        assert_eq!(state.visible_issue_count(), 3);
        let type_text = |state: &mut State, text: &str| {
            for c in text.chars() {
                update(state, key(c));
            }
        };

        update(&mut state, key('/'));
        assert_eq!(state.focus(), Focus::Filter(View::Board));
        type_text(&mut state, "kan3");
        assert_eq!(state.visible_issue_count(), 1, "fuzzy: kan3 finds KAN-3");
        assert_eq!(selected(&state), Some("KAN-3"));
        assert!(!state.quit, "q and friends are typed, not pressed");

        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let esc = || Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        update(&mut state, enter());
        assert_eq!(state.filter, ListFilter::Applied("kan3".into()));
        assert_eq!(state.focus(), Focus::Board);
        assert_eq!(state.visible_issue_count(), 1, "kept after Enter");

        // `/` again edits the kept query; Esc while typing drops it.
        update(&mut state, key('/'));
        assert_eq!(state.filter.query(), "kan3");
        update(&mut state, esc());
        assert_eq!(state.filter, ListFilter::Off);
        assert_eq!(state.visible_issue_count(), 3);

        // Esc on the board clears a kept filter before anything else.
        update(&mut state, key('/'));
        type_text(&mut state, "kan-1");
        update(&mut state, enter());
        state.preview = true;
        update(&mut state, esc());
        assert_eq!(state.filter, ListFilter::Off);
        assert!(state.preview, "the preview waits for the next Esc");
    }

    #[test]
    fn slash_filters_the_merge_requests_and_the_dashboard() {
        use crate::domain::link::tests::mr;
        use crate::domain::{MrId, PipelineStatus};

        let mut state = kan_board();
        let mut export = mr(4, "KAN-1-export", "Export invoices");
        export.pipeline = Some(PipelineStatus::Failed);
        let mut refund = mr(5, "KAN-2-refund", "Refund orders");
        refund.pipeline = Some(PipelineStatus::Failed);
        update(&mut state, gitlab_snapshot(vec![export, refund]));
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let esc = || Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let type_text = |state: &mut State, text: &str| {
            for c in text.chars() {
                update(state, key(c));
            }
        };
        let titles = |state: &State| -> Vec<String> {
            state
                .gitlab
                .rows()
                .iter()
                .map(|mr| mr.title.clone())
                .collect()
        };

        update(&mut state, alt('3'));
        if state.gitlab.selected().unwrap().title != "Refund orders" {
            update(&mut state, key('j'));
        }
        assert_eq!(state.gitlab.selected().unwrap().title, "Refund orders");
        update(&mut state, key('/'));
        assert_eq!(state.focus(), Focus::Filter(View::MergeRequests));
        type_text(&mut state, "export");
        assert_eq!(titles(&state), ["Export invoices"]);
        assert_eq!(state.gitlab.selected().unwrap().title, "Export invoices");
        update(&mut state, key('x'));
        assert!(state.gitlab.rows().is_empty(), "typed, not an action");
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
        );
        update(&mut state, enter());
        assert_eq!(state.focus(), Focus::Mr(MrPane::List));
        assert_eq!(titles(&state), ["Export invoices"], "kept after Enter");

        // In the panel `/` is not the list's; Esc there leaves the panel.
        update(&mut state, enter());
        update(&mut state, key('/'));
        assert!(matches!(state.gitlab.pane, MrPane::Panel { .. }));
        update(&mut state, esc());
        assert_eq!(state.gitlab.pane, MrPane::List);
        assert_eq!(titles(&state).len(), 1);
        update(&mut state, esc());
        assert_eq!(titles(&state).len(), 2, "then Esc clears the filter");
        assert_eq!(
            state.gitlab.selected().unwrap().title,
            "Export invoices",
            "the cursor stays on its merge request"
        );

        // Opening one the filter hides drops the filter.
        state.gitlab.filter = ListFilter::Applied("export".into());
        open_mr(&mut state, &MrId::new("group/api", 5));
        assert_eq!(state.gitlab.filter, ListFilter::Off);
        assert_eq!(state.gitlab.selected().unwrap().title, "Refund orders");

        // The dashboard has a filter of its own.
        update(&mut state, alt('1'));
        assert_eq!(dashboard::entries(&state).len(), 2);
        update(&mut state, key('/'));
        assert_eq!(state.focus(), Focus::Filter(View::Dashboard));
        type_text(&mut state, "refund");
        let entries = dashboard::entries(&state);
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].subject,
            dashboard::Subject::Mr(MrId::new("group/api", 5))
        );
        type_text(&mut state, "zzz");
        assert!(dashboard::entries(&state).is_empty());
        update(&mut state, esc());
        assert_eq!(dashboard::entries(&state).len(), 2);
        assert_eq!(
            state.gitlab.filter,
            ListFilter::Off,
            "apart from the view's"
        );
    }

    #[test]
    fn y_copies_a_merge_requests_title_linking_to_it() {
        use crate::domain::PipelineStatus;
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        let mut export = mr(4, "KAN-1-export", "Export invoices");
        export.pipeline = Some(PipelineStatus::Failed);
        let url = export.web_url.clone();
        update(&mut state, gitlab_snapshot(vec![export]));
        let copied = |cmds: Vec<Cmd>| match cmds.as_slice() {
            [Cmd::CopyLink { title, url, what }] => {
                Some((title.clone(), url.clone(), what.clone()))
            }
            _ => None,
        };
        let expected = Some((
            "Export invoices".to_owned(),
            url,
            "the link to api!4".to_owned(),
        ));

        update(&mut state, alt('3'));
        assert_eq!(copied(update(&mut state, key('y'))), expected, "the list");
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert_eq!(copied(update(&mut state, key('y'))), expected, "the panel");

        update(&mut state, alt('1'));
        assert_eq!(
            copied(update(&mut state, key('y'))),
            expected,
            "the dashboard"
        );

        // Y copies the ticket's link, from the merge request too.
        let ticket_copied = |cmds: Vec<Cmd>| match cmds.as_slice() {
            [Cmd::Copy { text, .. }] => Some(text.clone()),
            _ => None,
        };
        let ticket_url = Some("https://example.atlassian.net/browse/KAN-1".to_owned());
        assert_eq!(ticket_copied(update(&mut state, key('Y'))), ticket_url);

        // O on the dashboard shows it in the Merge requests view.
        update(&mut state, key('O'));
        assert_eq!(
            ticket_copied(update(&mut state, key('Y'))),
            ticket_url,
            "Y in the Merge requests view"
        );
        assert_eq!(state.view, View::MergeRequests);
        assert_eq!(state.gitlab.selected().unwrap().title, "Export invoices");

        // The ticket's menu on the board, and its detail.
        update(&mut state, alt('2'));
        assert!(state.select(&"KAN-1".into()));
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        update(&mut state, enter());
        let Some(Modal::Actions(menu)) = &state.modal else {
            panic!("the menu is open");
        };
        assert!(
            menu.items
                .iter()
                .any(|i| i.key == Some('m') && i.label == "Copy merge request link (!4)")
        );
        assert_eq!(copied(update(&mut state, key('m'))), expected, "the menu");
        state.open_detail(None);
        assert_eq!(copied(update(&mut state, key('y'))), expected, "the detail");
        update(&mut state, key('O'));
        assert_eq!(state.view, View::MergeRequests, "O in the detail");

        // Opening the palette over it lists what is in view first.
        update(&mut state, ctrl('k'));
        let Some(Modal::Palette(open)) = &state.modal else {
            panic!("the palette is open");
        };
        let shown = palette::results(&state, open.query.0.value());
        assert_eq!(shown[0].kind, palette::Kind::InView);
        assert_eq!(
            shown[0].target,
            palette::Target::Mr {
                id: crate::domain::MrId::new("group/api", 4)
            }
        );
        assert_eq!(shown[1].kind, palette::Kind::InView, "its ticket");
    }

    #[test]
    fn a_and_r_add_me_to_the_merge_request_in_view() {
        use crate::domain::PipelineStatus;
        use crate::domain::link::tests::mr;
        use crate::domain::mr::MrRole;

        let mut state = kan_board();
        let mut export = mr(4, "KAN-1-export", "Export");
        // Another reviewer, with a numeric id, must survive my joining.
        export.reviewers = vec![crate::domain::GitlabUser {
            username: "grace".into(),
            name: "Grace".into(),
        }];
        export.reviewer_ids = vec![3];
        // A failed pipeline puts it on the dashboard too.
        export.pipeline = Some(PipelineStatus::Failed);
        update(&mut state, gitlab_snapshot(vec![export]));
        let id = MrId::new("group/api", 4);

        // A assigns me (I am the only assignee), in the Merge requests view.
        update(&mut state, alt('3'));
        let cmds = update(&mut state, key('A'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SetMrPeople { id: got, project, iid, role, ids }]
                if *got == id && project == "group/api" && *iid == 4
                    && *role == MrRole::Assignee && *ids == vec![1]
        ));
        assert!(state.gitlab.get(&id).unwrap().has(MrRole::Assignee, "me"));

        // R adds me as a reviewer, keeping Grace (id 3) ahead of me.
        let cmds = update(&mut state, key('R'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SetMrPeople { role, ids, .. }]
                if *role == MrRole::Reviewer && *ids == vec![3, 1]
        ));
        let reviewers = &state.gitlab.get(&id).unwrap().reviewers;
        assert_eq!(reviewers.len(), 2);
        assert!(reviewers.iter().any(|r| r.username == "grace"));
        assert!(reviewers.iter().any(|r| r.username == "me"));

        // Already a reviewer: a notice, no second write.
        assert!(update(&mut state, key('R')).is_empty());

        // A failed write drops me from that role only.
        update(
            &mut state,
            Msg::MrPeopleSet {
                id: id.clone(),
                role: MrRole::Reviewer,
                result: Err("boom".into()),
            },
        );
        assert!(!state.gitlab.get(&id).unwrap().has(MrRole::Reviewer, "me"));
        assert!(state.gitlab.get(&id).unwrap().has(MrRole::Assignee, "me"));
        assert!(state.notice.as_ref().is_some_and(|n| n.error));

        // From the dashboard it works on the row's merge request too.
        update(&mut state, alt('1'));
        let cmds = update(&mut state, key('R'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SetMrPeople { id: got, role, .. }] if *got == id && *role == MrRole::Reviewer
        ));
    }

    #[test]
    fn slash_filters_the_settings() {
        let mut state = settings_state();
        let type_text = |state: &mut State, text: &str| {
            for c in text.chars() {
                update(state, key(c));
            }
        };
        update(&mut state, key('/'));
        assert_eq!(state.focus(), Focus::Filter(View::Settings));
        type_text(&mut state, "token");
        let shown = settings(&state).shown(&state.repos);
        assert!(!shown.is_empty());
        assert!(
            shown.iter().all(|&row| {
                let crate::app::state::SettingsRow::Field(index) = row else {
                    return false;
                };
                let field = &crate::config::settings::FIELDS[index];
                format!("{} {}", field.label, field.key)
                    .to_lowercase()
                    .contains("token")
            }),
            "only the token fields"
        );
        assert_eq!(settings(&state).cursor, shown[0], "the cursor on a match");
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
        );
        if shown.len() > 1 {
            assert_eq!(settings(&state).cursor, shown[1], "↓ moves among them");
        }
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        update(&mut state, key('j'));
        assert_eq!(
            settings(&state).cursor,
            *shown.last().unwrap(),
            "j stays among the matches"
        );
    }

    #[test]
    fn the_ticket_detail_opens_fresh_every_time() {
        let mut state = kan_board();
        let enter = || Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        update(&mut state, enter()); // menu
        update(&mut state, enter()); // open details
        state.detail.as_mut().unwrap().scroll = 3;
        update(&mut state, key('q'));
        assert_eq!(state.detail, None);
        assert_eq!(state.mode(), Mode::Board);

        update(&mut state, key('j'));
        update(&mut state, enter());
        update(&mut state, enter());
        assert_eq!(
            state.detail,
            Some(crate::app::state::TicketDetail::default())
        );
        assert_eq!(selected(&state), Some("KAN-2"));
    }

    #[test]
    fn the_selection_follows_its_merge_request_across_syncs() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::MrDetail;

        let mut state = kan_board();
        let mine = |iid: u64, updated: i64| {
            let mut m = mr(iid, "KAN-1-export", "Export");
            m.updated_at = Timestamp::from_second(updated).unwrap();
            m
        };
        update(&mut state, gitlab_snapshot(vec![mine(4, 40), mine(2, 20)]));
        update(&mut state, alt('3'));
        update(&mut state, key('j'));
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(2));
        update(
            &mut state,
            Msg::MrDetail {
                id: MrId::new("group/api", 2),
                updated_at: Timestamp::from_second(20).unwrap(),
                result: Ok(MrDetail::default()),
            },
        );
        update(&mut state, key('l'));
        assert!(matches!(state.gitlab.pane, MrPane::Panel { .. }));

        // A newer merge request appears above: the cursor stays on !2.
        let cmds = update(
            &mut state,
            gitlab_snapshot(vec![mine(9, 90), mine(4, 40), mine(2, 20)]),
        );
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(2));
        assert!(matches!(state.gitlab.pane, MrPane::Panel { .. }));
        assert!(
            !cmds.iter().any(|c| matches!(c, Cmd::FetchMrDetail(_))),
            "its details are still current"
        );

        // !2 changed on GitLab: its details are fetched again right away.
        let cmds = update(
            &mut state,
            gitlab_snapshot(vec![mine(9, 90), mine(4, 40), mine(2, 25)]),
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::FetchMrDetail(mr) if mr.iid == 2))
        );

        // !2 is gone: the cursor keeps its row and the panel, which showed
        // !2, closes.
        update(&mut state, gitlab_snapshot(vec![mine(9, 90), mine(4, 40)]));
        assert_eq!(state.gitlab.selected().map(|mr| mr.iid), Some(4));
        assert_eq!(state.gitlab.pane, MrPane::List);
        assert!(
            state
                .gitlab
                .details
                .contains_key(&MrId::new("group/api", 4)),
            "the merge request now under the cursor has its details asked for"
        );
    }

    #[test]
    fn the_latest_merge_stays_on_top_when_grouped_by_project() {
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        let merged = |iid: u64, project: &str, at: i64| {
            let mut done = mr(iid, "KAN-2-done", "Done");
            done.project = project.into();
            done.id = MrId::new(project, iid);
            done.state = MrState::Merged;
            done.merged_at = Some(Timestamp::from_second(at).unwrap());
            done
        };
        update(
            &mut state,
            Msg::Merged {
                limit: 5,
                result: Ok((
                    vec![
                        merged(1, "group/api", 10),
                        merged(2, "group/web", 30),
                        merged(3, "group/api", 20),
                        merged(4, "group/web", 5),
                    ],
                    false,
                )),
            },
        );
        let order = |state: &State| -> Vec<u64> {
            let sections = state.gitlab.sections();
            let (_, merged) = sections.last().unwrap();
            merged.iter().map(|mr| mr.iid).collect()
        };
        assert_eq!(order(&state), [2, 3, 1, 4], "newest merge first");
        update(&mut state, alt('3'));
        update(&mut state, key('p'));
        assert!(state.gitlab.by_project);
        assert_eq!(
            order(&state),
            [2, 4, 3, 1],
            "projects by their latest merge, newest first within each"
        );
    }

    #[test]
    fn c_starts_claude_for_whatever_is_focused() {
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{FailedJob, MrDetail, ReviewThread};

        let mut state = kan_board();
        let kan_1 = format!("KAN-1 {}", state.issues[&IssueKey::from("KAN-1")].summary);
        let mine = mr(4, "KAN-1-export", "Export");
        let mut theirs = mr(9, "KAN-2-fix", "Fix");
        theirs.authored_by_me = false;
        theirs.review_requested = true;
        update(&mut state, gitlab_snapshot(vec![mine, theirs]));
        assert_eq!(claude_for(&state), (PromptKind::Ticket, kan_1.clone()));

        update(&mut state, alt('3'));
        assert_eq!(
            claude_for(&state),
            (PromptKind::Feedback, "feedback api!4".to_owned()),
            "my own merge request: pick up its feedback"
        );
        update(&mut state, key('j'));
        assert_eq!(
            claude_for(&state),
            (PromptKind::Review, "Fix !9".to_owned()),
            "a review is named as the merge request reads in GitLab"
        );

        let id = MrId::new("group/api", 9);
        let updated = state.gitlab.mrs[&id].updated_at;
        state.gitlab.details.insert(
            id,
            (
                updated,
                DetailState::Ready(MrDetail {
                    description: String::new(),
                    threads: vec![ReviewThread {
                        id: String::new(),
                        author: "Ada".into(),
                        location: Some("app/Fix.php:3".into()),
                        body: "Off by one?".into(),
                        created_at: None,
                        replies: vec![],
                    }],
                    failed_jobs: vec![FailedJob {
                        id: Some(77),
                        name: "phpunit".into(),
                        stage: "test".into(),
                        web_url: None,
                    }],
                }),
            ),
        );
        update(&mut state, key('t'));
        update(&mut state, key('j'));
        let task = super::super::claude_task::current(&state).unwrap();
        assert_eq!(task.kind, PromptKind::ThreadReview);
        assert_eq!(var(&task, "thread"), "Off by one?");
        assert_eq!(var(&task, "thread_location"), "app/Fix.php:3");
        assert_eq!(var(&task, "key"), "KAN-2", "the ticket comes along");
        assert!(!task.resumable(), "a thread starts a fresh session");

        update(&mut state, key('j'));
        update(&mut state, key('j'));
        assert_eq!(
            claude_for(&state),
            (PromptKind::FailedJob, "fix phpunit api!9".to_owned())
        );

        // The same thread from the ticket's detail.
        update(&mut state, key('\\'));
        assert_eq!(selected(&state), Some("KAN-2"));
        assert_eq!(claude_for(&state).0, PromptKind::Ticket);
        update(&mut state, key('l'));
        assert_eq!(claude_for(&state).0, PromptKind::ThreadReview);

        // On the dashboard, the selected item: here the review asked of me.
        update(&mut state, key('h'));
        update(&mut state, alt('1'));
        assert_eq!(claude_for(&state).0, PromptKind::Review);

        // A whole item of the daily summary.
        state.summary = crate::demo::state(jiff::Timestamp::now()).summary;
        update(&mut state, press(KeyCode::Tab));
        assert_eq!(
            claude_for(&state),
            (
                PromptKind::SummaryItem,
                "Review the invoice export".to_owned()
            )
        );
        update(&mut state, press(KeyCode::Tab));

        // The Claude view's New chat: a chat about nothing.
        update(&mut state, alt('4'));
        assert_eq!(claude_for(&state), (PromptKind::Chat, "chat".to_owned()));

        // A Slack conversation that names a ticket: about it, with the talk.
        state.slack = slack_on();
        to_view(&mut state, View::Slack);
        update(&mut state, press(KeyCode::Enter));
        update(&mut state, slack_history("C1"));
        let task = super::super::claude_task::current(&state).unwrap();
        assert_eq!(task.kind, PromptKind::SlackThread);
        assert_eq!(task.label, format!("slack {kan_1}"));
        assert_eq!(var(&task, "channel"), "#otter-dev");
        assert!(var(&task, "thread").contains("Is KAN-1 done?"));

        // The calendar is read-only: `c` opts out there, like the settings.
        state.outlook = crate::demo::outlook_for_tests(jiff::Timestamp::now());
        to_view(&mut state, View::Outlook);
        assert_eq!(state.view, View::Outlook);
        assert!(
            super::super::claude_task::current(&state).is_err(),
            "Claude does not work on calendar events"
        );

        // A Sentry issue a merge request names: in that work, about the issue.
        state.sentry = sentry_on(vec![sentry_issue("API-7", "77")]);
        state
            .gitlab
            .mrs
            .get_mut(&MrId::new("group/api", 4))
            .unwrap()
            .sentry_refs = vec!["API-7".into()];
        to_view(&mut state, View::Sentry);
        assert_eq!(state.view, View::Sentry);
        let task = super::super::claude_task::current(&state).unwrap();
        assert_eq!(task.kind, PromptKind::Sentry);
        assert_eq!(task.label, "sentry API-7");
        assert_eq!(var(&task, "issue"), "API-7");
        assert_eq!(
            var(&task, "title"),
            "Boom in API-7",
            "the issue's, not the MR's"
        );
        assert_eq!(var(&task, "mr"), "group/api!4");
        assert!(var(&task, "details").contains("API-7: Boom in API-7"));

        // Mail: the inbox row is about the whole inbox, a conversation
        // about itself with its thread, both in the mail folder.
        state.mail = crate::demo::mail_for_tests(jiff::Timestamp::now());
        to_view(&mut state, View::Mail);
        assert_eq!(state.view, View::Mail);
        let task = super::super::claude_task::current(&state).unwrap();
        assert_eq!(task.kind, PromptKind::Inbox);
        assert_eq!(task.label, "inbox");
        assert_eq!(var(&task, "conversations"), "5");
        assert!(var(&task, "overview").contains("Mila Peters <mila@acme.example>"));
        update(&mut state, key('j'));
        let task = super::super::claude_task::current(&state).unwrap();
        assert_eq!(task.kind, PromptKind::Mail);
        assert_eq!(var(&task, "uid"), "214");
        assert!(var(&task, "thread").contains("can the fix go out before Friday?"));
        assert!(var(&task, "thread").contains("(uid 31 in Sent Items)"));

        // Notifications: what the notification is about, as from its own view.
        state.notifications.sent = vec![
            crate::domain::notify::Sent {
                id: "review".into(),
                at: jiff::Timestamp::now(),
                kind: crate::domain::notify::EventKind::ReviewRequested,
                title: "Review requested: api!9".into(),
                body: String::new(),
                urgent: false,
                opens: crate::domain::notify::Opens::Mr(MrId::new("group/api", 9)),
                read: false,
            },
            crate::domain::notify::Sent {
                id: "assigned".into(),
                at: jiff::Timestamp::now(),
                kind: crate::domain::notify::EventKind::AssignedToMe,
                title: "Assigned to you: KAN-1".into(),
                body: String::new(),
                urgent: false,
                opens: crate::domain::notify::Opens::Ticket("KAN-1".into()),
                read: false,
            },
        ];
        to_view(&mut state, View::Notifications);
        assert_eq!(state.view, View::Notifications);
        assert_eq!(
            claude_for(&state),
            (PromptKind::Review, "Fix !9".to_owned())
        );
        update(&mut state, key('j'));
        assert_eq!(claude_for(&state), (PromptKind::Ticket, kan_1.clone()));
    }

    #[test]
    fn x_answers_a_meeting_at_once_and_puts_it_back_when_refused() {
        use super::super::msg::OutlookEvent;
        use crate::domain::outlook::{Response, Rsvp};

        let mut state = kan_board();
        state.outlook = crate::demo::outlook_for_tests(jiff::Timestamp::now());
        to_view(&mut state, View::Outlook);
        let response = |state: &State, id: &str| {
            state
                .outlook
                .on()
                .and_then(|on| on.events())
                .and_then(|events| events.iter().find(|e| e.id == id))
                .map(|e| e.meeting.response)
        };

        // Your own meeting has nothing to answer.
        state.outlook_view.selected = Some("e1".into());
        update(&mut state, key('x'));
        assert!(state.modal.is_none());
        assert_eq!(
            state.notice.as_ref().unwrap().text,
            "You organize this meeting"
        );

        state.outlook_view.selected = Some("e5".into());
        assert_eq!(response(&state, "e5"), Some(Response::NotResponded));
        update(&mut state, key('x'));
        assert!(matches!(state.modal, Some(Modal::Rsvp(_))));
        update(&mut state, key('n'));
        for c in "Running late".chars() {
            update(&mut state, key(c));
        }
        update(&mut state, press(KeyCode::Esc));
        let cmds = update(&mut state, key('t'));
        let [
            Cmd::OutlookRespond {
                id,
                rsvp: Rsvp::Tentative,
                note,
                series: false,
                before: Response::NotResponded,
                ..
            },
        ] = cmds.as_slice()
        else {
            panic!("{cmds:?}");
        };
        assert_eq!((id.as_str(), note.as_str()), ("e5", "Running late"));
        assert_eq!(response(&state, "e5"), Some(Response::Tentative));

        update(
            &mut state,
            Msg::Outlook(OutlookEvent::Responded {
                id: "e5".into(),
                rsvp: Rsvp::Tentative,
                before: Response::NotResponded,
                result: Err("Exchange: The meeting request is out of date.".into()),
            }),
        );
        assert_eq!(response(&state, "e5"), Some(Response::NotResponded));
        assert!(state.notice.as_ref().unwrap().text.contains("out of date"));

        // Accepted: Exchange's version is fetched again.
        update(&mut state, key('x'));
        let cmds = update(&mut state, key('a'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::OutlookRespond {
                rsvp: Rsvp::Accept,
                ..
            }]
        ));
        let cmds = update(
            &mut state,
            Msg::Outlook(OutlookEvent::Responded {
                id: "e5".into(),
                rsvp: Rsvp::Accept,
                before: Response::NotResponded,
                result: Ok(()),
            }),
        );
        assert!(cmds.iter().any(|c| matches!(c, Cmd::OutlookFetch { .. })));
        assert!(state.notice.as_ref().unwrap().text.starts_with("Accepted"));
    }

    #[test]
    fn mail_changes_show_at_once_and_are_undone_when_refused() {
        use super::super::msg::MailEvent;
        use crate::domain::mail::MailChange;

        let mut state = kan_board();
        state.mail = crate::demo::mail_for_tests(jiff::Timestamp::now());
        to_view(&mut state, View::Mail);
        update(&mut state, key('j'));
        let unread = |state: &State| super::super::mail_view::selected(state).unwrap().unread();
        assert_eq!(unread(&state), 1);

        // Opening reads it, at once.
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(cmds.iter().any(|cmd| matches!(
            cmd,
            Cmd::MailChange {
                change: MailChange::Read,
                ..
            }
        )));
        assert_eq!(unread(&state), 0);
        update(&mut state, press(KeyCode::Esc));

        // Archiving drops it from the list and moves to the next one.
        let cmds = update(&mut state, key('x'));
        let Some(Cmd::MailChange {
            conversation,
            before,
            ..
        }) = cmds
            .into_iter()
            .find(|cmd| matches!(cmd, Cmd::MailChange { .. }))
        else {
            panic!("no archive");
        };
        assert_eq!(before.len(), 2, "both inbox messages");
        let rows = |state: &State| super::super::mail_view::rows(state).len();
        assert_eq!(rows(&state), 4);
        assert_eq!(
            super::super::mail_view::selected(&state)
                .unwrap()
                .latest()
                .uid,
            213
        );

        // Refused: back in the list.
        update(
            &mut state,
            Msg::Mail(MailEvent::Changed {
                conversation,
                change: MailChange::Archive,
                before,
                result: Err("Mail: refused".into()),
            }),
        );
        assert_eq!(rows(&state), 5);
        assert!(state.notice.as_ref().unwrap().text.contains("refused"));
    }

    fn sentry_issue(short_id: &str, id: &str) -> crate::domain::sentry::SentryIssue {
        crate::domain::sentry::SentryIssue {
            id: id.into(),
            short_id: short_id.into(),
            title: format!("Boom in {short_id}"),
            culprit: "app/Boom.php".into(),
            project: "api".into(),
            level: "error".into(),
            status: "unresolved".into(),
            substatus: None,
            priority: None,
            count: 3,
            users: 1,
            first_seen: None,
            last_seen: None,
            permalink: format!("https://sentry.example.com/organizations/acme/issues/{id}/"),
            assignee: None,
            unhandled: false,
            annotations: vec![],
        }
    }

    fn sentry_on(issues: Vec<crate::domain::sentry::SentryIssue>) -> crate::app::state::Sentry {
        let mut on = crate::app::state::SentryOn::new();
        on.issues = Loadable::Ready(issues);
        on.at = Some(Timestamp::now());
        crate::app::state::Sentry::On(Box::new(on))
    }

    fn sentry_listed(issues: Vec<crate::domain::sentry::SentryIssue>) -> Msg {
        Msg::Sentry(super::super::msg::SentryEvent::Listed(Ok(
            crate::domain::sentry::SentryList {
                issues,
                at: Timestamp::now(),
            },
        )))
    }

    #[test]
    fn sentry_keeps_its_cursor_and_fetches_one_issue_at_a_time() {
        use super::super::msg::SentryEvent;
        use crate::domain::sentry::SentryDetail;

        let mut state = board_state();
        state.sentry = crate::app::state::Sentry::On(Box::new(crate::app::state::SentryOn::new()));
        let cmds = to_view(&mut state, View::Sentry);
        assert!(matches!(cmds.as_slice(), [Cmd::SentryList]), "{cmds:?}");
        assert!(
            update(&mut state, key('r')).is_empty(),
            "one listing at a time"
        );

        let issues = vec![
            sentry_issue("API-1", "1"),
            sentry_issue("API-2", "2"),
            sentry_issue("API-3", "3"),
        ];
        let cmds = update(&mut state, sentry_listed(issues.clone()));
        assert!(
            matches!(cmds.as_slice(), [Cmd::SaveSentry(_), Cmd::SentryDetail(id)] if id == "API-1")
        );
        assert!(
            update(&mut state, key('j')).is_empty(),
            "the next waits for the one under way"
        );
        assert_eq!(state.sentry_view.selected.as_deref(), Some("API-2"));
        let cmds = update(
            &mut state,
            Msg::Sentry(SentryEvent::Detail {
                short_id: "API-1".into(),
                result: Ok(Box::new((issues[0].clone(), SentryDetail::default()))),
            }),
        );
        assert!(matches!(cmds.as_slice(), [Cmd::SentryDetail(id)] if id == "API-2"));

        let cmds = update(&mut state, key('o'));
        assert!(matches!(cmds.as_slice(), [Cmd::OpenUrl(url)] if url.ends_with("/issues/2/")));
        let cmds = update(&mut state, key('y'));
        assert!(
            matches!(cmds.as_slice(), [Cmd::Copy { text, .. }] if text.ends_with("/issues/2/"))
        );

        update(&mut state, press(KeyCode::Enter));
        assert_eq!(
            state.focus(),
            Focus::Sentry(crate::app::state::SentryFocus::Detail)
        );
        update(&mut state, key('j'));
        assert_eq!(
            state.sentry_view.selected.as_deref(),
            Some("API-2"),
            "j scrolls here"
        );
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(
            state.focus(),
            Focus::Sentry(crate::app::state::SentryFocus::List)
        );

        // A new listing keeps the cursor on its issue, wherever it went.
        update(&mut state, key('r'));
        update(
            &mut state,
            sentry_listed(vec![issues[2].clone(), issues[1].clone()]),
        );
        assert_eq!(state.sentry_view.selected.as_deref(), Some("API-2"));
        // One that fails keeps the list and says why.
        update(&mut state, key('r'));
        update(
            &mut state,
            Msg::Sentry(SentryEvent::Listed(Err("Sentry: not signed in".into()))),
        );
        let on = state.sentry.on().unwrap();
        assert_eq!(on.issues().len(), 2);
        assert_eq!(on.error.as_deref(), Some("Sentry: not signed in"));

        // `\` goes to the ticket that names the issue.
        assert_eq!(state.ticket_in_view(), None);
        let key_of = state.issues.keys().min().unwrap().clone();
        state.issues.get_mut(&key_of).unwrap().summary = "Fix API-2".into();
        assert_eq!(state.ticket_in_view(), Some(key_of.clone()));
        update(&mut state, key('\\'));
        assert_eq!(state.view, View::Board);
        assert_eq!(state.selected_key(), Some(&key_of));

        // And back: `E` on the ticket shows the issue it names.
        update(&mut state, key('E'));
        assert_eq!(state.view, View::Sentry);
        assert_eq!(state.sentry_view.selected.as_deref(), Some("API-2"));
    }

    #[test]
    fn x_resolves_or_archives_a_sentry_issue_and_a_refusal_undoes_it() {
        use super::super::msg::SentryEvent;
        use crate::domain::sentry::StatusChange;

        let mut state = board_state();
        state.sentry = sentry_on(vec![sentry_issue("API-1", "1")]);
        to_view(&mut state, View::Sentry);
        update(&mut state, key('x'));
        assert!(matches!(state.modal, Some(Modal::SentryStatus { .. })));
        update(&mut state, key('j'));
        let cmds = update(&mut state, press(KeyCode::Enter));
        let [
            Cmd::SentryStatus {
                short_id,
                change,
                before,
            },
        ] = cmds.as_slice()
        else {
            panic!("unexpected {cmds:?}");
        };
        assert_eq!(
            (short_id.as_str(), *change, before.as_str()),
            ("API-1", StatusChange::ArchiveEscalating, "unresolved")
        );
        assert_eq!(state.modal, None);
        assert_eq!(state.sentry.issue("API-1").unwrap().status, "ignored");

        update(
            &mut state,
            Msg::Sentry(SentryEvent::StatusSet {
                short_id: "API-1".into(),
                change: StatusChange::ArchiveEscalating,
                before: "unresolved".into(),
                result: Err("Sentry: forbidden".into()),
            }),
        );
        assert_eq!(state.sentry.issue("API-1").unwrap().status, "unresolved");
        assert!(state.notice.as_ref().unwrap().text.contains("forbidden"));

        // A key picks straight away: `r` resolves.
        update(&mut state, key('x'));
        let cmds = update(&mut state, key('r'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SentryStatus {
                change: StatusChange::Resolve,
                ..
            }]
        ));
        update(
            &mut state,
            Msg::Sentry(SentryEvent::StatusSet {
                short_id: "API-1".into(),
                change: StatusChange::Resolve,
                before: "unresolved".into(),
                result: Ok(()),
            }),
        );
        assert_eq!(state.sentry.issue("API-1").unwrap().status, "resolved");
        // Resolved, it can only be reopened.
        update(&mut state, key('x'));
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::SentryStatus {
                change: StatusChange::Reopen,
                ..
            }]
        ));
    }

    #[test]
    fn f_sends_a_sentry_issue_to_slack() {
        let mut state = board_state();
        state.slack = slack_on();
        state.sentry = sentry_on(vec![sentry_issue("API-1", "1")]);
        to_view(&mut state, View::Sentry);
        update(&mut state, key('f'));
        let Some(Modal::Send(send)) = &state.modal else {
            panic!("no send modal: {:?}", state.modal);
        };
        assert_eq!(send.item.name(), "API-1");
        assert_eq!(
            send.item.message(),
            "<https://sentry.example.com/organizations/acme/issues/1/|API-1> Boom in API-1 (error, 3 events, 1 user)"
        );
    }

    #[test]
    fn the_outlook_grid_steps_across_days_and_w_switches_to_the_agenda() {
        use super::super::outlook_view::this_week;
        use crate::app::state::{Outlook, OutlookFocus, OutlookLayout, OutlookOn, OutlookPane};
        use crate::domain::outlook::{CalendarEvent, OutlookWeek, ShowAs};

        let week = this_week();
        let event = |id: &str, day: i64, hour: i8| {
            let date = crate::outlook::shift_days(week, day);
            let at = |h: i8| {
                date.at(h, 0, 0, 0)
                    .to_zoned_datetime(jiff::tz::TimeZone::UTC)
                    .unwrap()
            };
            CalendarEvent {
                id: id.into(),
                subject: id.into(),
                start: at(hour),
                end: at(hour + 1),
                all_day: false,
                location: None,
                status: ShowAs::Busy,
                cancelled: false,
                online_join_url: None,
                body: String::new(),
                web_link: None,
                meeting: Default::default(),
            }
        };
        let mut state = board_state();
        let mut on = OutlookOn::new(week);
        on.weeks.insert(
            week,
            Loadable::Ready(OutlookWeek {
                start: week,
                events: vec![
                    event("mon-9", 0, 9),
                    event("mon-15", 0, 15),
                    event("wed-9", 2, 9),
                    event("wed-14", 2, 14),
                ],
                at: Timestamp::now(),
            }),
        );
        state.outlook = Outlook::On(Box::new(on));
        to_view(&mut state, View::Outlook);
        assert_eq!(
            state.focus(),
            Focus::Outlook(OutlookFocus::Grid),
            "the grid first"
        );
        update(&mut state, key('g'));
        update(&mut state, key('j'));
        assert_eq!(state.outlook_view.selected.as_deref(), Some("mon-15"));

        // Tuesday is empty, so `l` goes on to Wednesday, nearest in time.
        update(&mut state, key('l'));
        assert_eq!(state.outlook_view.selected.as_deref(), Some("wed-14"));
        update(&mut state, key('h'));
        assert_eq!(state.outlook_view.selected.as_deref(), Some("mon-15"));
        update(&mut state, key('h'));
        assert_eq!(
            state.outlook_view.selected.as_deref(),
            Some("mon-15"),
            "nothing before Monday"
        );

        // ⏎ drops the meeting's menu down, whose first item opens it.
        update(&mut state, press_key(KeyCode::Enter));
        let Some(Modal::MeetingMenu(menu)) = &state.modal else {
            panic!("no menu: {:?}", state.modal);
        };
        assert_eq!(menu.id, "mon-15");
        assert_eq!(menu.items[0].1, "Open details");
        update(&mut state, press_key(KeyCode::Enter));
        assert!(state.modal.is_none());
        assert_eq!(state.outlook_view.pane, OutlookPane::Event { scroll: 0 });
        update(&mut state, key('h'));
        assert_eq!(state.outlook_view.pane, OutlookPane::List);

        let cmds = update(&mut state, key('w'));
        assert_eq!(state.outlook_view.layout, OutlookLayout::Agenda);
        assert!(
            matches!(&cmds[..], [Cmd::SaveLanePrefs(p)] if p.outlook_agenda),
            "remembered"
        );
        update(&mut state, key('l'));
        assert_eq!(
            state.outlook_view.pane,
            OutlookPane::Event { scroll: 0 },
            "in the agenda l opens"
        );
    }

    #[test]
    fn outlook_shows_a_kept_week_at_once_and_refreshes_it_behind() {
        use super::super::msg::OutlookEvent;
        use super::super::outlook_view::this_week;
        use crate::app::state::{Outlook, OutlookFocus, OutlookOn, OutlookPane};
        use crate::domain::outlook::{CalendarEvent, OutlookWeek, ShowAs};

        let week = this_week();
        let event = |id: &str, online: bool| CalendarEvent {
            id: id.into(),
            subject: id.into(),
            start: week
                .at(10, 0, 0, 0)
                .to_zoned_datetime(jiff::tz::TimeZone::UTC)
                .unwrap(),
            end: week
                .at(11, 0, 0, 0)
                .to_zoned_datetime(jiff::tz::TimeZone::UTC)
                .unwrap(),
            all_day: false,
            location: None,
            status: ShowAs::Busy,
            cancelled: false,
            online_join_url: online.then(|| "https://teams.microsoft.com/l/meetup-join/1".into()),
            body: String::new(),
            web_link: None,
            meeting: Default::default(),
        };
        let fetches = |cmds: &[Cmd]| -> Vec<jiff::civil::Date> {
            cmds.iter()
                .filter_map(|cmd| match cmd {
                    Cmd::OutlookFetch { week_start } => Some(*week_start),
                    _ => None,
                })
                .collect()
        };
        let finished = |start, events| {
            Msg::Outlook(OutlookEvent::Finished {
                week_start: start,
                events,
                at: Timestamp::now(),
            })
        };

        // Cached from the last run, an hour old.
        let mut state = board_state();
        let mut on = OutlookOn::new(week);
        on.weeks.insert(
            week,
            Loadable::Ready(OutlookWeek {
                start: week,
                events: vec![event("a", false)],
                at: Timestamp::from_second(Timestamp::now().as_second() - 3600).unwrap(),
            }),
        );
        state.outlook = Outlook::On(Box::new(on));

        let cmds = to_view(&mut state, View::Outlook);
        assert_eq!(
            state.outlook_view.selected.as_deref(),
            Some("a"),
            "shown at once"
        );
        assert_eq!(fetches(&cmds), [week], "and refreshed behind it");
        update(&mut state, alt('1'));
        assert!(
            fetches(&to_view(&mut state, View::Outlook)).is_empty(),
            "no second fetch while one is under way"
        );

        let cmds = update(
            &mut state,
            finished(week, vec![event("a", false), event("b", true)]),
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::SaveOutlookWeek(w) if w.events.len() == 2)),
            "this week is cached for the next run"
        );
        update(&mut state, alt('1'));
        assert!(
            fetches(&to_view(&mut state, View::Outlook)).is_empty(),
            "fresh: not fetched again"
        );

        // Another week loads; its answer is kept even after going back.
        let next = crate::outlook::shift_days(week, 7);
        assert_eq!(fetches(&update(&mut state, key('L'))), [next]);
        assert!(fetches(&update(&mut state, key('H'))).is_empty());
        assert_eq!(state.outlook_view.selected.as_deref(), Some("a"));
        update(&mut state, finished(next, vec![]));
        assert!(matches!(
            state.outlook.on().unwrap().weeks.get(&next),
            Some(Loadable::Ready(_))
        ));

        // The detail: open (the menu's first item), next meeting, join it, back.
        update(&mut state, press(KeyCode::Enter));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.focus(), Focus::Outlook(OutlookFocus::Event));
        update(&mut state, key('j'));
        assert_eq!(state.outlook_view.selected.as_deref(), Some("b"));
        let cmds = update(&mut state, key('J'));
        assert!(matches!(&cmds[..], [Cmd::JoinMeeting(url)] if url.contains("teams")));
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.outlook_view.pane, OutlookPane::List);
    }

    #[test]
    fn outlook_fetches_this_week_in_the_background_and_reminds_of_meetings() {
        use super::super::msg::OutlookEvent;
        use super::super::outlook_view::this_week;
        use crate::app::state::{Outlook, OutlookOn};
        use crate::domain::outlook::{CalendarEvent, ShowAs};

        let week = this_week();
        let now = Timestamp::now();
        let at = |mins: i64| {
            Timestamp::from_second(now.as_second() + mins * 60)
                .unwrap()
                .to_zoned_datetime(jiff::tz::TimeZone::system())
        };
        let meeting = |id: &str, start: i64, end: i64, online: bool| CalendarEvent {
            id: id.into(),
            subject: id.into(),
            start: at(start),
            end: at(end),
            all_day: false,
            location: None,
            status: ShowAs::Busy,
            cancelled: false,
            online_join_url: online.then(|| "https://teams.microsoft.com/l/meetup-join/1".into()),
            body: String::new(),
            web_link: None,
            meeting: Default::default(),
        };
        let mut state = board_state();
        let mut on = OutlookOn::new(week);
        on.remind = jiff::SignedDuration::from_mins(5);
        state.outlook = Outlook::On(Box::new(on));

        let cmds = update(&mut state, Msg::Outlook(OutlookEvent::Tick));
        assert!(
            matches!(&cmds[..], [Cmd::OutlookFetch { week_start }] if *week_start == week),
            "this week is fetched without the view open: {cmds:?}"
        );

        let cmds = update(
            &mut state,
            Msg::Outlook(OutlookEvent::Finished {
                week_start: week,
                events: vec![
                    meeting("Standup", -1, 30, true),
                    meeting("Review", 3, 60, false),
                ],
                at: now,
            }),
        );
        let reminded = |cmds: &[Cmd]| -> Vec<String> {
            cmds.iter()
                .flat_map(|cmd| match cmd {
                    Cmd::Notify(list) => list.iter().map(|n| n.title.clone()).collect(),
                    _ => vec![],
                })
                .collect()
        };
        assert_eq!(reminded(&cmds), ["Review"], "starts within five minutes");
        assert!(
            reminded(&update(&mut state, Msg::Outlook(OutlookEvent::Minute))).is_empty(),
            "asked for once"
        );

        // On the Dashboard `J` joins the meeting under way.
        update(&mut state, alt('1'));
        let cmds = update(&mut state, key('J'));
        assert!(matches!(&cmds[..], [Cmd::JoinMeeting(url)] if url.contains("teams")));
    }

    fn slack_on() -> crate::app::state::Slack {
        use crate::domain::slack::{Conversation, ConversationKind, Directory, SlackUser};
        crate::app::state::Slack::On(Box::new(crate::app::state::SlackOn::new(Loadable::Ready(
            Directory {
                team_url: "https://acme.slack.com/".into(),
                team_id: "T1".into(),
                me: "U0".into(),
                users: vec![SlackUser {
                    id: "U1".into(),
                    name: "mila".into(),
                    real_name: "Mila Peters".into(),
                    display_name: String::new(),
                    email: None,
                }],
                conversations: vec![Conversation {
                    id: "C1".into(),
                    kind: ConversationKind::Channel { private: false },
                    name: "otter-dev".into(),
                    members: Some(3),
                }],
                fetched: None,
            },
        ))))
    }

    fn slack_history(channel: &str) -> Msg {
        use crate::domain::slack::{Author, Message};
        Msg::Slack(super::super::msg::SlackEvent::History {
            channel: channel.into(),
            result: Ok(vec![Message {
                ts: "1700000000.000100".into(),
                author: Author::User("U1".into()),
                text: "Is KAN-1 done?".into(),
                thread_ts: None,
                replies: 0,
                latest_reply: None,
                files: vec![],
                edited: false,
            }]),
        })
    }

    #[test]
    fn slack_conversations_go_in_groups_of_my_own_that_fold() {
        use crate::app::slack_view::{ListRow, rows};
        use crate::app::state::{Slack, SlackKey, SlackSection};
        use crate::domain::slack::{Conversation, ConversationKind, SlackUser};

        let mut state = kan_board();
        state.slack = slack_on();
        let Slack::On(on) = &mut state.slack else {
            unreachable!()
        };
        let Loadable::Ready(directory) = &mut on.directory else {
            unreachable!()
        };
        directory.users.push(SlackUser {
            id: "U0".into(),
            name: "me".into(),
            real_name: "Me".into(),
            display_name: String::new(),
            email: None,
        });
        directory.conversations.push(Conversation {
            id: "D1".into(),
            kind: ConversationKind::Direct { user: "U1".into() },
            name: String::new(),
            members: None,
        });
        directory.conversations.push(Conversation {
            id: "G1".into(),
            kind: ConversationKind::Group,
            name: "mila, me, sanne".into(),
            members: Some(3),
        });
        let titles = |state: &State| -> Vec<String> {
            rows(state)
                .into_iter()
                .map(|row| match row {
                    ListRow::Section(section) => format!("{}:", section.title),
                    ListRow::Conversation(row) => row.label,
                })
                .collect()
        };
        to_view(&mut state, View::Slack);
        assert_eq!(
            titles(&state),
            [
                "Direct messages:",
                "Mila Peters",
                "Group messages:",
                "Mila Peters, sanne",
                "Channels:",
                "#otter-dev"
            ],
            "a group message apart, named by the others in it"
        );

        // `a` on #otter-dev, a new group by the name typed.
        update(&mut state, key('G'));
        assert!(update(&mut state, key('a')).is_empty());
        update(&mut state, Msg::Paste("Dev Teams".into()));
        let cmds = update(&mut state, press(KeyCode::Enter));
        let [Cmd::SaveSlackGroups(groups)] = cmds.as_slice() else {
            panic!("not saved: {cmds:?}");
        };
        assert_eq!(groups[0].name, "Dev Teams");
        assert_eq!(groups[0].conversations, ["#otter-dev"]);
        assert_eq!(titles(&state)[..2], ["Dev Teams:", "#otter-dev"]);
        assert_eq!(
            state.slack_view.selected,
            Some(SlackKey::Conversation("C1".into())),
            "the cursor goes along"
        );

        // An existing group is picked by part of its name.
        update(&mut state, key('j'));
        update(&mut state, key('j'));
        update(&mut state, key('a'));
        update(&mut state, Msg::Paste("dev".into()));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(
            titles(&state)[..3],
            ["Dev Teams:", "#otter-dev", "Mila Peters"]
        );

        // Its title folds it, the cursor stays on it.
        update(&mut state, key('g'));
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(cmds.as_slice(), [Cmd::SaveSlackFolds(f)] if f.len() == 1));
        assert_eq!(titles(&state)[..2], ["Dev Teams:", "Group messages:"]);
        assert_eq!(
            state.slack_view.selected,
            Some(SlackKey::Section(SlackSection::Group("Dev Teams".into())))
        );

        // Filtering looks inside folded sections.
        update(&mut state, key('/'));
        update(&mut state, Msg::Paste("mila".into()));
        assert_eq!(
            titles(&state),
            [
                "Dev Teams:",
                "Mila Peters",
                "Group messages:",
                "Mila Peters, sanne"
            ]
        );
        update(&mut state, press(KeyCode::Esc));

        // `x` on the group's title removes it.
        update(&mut state, key('g'));
        let cmds = update(&mut state, key('x'));
        assert!(matches!(cmds.as_slice(), [Cmd::SaveSlackGroups(g), _] if g.is_empty()));
        assert_eq!(titles(&state)[0], "Direct messages:");
    }

    #[test]
    fn slack_messages_have_a_menu_and_mine_are_edited_and_deleted() {
        use crate::app::msg::SlackEvent;
        use crate::app::state::Spot;
        use crate::domain::slack::{Author, Message};

        let message = |ts: &str, author: &str, text: &str| Message {
            ts: ts.into(),
            author: Author::User(author.into()),
            text: text.into(),
            thread_ts: None,
            replies: 0,
            latest_reply: None,
            files: vec![],
            edited: false,
        };
        let mut state = kan_board();
        state.slack = slack_on();
        to_view(&mut state, View::Slack);
        update(&mut state, press(KeyCode::Enter));
        update(
            &mut state,
            Msg::Slack(SlackEvent::History {
                channel: "C1".into(),
                result: Ok(vec![
                    message("1.000001", "U1", "Is KAN-1 done?"),
                    message("1.000002", "U0", "<@U1> on it"),
                ]),
            }),
        );
        let menu = |state: &State| -> Vec<(String, String)> {
            match &state.modal {
                Some(Modal::SlackMenu(menu)) => menu
                    .items
                    .iter()
                    .map(|(label, key, _)| (label.clone(), key.clone()))
                    .collect(),
                other => panic!("no menu: {other:?}"),
            }
        };

        // My own message, the newest: its menu offers to change it.
        update(&mut state, press(KeyCode::Enter));
        let items = menu(&state);
        assert!(items.contains(&("Edit".into(), "e".into())), "{items:?}");
        assert!(items.contains(&("Delete".into(), "d".into())), "{items:?}");
        assert!(items.contains(&("Reply in the thread".into(), "r".into())));

        // Its key picks it, mentions edited as names and sent as mentions.
        update(&mut state, key('e'));
        assert_eq!(state.modal, None);
        let writing = |state: &State| {
            state
                .slack_view
                .pane
                .reading()
                .filter(|r| r.keys == crate::app::state::KeysIn::Box)
                .map(|r| r.writing.clone())
        };
        let editing = writing(&state).expect("editing");
        assert_eq!(editing.editor.text(), "@mila on it");
        assert_eq!(editing.edits.as_deref(), Some("1.000002"));
        update(&mut state, Msg::Paste(" now".into()));
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(
            matches!(cmds.as_slice(), [Cmd::SlackPost { text, edit: Some(ts), thread: None, .. }]
                if text == "<@U1> on it now" && ts == "1.000002"),
            "{cmds:?}"
        );
        update(
            &mut state,
            Msg::Slack(SlackEvent::Posted {
                channel: "C1".into(),
                thread: None,
                edit: Some("1.000002".into()),
                result: Ok("1.000002".into()),
            }),
        );
        assert!(writing(&state).is_none());
        let selected = |state: &State| {
            state
                .slack_view
                .pane
                .reading()
                .and_then(|r| r.selected.clone())
        };
        assert_eq!(selected(&state), Some(Spot::message("1.000002")), "kept");

        // Deleting asks first; anything but ⏎ or d keeps it.
        update(&mut state, key('d'));
        assert!(matches!(state.modal, Some(Modal::SlackDelete(_))));
        assert!(update(&mut state, press(KeyCode::Esc)).is_empty());
        assert_eq!(state.modal, None);
        update(&mut state, key('d'));
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(
            matches!(cmds.as_slice(), [Cmd::SlackDelete { ts, .. }] if ts == "1.000002"),
            "{cmds:?}"
        );
        update(
            &mut state,
            Msg::Slack(SlackEvent::Deleted {
                channel: "C1".into(),
                thread: None,
                ts: "1.000002".into(),
                result: Ok(()),
            }),
        );
        assert_eq!(selected(&state), None, "the newest is followed again");
        let left: Vec<String> = match state.slack.on().unwrap().history.get("C1") {
            Some(Loadable::Ready(messages)) => messages.iter().map(|m| m.ts.clone()).collect(),
            other => panic!("{other:?}"),
        };
        assert_eq!(left, ["1.000001"]);

        // Someone else's message: not mine to change.
        update(&mut state, press(KeyCode::Enter));
        assert!(!menu(&state).iter().any(|(label, _)| label == "Edit"));
        update(&mut state, press(KeyCode::Esc));
        update(&mut state, key('e'));
        assert!(writing(&state).is_none());
        assert!(state.notice.is_some());
    }

    #[test]
    fn ctrl_k_finds_slack_channels_and_people_but_not_group_messages() {
        use crate::app::palette::{Kind, Target, results};
        use crate::domain::slack::{Conversation, ConversationKind};

        let mut state = kan_board();
        state.slack = slack_on();
        let Loadable::Ready(directory) = &mut state.slack.on_mut().unwrap().directory else {
            unreachable!()
        };
        directory.conversations.extend([
            Conversation {
                id: "D1".into(),
                kind: ConversationKind::Direct { user: "U1".into() },
                name: String::new(),
                members: None,
            },
            Conversation {
                id: "G1".into(),
                kind: ConversationKind::Group,
                name: "mpdm-mila--me".into(),
                members: Some(2),
            },
        ]);
        let found = |query: &str| -> Vec<(String, Target)> {
            results(&state, query)
                .into_iter()
                .filter(|e| e.kind == Kind::Slack)
                .map(|e| (e.title, e.target))
                .collect()
        };
        assert_eq!(
            found("mila"),
            [("Mila Peters".to_owned(), Target::Slack { id: "D1".into() })]
        );
        assert_eq!(
            found("otter"),
            [("#otter-dev".to_owned(), Target::Slack { id: "C1".into() })]
        );

        let cmds = crate::app::palette::run(
            &mut state,
            &Target::Slack { id: "D1".into() },
            crate::app::palette::Do::Write,
        );
        assert_eq!(state.view, View::Slack);
        assert!(matches!(
            &state.slack_view.pane,
            SlackPane::Conversation { id, reading } if id == "D1" && reading.keys == crate::app::state::KeysIn::Box
        ));
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::SlackHistory(id) if id == "D1")),
            "{cmds:?}"
        );
    }

    #[test]
    fn slack_recent_holds_the_latest_read_conversations_filtered_or_not() {
        use crate::app::slack_view::{ListRow, rows};
        use crate::domain::slack::{Activity, Conversation, ConversationKind};

        let mut state = kan_board();
        state.slack = slack_on();
        let on = state.slack.on_mut().unwrap();
        let Loadable::Ready(directory) = &mut on.directory else {
            unreachable!()
        };
        directory.conversations.clear();
        for n in 1..=7 {
            directory.conversations.push(Conversation {
                id: format!("C{n}"),
                kind: ConversationKind::Channel { private: false },
                name: format!("team-{n}"),
                members: Some(3),
            });
            on.activity.insert(
                format!("C{n}"),
                Activity {
                    last_read: Some("1600000000.000000".into()),
                    latest: Some(format!("17000000{n:02}.000000")),
                    mentions: 0,
                    unread: n == 7,
                },
            );
        }
        let listed = |state: &State| -> Vec<String> {
            rows(state)
                .iter()
                .map(|row| match row {
                    ListRow::Section(s) => format!("{}:", s.title),
                    ListRow::Conversation(c) => c.label.clone(),
                })
                .collect()
        };
        to_view(&mut state, View::Slack);
        assert_eq!(
            listed(&state),
            [
                "Unread:",
                "#team-7",
                "Recent:",
                "#team-6",
                "#team-5",
                "#team-4",
                "#team-3",
                "#team-2",
                "Channels:",
                "#team-1"
            ]
        );

        update(&mut state, key('/'));
        for c in "team-1".chars() {
            update(&mut state, key(c));
        }
        assert_eq!(
            listed(&state),
            ["Channels:", "#team-1"],
            "not moved up by the search"
        );
    }

    #[test]
    fn slack_unread_goes_on_top_and_u_marks_it_unread_again() {
        use crate::app::slack_view::{ListRow, rows};
        use crate::app::state::{SlackPane, SlackSection};
        use crate::domain::slack::Activity;

        let mut state = kan_board();
        state.slack = slack_on();
        state.slack.on_mut().unwrap().activity.insert(
            "C1".into(),
            Activity {
                last_read: Some("1600000000.000000".into()),
                latest: Some("1700000000.000100".into()),
                mentions: 0,
                unread: true,
            },
        );
        let first = |state: &State| match rows(state).first() {
            Some(ListRow::Section(section)) => section.section.clone(),
            other => panic!("{other:?}"),
        };
        to_view(&mut state, View::Slack);
        assert_eq!(first(&state), SlackSection::Unread);

        update(&mut state, press(KeyCode::Enter));
        let cmds = update(&mut state, slack_history("C1"));
        assert!(matches!(cmds.as_slice(), [Cmd::SlackMark { .. }]));
        assert_eq!(first(&state), SlackSection::Recent, "read: under Recent");
        let new_from = |state: &State| {
            state
                .slack_view
                .pane
                .reading()
                .and_then(|r| r.new_from.clone())
        };
        assert_eq!(
            new_from(&state).as_deref(),
            Some("1600000000.000000"),
            "the New line stays where it was before reading"
        );
        update(&mut state, press(KeyCode::Enter));
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(new_from(&state).as_deref(), Some("1600000000.000000"));

        let cmds = update(&mut state, key('u'));
        assert!(
            matches!(cmds.as_slice(), [Cmd::SlackMarkUnread { channel, thread: None, ts }]
                if channel == "C1" && ts == "1700000000.000099"),
            "{cmds:?}"
        );
        assert_eq!(
            state.slack_view.pane,
            SlackPane::List,
            "staying would read it"
        );
        assert_eq!(first(&state), SlackSection::Unread);

        // In a thread, the thread from the selected reply.
        update(&mut state, press(KeyCode::Enter));
        update(&mut state, slack_history("C1"));
        update(&mut state, key('l'));
        let Msg::Slack(super::super::msg::SlackEvent::History {
            result: Ok(thread), ..
        }) = slack_history("C1")
        else {
            unreachable!()
        };
        update(
            &mut state,
            Msg::Slack(super::super::msg::SlackEvent::Replies {
                channel: "C1".into(),
                thread: "1700000000.000100".into(),
                result: Ok(thread),
            }),
        );
        let cmds = update(&mut state, key('u'));
        assert!(
            matches!(cmds.as_slice(), [Cmd::SlackMarkUnread { thread: Some(t), .. }]
                if t == "1700000000.000100"),
            "{cmds:?}"
        );
        assert!(matches!(state.slack_view.pane, SlackPane::Thread { .. }));
    }

    #[test]
    fn slack_images_are_stops_of_their_own_and_open_full_size() {
        use crate::app::state::{SlackPane, Spot};
        use crate::domain::slack::{Author, File, Message};

        let mut state = kan_board();
        state.slack = slack_on();
        to_view(&mut state, View::Slack);
        update(&mut state, press(KeyCode::Enter));
        let message = |ts: &str, files: Vec<File>| Message {
            ts: ts.into(),
            author: Author::User("U1".into()),
            text: "Look".into(),
            thread_ts: None,
            replies: 0,
            latest_reply: None,
            files,
            edited: false,
        };
        let shot = File {
            name: "shot.png".into(),
            url: Some("https://files.slack.com/shot.png".into()),
            image: true,
            permalink: None,
        };
        update(
            &mut state,
            Msg::Slack(super::super::msg::SlackEvent::History {
                channel: "C1".into(),
                result: Ok(vec![
                    message("1.000001", vec![shot]),
                    message("2.000001", vec![]),
                ]),
            }),
        );
        let spot = |state: &State| {
            state
                .slack_view
                .pane
                .reading()
                .and_then(|r| r.selected.clone())
        };

        update(&mut state, key('k'));
        let image = Spot {
            ts: "1.000001".into(),
            image: Some(0),
        };
        assert_eq!(
            spot(&state),
            Some(image.clone()),
            "the image before the newest message"
        );
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(
            state.slack_view.pane,
            SlackPane::Image { index: 0, .. }
        ));
        assert_eq!(state.focus(), Focus::Slack(SlackFocus::Image));
        assert!(
            cmds.is_empty() || matches!(cmds.as_slice(), [Cmd::FetchSlackImage(_)]),
            "{cmds:?}"
        );

        update(&mut state, key('q'));
        assert!(!state.quit, "q goes back from an image");
        assert!(matches!(
            state.slack_view.pane,
            SlackPane::Conversation { .. }
        ));
        assert_eq!(spot(&state), Some(image), "back on the image");

        update(&mut state, key('k'));
        assert_eq!(spot(&state), Some(Spot::message("1.000001")));
        update(&mut state, press(KeyCode::Enter));
        assert!(
            matches!(state.modal, Some(Modal::SlackMenu(_))),
            "⏎ on a message: its menu"
        );
        update(&mut state, press(KeyCode::Esc));
        let cmds = update(&mut state, key('l'));
        assert!(
            matches!(cmds.as_slice(), [Cmd::SlackReplies { .. }]),
            "l opens its thread"
        );
    }

    #[test]
    fn slack_conversations_are_read_and_answered_in_kanso() {
        use crate::app::state::{SlackFocus, SlackPane};

        let mut state = kan_board();
        assert!(
            !state.views().contains(&View::Slack),
            "without Slack there is no Slack view"
        );

        state.slack = slack_on();
        let cmds = to_view(&mut state, View::Slack);
        assert!(matches!(cmds.as_slice(), [Cmd::SlackCounts { .. }]));
        assert_eq!(state.slack_view.conversation(), Some("C1"));

        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(cmds.as_slice(), [Cmd::SlackHistory(id)] if id == "C1"));
        assert_eq!(state.focus(), Focus::Slack(SlackFocus::Conversation));
        let cmds = update(&mut state, slack_history("C1"));
        assert!(
            matches!(cmds.as_slice(), [Cmd::SlackMark { channel, ts }] if channel == "C1" && ts == "1700000000.000100"),
            "what was shown is read: {cmds:?}"
        );

        // `y` copies the message's link, `o` opens it in the desktop app.
        let cmds = update(&mut state, key('y'));
        assert!(matches!(cmds.as_slice(), [Cmd::Copy { text, .. }]
            if text == "https://acme.slack.com/archives/C1/p1700000000000100"));
        let cmds = update(&mut state, key('o'));
        assert!(
            matches!(cmds.as_slice(), [Cmd::OpenUrl(url)]
                if url == "slack://channel?team=T1&id=C1&message=1700000000.000100"),
            "{cmds:?}"
        );

        // `r` answers in the message's thread.
        let cmds = update(&mut state, key('r'));
        assert!(
            matches!(cmds.as_slice(), [Cmd::SlackReplies { thread, .. }] if thread == "1700000000.000100")
        );
        assert_eq!(state.focus(), Focus::Slack(SlackFocus::Writing));
        assert!(update(&mut state, key('q')).is_empty(), "q is typed");
        assert!(!state.quit);
        update(&mut state, Msg::Paste("uick fix".into()));
        let cmds = update(&mut state, press(KeyCode::Enter));
        let [
            Cmd::SlackPost {
                channel,
                thread,
                text,
                edit: None,
            },
        ] = cmds.as_slice()
        else {
            panic!("not posted: {cmds:?}");
        };
        assert_eq!(
            (channel.as_str(), thread.as_deref()),
            ("C1", Some("1700000000.000100"))
        );
        assert_eq!(text, "quick fix");

        let cmds = update(
            &mut state,
            Msg::Slack(super::super::msg::SlackEvent::Posted {
                channel: "C1".into(),
                thread: Some("1700000000.000100".into()),
                edit: None,
                result: Ok("1700000100.000000".into()),
            }),
        );
        assert_eq!(
            state.focus(),
            Focus::Slack(SlackFocus::Writing),
            "the box stays, empty, to go on"
        );
        let draft = |state: &State| {
            state
                .slack_view
                .pane
                .reading()
                .map(|r| r.writing.editor.text())
        };
        assert_eq!(draft(&state).as_deref(), Some(""));
        assert!(
            cmds.is_empty(),
            "the thread's first fetch is still under way"
        );

        // Esc leaves the box and keeps what was written; j past the newest
        // message comes back to it.
        update(&mut state, Msg::Paste("half a thought".into()));
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.focus(), Focus::Slack(SlackFocus::Thread));
        update(&mut state, key('j'));
        assert_eq!(state.focus(), Focus::Slack(SlackFocus::Writing));
        assert_eq!(draft(&state).as_deref(), Some("half a thought"));
        update(&mut state, press(KeyCode::Up));
        assert_eq!(
            state.focus(),
            Focus::Slack(SlackFocus::Thread),
            "↑ on its first line"
        );

        update(&mut state, press(KeyCode::Esc));
        assert!(matches!(
            state.slack_view.pane,
            SlackPane::Conversation { .. }
        ));
        // `\` opens the ticket the message names.
        update(&mut state, key('\\'));
        assert_eq!(state.view, View::Board);
        assert_eq!(selected(&state), Some("KAN-1"));
        to_view(&mut state, View::Slack);
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.focus(), Focus::Slack(SlackFocus::List));
    }

    #[test]
    fn c_on_the_settings_says_what_claude_is_for() {
        let mut state = board_state();
        to_view(&mut state, View::Settings);
        update(
            &mut state,
            Msg::Settings(SettingsEvent::Loaded(Ok(vec![
                None;
                crate::config::settings::FIELDS.len()
            ]))),
        );
        assert!(update(&mut state, key('c')).is_empty());
        assert_eq!(
            state.notice.as_ref().map(|n| n.text.as_str()),
            Some("Claude works on tickets and merge requests")
        );
    }

    fn field(label: &str) -> usize {
        crate::config::settings::FIELDS
            .iter()
            .position(|f| f.label == label)
            .unwrap()
    }

    fn settings_state() -> State {
        let mut state = board_state();
        let cmds = to_view(&mut state, View::Settings);
        assert!(matches!(cmds.as_slice(), [Cmd::LoadSettings]));
        let mut file = vec![None; crate::config::settings::FIELDS.len()];
        file[field("Board")] = Some("42".into());
        file[field("Token")] = Some("cmd:pass jira".into());
        update(&mut state, Msg::Settings(SettingsEvent::Loaded(Ok(file))));
        state
    }

    fn settings(state: &State) -> &crate::app::state::SettingsView {
        match &state.settings {
            Loadable::Ready(settings) => settings,
            other => panic!("settings not loaded: {other:?}"),
        }
    }

    fn go_to(state: &mut State, label: &str) {
        go_to_row(state, crate::app::state::SettingsRow::Field(field(label)));
    }

    fn go_to_row(state: &mut State, target: crate::app::state::SettingsRow) {
        update(state, key('g'));
        for _ in 0..crate::app::state::SettingsRow::all(state.repos.len()).len() {
            if settings(state).cursor == target {
                break;
            }
            update(state, key('j'));
        }
        assert_eq!(settings(state).cursor, target);
    }

    fn press(code: KeyCode) -> Msg {
        Msg::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn a_notification_gets_its_own_sound_and_volume_tried_as_picked() {
        use crate::config::settings::{Kind, index_of};
        use crate::domain::notify::EventKind;

        let mut state = settings_state();
        update(
            &mut state,
            Msg::Settings(SettingsEvent::Sounds(vec!["ding".into()])),
        );
        let played = |cmds: &[Cmd]| match cmds {
            [Cmd::PlaySound { sound, volume }] => Some((sound.clone(), *volume)),
            // `p` on a notification tries it whole: shown, with its sound.
            [Cmd::TestNotification { sound, volume, .. }] => Some((sound.clone(), *volume)),
            _ => None,
        };

        // The sound for all: moving through the list plays each.
        go_to(&mut state, "Sound");
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Sound));
        let cmds = update(&mut state, press(KeyCode::Down));
        assert_eq!(played(&cmds), Some(("pling".into(), 100)));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(settings(&state).value(index_of(Kind::Sound)), Some("pling"));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));

        // A meeting: quieter, with the user's own sound.
        go_to(&mut state, "Meeting soon");
        update(&mut state, press(KeyCode::Enter));
        update(&mut state, press(KeyCode::Down));
        update(&mut state, press(KeyCode::Down));
        update(&mut state, press(KeyCode::Down));
        update(&mut state, press(KeyCode::Left));
        update(&mut state, press(KeyCode::Left));
        let meeting_volume = index_of(Kind::EventVolume(EventKind::Meeting));
        assert_eq!(settings(&state).value(meeting_volume), Some("80"));
        update(&mut state, press(KeyCode::Up));
        update(&mut state, press(KeyCode::Enter));
        // Options: as for all, off, Kanso's four, then the user's.
        let cmds = update(&mut state, key('G'));
        assert!(played(&cmds).is_none(), "the file row plays nothing");
        let cmds = update(&mut state, press(KeyCode::Up));
        assert_eq!(played(&cmds), Some(("ding".into(), 80)));
        update(&mut state, press(KeyCode::Enter));
        let meeting_sound = index_of(Kind::EventSound(EventKind::Meeting));
        assert_eq!(settings(&state).value(meeting_sound), Some("ding"));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Event));
        let cmds = update(&mut state, key('p'));
        assert_eq!(played(&cmds), Some(("ding".into(), 80)));

        // x goes back to the ones for all.
        update(&mut state, key('x'));
        assert_eq!(settings(&state).value(meeting_sound), None);
        let cmds = update(&mut state, key('p'));
        assert_eq!(played(&cmds), Some(("pling".into(), 80)));

        // Sound on, above it, keeps it quiet and the sound picked.
        update(&mut state, press(KeyCode::Up));
        update(&mut state, press(KeyCode::Enter));
        let meeting_play = index_of(Kind::EventPlay(EventKind::Meeting));
        assert_eq!(settings(&state).value(meeting_play), Some("false"));
        let cmds = update(&mut state, key('p'));
        assert_eq!(played(&cmds), Some(("off".into(), 0)));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(settings(&state).value(meeting_play), None);
        let cmds = update(&mut state, key('p'));
        assert_eq!(played(&cmds), Some(("pling".into(), 80)));

        // Test notification, below the notifications: shown, with the sound
        // for all.
        update(&mut state, press(KeyCode::Esc));
        go_to_row(&mut state, crate::app::state::SettingsRow::TestNotification);
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::TestNotification { sound, volume: 100, .. }] if sound == "pling"
        ));
    }

    #[test]
    fn settings_change_on_screen_and_save_together() {
        let mut state = settings_state();
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));

        go_to(&mut state, "Strategy");
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(
            settings(&state).value(field("Strategy")),
            Some("checkout"),
            "checkout comes after worktree"
        );

        // A notification opens its pane, where Enter turns it off and on.
        go_to(&mut state, "Pipeline passed");
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Event));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(
            settings(&state).value(field("Pipeline passed")),
            Some("off")
        );
        update(&mut state, press(KeyCode::Enter));
        assert!(
            !settings(&state)
                .changes
                .contains_key(&field("Pipeline passed")),
            "back to what the file says is no change"
        );
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));

        go_to(&mut state, "Context size");
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Editing));
        for c in "8000".chars() {
            update(&mut state, key(c));
        }
        assert!(update(&mut state, key('q')).is_empty(), "q is typed");
        update(&mut state, press(KeyCode::Backspace));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(settings(&state).value(field("Context size")), Some("8000"));

        let cmds = update(&mut state, key('s'));
        let [Cmd::SaveSettings(changes)] = cmds.as_slice() else {
            panic!("unexpected {cmds:?}");
        };
        assert_eq!(
            changes,
            &vec![
                (field("Strategy"), Some("checkout".into())),
                (field("Context size"), Some("8000".into())),
            ]
        );

        let mut file = settings(&state).file.clone();
        file[field("Strategy")] = Some("checkout".into());
        file[field("Context size")] = Some("8000".into());
        update(
            &mut state,
            Msg::Settings(SettingsEvent::Saved(Ok(crate::app::msg::Saved {
                file,
                on_restart: vec![],
            }))),
        );
        assert!(settings(&state).changes.is_empty());
        assert_eq!(
            state.notice.as_ref().map(|n| n.text.as_str()),
            Some("Saved")
        );
    }

    #[test]
    fn q_hides_to_the_tray_and_the_tray_or_palette_quits() {
        use crate::app::palette::{Command, Do, Target};

        let mut state = board_state();
        update(&mut state, Msg::QuitToTray(false));
        update(&mut state, key('q'));
        assert!(state.quit && !state.quit_to_tray, "no icon to hide behind");

        let mut state = board_state();
        update(&mut state, Msg::QuitToTray(true));
        update(&mut state, key('q'));
        assert!(state.quit && state.quit_to_tray, "the loop hides Kanso");

        state.quit = false;
        crate::app::palette::run(
            &mut state,
            &Target::Command {
                command: Command::Quit,
            },
            Do::Run,
        );
        assert!(state.quit && !state.quit_to_tray, "the palette quits");

        let mut state = board_state();
        state.quit_to_tray = true;
        update(&mut state, Msg::Quit);
        assert!(state.quit && !state.quit_to_tray, "the tray quits");
    }

    #[test]
    fn unsaved_settings_hold_off_quitting_until_saved_or_discarded() {
        let mut state = settings_state();
        go_to(&mut state, "Board");
        update(&mut state, key('x'));
        assert_eq!(settings(&state).value(field("Board")), None, "x resets");
        update(&mut state, alt('2'));
        update(&mut state, key('q'));
        assert!(!state.quit);
        assert_eq!(state.view, View::Settings, "the changes are shown");

        assert!(
            to_view(&mut state, View::Settings).is_empty(),
            "the file is not read over the changes"
        );
        update(&mut state, key('u'));
        update(&mut state, key('q'));
        assert!(state.quit);
    }

    #[test]
    fn the_board_is_picked_from_what_jira_lists() {
        let mut state = settings_state();
        go_to(&mut state, "Board");
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(cmds.as_slice(), [Cmd::FetchBoards(changes)] if changes.is_empty()));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Boards));
        update(
            &mut state,
            Msg::Settings(SettingsEvent::Boards(Ok(vec![
                (7, "Otter".into()),
                (42, "Feature Teams".into()),
                (50, "Support".into()),
            ]))),
        );
        let crate::app::state::SettingsPane::Boards { cursor, .. } = &settings(&state).pane else {
            panic!("not picking");
        };
        assert_eq!(*cursor, 1, "starts on the board set now");
        update(&mut state, key('j'));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(settings(&state).value(field("Board")), Some("50"));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));
    }

    #[test]
    fn repos_are_added_and_removed_in_the_settings() {
        use crate::app::state::{SettingsPane, SettingsRow};

        let dir = tempfile::TempDir::new().unwrap();
        let api = dir.path().join("api");
        std::fs::create_dir_all(api.join(".git")).unwrap();
        let api = api.to_str().unwrap().to_owned();

        let mut state = settings_state();
        let rows = SettingsRow::all(0);
        let add = rows
            .iter()
            .position(|r| *r == SettingsRow::AddRepo)
            .unwrap();
        assert_eq!(
            rows[add - 1],
            SettingsRow::Field(field("Extra projects")),
            "after GitLab's settings"
        );
        update(&mut state, key('g'));
        for _ in 0..add {
            update(&mut state, key('j'));
        }
        assert_eq!(settings(&state).cursor, SettingsRow::AddRepo);

        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::AddRepo));
        update(&mut state, Msg::Paste(dir.path().to_str().unwrap().into()));
        assert!(update(&mut state, press(KeyCode::Enter)).is_empty());
        assert!(
            matches!(&settings(&state).pane, SettingsPane::AddRepo { error: Some(e), .. } if e.contains("not a git repository"))
        );

        let SettingsPane::AddRepo { input, .. } = &mut state_settings(&mut state).pane else {
            panic!("not adding");
        };
        input.0 = tui_input::Input::default();
        update(&mut state, Msg::Paste(format!("{api}/")));
        let cmds = update(&mut state, press(KeyCode::Enter));
        let [Cmd::AddRepo(repo)] = cmds.as_slice() else {
            panic!("unexpected {cmds:?}");
        };
        assert_eq!(
            (repo.name.as_str(), repo.path.as_str()),
            ("api", api.as_str())
        );
        assert_eq!(state.repos.len(), 1);
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));
        assert_eq!(
            settings(&state).cursor,
            SettingsRow::AddRepo,
            "on adding, for the next one"
        );

        update(&mut state, press(KeyCode::Enter));
        update(&mut state, Msg::Paste(api.clone()));
        assert!(update(&mut state, press(KeyCode::Enter)).is_empty());
        assert!(
            matches!(&settings(&state).pane, SettingsPane::AddRepo { error: Some(e), .. } if e.contains("already listed as api"))
        );
        update(&mut state, press(KeyCode::Esc));

        update(&mut state, key('k'));
        assert_eq!(settings(&state).cursor, SettingsRow::Repo(0));

        // Its settings, beside the list: typed, toggled and cleared.
        use crate::config::settings::RepoField;
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Repo));
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Editing));
        update(&mut state, Msg::Paste("rf, front".into()));
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(
            matches!(cmds.as_slice(), [Cmd::UpdateRepo { repo, field: RepoField::Aliases }] if repo.aliases == ["rf", "front"]),
            "{cmds:?}"
        );
        assert_eq!(state.repos[0].aliases, ["rf", "front"]);
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Repo));

        update(&mut state, key('j'));
        update(&mut state, press(KeyCode::Enter));
        update(&mut state, Msg::Paste("ORB".into()));
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(
            state.focus(),
            Focus::Settings(SettingsFocus::Repo),
            "esc leaves the typing, not the repo"
        );
        assert!(state.repos[0].matches.projects.is_empty());

        // Components, picked from what Jira lists.
        update(&mut state, key('j'));
        let cmds = update(&mut state, press(KeyCode::Enter));
        let [Cmd::FetchMatchValues { field, projects }] = cmds.as_slice() else {
            panic!("unexpected {cmds:?}");
        };
        assert_eq!(*field, RepoField::Components);
        let mut on_board: Vec<String> = state
            .issues
            .keys()
            .map(|k| k.0.split('-').next().unwrap().to_owned())
            .collect();
        on_board.sort();
        on_board.dedup();
        let mut asked = projects.clone();
        asked.sort();
        assert_eq!(asked, on_board, "the board's projects");
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Search));
        let projects = projects.clone();
        update(
            &mut state,
            Msg::Settings(SettingsEvent::MatchValues {
                field: RepoField::Components,
                projects,
                result: Ok(["Checkout", "Catalog", "Cart", "Search"]
                    .map(|c| (c.to_owned(), "KAN".to_owned()))
                    .to_vec()),
            }),
        );
        let shown = |state: &State| -> Vec<String> {
            match crate::app::settings::suggestions(state) {
                Some(Loadable::Ready(list)) => list.iter().map(|v| v.value.clone()).collect(),
                other => panic!("no suggestions: {other:?}"),
            }
        };
        assert_eq!(shown(&state), ["Cart", "Catalog", "Checkout", "Search"]);
        update(&mut state, key('c'));
        update(&mut state, key('a'));
        assert_eq!(shown(&state), ["Cart", "Catalog"], "starting with ca");
        update(&mut state, press(KeyCode::Down));
        assert!(
            update(&mut state, press(KeyCode::Enter)).is_empty(),
            "⏎ completes a word first"
        );
        assert_eq!(
            shown(&state),
            ["Cart", "Checkout", "Search"],
            "what is typed is left out"
        );
        update(&mut state, Msg::Paste("search".into()));
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(
            matches!(cmds.as_slice(), [Cmd::UpdateRepo { repo, field: RepoField::Components }] if repo.matches.components == ["Catalog", "search"]),
            "a value as Jira has it is kept as typed: {cmds:?}"
        );
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Repo));
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(cmds.is_empty(), "asked Jira once: {cmds:?}");

        // Nothing typed: the arrows choose, and ⏎ takes what they chose.
        let highlighted = |state: &State| match &settings(state).pane {
            SettingsPane::RepoEdit { input, pick, .. } => {
                crate::app::settings::highlighted(*pick, input.0.value(), shown(state).len())
            }
            other => panic!("not typing: {other:?}"),
        };
        assert_eq!(shown(&state), ["Cart", "Checkout"]);
        assert_eq!(highlighted(&state), None, "none before the arrows");
        update(&mut state, press(KeyCode::Down));
        update(&mut state, press(KeyCode::Down));
        assert_eq!(highlighted(&state), Some(1));
        assert!(update(&mut state, press(KeyCode::Enter)).is_empty());
        assert_eq!(shown(&state), ["Cart"]);
        update(&mut state, press(KeyCode::Down));
        update(&mut state, press(KeyCode::Up));
        assert_eq!(highlighted(&state), None, "up from the first chooses none");
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(
            matches!(cmds.as_slice(), [Cmd::UpdateRepo { repo, .. }] if repo.matches.components == ["Catalog", "search", "Checkout"]),
            "{cmds:?}"
        );
        update(&mut state, press(KeyCode::Enter));
        update(&mut state, press(KeyCode::Esc));

        for _ in 0..2 {
            update(&mut state, key('j'));
        }
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::UpdateRepo {
                field: RepoField::Default,
                ..
            }]
        ));
        assert!(state.repos[0].default);
        update(&mut state, key('g'));
        let cmds = update(&mut state, key('x'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::UpdateRepo {
                field: RepoField::Aliases,
                ..
            }]
        ));
        assert!(state.repos[0].aliases.is_empty());
        assert!(
            update(&mut state, key('x')).is_empty(),
            "nothing left to clear"
        );
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));

        assert!(update(&mut state, key('x')).is_empty());
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::RemoveRepo));
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.repos.len(), 1, "esc keeps it");

        update(&mut state, key('x'));
        let cmds = update(&mut state, key('y'));
        assert!(matches!(cmds.as_slice(), [Cmd::RemoveRepo(name)] if name == "api"));
        assert!(state.repos.is_empty());
        assert_eq!(settings(&state).cursor, SettingsRow::AddRepo);
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));
    }

    fn state_settings(state: &mut State) -> &mut crate::app::state::SettingsView {
        match &mut state.settings {
            Loadable::Ready(settings) => settings,
            other => panic!("settings not loaded: {other:?}"),
        }
    }

    #[test]
    fn prompt_files_are_edited_on_the_settings_screen() {
        use crate::app::state::{SettingsPane, SettingsRow};
        use crate::claude::prompt::PromptKind;

        let mut state = settings_state();
        update(&mut state, key('G'));
        assert_eq!(
            settings(&state).cursor,
            SettingsRow::Ignored,
            "the ignored items come last"
        );
        update(&mut state, key('k'));
        assert_eq!(
            settings(&state).cursor,
            SettingsRow::Prompt(PromptKind::Chat),
            "the prompts before them"
        );
        for _ in 0..8 {
            update(&mut state, key('k'));
        }
        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::ReadPrompt(PromptKind::ThreadReview)]
        ));
        update(
            &mut state,
            Msg::Settings(SettingsEvent::PromptRead {
                kind: PromptKind::ThreadReview,
                result: Ok("Look at {thread}\n".into()),
            }),
        );
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Prompt));
        assert!(update(&mut state, key('q')).is_empty(), "q is typed");
        assert!(!state.quit);
        update(&mut state, key('!'));
        let cmds = update(&mut state, ctrl('s'));
        let [Cmd::SavePrompt { kind, text }] = cmds.as_slice() else {
            panic!("unexpected {cmds:?}");
        };
        assert_eq!(*kind, PromptKind::ThreadReview);
        assert_eq!(text, "Look at {thread}q!");
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));

        // x starts from Kanso's own; nothing is written until ctrl-s.
        assert!(update(&mut state, key('x')).is_empty());
        let SettingsPane::Prompt { editor, .. } = &settings(&state).pane else {
            panic!("not editing");
        };
        assert_eq!(
            editor.text(),
            PromptKind::ThreadReview.default_text().trim_end()
        );
        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));
    }

    #[test]
    fn a_token_in_the_file_is_typed_anew_and_kept_when_left_empty() {
        let mut state = settings_state();
        go_to(&mut state, "Token");
        update(&mut state, press(KeyCode::Enter));
        let crate::app::state::SettingsPane::Editing(input) = &settings(&state).pane else {
            panic!("not editing");
        };
        assert_eq!(input.0.value(), "cmd:pass jira", "a command shows");

        if let Loadable::Ready(view) = &mut state.settings {
            view.file[field("Token")] = Some(crate::config::settings::HIDDEN.into());
            view.pane = crate::app::state::SettingsPane::List;
        }
        update(&mut state, press(KeyCode::Enter));
        let crate::app::state::SettingsPane::Editing(input) = &settings(&state).pane else {
            panic!("not editing");
        };
        assert_eq!(input.0.value(), "", "a token in the file does not");
        update(&mut state, press(KeyCode::Enter));
        assert!(settings(&state).changes.is_empty());
    }

    #[test]
    fn shift_c_opens_the_prompt_for_editing_first() {
        use crate::config::{RepoConfig, RepoMatch};
        use crate::domain::link::tests::mr;

        let mut state = kan_board();
        state.repos = ["shop", "api"]
            .map(|name| RepoConfig {
                name: name.into(),
                path: format!("/code/{name}"),
                matches: RepoMatch::default(),
                default: false,
                strategy: None,
                post_worktree: vec![],
                aliases: vec![],
            })
            .into();
        state.repo_projects.insert("group/api".into(), "api".into());
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        update(&mut state, alt('3'));

        let cmds = update(&mut state, key('C'));
        let [Cmd::LoadPrompt(task)] = cmds.as_slice() else {
            panic!("unexpected {cmds:?}");
        };
        update(
            &mut state,
            Msg::PromptLoaded {
                task: task.clone(),
                text: "Pick up the feedback".into(),
            },
        );
        assert!(matches!(state.modal, Some(Modal::Prompt { .. })));
        update(&mut state, key('c'));
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        update(&mut state, Msg::Paste("Run the tests.".into()));
        let cmds = update(&mut state, ctrl('s'));
        match cmds.as_slice() {
            [Cmd::Launch { task, repo, .. }] => {
                assert_eq!(repo, "api", "the repo that checks out the project");
                assert_eq!(
                    task.prompt.as_deref(),
                    Some("Pick up the feedbackc\nRun the tests.")
                );
                assert_eq!(task.cwd, None, "the directory as Kanso picks it");
            }
            other => panic!("unexpected {other:?}"),
        }

        // Ctrl-D empties the prompt; Tab goes to the directory, where a
        // directory typed makes Claude start there.
        update(
            &mut state,
            Msg::PromptLoaded {
                task: task.clone(),
                text: "Pick up the feedback".into(),
            },
        );
        update(&mut state, ctrl('d'));
        update(&mut state, Msg::Paste("Plan only".into()));
        update(&mut state, press(KeyCode::Tab));
        update(&mut state, ctrl('d'));
        update(&mut state, Msg::Paste("/srv/scratch/".into()));
        let cmds = update(&mut state, ctrl('s'));
        match cmds.as_slice() {
            [Cmd::Launch { task, .. }] => {
                assert_eq!(task.prompt.as_deref(), Some("Plan only"));
                assert_eq!(task.cwd, Some("/srv/scratch".into()));
                assert_eq!(
                    (task.model.as_deref(), task.effort.as_deref()),
                    (None, None)
                );
            }
            other => panic!("unexpected {other:?}"),
        }

        // On past the directory: the model, then the effort, each starting
        // at Claude's own default; `←` wraps to the last choice.
        update(
            &mut state,
            Msg::PromptLoaded {
                task: task.clone(),
                text: "Pick up the feedback".into(),
            },
        );
        update(&mut state, press(KeyCode::Tab));
        update(&mut state, press(KeyCode::Tab));
        update(&mut state, press(KeyCode::Right));
        update(&mut state, press(KeyCode::Tab));
        update(&mut state, press(KeyCode::Left));
        update(&mut state, press(KeyCode::Left));
        let cmds = update(&mut state, ctrl('s'));
        match cmds.as_slice() {
            [Cmd::Launch { task, .. }] => {
                assert_eq!(task.model.as_deref(), Some("fable"));
                assert_eq!(task.effort.as_deref(), Some("xhigh"));
                assert_eq!(task.cwd, None, "the directory untouched");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn i_keeps_a_ticket_and_a_merge_request_off_every_list() {
        use crate::domain::ignored::Target;
        use crate::domain::link::tests::mr;
        use crate::domain::{MrId, PipelineStatus};

        let mut state = kan_board();
        let mut red = mr(4, "KAN-2-export", "Export");
        red.pipeline = Some(PipelineStatus::Failed);
        update(&mut state, gitlab_snapshot(vec![red]));
        let id = MrId::new("group/api", 4);

        update(&mut state, alt('1'));
        assert_eq!(dashboard::entries(&state).len(), 1, "the failed pipeline");
        let cmds = update(&mut state, key('i'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Ignore(ignored)] if ignored.target == Target::Mr(id.clone())
                && ignored.label == "api!4"
                && ignored.title == "Export"
        ));
        assert!(dashboard::entries(&state).is_empty());
        assert!(state.gitlab.rows().iter().all(|mr| mr.id != id));
        assert_eq!(
            state.linked_mrs(&"KAN-2".into()).len(),
            1,
            "its ticket still knows it"
        );

        update(&mut state, alt('2'));
        assert_eq!(selected(&state), Some("KAN-1"));
        let cmds = update(&mut state, key('i'));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Ignore(ignored)] if ignored.target == Target::Ticket("KAN-1".into())
        ));
        assert_eq!(selected(&state), Some("KAN-2"), "the cursor stays in place");
        assert!(!state.select(&"KAN-1".into()), "off the board");
        assert_eq!(state.ignored().len(), 2);
    }

    #[test]
    fn settings_search_the_ignored_items_and_bring_one_back() {
        use crate::app::state::{SettingsPane, SettingsRow};
        use crate::domain::ignored::Target;

        let mut state = settings_state();
        ignore::ignore(&mut state, Target::Ticket("A-1".into()));
        ignore::ignore(&mut state, Target::Ticket("A-2".into()));
        assert!(!state.select(&"A-2".into()));

        update(&mut state, key('G'));
        assert_eq!(settings(&state).cursor, SettingsRow::Ignored);
        update(&mut state, press(KeyCode::Enter));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::Ignored));
        for c in "a-2".chars() {
            update(&mut state, key(c));
        }
        let SettingsPane::Ignored { query, cursor } = &settings(&state).pane else {
            panic!("not searching");
        };
        assert_eq!((query.0.value(), *cursor), ("a-2", 0));
        assert_eq!(state.ignored_matching("a-2").len(), 1);

        let cmds = update(&mut state, press(KeyCode::Enter));
        assert!(matches!(
            cmds.as_slice(),
            [Cmd::Unignore(Target::Ticket(key))] if key.0 == "A-2"
        ));
        assert!(state.select(&"A-2".into()), "back on the board");
        assert!(state.is_ignored(&Target::Ticket("A-1".into())));
        let SettingsPane::Ignored { cursor, .. } = &settings(&state).pane else {
            panic!("still searching");
        };
        assert_eq!(
            *cursor, 0,
            "nothing matches now, the cursor stays at the top"
        );

        update(&mut state, press(KeyCode::Esc));
        assert_eq!(state.focus(), Focus::Settings(SettingsFocus::List));
    }

    #[test]
    fn s_shows_the_claude_sessions_of_a_ticket_and_its_merge_requests() {
        use crate::claude::prompt::PromptKind;
        use crate::domain::link::tests::mr;
        use crate::domain::session::tests::session;

        let mut state = kan_board();
        update(
            &mut state,
            gitlab_snapshot(vec![mr(4, "KAN-1-export", "Export")]),
        );
        let now = Timestamp::now().as_second();
        let mut review = session("group/api!4", "review", Some(PromptKind::Review), now);
        review.tmux_target = Some("review".into());
        state.sessions.insert(review);
        state.tmux_live.insert("review".into());
        state
            .sessions
            .insert(session("KAN-2", "other", Some(PromptKind::Ticket), now));

        assert_eq!(selected(&state), Some("KAN-1"));
        let cmds = update(&mut state, key('s'));
        assert_eq!(state.view, View::Claude);
        assert!(
            matches!(cmds.as_slice(), [Cmd::Attach(id)] if id == "review"),
            "its merge request's running session opens"
        );
        assert_eq!(
            state.focus(),
            Focus::Claude(ClaudeFocus::Session),
            "Claude has the keys"
        );
        assert_eq!(state.claude_view.selected.as_deref(), Some("review"));
        let rows = claude_view::rows(&state, Timestamp::now());
        let ids: Vec<String> = rows.iter().map(claude_view::Row::id).collect();
        assert_eq!(ids, ["new", "review", "other"], "every session is listed");

        update(&mut state, alt('2'));
        update(&mut state, key('j'));
        update(&mut state, key('j'));
        assert_eq!(selected(&state), Some("KAN-3"));
        update(&mut state, key('s'));
        assert_eq!(state.view, View::Board, "KAN-3 has none");
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("no Claude sessions"))
        );
    }
}
