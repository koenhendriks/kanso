use std::path::{Path, PathBuf};

use crate::config::{ClaudeConfig, LauncherConfig};
use crate::domain::{Issue, IssueKey};

/// A fully resolved `claude` invocation. Arguments are passed as argv, never
/// through a shell, so ticket text cannot break or inject into the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub key: IssueKey,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionMode {
    New(String),
    Resume(String),
}

impl SessionMode {
    pub fn id(&self) -> &str {
        match self {
            Self::New(id) | Self::Resume(id) => id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher {
    Suspend,
    TmuxWindow,
    TmuxSplit,
}

impl Launcher {
    pub fn resolve(config: LauncherConfig, in_tmux: bool) -> Self {
        match config {
            LauncherConfig::Auto if in_tmux => Self::TmuxWindow,
            LauncherConfig::Auto | LauncherConfig::Suspend => Self::Suspend,
            // Asking for tmux outside tmux would open a window nobody sees.
            LauncherConfig::TmuxWindow if in_tmux => Self::TmuxWindow,
            LauncherConfig::TmuxSplit if in_tmux => Self::TmuxSplit,
            LauncherConfig::TmuxWindow | LauncherConfig::TmuxSplit => Self::Suspend,
        }
    }

    pub fn is_tmux(self) -> bool {
        !matches!(self, Self::Suspend)
    }
}

pub fn spec(
    config: &ClaudeConfig,
    issue: &Issue,
    mode: &SessionMode,
    context_file: &Path,
    cwd: &Path,
) -> LaunchSpec {
    let mut args = match mode {
        SessionMode::New(id) => vec![
            "--session-id".to_owned(),
            id.clone(),
            "--name".to_owned(),
            issue.key.0.clone(),
        ],
        SessionMode::Resume(id) => vec!["--resume".to_owned(), id.clone()],
    };
    args.push("--append-system-prompt-file".into());
    args.push(context_file.to_string_lossy().into_owned());
    args.extend(config.extra_args.iter().cloned());
    if let SessionMode::New(_) = mode {
        args.push(render_prompt(&config.initial_prompt, issue));
    }

    LaunchSpec {
        key: issue.key.clone(),
        program: config.binary.clone(),
        args,
        cwd: cwd.to_owned(),
        env: vec![("KANSO_TICKET".into(), issue.key.0.clone())],
    }
}

pub fn render_prompt(template: &str, issue: &Issue) -> String {
    template
        .replace("{key}", &issue.key.0)
        .replace("{summary}", &issue.summary)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::domain::board::tests::issue;

    #[test]
    fn new_session_argv() {
        let mut ticket = issue("KAN-1", "1", 0);
        ticket.summary = "Fix \"quotes\"; rm -rf /".into();
        let config = ClaudeConfig {
            extra_args: vec!["--model".into(), "opus".into()],
            initial_prompt: "Work on {key}: {summary}".into(),
            ..ClaudeConfig::default()
        };
        let spec = spec(
            &config,
            &ticket,
            &SessionMode::New("uuid-1".into()),
            Path::new("/cache/KAN-1/context.md"),
            Path::new("/code/api.worktrees/KAN-1"),
        );
        assert_eq!(
            spec.args,
            [
                "--session-id",
                "uuid-1",
                "--name",
                "KAN-1",
                "--append-system-prompt-file",
                "/cache/KAN-1/context.md",
                "--model",
                "opus",
                "Work on KAN-1: Fix \"quotes\"; rm -rf /",
            ]
        );
        assert_eq!(spec.program, "claude");
        assert_eq!(spec.env, [("KANSO_TICKET".to_owned(), "KAN-1".to_owned())]);
    }

    #[test]
    fn resume_has_no_initial_prompt() {
        let spec = spec(
            &ClaudeConfig::default(),
            &issue("KAN-1", "1", 0),
            &SessionMode::Resume("uuid-1".into()),
            Path::new("/ctx.md"),
            Path::new("/code"),
        );
        assert_eq!(
            spec.args,
            [
                "--resume",
                "uuid-1",
                "--append-system-prompt-file",
                "/ctx.md"
            ]
        );
    }

    #[test]
    fn launcher_resolution() {
        use LauncherConfig as C;
        assert_eq!(Launcher::resolve(C::Auto, true), Launcher::TmuxWindow);
        assert_eq!(Launcher::resolve(C::Auto, false), Launcher::Suspend);
        assert_eq!(Launcher::resolve(C::TmuxSplit, true), Launcher::TmuxSplit);
        assert_eq!(Launcher::resolve(C::TmuxSplit, false), Launcher::Suspend);
        assert_eq!(Launcher::resolve(C::Suspend, true), Launcher::Suspend);
    }
}
