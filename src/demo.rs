//! `kanso demo`: the TUI on made-up tickets and merge requests, for
//! screenshots and trying the keys. Nothing talks to Jira, GitLab or the
//! cache; commands that would are answered with canned data or a notice.

use std::collections::HashMap;

use color_eyre::eyre::Result;
use jiff::{Timestamp, ToSpan};
use tokio::sync::mpsc;

use crate::app::cmd::Cmd;
use crate::app::msg::{LaunchEvent, Msg, TermEvent};
use crate::app::state::{Loadable, Notice, State, View};
use crate::app::update::update;
use crate::claude::Intent;
use crate::claude::launch::LaunchSpec;
use crate::claude::prompt::PromptKind;
use crate::claude::tmux;
use crate::claude::transcript::Activity;
use crate::config::RepoConfig;
use crate::domain::mr::{FailedJob, ReviewThread, ThreadNote};
use crate::domain::{
    BoardLayout, ClaudeSession, ColumnDef, GitlabUser, Issue, Me, MergeRequest, MrDetail, MrId,
    MrState, OtherSession, Person, PipelineStatus, Scope, Sprint, Status, StatusCategory,
    Transition,
};
use crate::gitlab::GitlabSnapshot;
use crate::jira::JiraSnapshot;
use crate::term::embed::Embedded;
use crate::term::{input::InputTask, tui};
use crate::ui;

const PROJECT: &str = "shop/storefront";
const SPRINT: u64 = 42;
const BACKLOG: u64 = 40;

/// Its own tmux server, so the made-up sessions never mix with real ones.
const DEMO_SOCKET: &str = "kanso-demo";

/// Stands in for `claude` in the demo's sessions: a banner, then whatever
/// is typed echoes back.
const FAKE_CLAUDE: &str = r#"printf '\033[38;5;208m*\033[0m Welcome to \033[1mClaude Code\033[0m, kanso demo\n\n  \033[1m%s\033[0m: %s\n  cwd: %s\n\n' "$1" "$2" "$PWD"
printf 'This is a stand-in for claude. Type away; ctrl-] goes back to the sessions.\n\n> '
exec cat"#;

pub async fn run() -> Result<()> {
    if let Some(theme) = ui::theme::load_omarchy() {
        ui::theme::set(theme);
    }
    tmux::use_socket(DEMO_SOCKET);
    let tmux_config = std::env::temp_dir().join("kanso-demo-tmux.conf");
    tmux::write_config(&tmux_config)?;
    let mut state = state(Timestamp::now());

    let (tx, mut rx) = mpsc::unbounded_channel();
    let (mut terminal, _guard) = tui::init()?;
    let input = InputTask::start(tx.clone());
    let mut demo = Demo {
        tx,
        tmux_config,
        embedded: None,
        size: ui::claude::terminal_size(terminal.size()?),
    };
    let running: Vec<ClaudeSession> = state
        .sessions
        .iter()
        .filter(|s| s.tmux_target.is_some())
        .cloned()
        .collect();
    for session in running {
        if demo.start(&fake_spec(&session)).await.is_ok() {
            state.tmux_live.insert(session.session_id.clone());
        }
    }

    while !state.quit {
        if state.dirty {
            terminal.draw(|frame| {
                ui::view(frame, &state);
                ui::links::apply(frame.buffer_mut());
            })?;
            state.dirty = false;
            let size = ui::claude::terminal_size(terminal.size()?);
            if size != demo.size {
                demo.size = size;
                if let Some(embedded) = &mut demo.embedded {
                    embedded.resize(size);
                }
            }
        }
        let Some(msg) = rx.recv().await else { break };
        let mut queue = vec![msg];
        while let Some(msg) = queue.pop() {
            for cmd in update(&mut state, msg) {
                queue.extend(demo.answer(&mut state, cmd).await);
            }
        }
    }

    input.stop().await;
    demo.embedded = None;
    tmux::kill_server().await;
    Ok(())
}

struct Demo {
    tx: mpsc::UnboundedSender<Msg>,
    tmux_config: std::path::PathBuf,
    embedded: Option<Embedded>,
    size: (u16, u16),
}

impl Demo {
    async fn start(&self, spec: &LaunchSpec) -> Result<(), String> {
        tmux::start(&self.tmux_config, spec, &spec.session_id, self.size).await
    }

    async fn started(&self, spec: LaunchSpec) -> LaunchEvent {
        match self.start(&spec).await {
            Ok(()) => LaunchEvent::Started {
                key: spec.key,
                session_id: spec.session_id,
            },
            Err(err) => LaunchEvent::Failed(err),
        }
    }

    /// What the real executor would eventually send back for `cmd`.
    async fn answer(&mut self, state: &mut State, cmd: Cmd) -> Option<Msg> {
        match cmd {
            Cmd::Launch { task, intent, .. } if matches!(intent, Intent::Claude { .. }) => {
                let previous = match intent {
                    Intent::Claude { resume: true } => {
                        state.sessions.resumable(&task.key, task.kind).cloned()
                    }
                    _ => None,
                };
                let label = task.label.clone();
                let answer = |event| match task.stay {
                    true => Msg::LaunchStaying { label, event },
                    false => Msg::Launch(event),
                };
                if let Some(session) = previous.filter(|s| state.session_running(s)) {
                    return Some(answer(LaunchEvent::Running {
                        session_id: session.session_id,
                    }));
                }
                let now = Timestamp::now();
                let session = ClaudeSession {
                    key: task.key.clone(),
                    repo: "storefront".into(),
                    cwd: std::env::temp_dir(),
                    branch: None,
                    session_id: uuid::Uuid::new_v4().to_string(),
                    tmux_target: None,
                    created_at: now,
                    last_used_at: now,
                    kind: Some(task.kind),
                    label: task.label.clone(),
                    finished_at: None,
                };
                Some(answer(LaunchEvent::Ready {
                    spec: Box::new(fake_spec(&session)),
                    session: Box::new(session),
                    warnings: vec![],
                }))
            }
            Cmd::StartClaude(spec) => Some(Msg::Launch(self.started(*spec).await)),
            Cmd::StartClaudeStaying { label, spec } => Some(Msg::LaunchStaying {
                label,
                event: self.started(*spec).await,
            }),
            Cmd::ResumeClaude(session) => {
                Some(Msg::Launch(self.started(fake_spec(&session)).await))
            }
            Cmd::Attach(session_id) => {
                self.embedded = None;
                let event = match Embedded::attach(
                    &self.tmux_config,
                    &session_id,
                    self.size,
                    self.tx.clone(),
                ) {
                    Ok(embedded) => {
                        let screen = embedded.screen();
                        self.embedded = Some(embedded);
                        TermEvent::Attached { session_id, screen }
                    }
                    Err(error) => TermEvent::Failed { session_id, error },
                };
                Some(Msg::Terminal(event))
            }
            Cmd::Detach => {
                self.embedded = None;
                None
            }
            Cmd::StopClaude(session_id) => {
                if let Err(err) = tmux::stop(&self.tmux_config, &session_id).await {
                    return Some(Msg::Error(err));
                }
                None
            }
            Cmd::TermInput(bytes) => {
                if let Some(embedded) = &mut self.embedded {
                    embedded.write(&bytes);
                }
                None
            }
            cmd => answer(state, cmd),
        }
    }
}

/// A session of the demo's tmux server running the stand-in for `claude`.
fn fake_spec(session: &ClaudeSession) -> LaunchSpec {
    LaunchSpec {
        key: session.key.clone(),
        session_id: session.session_id.clone(),
        program: "sh".into(),
        args: vec![
            "-c".into(),
            FAKE_CLAUDE.into(),
            "sh".into(),
            session.label.clone(),
            session.doing().into(),
        ],
        cwd: std::env::temp_dir(),
        env: vec![],
    }
}

/// Answers that need nothing but the state.
pub fn answer(state: &mut State, cmd: Cmd) -> Option<Msg> {
    match cmd {
        // An empty config: every setting shows its default.
        Cmd::LoadSettings => Some(Msg::Settings(crate::app::msg::SettingsEvent::Loaded(Ok(
            vec![None; crate::config::settings::FIELDS.len()],
        )))),
        Cmd::FetchIssueTypes(project) => {
            let kind = |id: &str, name: &str, level: i32| crate::domain::issue::IssueType {
                id: id.into(),
                name: name.into(),
                subtask: level < 0,
                hierarchy_level: level,
            };
            Some(Msg::IssueTypes {
                project,
                result: Ok(vec![
                    kind("10000", "Epic", 1),
                    kind("10001", "Story", 0),
                    kind("10002", "Bug", 0),
                    kind("10003", "Task", 0),
                    kind("10004", "Sub-task", -1),
                ]),
            })
        }
        // A made-up ticket, put on the demo's board.
        Cmd::CreateIssue(create) => {
            let number = 200 + state.issues.len();
            let key = format!("SHOP-{number}");
            let mut new = state.issues.values().next()?.clone();
            new.key = key.as_str().into();
            new.summary = create.new.summary.clone();
            new.issue_type = create.type_name.clone();
            new.status = status("10");
            new.description_md = create.new.description_md.clone().unwrap_or_default();
            new.labels = create.new.labels.clone();
            new.url = format!("https://example.atlassian.net/browse/{key}");
            new.updated = Timestamp::now();
            new.assignee = create.new.assignee_account_id.as_ref().and_then(|_| {
                let me = state.me.as_ref()?;
                Some(crate::domain::Person {
                    account_id: me.account_id.clone(),
                    display_name: me.display_name.clone(),
                })
            });
            state.issues.insert(new.key.clone(), new);
            state.rebuild_board();
            Some(Msg::IssueCreated(Ok(crate::app::msg::Created {
                key,
                warning: None,
            })))
        }
        // The demo's own tickets stand in for what Jira lists.
        Cmd::FetchMatchValues { field, projects } => {
            Some(Msg::Settings(crate::app::msg::SettingsEvent::MatchValues {
                field,
                projects,
                result: Ok(vec![]),
            }))
        }
        // The demo's data is all there is.
        Cmd::PaletteSearch { query, .. } => Some(Msg::PaletteFound {
            query,
            tickets: Ok(vec![]),
            mrs: Ok(vec![]),
        }),
        Cmd::FetchTransitions { key, status } => {
            let current = state.issues.get(&key)?.status.id.clone();
            Some(Msg::Transitions {
                key,
                status,
                result: Ok(transitions(&current)),
            })
        }
        Cmd::Transition { key, to, .. } => Some(Msg::Transitioned {
            key,
            to,
            result: Ok(()),
        }),
        Cmd::FetchMrDetail(mr) => Some(Msg::MrDetail {
            id: mr.id.clone(),
            updated_at: mr.updated_at,
            result: Ok(mr_detail(&mr.id)),
        }),
        Cmd::FetchMerged(limit) => Some(Msg::Merged {
            limit,
            result: Ok((merged(Timestamp::now()), false)),
        }),
        Cmd::FetchComments { key, updated, .. } => Some(Msg::Comments {
            key,
            updated,
            result: Ok(Default::default()),
        }),
        Cmd::Assign { key, .. } => Some(Msg::Assigned {
            key,
            result: Ok(()),
        }),
        Cmd::MailList => Some(Msg::Mail(crate::app::msg::MailEvent::Listed(Ok(
            crate::domain::mail::MailList {
                messages: mail_messages(Timestamp::now()),
                at: Timestamp::now(),
            },
        )))),
        Cmd::MailThread { conversation, .. } => {
            let thread = mail_thread(Timestamp::now(), &conversation);
            Some(Msg::Mail(crate::app::msg::MailEvent::Thread {
                conversation,
                result: Ok(thread),
            }))
        }
        Cmd::MailChange {
            conversation,
            change,
            before,
        } => Some(Msg::Mail(crate::app::msg::MailEvent::Changed {
            conversation,
            change,
            before,
            result: Ok("Archive".into()),
        })),
        Cmd::SentryList => Some(Msg::Sentry(crate::app::msg::SentryEvent::Listed(Ok(
            crate::domain::sentry::SentryList {
                issues: sentry_issues(Timestamp::now()),
                at: Timestamp::now(),
            },
        )))),
        Cmd::SentryDetail(short_id) => {
            let issue = sentry_issues(Timestamp::now())
                .into_iter()
                .find(|i| i.short_id == short_id)?;
            let detail = sentry_detail(&issue);
            Some(Msg::Sentry(crate::app::msg::SentryEvent::Detail {
                short_id,
                result: Ok(Box::new((issue, detail))),
            }))
        }
        Cmd::IndexLocalSessions => Some(Msg::LocalSessions(std::sync::Arc::new(local_sessions(
            Timestamp::now(),
        )))),
        Cmd::GenerateSummary(_) => {
            let crate::app::state::Summary::On(on) = summary(Timestamp::now()) else {
                return None;
            };
            let mut written = on.shown?;
            written.at = Timestamp::now();
            Some(Msg::Summary(crate::app::msg::SummaryEvent::Done(Ok(
                Box::new(written),
            ))))
        }
        Cmd::OutlookRespond {
            id, rsvp, before, ..
        } => Some(Msg::Outlook(crate::app::msg::OutlookEvent::Responded {
            id,
            rsvp,
            before,
            result: Ok(()),
        })),
        Cmd::FindColleagues(query) => {
            let words = query.to_lowercase();
            let people = colleagues()
                .into_iter()
                .filter(|c| c.person.full().to_lowercase().contains(&words))
                .collect();
            Some(Msg::Outlook(crate::app::msg::OutlookEvent::Colleagues {
                query,
                result: Ok(people),
            }))
        }
        Cmd::FetchColleagueWeek { email, week_start } => {
            let result = Ok(colleague_week(Timestamp::now(), week_start, &email));
            Some(Msg::Outlook(crate::app::msg::OutlookEvent::ColleagueWeek {
                email,
                week_start,
                at: Timestamp::now(),
                result,
            }))
        }
        Cmd::OutlookFetch { week_start } => {
            Some(Msg::Outlook(crate::app::msg::OutlookEvent::Finished {
                events: outlook_week(Timestamp::now(), week_start),
                week_start,
                at: Timestamp::now(),
            }))
        }
        Cmd::SlackHistory(channel) => {
            // What the demo already shows, posts included, stays.
            let kept = match state.slack.on().and_then(|on| on.history.get(&channel)) {
                Some(Loadable::Ready(messages)) => Some(messages.clone()),
                _ => None,
            };
            Some(Msg::Slack(crate::app::msg::SlackEvent::History {
                result: Ok(kept.unwrap_or_else(|| slack_history(&channel, Timestamp::now()))),
                channel,
            }))
        }
        Cmd::SlackReplies { channel, thread } => {
            let on = state.slack.on()?;
            let kept = match on.threads.get(&(channel.clone(), thread.clone())) {
                Some(Loadable::Ready(messages)) => messages.clone(),
                _ => match on.history.get(&channel) {
                    Some(Loadable::Ready(messages)) => messages
                        .iter()
                        .find(|m| m.ts == thread)
                        .map(slack_thread)
                        .unwrap_or_default(),
                    _ => vec![],
                },
            };
            Some(Msg::Slack(crate::app::msg::SlackEvent::Replies {
                result: Ok(kept),
                channel,
                thread,
            }))
        }
        Cmd::SlackPost {
            channel,
            thread,
            text,
            edit: Some(ts),
        } => {
            if let Some(on) = state.slack.on_mut() {
                let lists = on.history.get_mut(&channel).into_iter().chain(
                    thread
                        .as_ref()
                        .and_then(|t| on.threads.get_mut(&(channel.clone(), t.clone()))),
                );
                for list in lists {
                    if let Loadable::Ready(messages) = list
                        && let Some(message) = messages.iter_mut().find(|m| m.ts == ts)
                    {
                        message.text = text.clone();
                        message.edited = true;
                    }
                }
            }
            Some(Msg::Slack(crate::app::msg::SlackEvent::Posted {
                channel,
                thread,
                edit: Some(ts.clone()),
                result: Ok(ts),
            }))
        }
        Cmd::SlackDelete {
            channel,
            thread,
            ts,
        } => Some(Msg::Slack(crate::app::msg::SlackEvent::Deleted {
            channel,
            thread,
            ts,
            result: Ok(()),
        })),
        Cmd::SlackPost {
            channel,
            thread,
            text,
            edit: None,
        } => {
            let ts = slack_ts(Timestamp::now());
            let message = |thread_ts: Option<String>| crate::domain::slack::Message {
                ts: ts.clone(),
                author: crate::domain::slack::Author::User("U0".into()),
                text: text.clone(),
                thread_ts,
                replies: 0,
                latest_reply: None,
                files: vec![],
                edited: false,
            };
            if let Some(on) = state.slack.on_mut() {
                match &thread {
                    None => {
                        if let Some(Loadable::Ready(messages)) = on.history.get_mut(&channel) {
                            messages.push(message(None));
                        }
                    }
                    Some(thread) => {
                        let key = (channel.clone(), thread.clone());
                        if let Some(Loadable::Ready(messages)) = on.threads.get_mut(&key) {
                            messages.push(message(Some(thread.clone())));
                        }
                        if let Some(Loadable::Ready(messages)) = on.history.get_mut(&channel)
                            && let Some(parent) = messages.iter_mut().find(|m| m.ts == *thread)
                        {
                            parent.thread_ts = Some(thread.clone());
                            parent.replies += 1;
                            parent.latest_reply = Some(ts.clone());
                        }
                    }
                }
            }
            Some(Msg::Slack(crate::app::msg::SlackEvent::Posted {
                channel,
                thread,
                edit: None,
                result: Ok(ts),
            }))
        }
        // A made-up picture: a gradient in the demo's own colors.
        Cmd::FetchSlackImage(url) => {
            let picture = image::RgbImage::from_fn(480, 270, |x, y| {
                image::Rgb([(40 + x / 4) as u8, (60 + y / 3) as u8, 160])
            });
            Some(Msg::Slack(crate::app::msg::SlackEvent::Image {
                url,
                result: Ok(crate::app::state::ImageData(std::sync::Arc::new(
                    image::DynamicImage::ImageRgb8(picture),
                ))),
            }))
        }
        Cmd::FetchMailImage(src) => {
            let picture = image::RgbImage::from_fn(480, 160, |x, y| {
                image::Rgb([(40 + x / 4) as u8, 110, (90 + y / 2) as u8])
            });
            Some(Msg::Mail(crate::app::msg::MailEvent::Image {
                src,
                result: Ok(crate::app::state::ImageData(std::sync::Arc::new(
                    image::DynamicImage::ImageRgb8(picture),
                ))),
            }))
        }
        Cmd::SlackCounts { .. } => {
            let activity = state
                .slack
                .on()
                .map(|on| on.activity.clone().into_iter().collect())
                .unwrap_or_default();
            Some(Msg::Slack(crate::app::msg::SlackEvent::Counts(Ok((
                activity,
                vec![],
            )))))
        }
        Cmd::SlackSend { item, to, .. } => Some(Msg::Slack(crate::app::msg::SlackEvent::Sent {
            item,
            to,
            result: Ok("https://example.slack.com/archives/C01/p1700000000000100".into()),
        })),
        Cmd::Launch { .. }
        | Cmd::StartChat(_)
        | Cmd::LoadPrompt(_)
        | Cmd::OpenUrl(_)
        | Cmd::OpenTermLink { .. }
        | Cmd::AddRepo(_)
        | Cmd::RemoveRepo(_)
        | Cmd::UpdateRepo { .. }
        | Cmd::Copy { .. }
        | Cmd::CopyLink { .. }
        | Cmd::WriteThread { .. } => {
            state.notice = Some(Notice::info("demo mode: nothing is started or opened"));
            state.modal = None;
            state.dirty = true;
            None
        }
        _ => None,
    }
}

pub fn state(now: Timestamp) -> State {
    let mut state = State::new(Scope::MineAndUnassigned);
    state.view = View::Dashboard;
    state.team = Some("Otter".into());
    state.backlog_name = Some("Otter Backlog".into());
    state.repos = vec![RepoConfig {
        name: "storefront".into(),
        path: "~/Code/storefront".into(),
        matches: Default::default(),
        default: true,
        strategy: None,
        post_worktree: vec![],
        aliases: vec![],
    }];

    update(
        &mut state,
        Msg::Sync(crate::app::msg::SyncEvent::Finished {
            snapshot: Box::new(jira(now)),
            at: now - 40.seconds(),
        }),
    );
    state.apply_gitlab(gitlab(now));
    state.gitlab.enabled = true;
    state.gitlab.sync.last_ok = Some(now - 12.seconds());
    state.slack = slack(now);
    state.outlook = outlook(now);
    state.sentry = sentry(now);
    state.mail = mail(now);
    state.summary = summary(now);
    state.notifications.sent = sent(now);
    state.notifications.seen = Some(now - 2.hours());

    let session = |key: &str, id: &str, kind, label: &str, used: jiff::Span, running: bool| {
        ClaudeSession {
            key: key.into(),
            repo: "storefront".into(),
            cwd: format!("~/Code/storefront-worktrees/{key}").into(),
            branch: Some(format!("{key}-work")),
            session_id: id.into(),
            // `run` starts the running ones on the demo's tmux server.
            tmux_target: running.then(|| id.to_owned()),
            created_at: now - used - 1.hours(),
            last_used_at: now - used,
            kind: Some(kind),
            label: label.into(),
            finished_at: None,
        }
    };
    let mr = |iid: u64| format!("{PROJECT}!{iid}");
    for s in [
        session(
            "SHOP-150",
            "5f0c1d2e-demo-ticket",
            PromptKind::Ticket,
            "SHOP-150 Retry failed card payments before cancelling the order",
            20.minutes(),
            true,
        ),
        session(
            &mr(476),
            "8a7b4c3d-demo-job",
            PromptKind::FailedJob,
            "job phpunit storefront!476",
            5.minutes(),
            true,
        ),
        session(
            &mr(488),
            "9e1f2a3b-demo-review",
            PromptKind::Review,
            "Brand and price filters on search !488",
            26.hours(),
            false,
        ),
        session(
            "SHOP-131",
            "4c5d6e7f-demo-old",
            PromptKind::Ticket,
            "SHOP-131 VAT is rounded per line instead of per invoice on credit notes",
            50.hours(),
            false,
        ),
    ] {
        state.sessions.insert(s);
    }
    let mut done = session(
        &mr(470),
        "1a2b3c4d-demo-done",
        PromptKind::Feedback,
        "storefront!470",
        30.hours(),
        false,
    );
    done.finished_at = Some(now - 28.hours());
    state.sessions.insert(done);
    state.claude.insert(
        "8a7b4c3d-demo-job".into(),
        Activity::Waiting {
            since: Some(now - 3.minutes()),
        },
    );
    state
        .claude
        .insert("5f0c1d2e-demo-ticket".into(), Activity::Working);
    // Made up too: the demo never lists the machine's real Claude sessions.
    state.other_sessions = vec![
        OtherSession {
            pid: 41_207,
            cwd: "~/Code/storefront-worktrees/SHOP-163".into(),
            session_id: Some("b2c3d4e5-demo-other".into()),
            branch: Some("SHOP-163-mobile-images".into()),
            ticket: Some("SHOP-163".into()),
            tty: Some("/dev/pts/7".into()),
            name: Some("SHOP-163 image sizes".into()),
            background: true,
            job: Some("7c2e9a41".into()),
        },
        OtherSession {
            pid: 52_918,
            cwd: "~/Code/dotfiles".into(),
            session_id: None,
            branch: Some("main".into()),
            ticket: None,
            tty: Some("/dev/pts/9".into()),
            name: None,
            background: false,
            job: None,
        },
    ];

    state.select(&"SHOP-142".into());
    state
}

fn status(id: &str) -> Status {
    let (name, category) = match id {
        "10" => ("To Do", StatusCategory::ToDo),
        "11" => ("In Progress", StatusCategory::InProgress),
        "12" => ("In Review", StatusCategory::InProgress),
        _ => ("Done", StatusCategory::Done),
    };
    Status {
        id: id.into(),
        name: name.into(),
        category,
    }
}

fn transitions(current: &str) -> Vec<Transition> {
    [
        ("21", "Back to To Do", "10"),
        ("31", "Start progress", "11"),
        ("41", "Ready for review", "12"),
        ("51", "Done", "13"),
    ]
    .into_iter()
    .filter(|(_, _, to)| *to != current)
    .map(|(id, name, to)| Transition {
        id: id.into(),
        name: name.into(),
        to: status(to),
        needs_input: false,
    })
    .collect()
}

fn person(name: &str) -> Person {
    Person {
        account_id: name.to_lowercase().replace(' ', "."),
        display_name: name.into(),
    }
}

const ME: &str = "Robin Vos";

struct Ticket {
    key: &'static str,
    summary: &'static str,
    status: &'static str,
    kind: &'static str,
    priority: &'static str,
    assignee: Option<&'static str>,
    labels: &'static [&'static str],
    backlog: bool,
    age_hours: i64,
}

const TICKETS: &[Ticket] = &[
    Ticket {
        key: "SHOP-150",
        summary: "Retry failed card payments before cancelling the order",
        status: "11",
        kind: "Story",
        priority: "High",
        assignee: Some(ME),
        labels: &["checkout", "payments"],
        backlog: false,
        age_hours: 1,
    },
    Ticket {
        key: "SHOP-131",
        summary: "VAT is rounded per line instead of per invoice on credit notes",
        status: "11",
        kind: "Bug",
        priority: "Highest",
        assignee: Some(ME),
        labels: &["billing"],
        backlog: false,
        age_hours: 5,
    },
    Ticket {
        key: "SHOP-142",
        summary: "Export invoices as CSV so finance can reconcile them",
        status: "12",
        kind: "Story",
        priority: "Medium",
        assignee: Some(ME),
        labels: &["billing", "finance"],
        backlog: false,
        age_hours: 2,
    },
    Ticket {
        key: "SHOP-155",
        summary: "Show stock per warehouse on the product page",
        status: "10",
        kind: "Story",
        priority: "Medium",
        assignee: Some(ME),
        labels: &["catalog"],
        backlog: false,
        age_hours: 26,
    },
    Ticket {
        key: "SHOP-158",
        summary: "Upgrade the payment provider SDK to v5",
        status: "10",
        kind: "Task",
        priority: "Low",
        assignee: Some(ME),
        labels: &["payments"],
        backlog: false,
        age_hours: 48,
    },
    Ticket {
        key: "SHOP-128",
        summary: "Send the order confirmation in the customer's language",
        status: "13",
        kind: "Story",
        priority: "Medium",
        assignee: Some(ME),
        labels: &["email"],
        backlog: false,
        age_hours: 30,
    },
    Ticket {
        key: "SHOP-136",
        summary: "Remember the last used delivery address",
        status: "13",
        kind: "Story",
        priority: "Low",
        assignee: Some(ME),
        labels: &["checkout"],
        backlog: false,
        age_hours: 70,
    },
    Ticket {
        key: "SHOP-147",
        summary: "Filter search results by brand and price range",
        status: "12",
        kind: "Story",
        priority: "Medium",
        assignee: Some("Lars Smit"),
        labels: &["search"],
        backlog: false,
        age_hours: 3,
    },
    Ticket {
        key: "SHOP-149",
        summary: "Coupon codes are case sensitive at checkout",
        status: "11",
        kind: "Bug",
        priority: "High",
        assignee: Some("Noor Bakker"),
        labels: &["checkout"],
        backlog: false,
        age_hours: 4,
    },
    Ticket {
        key: "SHOP-153",
        summary: "Lazy-load images below the fold on category pages",
        status: "12",
        kind: "Story",
        priority: "Medium",
        assignee: Some("Mila Peters"),
        labels: &["performance"],
        backlog: false,
        age_hours: 6,
    },
    Ticket {
        key: "SHOP-161",
        summary: "Abandoned cart email after 24 hours",
        status: "10",
        kind: "Story",
        priority: "Medium",
        assignee: None,
        labels: &["email"],
        backlog: false,
        age_hours: 20,
    },
    Ticket {
        key: "SHOP-163",
        summary: "Product images load at full size on mobile",
        status: "10",
        kind: "Bug",
        priority: "High",
        assignee: None,
        labels: &["performance"],
        backlog: false,
        age_hours: 8,
    },
    Ticket {
        key: "SHOP-170",
        summary: "Gift cards as a payment method",
        status: "10",
        kind: "Epic",
        priority: "Medium",
        assignee: None,
        labels: &["payments"],
        backlog: true,
        age_hours: 200,
    },
    Ticket {
        key: "SHOP-172",
        summary: "Wishlist shared by link",
        status: "10",
        kind: "Story",
        priority: "Low",
        assignee: None,
        labels: &[],
        backlog: true,
        age_hours: 300,
    },
];

const DESCRIPTION_142: &str = "\
Finance reconciles invoices against bank statements by hand. A CSV export of \
the invoice list saves them a day every month.

## Acceptance criteria

- **Export** button on the invoice overview, using the filters on screen
- Columns: number, date, customer, net, VAT, gross, paid on
- Amounts with a dot as decimal separator, no thousands separator
- Large exports (10k+ invoices) stream instead of loading everything at once

## Notes

The accounting package imports the same format, see the attached example.";

fn description(key: &str) -> String {
    match key {
        "SHOP-142" => DESCRIPTION_142.into(),
        "SHOP-150" => "When the card is declined with a soft decline code, retry once after \
                       a minute and again after an hour before cancelling.\n\n\
                       - only for soft declines\n- tell the customer by email after the last try"
            .into(),
        _ => String::new(),
    }
}

fn jira(now: Timestamp) -> JiraSnapshot {
    let sprint = Sprint {
        id: SPRINT,
        name: "Otter Sprint 42".into(),
    };
    let backlog = Sprint {
        id: BACKLOG,
        name: "Otter Backlog".into(),
    };
    let issues = TICKETS
        .iter()
        .enumerate()
        .map(|(rank, t)| Issue {
            key: t.key.into(),
            summary: t.summary.into(),
            status: status(t.status),
            issue_type: t.kind.into(),
            priority: Some(t.priority.into()),
            assignee: t.assignee.map(person),
            reporter: Some(person("Mila Peters")),
            labels: t.labels.iter().map(|l| (*l).into()).collect(),
            components: vec!["storefront".into()],
            description_md: description(t.key),
            updated: now - t.age_hours.hours(),
            url: format!("https://example.atlassian.net/browse/{}", t.key),
            rank: rank as u32,
            parent: None,
            image_attachments: std::collections::HashMap::new(),
            sprint: Some(if t.backlog {
                backlog.clone()
            } else {
                sprint.clone()
            }),
        })
        .collect();
    let column = |name: &str, id: &str| ColumnDef {
        name: name.into(),
        status_ids: vec![id.into()],
        status_names: vec![],
    };
    JiraSnapshot {
        me: Me {
            account_id: person(ME).account_id,
            display_name: ME.into(),
        },
        layout: BoardLayout {
            name: "Otter".into(),
            columns: vec![
                column("To Do", "10"),
                column("In Progress", "11"),
                column("In Review", "12"),
                column("Done", "13"),
            ],
        },
        issues,
        sprints: vec![
            sprint,
            Sprint {
                id: 43,
                name: "Birch Sprint 17".into(),
            },
        ],
        backlog: Some(backlog),
        mr_links: HashMap::new(),
    }
}

/// Made-up people and channels to send to, and one earlier send.
fn slack(now: Timestamp) -> crate::app::state::Slack {
    use crate::domain::slack::{
        Conversation, ConversationKind, Directory, Share, SlackUser, Target,
    };
    let users = [
        ME,
        "Mila Peters",
        "Lars Smit",
        "Noor Bakker",
        "Sanne de Wit",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, name)| SlackUser {
        id: format!("U{i}"),
        name: user(name).username,
        real_name: name.into(),
        display_name: String::new(),
        email: Some(format!("{}@example.com", user(name).username)),
    })
    .collect();
    let channel = |id: &str, name: &str, members| Conversation {
        id: id.into(),
        kind: ConversationKind::Channel { private: false },
        name: name.into(),
        members: Some(members),
    };
    let mut on = crate::app::state::SlackOn::new(crate::app::state::Loadable::Ready(Directory {
        team_url: "https://example.slack.com/".into(),
        team_id: "T1".into(),
        me: "U0".into(),
        users,
        conversations: vec![
            channel("C01", "otter-dev", 14),
            channel("C02", "storefront", 31),
            channel("C03", "releases", 52),
            Conversation {
                id: "D01".into(),
                kind: ConversationKind::Direct { user: "U1".into() },
                name: String::new(),
                members: None,
            },
            Conversation {
                id: "G01".into(),
                kind: ConversationKind::Group,
                name: "lars, noor, robin".into(),
                members: Some(3),
            },
            Conversation {
                id: "D02".into(),
                kind: ConversationKind::Direct { user: "U2".into() },
                name: String::new(),
                members: None,
            },
        ],
        fetched: Some(now),
    }));
    on.recents = vec![Target::Conversation("C01".into())];
    on.groups = vec![
        crate::config::SlackGroup {
            name: "Favorites".into(),
            conversations: vec!["@mila".into()],
        },
        crate::config::SlackGroup {
            name: "Dev Teams".into(),
            conversations: vec!["#otter-dev".into(), "#storefront".into()],
        },
    ];
    let ts = |minutes_ago: i64| slack_ts(now - minutes_ago.minutes());
    let activity = |latest: i64, read: i64, mentions| crate::domain::slack::Activity {
        last_read: Some(ts(read)),
        latest: Some(ts(latest)),
        mentions,
        unread: latest < read,
    };
    on.activity = HashMap::from([
        ("D01".to_owned(), activity(12, 40, 1)),
        ("D02".to_owned(), activity(300, 200, 0)),
        ("G01".to_owned(), activity(240, 240, 0)),
        ("C01".to_owned(), activity(25, 90, 0)),
        ("C02".to_owned(), activity(180, 180, 0)),
        ("C03".to_owned(), activity(1500, 1500, 0)),
    ]);
    on.shares = vec![Share {
        item: "SHOP-142".into(),
        to: "#otter-dev".into(),
        permalink: "https://example.slack.com/archives/C01/p1700000000000000".into(),
        at: now - 2.hours(),
    }];
    crate::app::state::Slack::On(Box::new(on))
}

/// A made-up week of meetings, so Alt+6 has something to show without M365.
/// Built around `now`, so the demo always opens on the current week.
#[cfg(test)]
pub fn mail_for_tests(now: Timestamp) -> crate::app::state::Mail {
    mail(now)
}

fn mail(now: Timestamp) -> crate::app::state::Mail {
    use crate::app::state::{Loadable, Mail, MailOn};
    let mut on = MailOn::new("robin@acme.example".into());
    let messages = mail_messages(now);
    let first = messages[0].conversation.clone();
    on.threads
        .insert(first.clone(), Loadable::Ready(mail_thread(now, &first)));
    on.messages = Loadable::Ready(messages);
    on.at = Some(now - 40.seconds());
    Mail::On(Box::new(on))
}

fn mail_person(name: &str, email: &str) -> crate::domain::mail::Address {
    crate::domain::mail::Address {
        name: name.into(),
        email: email.into(),
    }
}

/// Made-up mail: a conversation with a question, notifications, a flagged
/// invoice and a newsletter. Each with its text, for the thread.
fn mail_with_text(now: Timestamp) -> Vec<(crate::domain::mail::MailMessage, &'static str)> {
    use crate::domain::mail::MailMessage;
    let me = mail_person("Robin Vos", "robin@acme.example");
    let mila = mail_person("Mila Peters", "mila@acme.example");
    let lars = mail_person("Lars Smit", "lars@acme.example");
    let message = |uid: u32,
                   folder: &str,
                   conversation: &str,
                   from: &crate::domain::mail::Address,
                   to: &crate::domain::mail::Address,
                   subject: &str,
                   minutes: i64,
                   seen: bool| MailMessage {
        folder: folder.into(),
        uid,
        message_id: format!("{uid}@acme.example"),
        conversation: conversation.into(),
        subject: subject.into(),
        from: from.clone(),
        to: vec![to.clone()],
        cc: vec![],
        date: Some(now - (minutes * 60).seconds()),
        seen,
        flagged: false,
        answered: false,
        attachments: false,
        size: 4_000,
        links: vec![],
    };
    let mut invoice = message(
        208,
        "INBOX",
        "c-invoice",
        &lars,
        &me,
        "Invoice export for November",
        26 * 60,
        true,
    );
    invoice.flagged = true;
    invoice.attachments = true;
    vec![
        (
            message(
                214,
                "INBOX",
                "c-vat",
                &mila,
                &me,
                "RE: Credit notes and VAT rounding",
                12,
                false,
            ),
            "Thanks Robin, that explains it.\n\nOne more question: can the fix go out before Friday? Finance closes the quarter that day and would like the credit notes right before then.\n\nMila",
        ),
        (
            message(
                31,
                "Sent Items",
                "c-vat",
                &me,
                &mila,
                "RE: Credit notes and VAT rounding",
                95,
                true,
            ),
            "Hi Mila,\n\nThe VAT is rounded per line instead of per invoice; SHOP-131 fixes it and is in review.\n\nRobin",
        ),
        (
            message(
                205,
                "INBOX",
                "c-vat",
                &mila,
                &me,
                "Credit notes and VAT rounding",
                180,
                true,
            ),
            "Hi Robin,\n\nA customer's credit note is two cents off the invoice. Do you know why?\n\nMila",
        ),
        (
            message(
                213,
                "INBOX",
                "c-assign",
                &mail_person("Jira", "jira@acme.example"),
                &me,
                "[JIRA] Lars Smit assigned SHOP-152 to you",
                40,
                false,
            ),
            "Lars Smit assigned this work item to you: SHOP-152 Coupon codes are matched case-sensitively.",
        ),
        (
            message(
                211,
                "INBOX",
                "c-mr",
                &mail_person("GitLab", "gitlab@acme.example"),
                &me,
                "Re: storefront | Retry soft-declined card payments (!491)",
                75,
                true,
            ),
            "Lars Smit commented: The retry looks good, one question about the backoff.",
        ),
        (
            invoice,
            "Hi Robin,\n\nAttached is the November export. Can you check the totals?\n\nLars",
        ),
        (
            message(
                201,
                "INBOX",
                "c-digest",
                &mail_person("Tools Weekly", "news@tools.example"),
                &me,
                "This week: faster builds and a new editor theme",
                3 * 24 * 60,
                true,
            ),
            "The week's news in developer tools.",
        ),
    ]
}

/// A notification as Jira sends it: a layout table, a picture, links.
const JIRA_MAIL: &str = r#"<html><body>
<table><tr><td><img src="https://jira.acme.example/images/acme-logo.png" alt="Acme Jira"></td></tr>
<tr><td><p><b>Lars Smit</b> assigned this work item to you</p>
<p><a href="https://jira.acme.example/browse/SHOP-152">SHOP-152</a> Coupon codes are matched case-sensitively</p>
<table><tr><td>Status:</td><td>To Do</td></tr><tr><td>Priority:</td><td>High</td></tr></table>
<p><a href="https://jira.acme.example/browse/SHOP-152">View work item</a></p>
</td></tr>
<tr><td><img src="https://jira.acme.example/pixel.gif" width="1" height="1"></td></tr>
<tr><td><p>Get Jira notifications on your phone: <a href="https://jira.acme.example/mobile">download the app</a></p></td></tr>
</table></body></html>"#;

fn mail_messages(now: Timestamp) -> Vec<crate::domain::mail::MailMessage> {
    mail_with_text(now)
        .into_iter()
        .map(|(m, _)| m)
        .filter(|m| m.folder == "INBOX")
        .collect()
}

pub(crate) fn mail_thread(now: Timestamp, conversation: &str) -> crate::domain::mail::Thread {
    let mut thread: crate::domain::mail::Thread = mail_with_text(now)
        .into_iter()
        .filter(|(m, _)| m.conversation == conversation)
        .map(|(m, text)| {
            let html = (m.conversation == "c-assign").then(|| JIRA_MAIL.to_owned());
            (
                m,
                crate::domain::mail::MailBody {
                    html,
                    text: text.into(),
                    attachment_names: vec![],
                    ..Default::default()
                },
            )
        })
        .collect();
    thread.sort_by_key(|(m, _)| m.date);
    thread
}

#[cfg(test)]
pub fn sentry_for_tests(now: Timestamp) -> crate::app::state::Sentry {
    sentry(now)
}

fn sentry(now: Timestamp) -> crate::app::state::Sentry {
    use crate::app::state::{Loadable, Sentry, SentryOn};
    let mut on = SentryOn::new();
    let issues = sentry_issues(now);
    if let Some(first) = issues.first() {
        on.details.insert(
            first.short_id.clone(),
            Loadable::Ready(sentry_detail(first)),
        );
    }
    on.issues = Loadable::Ready(issues);
    on.at = Some(now - 50.seconds());
    Sentry::On(Box::new(on))
}

/// Made-up issues: one mentioned by a merge request (SHOP-150's), the rest
/// linked to nothing.
fn sentry_issues(now: Timestamp) -> Vec<crate::domain::sentry::SentryIssue> {
    let issue = |id: &str, short: &str, title: &str, culprit: &str, level: &str| {
        crate::domain::sentry::SentryIssue {
            id: id.into(),
            short_id: short.into(),
            title: title.into(),
            culprit: culprit.into(),
            project: "storefront".into(),
            level: level.into(),
            status: "unresolved".into(),
            substatus: Some("ongoing".into()),
            priority: Some("high".into()),
            count: 0,
            users: 0,
            first_seen: Some(now - (9 * 24).hours()),
            last_seen: Some(now - 4.minutes()),
            permalink: format!("https://sentry.example.com/organizations/acme/issues/{id}/"),
            assignee: None,
            unhandled: false,
            annotations: vec![],
        }
    };
    let mut charge = issue(
        "4512",
        "STOREFRONT-3K",
        "PaymentDeclined: card_declined (soft decline) was not retried",
        "App\\Payments\\ChargeCard::handle",
        "error",
    );
    charge.count = 1_284;
    charge.users = 312;
    charge.unhandled = true;
    charge.assignee = Some("Noor Bakker".into());
    let mut total = issue(
        "4498",
        "STOREFRONT-3F",
        "TypeError: Cannot read properties of undefined (reading 'total')",
        "checkout/summary",
        "error",
    );
    total.count = 87;
    total.users = 41;
    total.last_seen = Some(now - 2.hours());
    let mut export = issue(
        "4471",
        "STOREFRONT-2Z",
        "Slow DB Query: invoices export selects every column",
        "/admin/invoices/export",
        "warning",
    );
    export.count = 36_615;
    export.users = 18;
    export.last_seen = Some(now - 26.hours());
    let mut search = issue(
        "4402",
        "STOREFRONT-2M",
        "N+1 Query in search filters",
        "/search",
        "info",
    );
    search.count = 640;
    search.users = 220;
    search.last_seen = Some(now - 72.hours());
    vec![charge, total, export, search]
}

fn sentry_detail(
    issue: &crate::domain::sentry::SentryIssue,
) -> crate::domain::sentry::SentryDetail {
    use crate::domain::sentry::{SentryDetail, SentryException, SentryFrame};
    let frame =
        |file: &str, function: &str, line: u64, in_app: bool, code: Option<&str>| SentryFrame {
            file: file.into(),
            function: function.into(),
            line: Some(line),
            in_app,
            code: code.map(str::to_owned),
        };
    let (kind, value) = issue.title.split_once(": ").unwrap_or((&issue.title, ""));
    SentryDetail {
        event_id: "d3m0".into(),
        at: issue.last_seen,
        message: String::new(),
        release: Some("storefront@2.14.1".into()),
        environment: Some("production".into()),
        exceptions: vec![SentryException {
            kind: kind.into(),
            value: value.into(),
            handled: Some(!issue.unhandled),
            frames: vec![
                frame(
                    "/app/Payments/ChargeCard.php",
                    "App\\Payments\\ChargeCard::handle",
                    58,
                    true,
                    Some("throw PaymentDeclined::fromGateway($response);"),
                ),
                frame(
                    "/vendor/acme/gateway/src/Client.php",
                    "Acme\\Gateway\\Client::charge",
                    112,
                    false,
                    None,
                ),
                frame(
                    "/vendor/acme/gateway/src/Http.php",
                    "Acme\\Gateway\\Http::post",
                    40,
                    false,
                    None,
                ),
                frame(
                    "/app/Jobs/RenewSubscription.php",
                    "App\\Jobs\\RenewSubscription::handle",
                    31,
                    true,
                    Some("$this->charge->handle($subscription->order());"),
                ),
                frame(
                    "/vendor/laravel/framework/src/Queue/Worker.php",
                    "Worker::process",
                    410,
                    false,
                    None,
                ),
            ],
        }],
        tags: vec![
            ("environment".into(), "production".into()),
            ("release".into(), "storefront@2.14.1".into()),
            ("runtime".into(), "php 8.4".into()),
            ("transaction".into(), "App\\Jobs\\RenewSubscription".into()),
        ],
        request: None,
    }
}

/// Claude sessions on this PC that Kanso did not start, for the Claude
/// view's `/` search.
pub fn local_sessions(now: Timestamp) -> crate::domain::local_session::LocalSessions {
    use crate::domain::local_session::{Indexed, LocalSession, LocalSessions};

    let session =
        |id: &str, title: &str, cwd: &str, days: i64, prompts: &str, chat: &str| LocalSession {
            id: id.into(),
            cwd: Some(cwd.into()),
            ai_title: Some(title.into()),
            first_prompt: prompts.lines().next().map(str::to_owned),
            prompts: prompts.into(),
            chat: chat.into(),
            mtime: (now - (days * 24).hours()).as_second().unsigned_abs(),
            ..Default::default()
        };
    let sessions = vec![
        session(
            "3f1c9a20-5d1e-4b7a-9c2e-0a6b8d4e2f11",
            "Invoice export times out for large shops",
            "/home/robin/code/storefront",
            2,
            "the invoice export times out for shops with many orders\nstream the CSV instead",
            "The export builds the whole CSV in memory before sending it. Streaming it row by row keeps memory flat.",
        ),
        session(
            "8b27d4e6-1a9c-4f3e-b5d0-7e2c6a9f4b38",
            "Upgrade the payment client",
            "/home/robin/code/checkout",
            6,
            "upgrade the payment client to the new major version",
            "The new client renames refund to reverse; three call sites need it, and the webhook signature check moved.",
        ),
        session(
            "c45e8f12-7b3a-4d6c-8e1f-2a9b5c7d0e64",
            "Flaky search test",
            "/home/robin/code/storefront",
            19,
            "why does the brand filter test fail one in ten runs",
            "The test orders by relevance, and two products score the same; ordering by id as well makes it stable.",
        ),
    ];
    LocalSessions::new(
        sessions.into_iter().map(Indexed::new).collect(),
        std::collections::HashMap::from([(
            "8b27d4e6-1a9c-4f3e-b5d0-7e2c6a9f4b38".to_owned(),
            "8b27d4e6".to_owned(),
        )]),
    )
}

/// Notifications Kanso showed, newest first, for the Notifications view.
fn sent(now: Timestamp) -> Vec<crate::domain::notify::Sent> {
    use crate::domain::notify::{EventKind, Opens, Sent};

    let mr = |iid| crate::domain::MrId::new(PROJECT, iid);
    let entry = |id: &str, ago: jiff::Span, kind, title: &str, body: &str, opens| Sent {
        id: id.into(),
        at: now - ago,
        kind,
        title: title.into(),
        body: body.into(),
        urgent: kind == EventKind::PipelineFailed,
        opens,
        read: false,
    };
    vec![
        entry(
            "demo:claude",
            3.minutes(),
            EventKind::ClaudeDone,
            "Claude is done: job phpunit storefront!476",
            "Round VAT per invoice on credit notes",
            Opens::Claude {
                session: "8a7b4c3d-demo-job".into(),
                ticket: crate::domain::IssueKey(mr(476).0),
            },
        ),
        entry(
            "demo:approved",
            48.minutes(),
            EventKind::MrApproved,
            "Approved: storefront!482",
            "Mila Peters approved Export invoices as CSV",
            Opens::Mr(mr(482)),
        ),
        entry(
            "demo:pipeline",
            70.minutes(),
            EventKind::PipelineFailed,
            "Pipeline failed: storefront!476",
            "Round VAT per invoice on credit notes",
            Opens::Mr(mr(476)),
        ),
        entry(
            "demo:meeting",
            125.minutes(),
            EventKind::Meeting,
            "Daily standup",
            "in 5 min, 10:00 - 10:15, Microsoft Teams Meeting",
            Opens::Meeting("e3".into()),
        ),
        entry(
            "demo:review",
            3.hours(),
            EventKind::ReviewRequested,
            "Review requested: storefront!488",
            "Brand and price filters on search by Lars Smit",
            Opens::Mr(mr(488)),
        ),
        entry(
            "demo:assigned",
            26.hours(),
            EventKind::AssignedToMe,
            "Assigned to you: SHOP-142",
            "Export invoices as CSV for the accountant",
            Opens::Ticket("SHOP-142".into()),
        ),
    ]
}

fn summary(now: Timestamp) -> crate::app::state::Summary {
    use crate::app::state::{Summary, SummaryOn};
    use crate::domain::summary::{DailySummary, Focus, Kind, MeetingNote, Priority};
    use jiff::tz::TimeZone;

    let focus = |priority, kind, title: &str, why: &str, refs: &[&str]| Focus {
        priority,
        kind: Some(kind),
        title: title.into(),
        why: why.into(),
        refs: refs.iter().map(|r| (*r).to_owned()).collect(),
    };
    let summary = DailySummary {
        day: now.to_zoned_datetime(TimeZone::system()).date(),
        at: now - 2.hours(),
        model: "claude-opus-5-5".into(),
        headline: "A review-heavy morning: unblock Robin's export first, then get the \
            card payment retry ready before the design review at 13:00."
            .into(),
        focus: vec![
            focus(
                Priority::High,
                Kind::Review,
                "Review the invoice export",
                "Robin is waiting on you and it ships this sprint",
                &["shop/storefront!482", "SHOP-142"],
            ),
            focus(
                Priority::High,
                Kind::Mr,
                "Fix the failing pipeline on the payment retry",
                "phpunit fails, which blocks your own merge request",
                &["shop/storefront!476", "SHOP-150"],
            ),
            focus(
                Priority::Medium,
                Kind::Slack,
                "Answer Mila about the search filters",
                "She asked in #storefront before the design review",
                &["#storefront", "13:00"],
            ),
            focus(
                Priority::Low,
                Kind::Dev,
                "Pick up the coupon edge cases",
                "Next in the sprint once the above are done",
                &["SHOP-131"],
            ),
            focus(
                Priority::Low,
                Kind::Mail,
                "Check the totals of the November export",
                "Lars asked by mail and flagged it",
                &["Lars Smit"],
            ),
        ],
        meetings: vec![
            MeetingNote {
                time: "10:00 - 10:15".into(),
                title: "Daily standup".into(),
                note: String::new(),
            },
            MeetingNote {
                time: "13:00 - 14:00".into(),
                title: "Design review: search filters".into(),
                note: "Bring the filter mock-ups and Mila's questions".into(),
            },
        ],
        later: vec![
            "The newsletter mails".into(),
            "Ignored dependency updates".into(),
        ],
    };
    Summary::On(Box::new(SummaryOn {
        shown: Some(summary),
        ..Default::default()
    }))
}

#[cfg(test)]
pub fn outlook_for_tests(now: Timestamp) -> crate::app::state::Outlook {
    outlook(now)
}

fn outlook(now: Timestamp) -> crate::app::state::Outlook {
    use crate::app::state::{Loadable, Outlook, OutlookOn};
    use crate::domain::outlook::OutlookWeek;
    use jiff::tz::TimeZone;

    let monday =
        crate::outlook::Window::week_of(now.to_zoned_datetime(TimeZone::system()).date()).start;
    let mut on = OutlookOn::new(monday);
    on.me = Some("robin@acme.example".into());
    on.weeks.insert(
        monday,
        Loadable::Ready(OutlookWeek {
            start: monday,
            events: outlook_week(now, monday),
            at: now,
        }),
    );
    Outlook::On(Box::new(on))
}

/// The demo's events for the week starting on `monday`, so navigating to any
/// week shows the same made-up agenda rather than an empty one.
fn outlook_week(
    now: Timestamp,
    monday: jiff::civil::Date,
) -> Vec<crate::domain::outlook::CalendarEvent> {
    use crate::domain::outlook::{CalendarEvent, ShowAs};
    use jiff::civil::Date;
    use jiff::tz::TimeZone;

    let tz = TimeZone::system();
    let day = |offset: i64| crate::outlook::shift_days(monday, offset);
    let at = |date: Date, h: i8, m: i8| {
        date.at(h, m, 0, 0)
            .to_zoned_datetime(tz.clone())
            // A DST gap would reject the wall time; these demo times miss it.
            .unwrap_or_else(|_| now.to_zoned_datetime(tz.clone()))
    };
    let meeting = |id: &str, subject: &str, start, end, status, online: bool| CalendarEvent {
        id: id.into(),
        subject: subject.into(),
        start,
        end,
        all_day: false,
        location: online.then(|| "Microsoft Teams Meeting".to_owned()),
        status,
        cancelled: false,
        online_join_url: online
            .then(|| "https://teams.microsoft.com/l/meetup-join/demo".to_owned()),
        body: String::new(),
        web_link: Some("https://outlook.office365.com/calendar/demo".into()),
        meeting: Default::default(),
    };

    vec![
        meeting(
            "e1",
            "Sprint planning",
            at(day(0), 10, 0),
            at(day(0), 11, 0),
            ShowAs::Busy,
            true,
        ),
        CalendarEvent {
            location: Some("Koffiecorner".into()),
            ..meeting(
                "e2",
                "1:1 with Mila",
                at(day(0), 15, 0),
                at(day(0), 15, 30),
                ShowAs::Busy,
                false,
            )
        },
        meeting(
            "e3",
            "Daily standup",
            at(day(1), 9, 15),
            at(day(1), 9, 45),
            ShowAs::Busy,
            true,
        ),
        meeting(
            "e7",
            "Daily standup",
            at(day(3), 9, 15),
            at(day(3), 9, 45),
            ShowAs::Busy,
            true,
        ),
        meeting(
            "e8",
            "Daily standup",
            at(day(4), 9, 15),
            at(day(4), 9, 45),
            ShowAs::Busy,
            true,
        ),
        meeting(
            "e9",
            "Lunch talk: async Rust",
            at(day(1), 12, 0),
            at(day(1), 13, 0),
            ShowAs::Free,
            true,
        ),
        CalendarEvent {
            location: Some("Room Delta".into()),
            ..meeting(
                "e10",
                "Backlog refinement",
                at(day(1), 14, 0),
                at(day(1), 15, 30),
                ShowAs::Busy,
                false,
            )
        },
        CalendarEvent {
            cancelled: true,
            ..meeting(
                "e11",
                "Architecture sync",
                at(day(3), 10, 0),
                at(day(3), 11, 0),
                ShowAs::Busy,
                true,
            )
        },
        CalendarEvent {
            location: Some("Room Delta".into()),
            ..meeting(
                "e12",
                "Pairing: checkout flow",
                at(day(3), 13, 30),
                at(day(3), 15, 0),
                ShowAs::Busy,
                false,
            )
        },
        meeting(
            "e13",
            "Sprint demo and retro",
            at(day(4), 11, 0),
            at(day(4), 12, 30),
            ShowAs::Busy,
            true,
        ),
        CalendarEvent {
            all_day: true,
            ..meeting(
                "e4",
                "Day off",
                at(day(2), 0, 0),
                at(day(3), 0, 0),
                ShowAs::OutOfOffice,
                false,
            )
        },
        meeting(
            "e5",
            "Design review: search filters",
            at(day(3), 13, 0),
            at(day(3), 14, 0),
            ShowAs::Tentative,
            true,
        ),
        CalendarEvent {
            location: Some("Server room".into()),
            ..meeting(
                "e6",
                "Release storefront",
                at(day(4), 16, 0),
                at(day(4), 16, 30),
                ShowAs::Free,
                false,
            )
        },
    ]
    .into_iter()
    .map(with_people)
    .collect()
}

/// Who the demo's meetings are with, and how they answered: Robin organizes
/// the planning, Mila the 1:1, Lars the rest; the review is not answered yet.
fn with_people(
    mut event: crate::domain::outlook::CalendarEvent,
) -> crate::domain::outlook::CalendarEvent {
    use crate::domain::outlook::{Attendee, ItemRef, Meeting, Response};
    let person = |name: &str, email: &str| crate::domain::mail::Address {
        name: name.into(),
        email: email.into(),
    };
    let attendee = |name: &str, email: &str, response| Attendee {
        person: person(name, email),
        required: true,
        response,
    };
    let robin = ("Robin Vos", "robin@acme.example");
    let mila = ("Mila Peters", "mila@acme.example");
    let lars = ("Lars Smit", "lars@acme.example");
    let (organizer, response, others) = match event.id.as_str() {
        "e1" => (
            robin,
            Response::Organizer,
            vec![(mila, Response::Accepted), (lars, Response::Tentative)],
        ),
        "e2" => (mila, Response::Accepted, vec![]),
        "e5" => (
            lars,
            Response::NotResponded,
            vec![(mila, Response::Accepted)],
        ),
        "e4" => (robin, Response::Organizer, vec![]),
        _ => (lars, Response::Accepted, vec![(mila, Response::Accepted)]),
    };
    let mut attendees = vec![attendee(organizer.0, organizer.1, Response::Organizer)];
    if organizer != robin {
        attendees.push(attendee(robin.0, robin.1, response));
    }
    attendees.extend(others.into_iter().map(|((n, e), r)| attendee(n, e, r)));
    event.meeting = Meeting {
        organizer: Some(person(organizer.0, organizer.1)),
        attendees,
        response,
        recurring: event.subject == "Daily standup",
        item: Some(ItemRef {
            id: event.id.clone(),
            change_key: "1".into(),
        }),
        uid: Some(event.id.clone()),
    };
    event
}

fn colleagues() -> Vec<crate::domain::outlook::Colleague> {
    [
        ("Mila Peters", "mila@acme.example", "Product Owner, Shop"),
        ("Lars Smit", "lars@acme.example", "Engineer, Shop"),
        ("Sam de Wit", "sam@acme.example", "Designer, Brand"),
    ]
    .into_iter()
    .map(|(name, email, about)| crate::domain::outlook::Colleague {
        person: crate::domain::mail::Address {
            name: name.into(),
            email: email.into(),
        },
        about: about.into(),
    })
    .collect()
}

/// Mila shares her calendar, with the meetings Robin is in too and one of
/// her own; the others share only when they are busy.
fn colleague_week(
    now: Timestamp,
    monday: jiff::civil::Date,
    email: &str,
) -> (
    Vec<crate::domain::outlook::CalendarEvent>,
    crate::domain::outlook::Sharing,
) {
    use crate::domain::outlook::{Meeting, Response, Sharing};
    let full = email == "mila@acme.example";
    let mut events = outlook_week(now, monday);
    events.retain(|e| {
        e.meeting
            .attendees
            .iter()
            .any(|a| a.person.email == "mila@acme.example")
    });
    for event in &mut events {
        event.id = format!("{email}:{}", event.id);
        event.meeting.item = None;
        event.meeting.response = match event.subject.as_str() {
            "1:1 with Mila" => Response::Organizer,
            _ => Response::Accepted,
        };
        if event.subject == "Backlog refinement" {
            event.subject = "Roadmap with sales".into();
            event.online_join_url = Some("https://teams.microsoft.com/l/meetup-join/demo".into());
            event.meeting.uid = Some("roadmap".into());
            event
                .meeting
                .attendees
                .retain(|a| a.person.email != "robin@acme.example");
        }
        if !full {
            event.subject = "Busy".into();
            event.location = None;
            event.online_join_url = None;
            event.web_link = None;
            event.meeting = Meeting::default();
        }
    }
    let sharing = if full {
        Sharing::Full
    } else {
        Sharing::FreeBusy
    };
    (events, sharing)
}

fn slack_ts(at: Timestamp) -> String {
    format!("{}.{:06}", at.as_second(), at.subsec_microsecond())
}

/// A message `minutes_ago` by user `U{who}`.
fn slack_message(
    minutes_ago: i64,
    who: u8,
    text: &str,
    now: Timestamp,
) -> crate::domain::slack::Message {
    crate::domain::slack::Message {
        ts: slack_ts(now - minutes_ago.minutes()),
        author: crate::domain::slack::Author::User(format!("U{who}")),
        text: text.into(),
        thread_ts: None,
        replies: 0,
        latest_reply: None,
        files: vec![],
        edited: false,
    }
}

/// The latest messages of a made-up conversation.
fn slack_history(channel: &str, now: Timestamp) -> Vec<crate::domain::slack::Message> {
    let m = |minutes_ago, who, text: &str| slack_message(minutes_ago, who, text, now);
    match channel {
        "D01" => vec![
            m(55, 0, "Morning! I picked up SHOP-142, the CSV export."),
            m(
                40,
                1,
                "Nice. Finance asked whether the export can include *credit notes* too.",
            ),
            m(
                12,
                1,
                "<@U0> could you look at <https://gitlab.example.com/shop/storefront/-/merge_requests/476|!476> today? The VAT rounding blocks the release :pray:",
            ),
        ],
        "G01" => vec![m(250, 3, "Lunch at 12:30?"), m(240, 2, "I'm in")],
        "D02" => vec![
            m(320, 2, "Pipeline on main is green again"),
            m(300, 0, "Thanks for fixing it :tada:"),
        ],
        "C01" => {
            let mut thread = m(
                95,
                3,
                "Heads up: card payments with a soft decline are retried once since SHOP-150. Anything I missed?",
            );
            thread.thread_ts = Some(thread.ts.clone());
            thread.replies = 2;
            thread.latest_reply = Some(slack_ts(now - 60.minutes()));
            vec![
                m(130, 4, "Who owns the storefront deploy this week?"),
                {
                    let mut shot = m(128, 4, "The new checkout, before it goes out:");
                    shot.files = vec![crate::domain::slack::File {
                        name: "checkout.png".into(),
                        url: Some("https://files.slack.com/demo/checkout.png".into()),
                        image: true,
                        permalink: None,
                    }];
                    shot
                },
                m(125, 0, "I do, ping me"),
                thread,
                m(
                    25,
                    2,
                    "Reviewing shop/storefront!482 now. Two things in the `InvoiceExporter`:
```fn rows(&self) -> Vec<Row>```
should stream, and the header is not localized.",
                ),
            ]
        }
        "C02" => vec![m(180, 4, "New banner is live on the storefront :rocket:")],
        "C03" => vec![m(
            1500,
            3,
            "*Release 2026.48* is out: VAT fixes, faster search.",
        )],
        _ => vec![],
    }
}

/// A thread: its first message, then made-up replies when it has any.
fn slack_thread(parent: &crate::domain::slack::Message) -> Vec<crate::domain::slack::Message> {
    let now = Timestamp::now();
    let thread = parent.thread().to_owned();
    let reply = |minutes_ago, who, text: &str| {
        let mut message = slack_message(minutes_ago, who, text, now);
        message.thread_ts = Some(thread.clone());
        message
    };
    let mut messages = vec![parent.clone()];
    if parent.is_thread() {
        messages.push(reply(80, 2, "Do we log the retry? Support will ask."));
        messages.push(reply(
            60,
            3,
            "Yes, as `payment.retried` with the decline code.",
        ));
    }
    messages
}

fn user(name: &str) -> GitlabUser {
    GitlabUser {
        username: name.split(' ').next().unwrap_or(name).to_lowercase(),
        name: name.into(),
    }
}

fn mr(iid: u64, branch: &str, title: &str, author: &str, now: Timestamp) -> MergeRequest {
    MergeRequest {
        id: MrId::new(PROJECT, iid),
        project: PROJECT.into(),
        iid,
        title: title.into(),
        source_branch: branch.into(),
        state: MrState::Opened,
        draft: false,
        pipeline: Some(PipelineStatus::Success),
        approved: false,
        approvals_left: 1,
        approved_by: vec![],
        unresolved_threads: 0,
        conflicts: false,
        merge_status: "mergeable".into(),
        author: user(author),
        reviewers: vec![],
        assignees: vec![],
        reviewer_ids: vec![],
        assignee_ids: vec![],
        web_url: format!("https://gitlab.example.com/{PROJECT}/-/merge_requests/{iid}"),
        pipeline_id: Some(format!("{}", 90_000 + iid)),
        updated_at: now - (500 - iid as i64).minutes(),
        merged_at: None,
        mentions: vec![],
        sentry_refs: vec![],
        authored_by_me: author == ME,
        review_requested: author != ME,
        partial: false,
        my_review: crate::domain::MyReview::Open,
    }
}

fn gitlab(now: Timestamp) -> GitlabSnapshot {
    let mut export = mr(
        482,
        "SHOP-142-csv-export",
        "Export invoices as CSV",
        ME,
        now,
    );
    export.approved_by = vec!["lars".into()];
    export.approvals_left = 1;
    export.unresolved_threads = 2;
    export.reviewers = vec![user("Lars Smit"), user("Noor Bakker")];

    let mut retry = mr(
        491,
        "SHOP-150-retry-failed-payments",
        "Retry soft-declined card payments",
        ME,
        now,
    );
    retry.draft = true;
    retry.pipeline = Some(PipelineStatus::Running);
    retry.sentry_refs = vec!["STOREFRONT-3K".into()];

    let mut vat = mr(
        476,
        "SHOP-131-vat-rounding",
        "Round VAT per invoice on credit notes",
        ME,
        now,
    );
    vat.pipeline = Some(PipelineStatus::Failed);
    vat.unresolved_threads = 1;

    let mut confirmation = mr(
        470,
        "SHOP-128-localized-confirmation",
        "Localize the order confirmation email",
        ME,
        now,
    );
    confirmation.state = MrState::Merged;
    confirmation.merged_at = Some(now - 26.hours());

    let mut search = mr(
        488,
        "SHOP-147-search-filters",
        "Brand and price filters on search",
        "Lars Smit",
        now,
    );
    search.approvals_left = 2;

    let mut coupons = mr(
        490,
        "SHOP-149-coupon-case",
        "Match coupon codes case-insensitively",
        "Noor Bakker",
        now,
    );
    coupons.pipeline = Some(PipelineStatus::Pending);
    coupons.conflicts = true;
    coupons.unresolved_threads = 2;
    coupons.my_review = crate::domain::MyReview::ChangesRequested;

    let mut sitemap = mr(
        485,
        "SHOP-145-sitemap",
        "Sitemap for category pages",
        "Lars Smit",
        now,
    );
    sitemap.approved_by = vec!["robin".into()];
    sitemap.approvals_left = 0;
    sitemap.approved = true;

    let mut lazy = mr(
        489,
        "SHOP-153-lazy-images",
        "Lazy-load category page images",
        "Mila Peters",
        now,
    );
    lazy.review_requested = false;

    export.assignees = vec![user(ME)];
    GitlabSnapshot {
        me: user(ME),
        me_id: Some(1),
        mrs: vec![
            export,
            retry,
            vat,
            confirmation,
            search,
            coupons,
            sitemap,
            lazy,
        ],
        warnings: vec![],
    }
}

/// My merged merge requests, newest first.
fn merged(now: Timestamp) -> Vec<MergeRequest> {
    [
        (
            470,
            "SHOP-128-localized-confirmation",
            "Localize the order confirmation email",
            26,
        ),
        (
            466,
            "SHOP-136-last-address",
            "Remember the last used delivery address",
            70,
        ),
        (
            461,
            "SHOP-122-accounting-export",
            "Send orders to the accounting API",
            120,
        ),
    ]
    .into_iter()
    .map(|(iid, branch, title, hours)| {
        let mut mr = mr(iid, branch, title, ME, now);
        mr.state = MrState::Merged;
        mr.approved = true;
        mr.approvals_left = 0;
        mr.approved_by = vec!["lars".into()];
        mr.merged_at = Some(now - hours.hours());
        mr
    })
    .collect()
}

fn thread(id: &str, author: &str, location: Option<&str>, body: &str, hours: i64) -> ReviewThread {
    ReviewThread {
        id: id.into(),
        author: author.into(),
        location: location.map(Into::into),
        body: body.into(),
        created_at: Some(Timestamp::now() - hours.hours()),
        replies: vec![],
    }
}

fn mr_detail(id: &MrId) -> MrDetail {
    match id.0.rsplit_once('!').map(|(_, iid)| iid) {
        Some("482") => MrDetail {
            description: "Adds an **Export** button to the invoice overview that streams the \
                          filtered invoices as CSV.\n\nCloses SHOP-142."
                .into(),
            threads: vec![
                ReviewThread {
                    replies: vec![ThreadNote {
                        author: ME.into(),
                        body: "Good point, I'll switch to a lazy collection.".into(),
                        created_at: Some(Timestamp::now() - 1.hours()),
                    }],
                    ..thread(
                        "d1",
                        "Lars Smit",
                        Some("app/Invoices/CsvExport.php:41"),
                        "This loads every invoice into memory; can we chunk the query?",
                        3,
                    )
                },
                thread(
                    "d2",
                    "Noor Bakker",
                    None,
                    "Could the filename include the date range?",
                    2,
                ),
            ],
            failed_jobs: vec![],
        },
        Some("476") => MrDetail {
            description: "Credit notes now round VAT once per invoice, like invoices do.".into(),
            threads: vec![thread(
                "d3",
                "Mila Peters",
                Some("app/Billing/CreditNote.php:88"),
                "Is this also used for the PDF totals?",
                5,
            )],
            failed_jobs: vec![FailedJob {
                id: None,
                name: "phpunit".into(),
                stage: "test".into(),
                web_url: None,
            }],
        },
        _ => MrDetail::default(),
    }
}
