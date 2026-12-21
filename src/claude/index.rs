//! Reads every Claude Code transcript on this PC (`~/.claude/projects`)
//! into `LocalSession`s for the Claude view's search, and the background
//! jobs Claude keeps in `~/.claude/jobs`. Transcripts can be tens of
//! megabytes, so a line is parsed only when it carries what is kept, and
//! what was read is cached by modification time and size, so only changed
//! transcripts are read again.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::local_session::{Indexed, LocalSession, LocalSessions};

/// Raised when what is kept per transcript changes, so an old cache is
/// read again from the transcripts.
const CACHE_VERSION: u32 = 1;
const PROMPT_CHARS: usize = 400;
const ALL_PROMPTS_BYTES: usize = 64 * 1024;
const CHAT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    version: u32,
    entries: HashMap<PathBuf, LocalSession>,
}

/// Every session that can be continued, newest first, with the background
/// jobs. `cache` is the file the index is kept in between runs.
pub fn load(cache: &Path) -> LocalSessions {
    let Some(projects) = super::transcript::projects_dir() else {
        return LocalSessions::default();
    };
    let started = std::time::Instant::now();
    let old: Cache = fs::read(cache)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(|cache: &Cache| cache.version == CACHE_VERSION)
        .unwrap_or_default();
    let files = transcripts(&projects);
    let read = AtomicUsize::new(0);
    let scanned = in_parallel(files, |(path, mtime, size)| {
        if let Some(hit) = old.entries.get(&path)
            && hit.mtime == mtime
            && hit.size == size
        {
            return Some((path, hit.clone()));
        }
        read.fetch_add(1, Ordering::Relaxed);
        let mut session = scan(&path)?;
        session.mtime = mtime;
        session.size = size;
        Some((path, session))
    });
    let read = read.into_inner();
    if read > 0 || scanned.len() != old.entries.len() {
        save(cache, &scanned);
    }
    let mut sessions: Vec<LocalSession> = scanned
        .into_iter()
        .map(|(_, session)| session)
        .filter(LocalSession::listable)
        .collect();
    sessions.sort_by(|a, b| b.mtime.cmp(&a.mtime).then(a.id.cmp(&b.id)));
    tracing::debug!(
        sessions = sessions.len(),
        read,
        ms = started.elapsed().as_millis(),
        "Claude sessions on this PC indexed"
    );
    LocalSessions::new(
        sessions.into_iter().map(Indexed::new).collect(),
        projects.parent().map(jobs).unwrap_or_default(),
    )
}

/// `<projects>/<folder>/<uuid>.jsonl`, with modification time and size.
/// Leftovers like `<uuid>.orphaned-<ts>-<hash>.jsonl` are skipped.
fn transcripts(projects: &Path) -> Vec<(PathBuf, u64, u64)> {
    let mut files = Vec::new();
    let Ok(folders) = fs::read_dir(projects) else {
        return files;
    };
    for folder in folders.flatten() {
        let Ok(entries) = fs::read_dir(folder.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_session = path
                .file_stem()
                .is_some_and(|stem| stem.len() == 36 && !stem.to_string_lossy().contains('.'));
            if path.extension().is_some_and(|ext| ext == "jsonl")
                && is_session
                && let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                files.push((path, mtime, meta.len()));
            }
        }
    }
    files
}

/// `work` over `items` on a thread per core; the order is not kept.
fn in_parallel<T: Send, R: Send>(items: Vec<T>, work: impl Fn(T) -> Option<R> + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .min(items.len().max(1));
    let queue = Mutex::new(items);
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let Some(item) = queue.lock().ok().and_then(|mut q| q.pop()) else {
                        return;
                    };
                    if let Some(result) = work(item)
                        && let Ok(mut done) = done.lock()
                    {
                        done.push(result);
                    }
                }
            });
        }
    });
    done.into_inner().unwrap_or_default()
}

fn save(cache: &Path, scanned: &[(PathBuf, LocalSession)]) {
    let cache_data = Cache {
        version: CACHE_VERSION,
        entries: scanned.iter().cloned().collect(),
    };
    let Ok(bytes) = serde_json::to_vec(&cache_data) else {
        return;
    };
    // Written beside it and moved over it, so a Kanso quitting halfway
    // leaves the old index, not half a file.
    let tmp = cache.with_extension("json.tmp");
    if let Err(err) = fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, cache)) {
        tracing::warn!(path = %cache.display(), %err, "could not keep the index of Claude sessions");
    }
}

/// One transcript: its titles, folder, prompts, PR links and Claude's
/// text replies. Only metadata lines, the user's prompts and reply text
/// are parsed; tool calls and their output, most of the bytes, are not.
fn scan(path: &Path) -> Option<LocalSession> {
    let mut s = LocalSession {
        id: path.file_stem()?.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let mut reader = BufReader::new(File::open(path).ok()?);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let tag = line
            .strip_prefix(b"{\"type\":\"")
            .and_then(|rest| rest.iter().position(|&c| c == b'"').map(|end| &rest[..end]));
        let field = match tag {
            Some(b"custom-title") => Some("customTitle"),
            Some(b"agent-name") => Some("agentName"),
            Some(b"ai-title") => Some("aiTitle"),
            Some(b"last-prompt") => Some("lastPrompt"),
            Some(b"pr-link") => Some("prUrl"),
            _ => None,
        };
        if let (Some(tag), Some(field)) = (tag, field) {
            let Some(value) = serde_json::from_slice::<Value>(&line)
                .ok()
                .and_then(|v| v.get(field).and_then(Value::as_str).map(str::to_owned))
            else {
                continue;
            };
            match tag {
                b"custom-title" => s.custom_title = Some(value),
                b"agent-name" => s.agent_name = Some(value),
                b"ai-title" => s.ai_title = Some(value),
                b"last-prompt" => s.last_prompt = Some(truncate(&value, PROMPT_CHARS)),
                _ => {
                    if !s.prs.contains(&value) {
                        s.prs.push(value);
                    }
                }
            }
            continue;
        }

        let need_cwd = s.cwd.is_none() && contains(&line, b"\"cwd\":\"");
        // Tool results are logged as user turns and carry a tool_use_id.
        let need_prompt = s.prompts.len() < ALL_PROMPTS_BYTES
            && contains(&line, b"\"type\":\"user\"")
            && !contains(&line, b"\"tool_use_id\"");
        let need_chat = s.chat.len() < CHAT_BYTES
            && contains(&line, b"\"type\":\"assistant\"")
            && contains(&line, b"\"type\":\"text\"");
        if !need_cwd && !need_prompt && !need_chat {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if need_cwd {
            s.cwd = v.get("cwd").and_then(Value::as_str).map(str::to_owned);
        }
        if need_prompt
            && v.get("type").and_then(Value::as_str) == Some("user")
            && let Some(text) = user_text(&v)
        {
            let prompt = if is_wrapper(&text) {
                let command = slash_command(&text);
                if s.first_command.is_none() {
                    s.first_command.clone_from(&command);
                }
                command
            } else {
                s.first_prompt
                    .get_or_insert_with(|| truncate(&text, PROMPT_CHARS));
                Some(text)
            };
            if let Some(prompt) = prompt {
                if !s.prompts.is_empty() {
                    s.prompts.push('\n');
                }
                s.prompts.push_str(&one_line(&prompt));
            }
        }
        if need_chat
            && v.get("type").and_then(Value::as_str) == Some("assistant")
            && v.get("isSidechain").and_then(Value::as_bool) != Some(true)
            && let Some(Value::Array(blocks)) = v.get("message").and_then(|m| m.get("content"))
        {
            for text in blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
            {
                if !s.chat.is_empty() {
                    s.chat.push('\n');
                }
                s.chat.push_str(&one_line(text));
            }
        }
    }
    Some(s)
}

fn user_text(v: &Value) -> Option<String> {
    if v.get("isMeta").and_then(Value::as_bool) == Some(true)
        || v.get("isSidechain").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let text = match v.get("message")?.get("content")? {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .find_map(|b| b.get("text").and_then(Value::as_str))?
            .to_owned(),
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// `<command-name>/review</command-name>…<command-args>214</command-args>`
/// becomes `/review 214`.
fn slash_command(text: &str) -> Option<String> {
    let tag = |name: &str| {
        let open = format!("<{name}>");
        let start = text.find(&open)? + open.len();
        let end = text[start..].find(&format!("</{name}>"))? + start;
        Some(text[start..end].trim().to_owned())
    };
    let name = tag("command-name").filter(|n| !n.is_empty())?;
    match tag("command-args").filter(|a| !a.is_empty()) {
        Some(args) => Some(truncate(&format!("{name} {args}"), PROMPT_CHARS)),
        None => Some(name),
    }
}

/// Slash commands, local command output and system reminders are logged
/// as user turns wrapped in tags.
fn is_wrapper(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with('<') || text.starts_with("Caveat:")
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_owned(),
    }
}

/// The short id `claude attach` takes for every session that runs or ran
/// in the background, by session id, from `<claude>/jobs/*/state.json`.
fn jobs(claude: &Path) -> HashMap<String, String> {
    let mut jobs = HashMap::new();
    let Ok(dirs) = fs::read_dir(claude.join("jobs")) else {
        return jobs;
    };
    for dir in dirs.flatten() {
        let Some(state) = fs::read(dir.path().join("state.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        let get = |key: &str| state.get(key).and_then(Value::as_str).map(str::to_owned);
        let short =
            get("daemonShort").unwrap_or_else(|| dir.file_name().to_string_lossy().into_owned());
        for key in ["sessionId", "resumeSessionId"] {
            if let Some(id) = get(key) {
                jobs.insert(id, short.clone());
            }
        }
    }
    jobs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_lines(lines: &[&str]) -> LocalSession {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("00000000-0000-4000-8000-000000000001.jsonl");
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        scan(&path).unwrap()
    }

    #[test]
    fn reads_titles_prompts_and_replies_and_skips_tool_output() {
        let s = scan_lines(&[
            r#"{"type":"user","message":{"role":"user","content":"<local-command-caveat>Caveat: ignore</local-command-caveat>"},"isMeta":true,"cwd":"/srv/shop"}"#,
            r#"{"parentUuid":null,"type":"user","message":{"role":"user","content":"Cart totals are off by one cent"},"cwd":"/srv/shop"}"#,
            r#"{"parentUuid":"a","type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"huge output"}]},"cwd":"/srv/shop/sub"}"#,
            r#"{"parentUuid":"b","type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hidden"},{"type":"text","text":"The rounding\nhappens too early."}]},"cwd":"/srv/shop"}"#,
            r#"{"parentUuid":"c","type":"user","message":{"role":"user","content":"Can we add a regression test?"},"cwd":"/srv/shop"}"#,
            r#"{"type":"ai-title","aiTitle":"Old title","sessionId":"x"}"#,
            r#"{"type":"ai-title","aiTitle":"Checkout totals off by a cent","sessionId":"x"}"#,
            r#"{"type":"last-prompt","lastPrompt":"Can we add a regression test?","sessionId":"x"}"#,
            r#"{"type":"pr-link","sessionId":"x","prUrl":"https://git.example.com/shop/-/merge_requests/1"}"#,
            r#"{"type":"pr-link","sessionId":"x","prUrl":"https://git.example.com/shop/-/merge_requests/1"}"#,
        ]);
        assert_eq!(s.id, "00000000-0000-4000-8000-000000000001");
        assert_eq!(s.cwd.as_deref(), Some("/srv/shop"), "the first folder");
        assert_eq!(
            s.first_prompt.as_deref(),
            Some("Cart totals are off by one cent")
        );
        assert_eq!(
            s.prompts,
            "Cart totals are off by one cent\nCan we add a regression test?"
        );
        assert_eq!(s.chat, "The rounding happens too early.");
        assert_eq!(s.ai_title.as_deref(), Some("Checkout totals off by a cent"));
        assert_eq!(s.prs.len(), 1);
        assert!(s.listable());
    }

    #[test]
    fn a_session_started_with_a_slash_command_is_named_by_it() {
        let s = scan_lines(&[
            r#"{"parentUuid":null,"type":"user","message":{"role":"user","content":"<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>214</command-args>"},"cwd":"/srv/shop"}"#,
        ]);
        assert_eq!(s.first_prompt, None);
        assert_eq!(s.title(), "/review 214");
    }

    #[test]
    fn jobs_give_the_short_id_of_each_background_session() {
        let dir = tempfile::tempdir().unwrap();
        let job = dir.path().join("jobs/7c2e9a41");
        fs::create_dir_all(&job).unwrap();
        fs::write(
            job.join("state.json"),
            r#"{"sessionId":"7c2e9a41-0000-4000-8000-000000000001","resumeSessionId":"11111111-0000-4000-8000-000000000001","daemonShort":"7c2e9a41","state":"done"}"#,
        )
        .unwrap();
        let jobs = jobs(dir.path());
        assert_eq!(
            jobs.get("7c2e9a41-0000-4000-8000-000000000001")
                .map(String::as_str),
            Some("7c2e9a41")
        );
        assert_eq!(
            jobs.get("11111111-0000-4000-8000-000000000001")
                .map(String::as_str),
            Some("7c2e9a41"),
            "a resumed session attaches to the job that continued it"
        );
    }

    #[test]
    fn the_work_is_spread_and_nothing_is_lost() {
        let mut out = in_parallel((0..100).collect(), |n: u32| {
            n.is_multiple_of(2).then_some(n)
        });
        out.sort_unstable();
        assert_eq!(out, (0..100).step_by(2).collect::<Vec<_>>());
    }
}
