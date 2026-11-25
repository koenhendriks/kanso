use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::theme;
use crate::domain::{MergeRequest, MrState, PipelineStatus};

/// Compact status of a merge request, e.g. `!482 ✓ 1/2 ✎2`: pipeline,
/// approvals given/required and unresolved threads. Merged and closed
/// merge requests only show their state.
pub fn badge(mr: &MergeRequest) -> Vec<Span<'static>> {
    let current = theme::current();
    let reference = mr.reference();
    match mr.state {
        MrState::Merged => {
            return vec![Span::styled(
                format!("{reference} merged"),
                Style::new().fg(current.green),
            )];
        }
        MrState::Closed => {
            return vec![Span::styled(
                format!("{reference} closed"),
                theme::muted().add_modifier(Modifier::CROSSED_OUT),
            )];
        }
        MrState::Opened => {}
    }

    let mut spans = vec![Span::styled(reference, theme::bold())];
    if mr.draft {
        spans.push(Span::styled(" draft", theme::muted()));
    }
    if let Some((symbol, style)) = mr.pipeline.and_then(pipeline_symbol) {
        spans.push(Span::styled(format!(" {symbol}"), style));
    }
    if !mr.partial {
        if let Some((given, required)) = mr.approvals() {
            let style = if given >= required {
                Style::new().fg(current.green)
            } else {
                Style::new()
            };
            spans.push(Span::styled(format!(" {given}/{required}"), style));
        }
        if mr.unresolved_threads > 0 {
            spans.push(Span::styled(
                format!(" ✎{}", mr.unresolved_threads),
                Style::new().fg(current.accent),
            ));
        }
    }
    if mr.conflicts {
        spans.push(Span::styled(" ⚠", Style::new().fg(current.red)));
    }
    spans
}

fn pipeline_symbol(status: PipelineStatus) -> Option<(&'static str, Style)> {
    let current = theme::current();
    match status {
        PipelineStatus::Success => Some(("✓", Style::new().fg(current.green))),
        PipelineStatus::Failed => Some(("✗", Style::new().fg(current.red))),
        PipelineStatus::Running => Some(("●", Style::new().fg(current.accent))),
        PipelineStatus::Pending => Some(("○", theme::muted())),
        PipelineStatus::Canceled => Some(("⊘", theme::muted())),
        PipelineStatus::Manual => Some(("▶", theme::muted())),
        PipelineStatus::Skipped | PipelineStatus::Other => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::link::tests::mr;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn open_mr_shows_pipeline_approvals_and_threads() {
        let mut open = mr(482, "ORB-1", "x");
        open.pipeline = Some(PipelineStatus::Success);
        open.approved_by = vec!["ada".into()];
        open.approvals_left = 1;
        open.unresolved_threads = 2;
        assert_eq!(text(&badge(&open)), "!482 ✓ 1/2 ✎2");

        open.draft = true;
        open.conflicts = true;
        open.pipeline = Some(PipelineStatus::Failed);
        assert_eq!(text(&badge(&open)), "!482 draft ✗ 1/2 ✎2 ⚠");
    }

    #[test]
    fn no_approval_rules_means_no_fraction() {
        let mut open = mr(7, "ORB-1", "x");
        open.approvals_left = 0;
        assert_eq!(text(&badge(&open)), "!7");
    }

    #[test]
    fn partial_and_finished_mrs_show_less() {
        let mut partial = mr(9, "ORB-1", "x");
        partial.partial = true;
        partial.unresolved_threads = 3;
        assert_eq!(text(&badge(&partial)), "!9");

        let mut merged = mr(10, "ORB-1", "x");
        merged.state = MrState::Merged;
        assert_eq!(text(&badge(&merged)), "!10 merged");
    }
}
