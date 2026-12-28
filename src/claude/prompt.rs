//! The first message Claude gets, per kind of task. Each kind has a
//! Markdown file in `<config dir>/prompts/`, written with Kanso's default on
//! startup when missing, so it can be edited.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    Ticket,
    /// Someone else's merge request.
    Review,
    /// One of my own merge requests.
    Feedback,
    ThreadFeedback,
    ThreadReview,
    FailedJob,
    /// A new chat from the Claude view, linked to a ticket or merge
    /// request or to nothing.
    Chat,
    /// A Slack thread or conversation, from the Slack view.
    SlackThread,
    /// A Sentry issue, from the Sentry view.
    Sentry,
    /// A mail conversation, from the Mail view.
    Mail,
    /// The whole inbox, from the Mail view's top row.
    Inbox,
    /// A whole focus item of the daily summary, from the Dashboard.
    SummaryItem,
    /// The Dashboard's daily summary, written by `claude -p`, not a session.
    Daily,
}

impl PromptKind {
    pub const ALL: [Self; 13] = [
        Self::Ticket,
        Self::Review,
        Self::Feedback,
        Self::ThreadFeedback,
        Self::ThreadReview,
        Self::FailedJob,
        Self::SlackThread,
        Self::Sentry,
        Self::Mail,
        Self::Inbox,
        Self::SummaryItem,
        Self::Daily,
        Self::Chat,
    ];

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Ticket => "ticket.md",
            Self::Review => "mr-review.md",
            Self::Feedback => "mr-feedback.md",
            Self::ThreadFeedback => "thread-feedback.md",
            Self::ThreadReview => "thread-review.md",
            Self::FailedJob => "failed-job.md",
            Self::Chat => "chat.md",
            Self::SlackThread => "slack.md",
            Self::Sentry => "sentry.md",
            Self::Mail => "mail.md",
            Self::Inbox => "inbox.md",
            Self::SummaryItem => "summary-item.md",
            Self::Daily => "daily.md",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Ticket => "Ticket",
            Self::Review => "Review",
            Self::Feedback => "My merge request",
            Self::ThreadFeedback => "Thread on mine",
            Self::ThreadReview => "Thread to review",
            Self::FailedJob => "Failed job",
            Self::Chat => "New chat",
            Self::SlackThread => "Slack thread",
            Self::Sentry => "Sentry issue",
            Self::Mail => "Mail conversation",
            Self::Inbox => "Inbox",
            Self::SummaryItem => "Summary item",
            Self::Daily => "Daily summary",
        }
    }

    /// What a session started with it is doing, as the Claude view says.
    pub fn doing(self) -> &'static str {
        match self {
            Self::Ticket => "working on the ticket",
            Self::Review => "reviewing the merge request",
            Self::Feedback => "picking up review feedback",
            Self::ThreadFeedback => "addressing a review thread",
            Self::ThreadReview => "following up a review thread",
            Self::FailedJob => "fixing a failed pipeline job",
            Self::Chat => "chatting",
            Self::SlackThread => "following up a Slack thread",
            Self::Sentry => "looking into a Sentry issue",
            Self::Mail => "on a mail conversation",
            Self::Inbox => "going through the inbox",
            Self::SummaryItem => "on an item of the daily summary",
            Self::Daily => "summarizing the day",
        }
    }

    /// When `c` uses it, as a sentence.
    pub fn used_for(self) -> &'static str {
        match self {
            Self::Ticket => "Used when c starts Claude on a ticket, to work on it.",
            Self::Review => {
                "Used when c starts Claude on someone else's merge request, to review it."
            }
            Self::Feedback => {
                "Used when c starts Claude on one of your merge requests, to pick up its threads and failed jobs."
            }
            Self::ThreadFeedback => {
                "Used when c starts Claude on a review thread of your merge request, to address it."
            }
            Self::ThreadReview => {
                "Used when c starts Claude on a review thread of someone else's merge request, to follow it up."
            }
            Self::FailedJob => "Used when c starts Claude on a failed pipeline job, to fix it.",
            Self::Chat => {
                "Used when a new chat starts from the Claude view. Empty, Claude waits for your first message."
            }
            Self::SlackThread => {
                "Used when c starts Claude in the Slack view, on a thread or a conversation."
            }
            Self::Sentry => "Used when c starts Claude in the Sentry view, on an issue.",
            Self::Mail => "Used when c starts Claude in the Mail view, on a conversation.",
            Self::Inbox => {
                "Used when c starts Claude in the Mail view on its top row, about the whole inbox."
            }
            Self::SummaryItem => {
                "Used when c starts Claude on a whole item of the Dashboard's daily summary, with everything it is about."
            }
            Self::Daily => {
                "Used once a day, and by S on the Dashboard, to write the summary of what to focus on today."
            }
        }
    }

    pub fn default_text(self) -> &'static str {
        match self {
            Self::Ticket => include_str!("../../prompts/ticket.md"),
            Self::Review => include_str!("../../prompts/mr-review.md"),
            Self::Feedback => include_str!("../../prompts/mr-feedback.md"),
            Self::ThreadFeedback => include_str!("../../prompts/thread-feedback.md"),
            Self::ThreadReview => include_str!("../../prompts/thread-review.md"),
            Self::FailedJob => include_str!("../../prompts/failed-job.md"),
            Self::Chat => include_str!("../../prompts/chat.md"),
            Self::SlackThread => include_str!("../../prompts/slack.md"),
            Self::Sentry => include_str!("../../prompts/sentry.md"),
            Self::Mail => include_str!("../../prompts/mail.md"),
            Self::Inbox => include_str!("../../prompts/inbox.md"),
            Self::SummaryItem => include_str!("../../prompts/summary-item.md"),
            Self::Daily => include_str!("../../prompts/daily.md"),
        }
    }
}

/// `prompts/` next to the config file.
pub fn dir(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("prompts")
}

/// Writes the default of every prompt that has no file yet. A customised
/// `claude.initial_prompt` from before prompt files existed seeds
/// `ticket.md`.
pub fn write_defaults(dir: &Path, ticket_seed: Option<&str>) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for kind in PromptKind::ALL {
        let path = dir.join(kind.file_name());
        if path.exists() {
            continue;
        }
        let text = match (kind, ticket_seed) {
            (PromptKind::Ticket, Some(seed)) => format!("{}\n", seed.trim()),
            _ => kind.default_text().to_owned(),
        };
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// The prompt file's text as it is, the default when there is no file.
pub fn read(dir: &Path, kind: PromptKind) -> std::io::Result<String> {
    match std::fs::read_to_string(dir.join(kind.file_name())) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(kind.default_text().to_owned())
        }
        other => other,
    }
}

pub fn save(dir: &Path, kind: PromptKind, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let text = format!("{}\n", text.trim_end());
    std::fs::write(dir.join(kind.file_name()), text)
}

/// The prompt file's text, or the default when it cannot be read.
pub fn load(dir: &Path, kind: PromptKind) -> String {
    let path = dir.join(kind.file_name());
    std::fs::read_to_string(&path).unwrap_or_else(|err| {
        tracing::warn!(path = %path.display(), %err, "using the default prompt");
        kind.default_text().to_owned()
    })
}

static COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->").expect("valid regex"));

/// Drops `<!-- -->` comments and fills in `{name}` variables. Unknown
/// names stay as they are, so a typo shows up in the prompt.
pub fn render(template: &str, vars: &[(String, String)]) -> String {
    let mut text = COMMENT.replace_all(template, "").trim().to_owned();
    for (name, value) in vars {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_drops_comments_and_fills_variables() {
        let vars = [
            ("key".to_owned(), "KAN-1".to_owned()),
            ("summary".to_owned(), "Export".to_owned()),
        ];
        assert_eq!(
            render(
                "<!--\nnotes {key}\n-->\nWork on {key}: {summary} {typo}\n",
                &vars
            ),
            "Work on KAN-1: Export {typo}"
        );
    }

    #[test]
    fn every_default_renders_without_leftover_comments() {
        for kind in PromptKind::ALL {
            let text = render(kind.default_text(), &[]);
            // A new chat waits for the first message.
            assert_eq!(text.is_empty(), kind == PromptKind::Chat, "{kind:?}");
            assert!(!text.contains("<!--"), "{kind:?}");
        }
    }

    #[test]
    fn missing_files_get_defaults_and_edited_ones_stay() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("prompts");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mr-review.md"), "My review prompt").unwrap();

        write_defaults(&dir, Some("Old {key} prompt")).unwrap();
        assert_eq!(load(&dir, PromptKind::Review), "My review prompt");
        assert_eq!(load(&dir, PromptKind::Ticket), "Old {key} prompt\n");
        assert_eq!(
            load(&dir, PromptKind::FailedJob),
            PromptKind::FailedJob.default_text()
        );
    }
}
