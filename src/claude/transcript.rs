//! Whether a Claude Code session is working or waiting for the user, read
//! from the transcript Claude Code keeps per session in
//! `~/.claude/projects/<cwd>/<session id>.jsonl`.
//!
//! The file is JSON lines, many of them bookkeeping. A finished turn ends
//! with the reply (`stop_reason` `end_turn`) and a `system` entry of
//! subtype `turn_duration`; a turn in progress ends with a prompt, a tool
//! call or a tool result.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Working,
    /// The turn ended; Claude waits for the user since `since`.
    Waiting {
        since: Option<Timestamp>,
    },
}

impl Activity {
    /// Claude Code's own status corrects a turn the transcript reads as
    /// finished but that is really busy: a background agent it waits on, or
    /// a permission prompt. `busy` there means working, not waiting for me.
    pub fn with_status(self, status: Option<&str>) -> Self {
        if matches!(self, Self::Waiting { .. }) && status == Some("busy") {
            Self::Working
        } else {
            self
        }
    }
}

/// The model a session answers with and the effort it was asked for, as its
/// transcript records them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// The full id, `claude-opus-5-5`.
    pub id: String,
    pub effort: Option<String>,
}

impl Model {
    /// `opus 5.5 high`: the family and version from the id, then the effort.
    pub fn short(&self) -> String {
        let id = self.id.split('[').next().unwrap_or(&self.id);
        if !id.starts_with("claude-") {
            return [Some(self.id.as_str()), self.effort.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
        }
        let parts: Vec<&str> = id.trim_start_matches("claude-").split('-').collect();
        let name = parts
            .iter()
            .find(|p| p.chars().all(|c| c.is_ascii_alphabetic()))
            .copied();
        // Version numbers are short; a long one is a release date.
        let version: Vec<&str> = parts
            .iter()
            .filter(|p| p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit()))
            .copied()
            .collect();
        let mut short = match name {
            Some(name) if version.is_empty() => name.to_owned(),
            Some(name) => format!("{name} {}", version.join(".")),
            None => self.id.clone(),
        };
        if let Some(effort) = &self.effort {
            short.push(' ');
            short.push_str(effort);
        }
        short
    }
}

/// The session's model and effort from the end of its transcript: the last
/// request of its main thread (subagents and side requests such as titles
/// are recorded with another `querySource`), else the model of its last
/// reply, without an effort, for transcripts that record no requests.
pub fn model(tail: &str) -> Option<Model> {
    let mut replied: Option<String> = None;
    for line in tail.lines().rev() {
        let request = line.contains(r#""type":"api-request""#);
        if !request && (replied.is_some() || !line.contains(r#""type":"assistant""#)) {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if request {
            let main = entry["querySource"]
                .as_str()
                .is_some_and(|s| s.starts_with("repl_main_thread"));
            if let (true, Some(id)) = (main, entry["params"]["model"].as_str()) {
                return Some(Model {
                    id: id.to_owned(),
                    effort: entry["params"]["output_config"]["effort"]
                        .as_str()
                        .map(str::to_owned),
                });
            }
        } else if entry["isSidechain"].as_bool() != Some(true)
            && let Some(id) = entry["message"]["model"].as_str()
            && id.starts_with("claude")
        {
            replied = Some(id.to_owned());
        }
    }
    replied.map(|id| Model { id, effort: None })
}

/// How much of the end of a transcript is read: enough for the last turn's
/// entries, which can carry large tool results.
const TAIL_BYTES: u64 = 256 * 1024;

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    subtype: Option<String>,
    timestamp: Option<String>,
    message: Option<serde_json::Value>,
}

/// The session's activity from the end of its transcript; `None` when the
/// tail holds no turn at all.
pub fn activity(tail: &str) -> Option<Activity> {
    // The first line can be cut off by reading only the tail; it then
    // fails to parse and is skipped like any other line that is not JSON.
    for line in tail.lines().rev() {
        let Ok(entry) = serde_json::from_str::<Entry>(line) else {
            continue;
        };
        let since = entry.timestamp.as_deref().and_then(|t| t.parse().ok());
        let message = entry.message.as_ref();
        match (entry.kind.as_str(), entry.subtype.as_deref()) {
            ("system", Some("turn_duration")) => return Some(Activity::Waiting { since }),
            ("assistant", _) => {
                let stop = message.and_then(|m| m.get("stop_reason")?.as_str());
                return Some(if stop == Some("end_turn") {
                    Activity::Waiting { since }
                } else {
                    Activity::Working
                });
            }
            ("user", _) if interrupted(message) => return Some(Activity::Waiting { since }),
            ("user", _) => return Some(Activity::Working),
            _ => {}
        }
    }
    None
}

/// Esc in Claude Code ends the turn with this as the last user message.
fn interrupted(message: Option<&serde_json::Value>) -> bool {
    let Some(content) = message.and_then(|m| m.get("content")) else {
        return false;
    };
    let text = match content {
        serde_json::Value::String(text) => Some(text.as_str()),
        serde_json::Value::Array(parts) => parts.iter().find_map(|part| part.get("text")?.as_str()),
        _ => None,
    };
    text.is_some_and(|text| text.starts_with("[Request interrupted"))
}

/// Where Claude Code keeps its projects: `$CLAUDE_CONFIG_DIR/projects`, or
/// `~/.claude/projects`.
pub fn projects_dir() -> Option<PathBuf> {
    let base = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => directories::BaseDirs::new()?.home_dir().join(".claude"),
    };
    Some(base.join("projects"))
}

fn folder(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The session id of the transcript written last in `cwd`: the session a
/// `claude` started there without one on its command line is most likely in.
pub fn newest(projects: &Path, cwd: &Path) -> Option<String> {
    std::fs::read_dir(projects.join(folder(cwd)))
        .ok()?
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .max_by_key(|(modified, _)| *modified)
        .and_then(|(_, path)| Some(path.file_stem()?.to_string_lossy().into_owned()))
}

/// The transcript of `session_id`, started in `cwd`. Claude Code names the
/// folder after the path with every other character than a letter or
/// digit made a dash; when that guess misses, every folder is looked in.
pub fn find(projects: &Path, cwd: &Path, session_id: &str) -> Option<PathBuf> {
    let file = format!("{session_id}.jsonl");
    let guess = projects.join(folder(cwd)).join(&file);
    if guess.is_file() {
        return Some(guess);
    }
    std::fs::read_dir(projects)
        .ok()?
        .flatten()
        .map(|dir| dir.path().join(&file))
        .find(|path| path.is_file())
}

#[derive(Deserialize)]
struct CustomTitle {
    #[serde(rename = "customTitle")]
    custom_title: String,
}

/// The session's name in Claude Code, which `/rename` changes: kept in
/// `custom-title.json` in a folder named after the session, beside its
/// transcript.
pub fn title(transcript: &Path) -> Option<String> {
    let path = transcript.with_extension("").join("custom-title.json");
    let text = std::fs::read_to_string(path).ok()?;
    let title = serde_json::from_str::<CustomTitle>(&text)
        .ok()?
        .custom_title;
    Some(title.trim().to_owned()).filter(|t| !t.is_empty())
}

pub fn read_tail(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2026-11-27T10:00:00Z";

    fn line(json: &str) -> String {
        format!("{json}\n")
    }

    #[test]
    fn a_finished_turn_waits_from_when_it_ended() {
        let tail = [
            line(r#"{"type":"user","message":{"role":"user","content":"fix it"}}"#),
            line(
                r#"{"type":"assistant","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"Done"}]}}"#,
            ),
            line(&format!(
                r#"{{"type":"system","subtype":"turn_duration","timestamp":"{AT}"}}"#
            )),
            line(r#"{"type":"cost-state"}"#),
            line(r#"{"type":"last-prompt"}"#),
        ]
        .concat();
        assert_eq!(
            activity(&tail),
            Some(Activity::Waiting {
                since: Some(AT.parse().unwrap())
            })
        );
    }

    #[test]
    fn a_busy_status_turns_a_finished_looking_turn_back_to_working() {
        let done = Activity::Waiting { since: None };
        // Claude Code says it is still busy (a background agent): working.
        assert_eq!(done.with_status(Some("busy")), Activity::Working);
        // Idle or no record: the transcript's reading stands.
        assert_eq!(done.with_status(Some("idle")), done);
        assert_eq!(done.with_status(None), done);
        // A working turn is never turned into waiting.
        assert_eq!(
            Activity::Working.with_status(Some("idle")),
            Activity::Working
        );
    }

    #[test]
    fn a_turn_in_progress_is_working() {
        let calling = [
            line(r#"{"type":"user","message":{"content":"fix it"}}"#),
            line(r#"{"type":"assistant","message":{"stop_reason":"tool_use"}}"#),
            line(r#"{"type":"attachment"}"#),
        ]
        .concat();
        assert_eq!(activity(&calling), Some(Activity::Working));
        let result =
            calling + &line(r#"{"type":"user","message":{"content":[{"type":"tool_result"}]}}"#);
        assert_eq!(activity(&result), Some(Activity::Working));
    }

    #[test]
    fn an_interrupted_turn_waits_and_a_cut_first_line_is_skipped() {
        let tail = [
            "ype\":\"assistant\",\"message\":{\"stop_reason\":\"end_turn\"}}\n".to_owned(),
            line(
                r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
            ),
        ]
        .concat();
        assert_eq!(activity(&tail), Some(Activity::Waiting { since: None }));
        assert_eq!(activity("{\"type\":\"mode\"}\n"), None);
    }

    #[test]
    fn the_title_is_read_from_beside_the_transcript() {
        let tmp = tempfile::TempDir::new().unwrap();
        let transcript = tmp.path().join("abc.jsonl");
        assert_eq!(title(&transcript), None);
        std::fs::create_dir_all(tmp.path().join("abc")).unwrap();
        std::fs::write(
            tmp.path().join("abc/custom-title.json"),
            r#"{"customTitle":"Export spike","by":"user","at":"2026-12-01T11:27:11.902Z"}"#,
        )
        .unwrap();
        assert_eq!(title(&transcript).as_deref(), Some("Export spike"));
    }

    #[test]
    fn finds_the_transcript_by_folder_or_by_looking() {
        let tmp = tempfile::TempDir::new().unwrap();
        let projects = tmp.path();
        let folder = projects.join("-home-me-Code-api--worktrees-KAN-1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("abc.jsonl"), "").unwrap();
        assert_eq!(
            find(
                projects,
                Path::new("/home/me/Code/api.worktrees/KAN-1"),
                "abc"
            ),
            Some(folder.join("abc.jsonl"))
        );
        assert_eq!(
            find(projects, Path::new("/elsewhere"), "abc"),
            Some(folder.join("abc.jsonl")),
            "found in any folder"
        );
        assert_eq!(find(projects, Path::new("/elsewhere"), "xyz"), None);
    }

    #[test]
    fn the_model_and_effort_come_from_the_main_threads_last_request() {
        let request = |source: &str, model: &str, effort: &str| {
            format!(
                r#"{{"type":"api-request","querySource":"{source}","params":{{"model":"{model}","output_config":{{"effort":"{effort}"}}}}}}"#
            )
        };
        let reply = |model: &str, sidechain: bool| {
            format!(
                r#"{{"type":"assistant","isSidechain":{sidechain},"message":{{"model":"{model}"}}}}"#
            )
        };
        let tail = [
            request("repl_main_thread", "claude-sonnet-5-5", "medium"),
            reply("claude-sonnet-5-5", false),
            request("repl_main_thread", "claude-opus-5-5", "high"),
            reply("claude-opus-5-5", false),
            request("agent:custom", "claude-haiku-5-5", "low"),
            reply("claude-haiku-5-5", true),
        ]
        .join("\n");
        let found = model(&tail).unwrap();
        assert_eq!(found.id, "claude-opus-5-5", "not the subagent's");
        assert_eq!(found.short(), "opus 5.5 high");

        // Without requests recorded: the last reply's model, no effort.
        let older = [
            reply("claude-sonnet-4-5-20250929", false),
            reply("claude-haiku-4-5", true),
        ]
        .join("\n");
        assert_eq!(model_short(&older), "sonnet 4.5");
        assert_eq!(model(r#"{"type":"user"}"#), None);
    }

    fn model_short(tail: &str) -> String {
        model(tail).unwrap().short()
    }

    #[test]
    fn short_model_names() {
        let short = |id: &str| {
            Model {
                id: id.into(),
                effort: None,
            }
            .short()
        };
        assert_eq!(short("claude-fable-5-2"), "fable 5.2");
        assert_eq!(short("claude-opus-4-8[1m]"), "opus 4.8");
        assert_eq!(short("claude-3-5-haiku-20241022"), "haiku 3.5");
        assert_eq!(short("gpt-x"), "gpt-x");
    }
}
