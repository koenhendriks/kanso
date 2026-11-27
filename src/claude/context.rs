use std::fmt::Write;
use std::sync::LazyLock;

use regex::Regex;

use crate::domain::{Comments, Issue, MergeRequest, MrDetail, MrState};

/// The ticket as Markdown, passed to Claude as extra system prompt.
/// Per review thread, so one long comment cannot crowd out the rest.
const THREAD_CHARS: usize = 600;
const MAX_THREADS: usize = 30;
const MR_DESCRIPTION_CHARS: usize = 2000;
/// The latest Jira comments handed to Claude.
const CONTEXT_COMMENTS: usize = 5;

/// The ticket and its merge requests as Markdown, passed to Claude as
/// extra system prompt. Review feedback comes before the description so
/// that truncating to the budget cuts the description, not the feedback.
pub fn build(
    issue: &Issue,
    mrs: &[(MergeRequest, Option<MrDetail>)],
    comments: Option<&Comments>,
    budget_chars: usize,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}: {}", issue.key, issue.summary);
    let _ = writeln!(out);

    let mut meta = vec![
        format!("Type: {}", issue.issue_type),
        format!("Status: {}", issue.status.name),
    ];
    if let Some(priority) = &issue.priority {
        meta.push(format!("Priority: {priority}"));
    }
    meta.push(format!(
        "Assignee: {}",
        issue
            .assignee
            .as_ref()
            .map_or("unassigned", |a| a.display_name.as_str())
    ));
    let _ = writeln!(out, "{}", meta.join(" · "));
    if !issue.labels.is_empty() {
        let _ = writeln!(out, "Labels: {}", issue.labels.join(", "));
    }
    if !issue.components.is_empty() {
        let _ = writeln!(out, "Components: {}", issue.components.join(", "));
    }
    let _ = writeln!(out, "Jira: {}", issue.url);
    let _ = writeln!(out);
    for (mr, detail) in mrs {
        write_merge_request(&mut out, mr, detail.as_ref());
    }
    if let Some(comments) = comments {
        write_comments(&mut out, comments);
    }
    let _ = writeln!(out, "## Description");
    let _ = writeln!(out);

    let description = issue.description_md.trim();
    if description.is_empty() {
        let _ = writeln!(out, "(no description)");
    } else {
        let remaining = budget_chars.saturating_sub(out.chars().count());
        let _ = writeln!(out, "{}", truncate(description, remaining, &issue.url));
    }
    out
}

/// Lines of a failed job's log handed to Claude, from the end.
const JOB_LOG_LINES: usize = 150;

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b[()][A-Z0-9]").expect("valid regex")
});

/// A merge request with its threads, the failed job asked about and the
/// ticket it belongs to, as Markdown for Claude's system prompt. The
/// ticket's description comes last, so the budget cuts that first.
pub fn build_mr(
    mr: &MergeRequest,
    detail: Option<&MrDetail>,
    ticket: Option<&Issue>,
    job: Option<(&str, &[String])>,
    budget_chars: usize,
) -> String {
    let mut out = String::new();
    write_merge_request(&mut out, mr, detail);
    if let Some((name, lines)) = job {
        let skip = lines.len().saturating_sub(JOB_LOG_LINES);
        let _ = writeln!(out, "## End of the log of the failed {name} job");
        let _ = writeln!(out);
        let _ = writeln!(out, "```text");
        for line in &lines[skip..] {
            let _ = writeln!(out, "{}", ANSI.replace_all(line, ""));
        }
        let _ = writeln!(out, "```");
        let _ = writeln!(out);
    }
    if let Some(issue) = ticket {
        let _ = writeln!(out, "## Ticket {}: {}", issue.key, issue.summary);
        let _ = writeln!(out);
        let _ = writeln!(out, "Jira: {}", issue.url);
        let _ = writeln!(out);
        let description = issue.description_md.trim();
        if !description.is_empty() {
            let remaining = budget_chars.saturating_sub(out.chars().count());
            let _ = writeln!(out, "{}", truncate(description, remaining, &issue.url));
        }
    }
    out
}

/// Recent Jira comments, before the description so the budget cuts that
/// first; often they hold what changed since the description was written.
fn write_comments(out: &mut String, comments: &Comments) {
    let recent = comments.latest.len().saturating_sub(CONTEXT_COMMENTS);
    let recent = &comments.latest[recent..];
    if recent.is_empty() {
        return;
    }
    let _ = writeln!(out, "## Recent comments");
    let _ = writeln!(out);
    for comment in recent {
        let when = comment
            .created
            .map(|at| format!(" ({})", at.strftime("%Y-%m-%d")))
            .unwrap_or_default();
        let body: String = comment.body_md.chars().take(THREAD_CHARS).collect();
        let body = body.trim().replace('\n', "\n  ");
        let _ = writeln!(out, "- {}{when}: {body}", comment.author);
    }
    let _ = writeln!(out);
}

fn write_merge_request(out: &mut String, mr: &MergeRequest, detail: Option<&MrDetail>) {
    let state = match mr.state {
        MrState::Opened if mr.draft => "draft",
        MrState::Opened => "open",
        MrState::Merged => "merged",
        MrState::Closed => "closed",
    };
    let _ = writeln!(
        out,
        "## Merge request {} ({state}): {}",
        mr.reference(),
        mr.title
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Project: {} · Branch: {}",
        mr.project, mr.source_branch
    );
    let _ = writeln!(out, "URL: {}", mr.web_url);
    if mr.state == MrState::Opened && !mr.partial {
        let mut facts = Vec::new();
        if let Some(pipeline) = mr.pipeline {
            facts.push(format!("pipeline {}", pipeline.label()));
        }
        if let Some((given, required)) = mr.approvals() {
            facts.push(format!("approvals {given}/{required}"));
        }
        if mr.unresolved_threads > 0 {
            facts.push(format!(
                "{} unresolved review threads",
                mr.unresolved_threads
            ));
        }
        if mr.conflicts {
            facts.push("has merge conflicts".into());
        }
        if !facts.is_empty() {
            let _ = writeln!(out, "Status: {}", facts.join(" · "));
        }
    }
    let _ = writeln!(out);
    let Some(detail) = detail else {
        return;
    };
    let description = detail.description.trim();
    if !description.is_empty() {
        let description: String = description.chars().take(MR_DESCRIPTION_CHARS).collect();
        let _ = writeln!(out, "### Description");
        let _ = writeln!(out);
        let _ = writeln!(out, "{description}");
        let _ = writeln!(out);
    }
    if !detail.threads.is_empty() {
        let _ = writeln!(out, "### Unresolved review threads");
        let _ = writeln!(out);
        for thread in detail.threads.iter().take(MAX_THREADS) {
            let location = thread
                .location
                .as_deref()
                .map(|l| format!(" on `{l}`"))
                .unwrap_or_default();
            let body: String = thread.body.chars().take(THREAD_CHARS).collect();
            let body = body.trim().replace('\n', "\n  ");
            let _ = writeln!(out, "- {}{location}: {body}", thread.author);
            for reply in &thread.replies {
                let body: String = reply.body.chars().take(THREAD_CHARS).collect();
                let body = body.trim().replace('\n', "\n    ");
                let _ = writeln!(out, "  - {} replied: {body}", reply.author);
            }
        }
        let _ = writeln!(out);
    }
    if !detail.failed_jobs.is_empty() {
        let _ = writeln!(out, "### Failed pipeline jobs");
        let _ = writeln!(out);
        for job in &detail.failed_jobs {
            let link = job
                .web_url
                .as_deref()
                .map(|u| format!(" ({u})"))
                .unwrap_or_default();
            let _ = writeln!(out, "- {} in stage {}{link}", job.name, job.stage);
        }
        let _ = writeln!(out);
    }
}

fn truncate(text: &str, max_chars: usize, url: &str) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max_chars).collect();
    // Prefer to stop at a paragraph or line boundary over mid-sentence.
    let cut = match cut.rfind("\n\n").or_else(|| cut.rfind('\n')) {
        Some(at) if at > max_chars / 2 => cut[..at].to_owned(),
        _ => cut,
    };
    format!("{cut}\n\n[Truncated. Full ticket: {url}]")
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;

    use super::*;
    use crate::domain::board::tests::issue;

    #[test]
    fn full_context() {
        let mut ticket = issue("KAN-7", "1", 0);
        ticket.summary = "Add CSV export".into();
        ticket.priority = Some("High".into());
        ticket.labels = vec!["billing".into()];
        ticket.description_md =
            "Finance needs a CSV.\n\n## Acceptance criteria\n\n- has headers".into();
        let comment = |n: usize| crate::domain::Comment {
            author: format!("Person {n}"),
            created: Some(jiff::Timestamp::from_second(1_764_000_000 + n as i64 * 86_400).unwrap()),
            body_md: format!("Comment {n}\nwith a second line"),
        };
        // Seven loaded, the latest five go to Claude.
        let comments = Comments {
            latest: (1..=7).map(comment).collect(),
            total: 9,
        };
        assert_snapshot!(build(&ticket, &[], Some(&comments), 10_000));
    }

    #[test]
    fn long_descriptions_are_cut_at_a_paragraph() {
        let mut ticket = issue("KAN-8", "1", 0);
        ticket.description_md = format!("{}\n\n{}", "a".repeat(150), "b".repeat(500));
        let context = build(&ticket, &[], None, 400);
        assert!(context.contains(&"a".repeat(150)));
        assert!(!context.contains("bb"));
        assert!(
            context
                .contains("[Truncated. Full ticket: https://example.atlassian.net/browse/KAN-8]")
        );
    }

    #[test]
    fn merge_request_feedback_comes_before_the_description() {
        use crate::domain::PipelineStatus;
        use crate::domain::link::tests::mr;
        use crate::domain::mr::{FailedJob, ReviewThread};

        let mut ticket = issue("KAN-9", "1", 0);
        ticket.summary = "Add CSV export".into();
        ticket.description_md = "x".repeat(5000);
        let mut open = mr(482, "KAN-9-add-csv-export", "Add CSV export");
        open.pipeline = Some(PipelineStatus::Failed);
        open.approved_by = vec!["ada".into()];
        open.approvals_left = 1;
        open.unresolved_threads = 1;
        let detail = MrDetail {
            description: "Adds a CSV export for finance.".into(),
            threads: vec![ReviewThread {
                id: String::new(),
                author: "Ada".into(),
                location: Some("app/Export.php:41".into()),
                body: "This loads every invoice into memory.\nStream it instead.".into(),
                created_at: None,
                replies: vec![crate::domain::mr::ThreadNote {
                    author: "Me".into(),
                    body: "Would a cursor do?".into(),
                    created_at: None,
                }],
            }],
            failed_jobs: vec![FailedJob {
                id: Some(7001),
                name: "phpunit".into(),
                stage: "test".into(),
                web_url: None,
            }],
        };
        let context = build(&ticket, &[(open, Some(detail))], None, 1200);
        assert_snapshot!(context);
        assert!(
            context.contains("[Truncated."),
            "the description gave way, not the feedback"
        );
    }

    #[test]
    fn merge_request_context_has_the_job_log_without_colors_and_the_ticket() {
        use crate::domain::link::tests::mr;

        let mut ticket = issue("KAN-9", "1", 0);
        ticket.summary = "Add CSV export".into();
        ticket.description_md = "Finance needs a CSV.".into();
        let log: Vec<String> = (1..=200)
            .map(|n| format!("\x1b[31;1mline {n}\x1b[0m"))
            .collect();
        let context = build_mr(
            &mr(482, "KAN-9-export", "Add CSV export"),
            None,
            Some(&ticket),
            Some(("phpunit", &log)),
            10_000,
        );
        assert!(context.contains("## End of the log of the failed phpunit job"));
        assert!(context.contains("\nline 200\n"), "colors are stripped");
        assert!(!context.contains("line 50\n"), "only the end of the log");
        assert!(context.contains("line 51\n"));
        assert!(context.ends_with("Finance needs a CSV.\n"));
    }
}
