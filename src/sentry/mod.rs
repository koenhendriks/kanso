//! Sentry issues through the `sentry` CLI (cli.sentry.dev), which keeps the
//! sign-in, works with self-hosted Sentry and knows the user's organization:
//! Kanso holds no Sentry token of its own. `issue list --json` for the list,
//! `issue view --json` (the issue with its latest event) for the details.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use serde_json::Value;

use crate::config::SentryConfig;
use crate::domain::sentry::{SentryDetail, SentryException, SentryFrame, SentryIssue};

/// A listing of a whole organization takes a few seconds; a hung CLI should
/// not hold the view in Loading forever.
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct SentryClient {
    program: String,
    /// `org/` or `org/project`; empty asks the CLI for the organization.
    target: String,
    query: String,
    limit: u32,
    /// The organization found for an empty target, asked for once.
    found: Arc<tokio::sync::OnceCell<String>>,
}

impl SentryClient {
    async fn run(&self, args: &[&str]) -> Result<Value, String> {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args(args)
            // Away from any checkout, so the CLI does not guess a project
            // from the directory Kanso was started in.
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(TIMEOUT, command.output())
            .await
            .map_err(|_| "the sentry CLI did not answer within a minute".to_owned())?
            .map_err(|err| format!("could not run {}: {err}", self.program))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = stderr
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map_or("no message", |line| line.trim_start_matches("Error: "));
            tracing::debug!(code = ?output.status.code(), args = ?args.first(), "sentry CLI failed");
            // 10 to 19 are the CLI's sign-in errors.
            return Err(match output.status.code() {
                Some(10..=19) => "Sentry: not signed in; run sentry auth login".to_owned(),
                _ => format!("Sentry: {message}"),
            });
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|err| format!("Sentry: unexpected output from the CLI: {err}"))
    }

    async fn target(&self) -> Result<String, String> {
        if !self.target.is_empty() {
            return Ok(self.target.clone());
        }
        self.found
            .get_or_try_init(|| async {
                let orgs = self.run(&["org", "list", "--json"]).await?;
                let slugs: Vec<&str> = orgs
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|org| org["slug"].as_str())
                    .collect();
                match slugs.as_slice() {
                    [one] => Ok(format!("{one}/")),
                    [] => Err("Sentry: no organization to list issues of".to_owned()),
                    _ => Err(format!(
                        "Sentry: several organizations ({}); set sentry.target",
                        slugs.join(", ")
                    )),
                }
            })
            .await
            .cloned()
    }

    pub async fn issues(&self) -> Result<Vec<SentryIssue>, String> {
        let target = self.target().await?;
        let limit = self.limit.to_string();
        let mut args = vec![
            "issue",
            "list",
            target.as_str(),
            "--json",
            "--limit",
            &limit,
        ];
        args.extend(["--sort", "date"]);
        if !self.query.trim().is_empty() {
            args.extend(["--query", self.query.as_str()]);
        }
        let page = self.run(&args).await?;
        let list = page["data"].as_array().or_else(|| page.as_array());
        Ok(list.into_iter().flatten().filter_map(issue).collect())
    }

    pub async fn detail(&self, short_id: &str) -> Result<(SentryIssue, SentryDetail), String> {
        let value = self.run(&["issue", "view", short_id, "--json"]).await?;
        let found = issue(&value).ok_or("Sentry: the issue came back without its id")?;
        Ok((found, detail(&value["event"])))
    }

    pub async fn set_status(
        &self,
        short_id: &str,
        change: crate::domain::sentry::StatusChange,
    ) -> Result<(), String> {
        let mut args = vec!["issue"];
        args.extend(change.args());
        args.extend([short_id, "--json"]);
        self.run(&args).await.map(|_| ())
    }

    /// For `kanso doctor`: who the CLI is signed in as.
    pub async fn whoami(&self) -> Result<String, String> {
        let me = self.run(&["auth", "whoami", "--json"]).await?;
        Ok(me["email"]
            .as_str()
            .or(me["name"].as_str())
            .or(me["username"].as_str())
            .unwrap_or("someone")
            .to_owned())
    }
}

/// The client: `Ok(None)` when Sentry is turned off, `Err` when the CLI is
/// not installed.
pub fn client(config: &SentryConfig) -> Result<Option<SentryClient>, String> {
    if !config.enabled {
        return Ok(None);
    }
    if !installed(&config.program) {
        return Err(format!(
            "the {} CLI is not installed; see cli.sentry.dev",
            config.program
        ));
    }
    Ok(Some(SentryClient {
        program: config.program.clone(),
        target: config.target.trim().to_owned(),
        query: config.query.clone(),
        limit: config.limit.clamp(1, 1000),
        found: Arc::default(),
    }))
}

fn installed(program: &str) -> bool {
    let program = crate::config::expand_tilde(program);
    if program.components().count() > 1 {
        return program.is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(&program).is_file()))
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn number(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0)
}

fn time(value: &Value) -> Option<Timestamp> {
    value.as_str()?.parse().ok()
}

fn some(value: &Value) -> Option<String> {
    Some(text(value)).filter(|s| !s.is_empty())
}

fn issue(value: &Value) -> Option<SentryIssue> {
    let short_id = some(&value["shortId"])?;
    let assignee = &value["assignedTo"];
    Some(SentryIssue {
        id: text(&value["id"]),
        short_id,
        title: text(&value["title"]),
        culprit: text(&value["culprit"]),
        project: text(&value["project"]["slug"]),
        level: some(&value["level"]).unwrap_or_else(|| "error".to_owned()),
        status: text(&value["status"]),
        substatus: some(&value["substatus"]),
        priority: some(&value["priority"]),
        count: number(&value["count"]),
        users: number(&value["userCount"]),
        first_seen: time(&value["firstSeen"]),
        last_seen: time(&value["lastSeen"]),
        permalink: text(&value["permalink"]),
        assignee: some(&assignee["name"]).or_else(|| some(&assignee["email"])),
        unhandled: value["isUnhandled"].as_bool().unwrap_or(false),
        annotations: value["annotations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| match a {
                Value::String(s) => Some((s.clone(), String::new())),
                _ => Some((some(&a["displayName"])?, text(&a["url"]))),
            })
            .collect(),
    })
}

fn detail(event: &Value) -> SentryDetail {
    let mut detail = SentryDetail {
        event_id: text(&event["eventID"]),
        at: time(&event["dateCreated"]).or_else(|| time(&event["dateReceived"])),
        message: text(&event["message"]),
        release: some(&event["release"]["version"]).or_else(|| some(&event["release"])),
        ..SentryDetail::default()
    };
    for tag in event["tags"].as_array().into_iter().flatten() {
        let (key, value) = (text(&tag["key"]), text(&tag["value"]));
        if key == "environment" {
            detail.environment = Some(value.clone());
        }
        if !key.is_empty() {
            detail.tags.push((key, value));
        }
    }
    for entry in event["entries"].as_array().into_iter().flatten() {
        let data = &entry["data"];
        match entry["type"].as_str() {
            Some("exception") => {
                let values = data["values"].as_array().into_iter().flatten();
                // Sentry lists them outermost first; the cause reads first.
                detail.exceptions = values.rev().map(exception).collect();
            }
            Some("message") if detail.message.is_empty() => {
                detail.message = some(&data["formatted"])
                    .or_else(|| some(&data["message"]))
                    .unwrap_or_default();
            }
            Some("request") => {
                let url = text(&data["url"]);
                if !url.is_empty() {
                    let method = text(&data["method"]);
                    detail.request = Some(format!("{method} {url}").trim().to_owned());
                }
            }
            _ => {}
        }
    }
    detail
}

fn exception(value: &Value) -> SentryException {
    let frames = value["stacktrace"]["frames"].as_array();
    SentryException {
        kind: text(&value["type"]),
        value: text(&value["value"]),
        handled: value["mechanism"]["handled"].as_bool(),
        // Sentry lists frames outermost first.
        frames: frames.into_iter().flatten().rev().map(frame).collect(),
    }
}

fn frame(value: &Value) -> SentryFrame {
    let line = value["lineNo"].as_u64();
    let code = value["context"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|pair| pair[0].as_u64() == line && line.is_some())
        .and_then(|pair| some(&pair[1]));
    SentryFrame {
        file: some(&value["filename"])
            .or_else(|| some(&value["absPath"]))
            .or_else(|| some(&value["module"]))
            .unwrap_or_default(),
        function: text(&value["function"]),
        line,
        in_app: value["inApp"].as_bool().unwrap_or(false),
        code,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[tokio::test]
    #[ignore = "runs the real sentry CLI"]
    async fn the_real_cli_lists_and_shows_issues() {
        let client = client(&SentryConfig {
            limit: 5,
            ..SentryConfig::default()
        })
        .unwrap()
        .unwrap();
        let issues = client.issues().await.unwrap();
        assert!(!issues.is_empty());
        for issue in &issues {
            eprintln!(
                "{} {} {} {}",
                issue.short_id, issue.level, issue.count, issue.title
            );
        }
        let (found, detail) = client.detail(&issues[0].short_id).await.unwrap();
        eprintln!(
            "{} {:?} {:?}",
            found.short_id, detail.release, detail.environment
        );
        eprintln!(
            "{}",
            detail
                .to_text(&found)
                .lines()
                .take(25)
                .collect::<Vec<_>>()
                .join("\n")
        );
        eprintln!("signed in as {}", client.whoami().await.unwrap());
    }

    #[test]
    fn an_issue_reads_from_the_list() {
        let found = issue(&json!({
            "id": "4512", "shortId": "STOREFRONT-1A", "title": "TypeError: total is undefined",
            "culprit": "checkout/summary", "count": "12", "userCount": 3,
            "level": "error", "status": "unresolved", "substatus": "ongoing",
            "firstSeen": "2026-12-01T10:00:00Z", "lastSeen": "2026-12-14T09:30:00.123Z",
            "permalink": "https://sentry.example.com/organizations/acme/issues/4512/",
            "project": {"slug": "storefront"}, "assignedTo": {"name": "Ada"},
            "isUnhandled": true,
            "annotations": [{"displayName": "acme/storefront#12", "url": "https://git.example.com/acme/storefront/-/issues/12"}]
        }))
        .unwrap();
        assert_eq!(found.short_id, "STOREFRONT-1A");
        assert_eq!((found.count, found.users), (12, 3));
        assert_eq!(found.project, "storefront");
        assert_eq!(found.assignee.as_deref(), Some("Ada"));
        assert!(found.last_seen.is_some());
        assert_eq!(found.annotations[0].0, "acme/storefront#12");
    }

    #[test]
    fn the_latest_event_gives_the_cause_first_and_no_request_details() {
        let event = json!({
            "eventID": "abc", "dateCreated": "2026-12-14T09:30:00Z",
            "release": {"version": "storefront@1.4.0"},
            "tags": [{"key": "environment", "value": "production"}, {"key": "browser", "value": "Firefox"}],
            "entries": [
                {"type": "exception", "data": {"values": [
                    {"type": "PaymentError", "value": "charge failed", "mechanism": {"handled": false},
                     "stacktrace": {"frames": [{"filename": "app.js", "function": "main", "lineNo": 1, "inApp": true}]}},
                    {"type": "TypeError", "value": "total is undefined",
                     "stacktrace": {"frames": [
                        {"filename": "vendor.js", "function": "run", "lineNo": 9, "inApp": false},
                        {"filename": "summary.js", "function": "total", "lineNo": 42, "inApp": true,
                         "context": [[41, "const t = cart.items"], [42, "return t.total.sum"]]}
                     ]}}
                ]}},
                {"type": "request", "data": {"method": "POST", "url": "https://shop.example.com/checkout",
                    "headers": [["Cookie", "secret"]], "data": {"card": "4111"}}}
            ]
        });
        let detail = detail(&event);
        assert_eq!(detail.environment.as_deref(), Some("production"));
        assert_eq!(detail.release.as_deref(), Some("storefront@1.4.0"));
        assert_eq!(detail.exceptions[0].kind, "TypeError");
        let top = &detail.exceptions[0].frames[0];
        assert_eq!((top.function.as_str(), top.line), ("total", Some(42)));
        assert_eq!(top.code.as_deref(), Some("return t.total.sum"));
        assert_eq!(detail.exceptions[1].handled, Some(false));
        assert_eq!(
            detail.request.as_deref(),
            Some("POST https://shop.example.com/checkout")
        );
        let text = format!("{detail:?}");
        assert!(!text.contains("secret") && !text.contains("4111"), "{text}");
    }
}
