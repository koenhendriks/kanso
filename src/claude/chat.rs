//! A conversation with `claude -p` in stream-json mode: one long-lived
//! process per chat, user messages written to its stdin as JSON lines and
//! its stdout read back as events.
//!
//! The process runs in plan mode, so it never asks for a permission that
//! nobody in a TUI could grant.

use std::process::Stdio;
use std::sync::Arc;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use super::launch::LaunchSpec;

/// What one line of `claude`'s stream-json output means for the chat.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatEvent {
    /// The session is up; `model` as Claude reports it.
    Started { model: String },
    /// A piece of the reply being written.
    TextDelta(String),
    /// A finished block of reply text; it replaces the deltas before it.
    Text(String),
    /// Claude is thinking before it answers.
    Thinking,
    /// Claude used a tool, e.g. read a file.
    Tool { name: String, detail: String },
    /// The turn is over: Claude waits for the next message.
    TurnDone {
        cost_usd: Option<f64>,
        error: Option<String>,
    },
    /// The process ended; `error` holds why, when it did not end cleanly.
    Exited { error: Option<String> },
}

/// The events one line holds. Lines Kanso has no use for (hooks, rate
/// limits, the start and end of each block) and lines it cannot read give
/// none: a newer `claude` adding event types must not break the chat.
pub fn parse_line(line: &str) -> Vec<ChatEvent> {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        tracing::debug!(line = %line.chars().take(200).collect::<String>(), "unreadable chat line");
        return vec![];
    };
    let str_at = |value: &Value, pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    match value.get("type").and_then(Value::as_str) {
        Some("system") if str_at(&value, "/subtype").as_deref() == Some("init") => {
            vec![ChatEvent::Started {
                model: str_at(&value, "/model").unwrap_or_default(),
            }]
        }
        Some("stream_event") => match (
            str_at(&value, "/event/type").as_deref(),
            str_at(&value, "/event/delta/type").as_deref(),
        ) {
            (Some("content_block_delta"), Some("text_delta")) => {
                str_at(&value, "/event/delta/text")
                    .map(ChatEvent::TextDelta)
                    .into_iter()
                    .collect()
            }
            (Some("content_block_start"), _)
                if str_at(&value, "/event/content_block/type").as_deref() == Some("thinking") =>
            {
                vec![ChatEvent::Thinking]
            }
            _ => vec![],
        },
        Some("assistant") => value
            .pointer("/message/content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|block| match block.get("type").and_then(Value::as_str) {
                Some("text") => str_at(block, "/text").map(ChatEvent::Text),
                Some("tool_use") => Some(ChatEvent::Tool {
                    name: str_at(block, "/name").unwrap_or_else(|| "tool".into()),
                    detail: tool_detail(block.get("input")),
                }),
                _ => None,
            })
            .collect(),
        Some("result") => {
            let failed = value.get("is_error").and_then(Value::as_bool) == Some(true)
                || str_at(&value, "/subtype").is_some_and(|s| s != "success");
            vec![ChatEvent::TurnDone {
                cost_usd: value.get("total_cost_usd").and_then(Value::as_f64),
                error: failed.then(|| {
                    str_at(&value, "/result")
                        .or_else(|| str_at(&value, "/subtype"))
                        .unwrap_or_else(|| "the turn failed".into())
                }),
            }]
        }
        _ => vec![],
    }
}

/// The part of a tool's input worth a line: the file read, the pattern
/// searched, the command run.
fn tool_detail(input: Option<&Value>) -> String {
    let Some(input) = input else {
        return String::new();
    };
    [
        "file_path",
        "path",
        "pattern",
        "command",
        "url",
        "query",
        "description",
    ]
    .iter()
    .find_map(|field| input.get(field).and_then(Value::as_str))
    .map(|text| {
        text.lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(120)
            .collect()
    })
    .unwrap_or_default()
}

/// A running chat: where its messages go, and the task that reads its
/// output and owns the child process.
pub struct ChatProcess {
    stdin: Arc<Mutex<ChildStdin>>,
    reader: JoinHandle<()>,
}

/// Writes messages to a chat; cheap to clone into a task.
#[derive(Clone)]
pub struct ChatSender(Arc<Mutex<ChildStdin>>);

impl ChatProcess {
    pub fn sender(&self) -> ChatSender {
        ChatSender(self.stdin.clone())
    }

    /// Ends the process: dropping the reader drops the child, and
    /// `kill_on_drop` stops it, also in the middle of a reply.
    pub fn close(self) {
        self.reader.abort();
    }
}

impl ChatSender {
    pub async fn send(&self, text: &str) -> std::io::Result<()> {
        let line = format!("{}\n", user_message(text));
        let mut stdin = self.0.lock().await;
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await
    }
}

/// Starts `spec` and hands every event of its output to `on_event`, ending
/// with `Exited`; `on_event` returning false stops reading. Needs a tokio
/// runtime.
pub fn spawn(
    spec: &LaunchSpec,
    on_event: impl Fn(ChatEvent) -> bool + Send + 'static,
) -> std::io::Result<ChatProcess> {
    let mut child = Command::new(&spec.program)
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let missing = || std::io::Error::other("the chat's pipes were not set up");
    let stdin = child.stdin.take().ok_or_else(missing)?;
    let stdout = child.stdout.take().ok_or_else(missing)?;
    let stderr = child.stderr.take().ok_or_else(missing)?;
    let reader = tokio::spawn(async move {
        // Collected meanwhile, for when the process fails.
        let errors = tokio::spawn(async move {
            let mut text = String::new();
            let _ = BufReader::new(stderr).read_to_string(&mut text).await;
            text
        });
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            for event in parse_line(&line) {
                if !on_event(event) {
                    return;
                }
            }
        }
        let status = child.wait().await;
        let stderr = errors.await.unwrap_or_default();
        let error = match status {
            Ok(status) if status.success() => None,
            Ok(status) => Some(
                stderr
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map_or_else(|| format!("claude exited with {status}"), str::to_owned),
            ),
            Err(err) => Some(err.to_string()),
        };
        match &error {
            None => tracing::info!("chat process ended"),
            Some(err) => tracing::warn!(%err, "chat process ended with an error"),
        }
        on_event(ChatEvent::Exited { error });
    });
    Ok(ChatProcess {
        stdin: Arc::new(Mutex::new(stdin)),
        reader,
    })
}

/// A user message, as one line for `claude`'s stdin.
pub fn user_message(text: &str) -> String {
    serde_json::json!({
        "type": "user",
        "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real turn ("Reply with exactly: hello there"), recorded with
    /// claude 2.1 and scrubbed of anything personal.
    const TURN: &str = include_str!("fixtures/chat_turn.jsonl");

    #[test]
    fn a_recorded_turn_reads_as_start_thinking_reply_and_done() {
        let events: Vec<ChatEvent> = TURN.lines().flat_map(parse_line).collect();
        assert_eq!(
            events,
            [
                ChatEvent::Started {
                    model: "claude-opus-5-5".into()
                },
                ChatEvent::Thinking,
                ChatEvent::TextDelta("hello there".into()),
                ChatEvent::Text("hello there".into()),
                ChatEvent::TurnDone {
                    cost_usd: Some(0.1976588),
                    error: None
                },
            ]
        );
    }

    #[test]
    fn tool_use_and_failed_turns() {
        let tool = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"src/export.rs"}}]}}"#;
        assert_eq!(
            parse_line(tool),
            [ChatEvent::Tool {
                name: "Read".into(),
                detail: "src/export.rs".into()
            }]
        );
        let failed = r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#;
        assert_eq!(
            parse_line(failed),
            [ChatEvent::TurnDone {
                cost_usd: None,
                error: Some("error_during_execution".into())
            }]
        );
        assert!(parse_line("not json").is_empty());
        assert!(parse_line(r#"{"type":"some_future_event"}"#).is_empty());
    }

    /// A stand-in for `claude`: checks the first message it reads, then
    /// prints the recorded turn and exits; anything else fails.
    fn fake_claude() -> LaunchSpec {
        let fixture = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/claude/fixtures/chat_turn.jsonl"
        );
        LaunchSpec {
            key: "KAN-1".into(),
            program: "sh".into(),
            args: vec![
                "-c".into(),
                r#"read line; case "$line" in *'"text":"Why?"'*) cat "$1" ;; *) echo "unexpected: $line" >&2; exit 3 ;; esac"#.into(),
                "sh".into(),
                fixture.into(),
            ],
            cwd: std::env::temp_dir(),
            env: vec![],
        }
    }

    fn run(spec: &LaunchSpec, message: &str) -> Vec<ChatEvent> {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let process = spawn(spec, move |event| tx.send(event).is_ok()).unwrap();
            process.sender().send(message).await.unwrap();
            let mut events = Vec::new();
            while let Ok(Some(event)) =
                tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv()).await
            {
                let done = matches!(event, ChatEvent::Exited { .. });
                events.push(event);
                if done {
                    break;
                }
            }
            events
        })
    }

    #[test]
    fn a_chat_process_gets_the_message_and_its_reply_comes_back() {
        let events = run(&fake_claude(), "Why?");
        assert_eq!(
            events.first(),
            Some(&ChatEvent::Started {
                model: "claude-opus-5-5".into()
            })
        );
        assert!(events.contains(&ChatEvent::Text("hello there".into())));
        assert_eq!(events.last(), Some(&ChatEvent::Exited { error: None }));
    }

    #[test]
    fn a_failing_process_reports_its_last_error_line() {
        let events = run(&fake_claude(), "Something else");
        let [ChatEvent::Exited { error: Some(error) }] = events.as_slice() else {
            panic!("unexpected events: {events:?}");
        };
        assert!(error.starts_with("unexpected: "), "{error}");
        assert!(error.contains("Something else"), "{error}");
    }

    #[test]
    fn user_messages_are_one_json_line() {
        let line = user_message("Why does it \"fail\"?\nSee below");
        assert!(!line.contains('\n'));
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            value["message"]["content"][0]["text"],
            "Why does it \"fail\"?\nSee below"
        );
    }
}
