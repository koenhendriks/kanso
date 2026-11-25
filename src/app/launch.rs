//! Update logic for opening a ticket in a worktree and/or Claude Code.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tui_input::Input;

use super::cmd::Cmd;
use super::keymap::ModalAction;
use super::msg::LaunchEvent;
use super::state::{LaunchProgress, Modal, Notice, State, TextField};
use crate::claude::Intent;
use crate::config::{RepoConfig, RepoMatch};
use crate::domain::IssueKey;
use crate::domain::repo::candidates;
use crate::paths::{check_repo_dir, complete_dir, repo_name};
use crate::ui;

pub fn start(state: &mut State, intent: Intent) -> Vec<Cmd> {
    let Some(key) = state.board.selected_key().cloned() else {
        return vec![];
    };
    if matches!(intent, Intent::Claude { .. }) && state.sessions.contains_key(&key) {
        state.modal = Some(Modal::ResumeOrNew { key });
        return vec![];
    }
    choose_repo(state, key, intent)
}

fn choose_repo(state: &mut State, key: IssueKey, intent: Intent) -> Vec<Cmd> {
    if state.repos.is_empty() {
        state.modal = Some(Modal::AddRepo {
            key,
            input: TextField::default(),
            error: None,
            intent,
        });
        return vec![];
    }
    // A ticket that was opened before keeps its repo.
    if let Some(session) = state.sessions.get(&key)
        && state.repos.iter().any(|r| r.name == session.repo)
    {
        let repo = session.repo.clone();
        return launch(state, key, repo, intent);
    }
    let Some(issue) = state.issues.get(&key) else {
        return vec![];
    };
    let options = candidates(issue, &state.repos);
    if let [only] = options.as_slice() {
        let repo = state.repos[*only].name.clone();
        return launch(state, key, repo, intent);
    }
    state.modal = Some(Modal::PickRepo {
        key,
        options,
        cursor: 0,
        intent,
    });
    vec![]
}

fn launch(state: &mut State, key: IssueKey, repo: String, intent: Intent) -> Vec<Cmd> {
    let Some(issue) = state.issues.get(&key).cloned() else {
        return vec![];
    };
    let verb = match intent {
        Intent::Claude { resume: true } => "Resuming Claude for",
        Intent::Claude { resume: false } => "Starting Claude for",
        Intent::WorktreeOnly => "Preparing a worktree for",
    };
    state.modal = Some(Modal::Launch(LaunchProgress {
        title: format!("{verb} {key} in {repo}"),
        lines: vec![],
        error: None,
    }));
    let previous = match intent {
        Intent::Claude { resume: true } => state.sessions.get(&key).cloned().map(Box::new),
        _ => None,
    };
    let mrs = state.linked_mrs(&key).into_iter().cloned().collect();
    vec![Cmd::Launch {
        issue: Box::new(issue),
        repo,
        intent,
        previous,
        mrs,
    }]
}

/// Text entry for the "which repo?" prompt shown when no repos are configured.
pub fn add_repo_key(state: &mut State, key: KeyEvent) -> Vec<Cmd> {
    let Some(Modal::AddRepo {
        key: issue_key,
        input,
        error,
        intent,
    }) = &mut state.modal
    else {
        return vec![];
    };
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    match key.code {
        KeyCode::Esc => state.modal = None,
        _ if ctrl_c => state.modal = None,
        KeyCode::Tab => {
            if let Some(completed) = complete_dir(input.0.value()) {
                input.0 = Input::new(completed);
            }
        }
        KeyCode::Enter => {
            let typed = input.0.value().trim().trim_end_matches('/').to_owned();
            match check_repo_dir(&typed) {
                Err(err) => *error = Some(err),
                Ok(path) => {
                    let (issue_key, intent) = (issue_key.clone(), *intent);
                    let existing: Vec<String> =
                        state.repos.iter().map(|r| r.name.clone()).collect();
                    let repo = RepoConfig {
                        name: repo_name(&path, &existing),
                        path: typed,
                        matches: RepoMatch::default(),
                        default: true,
                        strategy: None,
                        post_worktree: vec![],
                    };
                    let name = repo.name.clone();
                    state.repos.push(repo.clone());
                    // AddRepo must run before Launch, which looks the repo up by name.
                    let mut cmds = vec![Cmd::AddRepo(Box::new(repo))];
                    cmds.extend(launch(state, issue_key, name, intent));
                    return cmds;
                }
            }
        }
        _ => {
            if let Some(request) = ui::input::request(key) {
                input.0.handle(request);
                *error = None;
            }
        }
    }
    vec![]
}

pub fn modal_key(state: &mut State, action: ModalAction) -> Vec<Cmd> {
    let Some(modal) = state.modal.take() else {
        return vec![];
    };
    match (modal, action) {
        (
            Modal::PickRepo {
                key,
                options,
                cursor,
                intent,
            },
            action,
        ) => match action {
            ModalAction::Confirm => {
                let repo = state.repos[options[cursor]].name.clone();
                launch(state, key, repo, intent)
            }
            ModalAction::Cancel => vec![],
            ModalAction::Up | ModalAction::Down => {
                let len = options.len();
                let cursor = if action == ModalAction::Up {
                    (cursor + len - 1) % len
                } else {
                    (cursor + 1) % len
                };
                state.modal = Some(Modal::PickRepo {
                    key,
                    options,
                    cursor,
                    intent,
                });
                vec![]
            }
            _ => {
                state.modal = Some(Modal::PickRepo {
                    key,
                    options,
                    cursor,
                    intent,
                });
                vec![]
            }
        },
        (Modal::ResumeOrNew { key }, ModalAction::Resume | ModalAction::Confirm) => {
            choose_repo(state, key, Intent::Claude { resume: true })
        }
        (Modal::ResumeOrNew { key }, ModalAction::New) => {
            choose_repo(state, key, Intent::Claude { resume: false })
        }
        (Modal::ResumeOrNew { .. }, ModalAction::Cancel) => vec![],
        (Modal::Launch(progress), ModalAction::Cancel) => {
            if progress.error.is_none() {
                vec![Cmd::CancelLaunch]
            } else {
                vec![]
            }
        }
        (Modal::Launch(progress), ModalAction::Confirm) if progress.error.is_some() => vec![],
        (modal, _) => {
            state.modal = Some(modal);
            vec![]
        }
    }
}

pub fn event(state: &mut State, event: LaunchEvent) -> Vec<Cmd> {
    match event {
        LaunchEvent::Log(line) => {
            if let Some(Modal::Launch(progress)) = &mut state.modal {
                progress.push(line);
            }
            vec![]
        }
        LaunchEvent::Failed(error) => {
            match &mut state.modal {
                Some(Modal::Launch(progress)) => progress.error = Some(error),
                _ => state.notice = Some(Notice::error(error)),
            }
            vec![]
        }
        LaunchEvent::Ready {
            spec,
            session,
            launcher,
            warnings,
        } => {
            state.modal = None;
            state
                .sessions
                .insert(session.key.clone(), (*session).clone());
            if !warnings.is_empty() {
                state.notice = Some(Notice::error(warnings.join("; ")));
            }
            let run = if launcher.is_tmux() {
                Cmd::SpawnTmux { spec, launcher }
            } else {
                Cmd::RunForeground(spec)
            };
            vec![Cmd::SaveSession(session), run]
        }
        LaunchEvent::WorktreeReady {
            key,
            path,
            warnings,
        } => {
            state.modal = None;
            let mut text = format!("{key}: worktree ready at {}", path.display());
            if !warnings.is_empty() {
                text.push_str(&format!(" ({})", warnings.join("; ")));
            }
            state.notice = Some(Notice::info(text));
            vec![]
        }
        LaunchEvent::Focused { key } => {
            state.modal = None;
            state.notice = Some(Notice::info(format!(
                "Switched to the running Claude session for {key}"
            )));
            vec![]
        }
        LaunchEvent::TmuxStarted { key, target } => {
            state.tmux_live.insert(target.clone());
            state.notice = Some(Notice::info(format!(
                "Claude is running for {key} in tmux {target}"
            )));
            match state.sessions.get_mut(&key) {
                Some(session) => {
                    session.tmux_target = Some(target);
                    vec![Cmd::SaveSession(Box::new(session.clone()))]
                }
                None => vec![],
            }
        }
        LaunchEvent::Exited { key, code } => {
            state.notice = Some(match code {
                Some(0) => Notice::info(format!("Back from Claude ({key})")),
                None => Notice::info(format!("Claude was stopped by a signal ({key})")),
                Some(code) => Notice::error(format!("Claude exited with code {code} ({key})")),
            });
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use jiff::Timestamp;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::claude::launch::{LaunchSpec, Launcher};
    use crate::config::{RepoConfig, RepoMatch};
    use crate::domain::board::tests::{issue, layout};
    use crate::domain::{ClaudeSession, Me, Scope};
    use crate::jira::JiraSnapshot;

    fn repo(name: &str) -> RepoConfig {
        RepoConfig {
            name: name.into(),
            path: format!("/code/{name}"),
            matches: RepoMatch::default(),
            default: false,
            strategy: None,
            post_worktree: vec![],
        }
    }

    fn state(repos: &[&str]) -> State {
        let mut state = State::new(Scope::All);
        state.repos = repos.iter().map(|r| repo(r)).collect();
        state.apply_snapshot(JiraSnapshot {
            me: Me {
                account_id: "me".into(),
                display_name: "Me".into(),
            },
            layout: layout(),
            issues: vec![issue("KAN-1", "1", 0)],
            sprints: vec![],
            backlog: None,
            mr_links: Default::default(),
        });
        state
    }

    fn session() -> ClaudeSession {
        ClaudeSession {
            key: "KAN-1".into(),
            repo: "web".into(),
            cwd: PathBuf::from("/code/web.worktrees/KAN-1"),
            branch: Some("KAN-1".into()),
            session_id: "uuid".into(),
            tmux_target: None,
            created_at: Timestamp::UNIX_EPOCH,
            last_used_at: Timestamp::UNIX_EPOCH,
        }
    }

    fn launched_repo(cmds: &[Cmd]) -> Option<(&str, Intent, bool)> {
        match cmds {
            [
                Cmd::Launch {
                    repo,
                    intent,
                    previous,
                    ..
                },
            ] => Some((repo.as_str(), *intent, previous.is_some())),
            _ => None,
        }
    }

    fn type_text(state: &mut State, text: &str) {
        for c in text.chars() {
            add_repo_key(state, KeyEvent::from(KeyCode::Char(c)));
        }
    }

    #[test]
    fn no_repos_prompts_for_one_then_launches_in_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo_dir = tmp.path().join("shop");
        std::fs::create_dir_all(repo_dir.join(".git")).unwrap();

        let mut state = state(&[]);
        assert!(start(&mut state, Intent::Claude { resume: false }).is_empty());
        assert!(matches!(state.modal, Some(Modal::AddRepo { .. })));

        type_text(&mut state, &tmp.path().display().to_string());
        assert!(add_repo_key(&mut state, KeyEvent::from(KeyCode::Enter)).is_empty());
        assert!(
            matches!(&state.modal, Some(Modal::AddRepo { error: Some(e), .. }) if e.contains("not a git repository"))
        );

        type_text(&mut state, "/shop");
        let cmds = add_repo_key(&mut state, KeyEvent::from(KeyCode::Enter));
        match cmds.as_slice() {
            [Cmd::AddRepo(repo), Cmd::Launch { repo: name, .. }] => {
                assert_eq!(repo.name, "shop");
                assert_eq!(name, "shop");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(state.repos.len(), 1);
        assert!(matches!(state.modal, Some(Modal::Launch(_))));
    }

    #[test]
    fn single_candidate_launches_directly() {
        let mut state = state(&["api"]);
        let cmds = start(&mut state, Intent::Claude { resume: false });
        assert_eq!(
            launched_repo(&cmds),
            Some(("api", Intent::Claude { resume: false }, false))
        );
        assert!(matches!(state.modal, Some(Modal::Launch(_))));
    }

    #[test]
    fn several_candidates_open_a_picker() {
        let mut state = state(&["api", "web"]);
        assert!(start(&mut state, Intent::WorktreeOnly).is_empty());
        assert!(matches!(state.modal, Some(Modal::PickRepo { .. })));

        modal_key(&mut state, ModalAction::Down);
        let cmds = modal_key(&mut state, ModalAction::Confirm);
        assert_eq!(
            launched_repo(&cmds),
            Some(("web", Intent::WorktreeOnly, false))
        );
    }

    #[test]
    fn existing_session_asks_resume_or_new_and_keeps_its_repo() {
        let mut state = state(&["api", "web"]);
        state.sessions.insert("KAN-1".into(), session());

        assert!(start(&mut state, Intent::Claude { resume: false }).is_empty());
        assert_eq!(
            state.modal,
            Some(Modal::ResumeOrNew {
                key: "KAN-1".into()
            })
        );
        let cmds = modal_key(&mut state, ModalAction::Resume);
        assert_eq!(
            launched_repo(&cmds),
            Some(("web", Intent::Claude { resume: true }, true))
        );

        state.modal = Some(Modal::ResumeOrNew {
            key: "KAN-1".into(),
        });
        let cmds = modal_key(&mut state, ModalAction::New);
        assert_eq!(
            launched_repo(&cmds),
            Some(("web", Intent::Claude { resume: false }, false))
        );
    }

    #[test]
    fn cancelling_a_running_launch_aborts_it() {
        let mut state = state(&["api"]);
        start(&mut state, Intent::WorktreeOnly);
        event(&mut state, LaunchEvent::Log("$ git fetch".into()));
        match &state.modal {
            Some(Modal::Launch(p)) => assert_eq!(p.lines, ["$ git fetch"]),
            other => panic!("unexpected modal {other:?}"),
        }
        assert!(matches!(
            modal_key(&mut state, ModalAction::Cancel).as_slice(),
            [Cmd::CancelLaunch]
        ));
        assert_eq!(state.modal, None);
    }

    #[test]
    fn failure_stays_on_screen_until_dismissed() {
        let mut state = state(&["api"]);
        start(&mut state, Intent::WorktreeOnly);
        event(&mut state, LaunchEvent::Failed("not a git repo".into()));
        assert!(modal_key(&mut state, ModalAction::Down).is_empty());
        assert!(state.modal.is_some());
        assert!(modal_key(&mut state, ModalAction::Confirm).is_empty());
        assert_eq!(state.modal, None);
    }

    #[test]
    fn ready_saves_session_and_picks_launcher() {
        let spec = LaunchSpec {
            key: "KAN-1".into(),
            program: "claude".into(),
            args: vec![],
            cwd: "/code".into(),
            env: vec![],
        };
        for (launcher, tmux) in [(Launcher::Suspend, false), (Launcher::TmuxWindow, true)] {
            let mut state = state(&["api"]);
            let cmds = event(
                &mut state,
                LaunchEvent::Ready {
                    spec: Box::new(spec.clone()),
                    session: Box::new(session()),
                    launcher,
                    warnings: vec![],
                },
            );
            assert!(state.sessions.contains_key(&IssueKey::from("KAN-1")));
            match cmds.as_slice() {
                [Cmd::SaveSession(_), Cmd::SpawnTmux { .. }] => assert!(tmux),
                [Cmd::SaveSession(_), Cmd::RunForeground(_)] => assert!(!tmux),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn tmux_start_records_target_for_live_badge() {
        let mut state = state(&["web"]);
        state.sessions.insert("KAN-1".into(), session());
        let cmds = event(
            &mut state,
            LaunchEvent::TmuxStarted {
                key: "KAN-1".into(),
                target: "@5".into(),
            },
        );
        assert!(
            matches!(cmds.as_slice(), [Cmd::SaveSession(s)] if s.tmux_target.as_deref() == Some("@5"))
        );
        assert!(state.session_is_live(&"KAN-1".into()));
    }
}
