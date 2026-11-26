use std::path::{Path, PathBuf};

use crate::config::{ClaudeConfig, LauncherConfig};
use crate::domain::IssueKey;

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

pub struct SpecInput<'a> {
    pub key: &'a IssueKey,
    /// Shown by `claude --resume` and as the tmux window name.
    pub name: &'a str,
    /// The ticket, exported as `KANSO_TICKET` when there is one.
    pub ticket: Option<&'a IssueKey>,
    pub mode: &'a SessionMode,
    pub context_file: &'a Path,
    pub cwd: &'a Path,
    /// The first message of a new session; a resumed one gets none.
    pub prompt: &'a str,
}

/// The chat's process: `claude -p` reading and writing stream-json, in
/// plan mode so it never stops at a permission prompt. It uses the session
/// id the interactive launcher would, so the conversation can move there.
pub fn chat_spec(config: &ClaudeConfig, input: SpecInput) -> LaunchSpec {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-mode",
        "plan",
    ]
    .map(str::to_owned)
    .into();
    match input.mode {
        SessionMode::New(id) => args.extend([
            "--session-id".to_owned(),
            id.clone(),
            "--name".to_owned(),
            input.name.to_owned(),
        ]),
        SessionMode::Resume(id) => args.extend(["--resume".to_owned(), id.clone()]),
    }
    args.push("--append-system-prompt-file".into());
    args.push(input.context_file.to_string_lossy().into_owned());
    args.extend(config.extra_args.iter().cloned());
    LaunchSpec {
        key: input.key.clone(),
        program: config.binary.clone(),
        args,
        cwd: input.cwd.to_owned(),
        env: input
            .ticket
            .map(|key| ("KANSO_TICKET".to_owned(), key.0.clone()))
            .into_iter()
            .collect(),
    }
}

pub fn spec(config: &ClaudeConfig, input: SpecInput) -> LaunchSpec {
    let mut args = match input.mode {
        SessionMode::New(id) => vec![
            "--session-id".to_owned(),
            id.clone(),
            "--name".to_owned(),
            input.name.to_owned(),
        ],
        SessionMode::Resume(id) => vec!["--resume".to_owned(), id.clone()],
    };
    args.push("--append-system-prompt-file".into());
    args.push(input.context_file.to_string_lossy().into_owned());
    args.extend(config.extra_args.iter().cloned());
    if let SessionMode::New(_) = input.mode {
        args.push(input.prompt.to_owned());
    }

    LaunchSpec {
        key: input.key.clone(),
        program: config.binary.clone(),
        args,
        cwd: input.cwd.to_owned(),
        env: input
            .ticket
            .map(|key| ("KANSO_TICKET".to_owned(), key.0.clone()))
            .into_iter()
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn input<'a>(key: &'a IssueKey, mode: &'a SessionMode, prompt: &'a str) -> SpecInput<'a> {
        SpecInput {
            key,
            name: &key.0,
            ticket: Some(key),
            mode,
            context_file: Path::new("/cache/KAN-1/context.md"),
            cwd: Path::new("/code/api.worktrees/KAN-1"),
            prompt,
        }
    }

    #[test]
    fn new_session_argv() {
        let key = IssueKey::from("KAN-1");
        let config = ClaudeConfig {
            extra_args: vec!["--model".into(), "opus".into()],
            ..ClaudeConfig::default()
        };
        let mode = SessionMode::New("uuid-1".into());
        let spec = spec(
            &config,
            input(&key, &mode, "Work on KAN-1: Fix \"quotes\"; rm -rf /"),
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
        let key = IssueKey::from("KAN-1");
        let mode = SessionMode::Resume("uuid-1".into());
        let spec = spec(&ClaudeConfig::default(), input(&key, &mode, "ignored"));
        assert_eq!(
            spec.args,
            [
                "--resume",
                "uuid-1",
                "--append-system-prompt-file",
                "/cache/KAN-1/context.md"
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
