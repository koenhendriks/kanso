//! Creating a Jira ticket from the palette. The board's project's issue
//! types become "Create Epic", "Create Story", ... commands; each opens a
//! form in the palette that sends the ticket to Jira.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::cmd::Cmd;
use super::msg::{CreateFailure, Created};
use super::palette::{Palette, Stage};
use super::state::{Loadable, Modal, Notice, State, TextField};
use super::textarea::TextArea;
use super::update;
use crate::domain::IssueKey;
use crate::domain::issue::{IssueType, NewIssue};

/// What Jira is asked to create, and the sprint it then goes into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateRequest {
    pub new: NewIssue,
    pub sprint: Option<u64>,
    /// "Bug", for the log and the notice.
    pub type_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Summary,
    Description,
    Labels,
    AssignMe,
    Sprint,
}

impl Field {
    const ALL: [Self; 5] = [
        Self::Summary,
        Self::Description,
        Self::Labels,
        Self::AssignMe,
        Self::Sprint,
    ];

    fn step(self, by: isize) -> Self {
        let at = Self::ALL.iter().position(|f| *f == self).unwrap_or(0) as isize;
        let count = Self::ALL.len() as isize;
        Self::ALL[(at + by).rem_euclid(count) as usize]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Editing,
    Sending,
    /// Jira wants fields the form does not have.
    NeedsJira(Vec<String>),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateForm {
    pub project: String,
    pub type_id: String,
    pub type_name: String,
    pub summary: TextField,
    pub description: TextArea,
    /// Comma separated.
    pub labels: TextField,
    pub assign_me: bool,
    /// Where it goes: its label and sprint id; `None` leaves it out of sprints.
    pub sprints: Vec<(String, Option<u64>)>,
    pub sprint: usize,
    pub field: Field,
    pub status: Status,
}

/// The board's project: the one most of its tickets are in.
pub fn project(state: &State) -> Option<String> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for key in state.issues.keys() {
        if let Some((project, _)) = key.0.rsplit_once('-') {
            *count.entry(project).or_default() += 1;
        }
    }
    count
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
        .map(|(project, _)| project.to_owned())
}

/// The palette opened: the project's issue types are fetched once, for
/// its create commands.
pub fn want_types(state: &mut State) -> Vec<Cmd> {
    let Some(project) = project(state) else {
        return vec![];
    };
    match &state.create_types {
        Some((known, Loadable::Ready(_) | Loadable::Loading)) if *known == project => vec![],
        _ => {
            state.create_types = Some((project.clone(), Loadable::Loading));
            vec![Cmd::FetchIssueTypes(project)]
        }
    }
}

pub fn types(state: &mut State, project: String, result: Result<Vec<IssueType>, String>) {
    let loaded = match result {
        Ok(types) => Loadable::Ready(types),
        Err(error) => {
            tracing::warn!(%project, %error, "no create commands: the issue types did not load");
            Loadable::Failed(error)
        }
    };
    state.create_types = Some((project, loaded));
}

/// The types the palette offers to create, epics and up first.
pub fn creatable(state: &State) -> Vec<(&str, &IssueType)> {
    let Some((project, Loadable::Ready(types))) = &state.create_types else {
        return vec![];
    };
    let mut types: Vec<&IssueType> = types.iter().filter(|t| !t.subtask).collect();
    types.sort_by(|a, b| {
        b.hierarchy_level
            .cmp(&a.hierarchy_level)
            .then_with(|| a.name.cmp(&b.name))
    });
    types.into_iter().map(|t| (project.as_str(), t)).collect()
}

/// A query such as `create bug Fix the export` or `bug Fix the export`:
/// the type it names and the summary after it.
pub fn typed<'a>(state: &'a State, query: &str) -> Option<(&'a IssueType, String)> {
    let mut words: Vec<&str> = query.split_whitespace().collect();
    if words
        .first()
        .is_some_and(|w| ["create", "new"].contains(&w.to_lowercase().as_str()))
    {
        words.remove(0);
    }
    let first = words.first()?.to_lowercase();
    let (_, kind) = creatable(state).into_iter().find(|(_, t)| {
        let name = t.name.to_lowercase();
        name.split_whitespace().next() == Some(first.as_str())
            || name.replace([' ', '-'], "") == first
    })?;
    let summary = words[1..].join(" ");
    (!summary.is_empty()).then_some((kind, summary))
}

/// The form for a new ticket of `kind`, its summary filled in when typed.
pub fn form(state: &State, project: &str, kind: &IssueType, summary: &str) -> CreateForm {
    let mut sprints: Vec<(String, Option<u64>)> = Vec::new();
    if let Some(backlog) = &state.backlog {
        sprints.push((backlog.name.clone(), Some(backlog.id)));
    }
    if let Some(sprint) = state.current_sprint() {
        sprints.push((sprint.name.clone(), Some(sprint.id)));
    }
    sprints.push(("no sprint".to_owned(), None));
    CreateForm {
        project: project.to_owned(),
        type_id: kind.id.clone(),
        type_name: kind.name.clone(),
        summary: TextField(tui_input::Input::new(summary.to_owned())),
        description: TextArea::new(""),
        labels: TextField::default(),
        assign_me: state.me.is_some(),
        sprints,
        sprint: 0,
        field: Field::Summary,
        status: Status::Editing,
    }
}

fn form_mut(state: &mut State) -> Option<&mut CreateForm> {
    match &mut state.modal {
        Some(Modal::Palette(palette)) => match &mut palette.stage {
            Stage::Create(form) => Some(form),
            _ => None,
        },
        _ => None,
    }
}

/// Keys of the form: Tab moves between fields, Ctrl-S creates, Esc goes
/// back to the results.
pub fn key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let me = state.me.as_ref().map(|me| me.account_id.clone());
    let host_create = state
        .issues
        .values()
        .next()
        .and_then(|i| i.url.split("/browse/").next())
        .map(|host| format!("{host}/secure/CreateIssue!default.jspa"));
    let Some(form) = form_mut(state) else {
        return vec![];
    };
    if form.status == Status::Sending {
        return vec![];
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc => {
            if let Some(Modal::Palette(palette)) = &mut state.modal {
                palette.stage = Stage::Results;
            }
            return vec![];
        }
        KeyCode::Char('s') if ctrl => return submit(state, me),
        KeyCode::Char('o') if ctrl && matches!(form.status, Status::NeedsJira(_)) => {
            return host_create
                .map(|url| vec![Cmd::OpenUrl(url)])
                .unwrap_or_default();
        }
        KeyCode::Tab => form.field = form.field.step(1),
        KeyCode::BackTab => form.field = form.field.step(-1),
        _ => match form.field {
            Field::Description => {
                form.description.handle(key);
            }
            Field::Summary | Field::Labels => match key.code {
                KeyCode::Enter | KeyCode::Down => form.field = form.field.step(1),
                KeyCode::Up => form.field = form.field.step(-1),
                _ => {
                    let input = if form.field == Field::Summary {
                        &mut form.summary.0
                    } else {
                        &mut form.labels.0
                    };
                    if let Some(request) = crate::ui::input::request(key) {
                        input.handle(request);
                    }
                }
            },
            Field::AssignMe | Field::Sprint => match key.code {
                KeyCode::Down => form.field = form.field.step(1),
                KeyCode::Up => form.field = form.field.step(-1),
                KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Right | KeyCode::Left => {
                    if form.field == Field::AssignMe {
                        form.assign_me = !form.assign_me;
                    } else {
                        let count = form.sprints.len();
                        form.sprint = if key.code == KeyCode::Left {
                            (form.sprint + count - 1) % count
                        } else {
                            (form.sprint + 1) % count
                        };
                    }
                }
                _ => {}
            },
        },
    }
    if form.status != Status::Editing {
        form.status = Status::Editing;
    }
    vec![]
}

pub fn paste(state: &mut State, text: &str) {
    let Some(form) = form_mut(state) else {
        return;
    };
    match form.field {
        Field::Summary => crate::ui::input::paste(&mut form.summary.0, text),
        Field::Labels => crate::ui::input::paste(&mut form.labels.0, text),
        Field::Description => form.description.insert_str(text),
        Field::AssignMe | Field::Sprint => {}
    }
}

fn submit(state: &mut State, me: Option<String>) -> Vec<Cmd> {
    let Some(form) = form_mut(state) else {
        return vec![];
    };
    let summary = form.summary.0.value().trim().to_owned();
    if summary.is_empty() {
        form.status = Status::Failed("A ticket needs a summary".to_owned());
        form.field = Field::Summary;
        return vec![];
    }
    let description = form.description.text();
    let request = CreateRequest {
        new: NewIssue {
            project_key: form.project.clone(),
            issue_type_id: form.type_id.clone(),
            summary,
            description_md: (!description.trim().is_empty()).then_some(description),
            assignee_account_id: me.filter(|_| form.assign_me),
            labels: form
                .labels
                .0
                .value()
                .split(',')
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .map(str::to_owned)
                .collect(),
            parent_key: None,
        },
        sprint: form.sprints.get(form.sprint).and_then(|(_, id)| *id),
        type_name: form.type_name.clone(),
    };
    form.status = Status::Sending;
    vec![Cmd::CreateIssue(Box::new(request))]
}

/// Jira answered the form: on success the palette closes, the board
/// refreshes and the new ticket opens.
pub fn created(state: &mut State, result: Result<Created, CreateFailure>) -> Vec<Cmd> {
    let Some(form) = form_mut(state) else {
        tracing::debug!("a ticket was created after its form closed");
        if let Ok(created) = result {
            state.notice = Some(Notice::info(format!("Created {}", created.key)));
            return vec![Cmd::Refresh];
        }
        return vec![];
    };
    match result {
        Ok(Created { key, warning }) => {
            state.modal = None;
            state.notice = Some(match warning {
                Some(warning) => Notice::error(format!("Created {key}, but {warning}")),
                None => Notice::info(format!("Created {key}; c on it starts Claude")),
            });
            let mut cmds = vec![Cmd::Refresh];
            cmds.extend(update::open_ticket(state, &IssueKey(key)));
            cmds
        }
        Err(CreateFailure::NeedsJira(fields)) => {
            form.status = Status::NeedsJira(fields);
            vec![]
        }
        Err(CreateFailure::Failed(error)) => {
            form.status = Status::Failed(error);
            vec![]
        }
    }
}

/// Whether `palette` shows a create form.
pub fn creating(palette: &Palette) -> bool {
    matches!(palette.stage, Stage::Create(_))
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use jiff::Timestamp;

    use super::*;
    use crate::app::msg::{Msg, SyncEvent};
    use crate::app::palette::{Kind, results};
    use crate::app::update::update;
    use crate::domain::board::tests::{issue, layout};
    use crate::domain::{Me, Scope};
    use crate::jira::JiraSnapshot;

    fn kind(id: &str, name: &str, level: i32) -> IssueType {
        IssueType {
            id: id.into(),
            name: name.into(),
            subtask: level < 0,
            hierarchy_level: level,
        }
    }

    fn state() -> State {
        let mut state = State::new(Scope::All);
        update(
            &mut state,
            Msg::Sync(SyncEvent::Finished {
                snapshot: Box::new(JiraSnapshot {
                    me: Me {
                        account_id: "me".into(),
                        display_name: "Me".into(),
                    },
                    layout: layout(),
                    issues: vec![issue("KAN-1", "1", 0), issue("KAN-2", "1", 1)],
                    sprints: vec![],
                    backlog: None,
                    mr_links: Default::default(),
                }),
                at: Timestamp::UNIX_EPOCH,
            }),
        );
        state
    }

    fn key(state: &mut State, code: KeyCode, modifiers: KeyModifiers) -> Vec<Cmd> {
        update(state, Msg::Key(KeyEvent::new(code, modifiers)))
    }

    fn type_text(state: &mut State, text: &str) {
        for c in text.chars() {
            key(state, KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    fn with_types(state: &mut State) {
        let cmds = key(state, KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert!(
            matches!(cmds.as_slice(), [Cmd::FetchIssueTypes(p)] if p == "KAN"),
            "the board's project: {cmds:?}"
        );
        update(
            state,
            Msg::IssueTypes {
                project: "KAN".into(),
                result: Ok(vec![
                    kind("3", "Bug", 0),
                    kind("1", "Epic", 1),
                    kind("2", "Story", 0),
                    kind("5", "Sub-task", -1),
                ]),
            },
        );
    }

    fn form(state: &State) -> &CreateForm {
        match &state.modal {
            Some(Modal::Palette(palette)) => match &palette.stage {
                Stage::Create(form) => form,
                other => panic!("not creating: {other:?}"),
            },
            other => panic!("no palette: {other:?}"),
        }
    }

    #[test]
    fn each_issue_type_is_a_create_command_epics_first() {
        let mut state = state();
        with_types(&mut state);
        let titles: Vec<String> = results(&state, ">create")
            .into_iter()
            .filter(|e| e.kind == Kind::Command && e.title.starts_with("Create"))
            .map(|e| e.title)
            .collect();
        assert_eq!(
            titles,
            ["Create epic", "Create bug", "Create story"],
            "subtasks need a parent, so they are left out"
        );
    }

    #[test]
    fn a_typed_summary_fills_the_form_and_ctrl_s_creates() {
        let mut state = state();
        with_types(&mut state);
        type_text(&mut state, "bug Fix the export");
        let first = &results(&state, "bug Fix the export")[0];
        assert_eq!(
            (first.title.as_str(), first.text.as_str()),
            ("Create bug", "Fix the export")
        );
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(form(&state).summary.0.value(), "Fix the export");
        assert!(form(&state).assign_me);

        key(&mut state, KeyCode::Tab, KeyModifiers::NONE);
        type_text(&mut state, "Totals are **off**.");
        key(&mut state, KeyCode::Tab, KeyModifiers::NONE);
        type_text(&mut state, "billing, csv");
        let cmds = key(&mut state, KeyCode::Char('s'), KeyModifiers::CONTROL);
        let [Cmd::CreateIssue(create)] = cmds.as_slice() else {
            panic!("{cmds:?}");
        };
        assert_eq!(create.new.project_key, "KAN");
        assert_eq!(create.new.issue_type_id, "3");
        assert_eq!(create.new.summary, "Fix the export");
        assert_eq!(
            create.new.description_md.as_deref(),
            Some("Totals are **off**.")
        );
        assert_eq!(create.new.labels, ["billing", "csv"]);
        assert_eq!(create.new.assignee_account_id.as_deref(), Some("me"));
        assert_eq!(create.sprint, None, "no sprints on this board");
        assert_eq!(form(&state).status, Status::Sending);

        let cmds = update(
            &mut state,
            Msg::IssueCreated(Ok(Created {
                key: "KAN-3".into(),
                warning: None,
            })),
        );
        assert_eq!(state.modal, None);
        assert!(matches!(cmds.first(), Some(Cmd::Refresh)));
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::FetchIssue(k) if k.0 == "KAN-3")),
            "the new ticket opens: {cmds:?}"
        );
    }

    #[test]
    fn what_jira_needs_or_refuses_stays_in_the_form() {
        let mut state = state();
        with_types(&mut state);
        type_text(&mut state, ">create story");
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        let cmds = key(&mut state, KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert!(cmds.is_empty(), "no summary yet");
        assert!(matches!(form(&state).status, Status::Failed(_)));

        type_text(&mut state, "Spike");
        key(&mut state, KeyCode::Char('s'), KeyModifiers::CONTROL);
        update(
            &mut state,
            Msg::IssueCreated(Err(CreateFailure::NeedsJira(vec!["Team".into()]))),
        );
        assert_eq!(form(&state).status, Status::NeedsJira(vec!["Team".into()]));
        update(
            &mut state,
            Msg::IssueCreated(Err(CreateFailure::Failed("Jira refused".into()))),
        );
        assert_eq!(form(&state).status, Status::Failed("Jira refused".into()));
        key(&mut state, KeyCode::Esc, KeyModifiers::NONE);
        assert!(matches!(
            &state.modal,
            Some(Modal::Palette(p)) if p.stage == Stage::Results
        ));
    }
}
