use std::path::{Path, PathBuf};

use crate::config::ClaudeConfig;
use crate::domain::IssueKey;

/// A fully resolved `claude` invocation. Arguments are passed as argv, never
/// through a shell, so ticket text cannot break or inject into the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub key: IssueKey,
    pub session_id: String,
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

pub struct SpecInput<'a> {
    pub key: &'a IssueKey,
    /// Shown by `claude --resume`.
    pub name: &'a str,
    /// The ticket, exported as `KANSO_TICKET` when there is one.
    pub ticket: Option<&'a IssueKey>,
    pub mode: &'a SessionMode,
    pub context_file: &'a Path,
    pub cwd: &'a Path,
    /// The first message of a new session; a resumed one gets none.
    pub prompt: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
}

/// `--model` and `--effort` as picked, after `extra_args` so they win over
/// a model set there.
fn choices(args: &mut Vec<String>, input: &SpecInput) {
    if let Some(model) = input.model {
        args.extend(["--model".to_owned(), model.to_owned()]);
    }
    if let Some(effort) = input.effort {
        args.extend(["--effort".to_owned(), effort.to_owned()]);
    }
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
    choices(&mut args, &input);
    LaunchSpec {
        key: input.key.clone(),
        session_id: input.mode.id().to_owned(),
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
    choices(&mut args, &input);
    // Without a prompt Claude waits for the first message.
    if let SessionMode::New(_) = input.mode
        && !input.prompt.is_empty()
    {
        args.push(input.prompt.to_owned());
    }

    LaunchSpec {
        key: input.key.clone(),
        session_id: input.mode.id().to_owned(),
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
            model: None,
            effort: None,
        }
    }

    #[test]
    fn a_model_and_effort_picked_win_over_extra_args() {
        let key = IssueKey::from("KAN-1");
        let config = ClaudeConfig {
            extra_args: vec!["--model".into(), "opus".into()],
            ..ClaudeConfig::default()
        };
        let mode = SessionMode::New("uuid-1".into());
        let spec = spec(
            &config,
            SpecInput {
                model: Some("fable"),
                effort: Some("high"),
                ..input(&key, &mode, "Go")
            },
        );
        assert_eq!(
            spec.args[6..],
            [
                "--model", "opus", "--model", "fable", "--effort", "high", "Go"
            ]
        );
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
    fn an_empty_prompt_leaves_claude_waiting() {
        let key = IssueKey::from("chat");
        let mode = SessionMode::New("uuid-1".into());
        let spec = spec(&ClaudeConfig::default(), input(&key, &mode, ""));
        assert_eq!(
            spec.args.last().map(String::as_str),
            Some("/cache/KAN-1/context.md")
        );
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
}
