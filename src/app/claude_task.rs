//! What `c` (and `C`) starts Claude for, on whatever screen it is pressed.
//!
//! Every `Focus` is covered by `current`: a new screen gets a branch here,
//! and a new kind of work gets its own prompt file (see `claude::prompt`).

use super::state::{
    ClaudeFocus, DetailState, Focus, Loadable, MrPane, PanelRow, ReviewItem, State, TicketPane,
    TicketRow,
};
use crate::claude::prompt::PromptKind;
use crate::claude::task::{JobLog, Subject, Task};
use crate::domain::link::ticket_keys;
use crate::domain::{Issue, IssueKey, MergeRequest};

/// The task for the focused thing: the ticket on the board or in the
/// detail, the selected merge request, or the review thread or failed job
/// picked in either.
pub fn current(state: &State) -> Result<Task, String> {
    for_focus(state, state.focus())
}

fn for_focus(state: &State, focus: Focus) -> Result<Task, String> {
    match focus {
        // Keys go to the query while typing, so `c` is typed, not pressed;
        // the palette still asks.
        Focus::Filter(view) => for_focus(state, view.list_focus()),
        Focus::Mr(pane) => {
            let gitlab = &state.gitlab;
            let mr = gitlab.selected().ok_or("No merge request selected")?;
            let items = gitlab.selected_items();
            let item = match pane {
                MrPane::List | MrPane::Image { .. } | MrPane::Chat => None,
                MrPane::Panel { cursor, .. } => match gitlab.panel_rows().get(cursor) {
                    Some(PanelRow::Item(index)) => items.get(*index).copied(),
                    _ => None,
                },
                MrPane::Item(view) => items.get(view.index()).copied(),
            };
            Ok(merge_request(state, mr, item))
        }
        Focus::Ticket(pane) => {
            let key = state.selected_key().ok_or("No ticket selected")?;
            let items = state.ticket_items(key);
            let item = match pane {
                TicketPane::Picking { cursor } => match state.ticket_rows(key).get(cursor) {
                    Some(TicketRow::Item(index)) => items.get(*index).copied(),
                    _ => None,
                },
                TicketPane::Item(view) => items.get(view.index()).copied(),
                TicketPane::Ticket | TicketPane::Chat => None,
            };
            match item {
                Some(item @ (ReviewItem::Thread(mr, _) | ReviewItem::Job(mr, _))) => {
                    Ok(merge_request(state, mr, Some(item)))
                }
                None => ticket(state, key),
            }
        }
        Focus::Dashboard => {
            use super::dashboard::{Subject, selected};
            if let Some(item) = super::summary::whole(state) {
                return Ok(super::summary::task(state, item));
            }
            if let Some(super::summary::Pick::Mail(id)) = super::summary::picked(state) {
                return super::mail_view::task_of(state, &id);
            }
            match selected(state).map(|item| item.subject) {
                Some(Subject::Mr(id)) => {
                    let mr = state
                        .gitlab
                        .get(&id)
                        .ok_or_else(|| format!("{id} is no longer listed"))?;
                    Ok(merge_request(state, mr, None))
                }
                Some(Subject::Ticket(key)) => ticket(state, &key),
                None => Err("Nothing needs you right now".to_owned()),
            }
        }
        Focus::Claude(ClaudeFocus::List | ClaudeFocus::Sidebar) => {
            use super::claude_view::{Row, cursor, rows};
            let rows = rows(state, jiff::Timestamp::now());
            match cursor(state, &rows).map(|at| &rows[at]) {
                Some(Row::NewChat) => Ok(new_chat()),
                // The view opens its sessions itself (`claude_view::act`).
                _ => Err("Claude works on tickets and merge requests".to_owned()),
            }
        }
        // The settings are Kanso's own, and the calendar is read-only;
        // nothing Claude works on.
        Focus::Settings(_) | Focus::Claude(ClaudeFocus::Session) | Focus::Outlook(_) => {
            Err("Claude works on tickets and merge requests".to_owned())
        }
        Focus::Board => {
            let key = state.selected_key().ok_or("No ticket selected")?;
            ticket(state, key)
        }
        Focus::Slack(_) => super::slack_view::task(state),
        Focus::Sentry(_) => super::sentry_view::task(state),
        Focus::Mail(_) => super::mail_view::task(state),
        Focus::Notifications => super::notifications_view::task(state),
    }
}

pub fn ticket(state: &State, key: &IssueKey) -> Result<Task, String> {
    let issue = state
        .issue(key)
        .ok_or_else(|| format!("{key} is still loading"))?;
    Ok(Task {
        key: key.clone(),
        label: format!("{key} {}", issue.summary.trim())
            .trim_end()
            .to_owned(),
        kind: PromptKind::Ticket,
        vars: ticket_vars(Some(issue))
            .into_iter()
            .chain(pairs([("url", issue.url.clone())]))
            .collect(),
        subject: Subject::Ticket {
            issue: Box::new(issue.clone()),
            mrs: state.linked_mrs(key).into_iter().cloned().collect(),
            comments: match state.comments.get(key) {
                Some((_, Loadable::Ready(comments))) => Some(comments.clone()),
                _ => None,
            },
        },
        prompt: None,
        cwd: None,
        model: None,
        effort: None,
        stay: false,
    })
}

/// Reviewing someone else's merge request, picking up feedback on my own,
/// or the one thread or failed job `item` points at.
pub(super) fn merge_request(state: &State, mr: &MergeRequest, item: Option<ReviewItem>) -> Task {
    let ticket = state
        .ticket_of(&mr.id)
        .and_then(|key| state.issue(key))
        .or_else(|| ticket_keys(mr).iter().find_map(|key| state.issue(key)));
    let detail = match state.gitlab.detail(&mr.id) {
        Some(DetailState::Ready(detail)) => Some(detail.clone()),
        _ => None,
    };
    let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
    let short = format!("{project}{}", mr.reference());
    let mut vars = ticket_vars(ticket);
    vars.extend(pairs([
        ("mr", format!("{}{}", mr.project, mr.reference())),
        ("title", mr.title.clone()),
        ("author", mr.author.name.clone()),
        ("branch", mr.source_branch.clone()),
        ("url", mr.web_url.clone()),
    ]));
    let mine = mr.authored_by_me;
    let mut job_log = None;
    let (kind, label) = match item {
        None if mine => (PromptKind::Feedback, format!("feedback {short}")),
        // Named as the merge request reads in GitLab, to find it by.
        None => (
            PromptKind::Review,
            format!("{} {}", mr.title.trim(), mr.reference()),
        ),
        Some(ReviewItem::Thread(_, thread)) => {
            vars.extend(pairs([
                ("thread_author", thread.author.clone()),
                (
                    "thread_location",
                    thread
                        .location
                        .clone()
                        .unwrap_or_else(|| "the merge request".to_owned()),
                ),
                ("thread", thread.body.trim().to_owned()),
            ]));
            let kind = if mine {
                PromptKind::ThreadFeedback
            } else {
                PromptKind::ThreadReview
            };
            (kind, format!("thread {short}"))
        }
        Some(ReviewItem::Job(_, job)) => {
            vars.extend(pairs([
                ("job", job.name.clone()),
                ("stage", job.stage.clone()),
                ("job_url", job.web_url.clone().unwrap_or_default()),
            ]));
            let lines = job.id.and_then(|id| match state.gitlab.job_logs.get(&id) {
                Some(Loadable::Ready(lines)) => Some(lines.clone()),
                _ => None,
            });
            job_log = Some(JobLog {
                id: job.id,
                name: job.name.clone(),
                lines,
            });
            (PromptKind::FailedJob, format!("fix {} {short}", job.name))
        }
    };
    Task {
        key: IssueKey(mr.id.0.clone()),
        label,
        kind,
        vars,
        subject: Subject::MergeRequest {
            mr: Box::new(mr.clone()),
            detail,
            ticket: ticket.cloned().map(Box::new),
            job: job_log,
        },
        prompt: None,
        cwd: None,
        model: None,
        effort: None,
        stay: false,
    }
}

/// The Claude view's New chat: about nothing, in a repo picked for it.
pub fn new_chat() -> Task {
    Task {
        key: IssueKey::chat(),
        label: "chat".to_owned(),
        kind: PromptKind::Chat,
        vars: chat_vars(vec![]),
        subject: Subject::Unlinked,
        prompt: None,
        cwd: None,
        model: None,
        effort: None,
        stay: false,
    }
}

/// A new chat about what `task` works on: its worktree and context, but
/// the chat prompt, and never continuing an earlier session.
pub fn linked_chat(task: Task) -> Task {
    let label = match &task.subject {
        Subject::MergeRequest { mr, .. } => {
            let project = mr.project.rsplit('/').next().unwrap_or(&mr.project);
            format!("chat {project}{}", mr.reference())
        }
        Subject::Ticket { .. } | Subject::Unlinked => format!("chat {}", task.key),
    };
    Task {
        label,
        kind: PromptKind::Chat,
        vars: chat_vars(task.vars),
        prompt: None,
        cwd: None,
        model: None,
        effort: None,
        ..task
    }
}

/// Every variable `chat.md` lists, empty when the chat has no value for
/// it, so none shows up raw.
fn chat_vars(mut vars: Vec<(String, String)>) -> Vec<(String, String)> {
    for name in ["key", "summary", "ticket_url", "mr", "title", "url"] {
        if !vars.iter().any(|(n, _)| n == name) {
            vars.push((name.to_owned(), String::new()));
        }
    }
    vars
}

/// Empty without a ticket, so `{key}` in a prompt never shows up raw.
fn ticket_vars(issue: Option<&Issue>) -> Vec<(String, String)> {
    pairs([
        ("key", issue.map(|i| i.key.0.clone()).unwrap_or_default()),
        (
            "summary",
            issue.map(|i| i.summary.clone()).unwrap_or_default(),
        ),
        (
            "ticket_url",
            issue.map(|i| i.url.clone()).unwrap_or_default(),
        ),
    ])
}

fn pairs<const N: usize>(vars: [(&str, String); N]) -> Vec<(String, String)> {
    vars.into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}
