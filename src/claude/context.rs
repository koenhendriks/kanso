use std::fmt::Write;

use crate::domain::Issue;

/// The ticket as Markdown, passed to Claude as extra system prompt.
pub fn build(issue: &Issue, budget_chars: usize) -> String {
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
        assert_snapshot!(build(&ticket, 10_000));
    }

    #[test]
    fn long_descriptions_are_cut_at_a_paragraph() {
        let mut ticket = issue("KAN-8", "1", 0);
        ticket.description_md = format!("{}\n\n{}", "a".repeat(150), "b".repeat(500));
        let context = build(&ticket, 400);
        assert!(context.contains(&"a".repeat(150)));
        assert!(!context.contains("bb"));
        assert!(
            context
                .contains("[Truncated. Full ticket: https://example.atlassian.net/browse/KAN-8]")
        );
    }
}
