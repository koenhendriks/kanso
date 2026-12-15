//! Which merge requests belong to which Jira tickets.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use super::issue::IssueKey;
use super::mr::{MergeRequest, MrId, MrState};

static KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b([A-Z][A-Z0-9]+-[0-9]+)\b").expect("valid regex"));

/// Ticket keys mentioned in a branch name or title, upper-cased. Branches
/// like `feature/orb-123-thing` match too.
pub fn keys_in(text: &str) -> Vec<IssueKey> {
    let mut seen = HashSet::new();
    KEY.captures_iter(text)
        .map(|c| c[1].to_ascii_uppercase())
        .filter(|k| seen.insert(k.clone()))
        .map(IssueKey)
        .collect()
}

/// The tickets a merge request names, most telling first: its branch, its
/// title, then its description.
pub fn ticket_keys(mr: &MergeRequest) -> Vec<IssueKey> {
    let mut keys = keys_in(&mr.source_branch);
    // A ticket named by the branch wins: tickets its description
    // mentions are then related work, not the ticket itself.
    let mentions: &[IssueKey] = if keys.is_empty() { &mr.mentions } else { &[] };
    for key in keys_in(&mr.title)
        .into_iter()
        .chain(mentions.iter().cloned())
    {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// Links every merge request to the tickets its source branch, title or
/// description mentions; when the branch names a ticket, description
/// mentions are ignored. Only keys of tickets Kanso knows about count, so
/// `UTF-8` in a title is not mistaken for a ticket. Per ticket, open MRs come first,
/// then the most recently updated.
pub fn link<'a>(
    mrs: impl IntoIterator<Item = &'a MergeRequest>,
    known: &HashSet<IssueKey>,
) -> HashMap<IssueKey, Vec<MrId>> {
    let mut links: HashMap<IssueKey, Vec<&MergeRequest>> = HashMap::new();
    for mr in mrs {
        for key in ticket_keys(mr).into_iter().filter(|k| known.contains(k)) {
            links.entry(key).or_default().push(mr);
        }
    }
    links
        .into_iter()
        .map(|(key, mut mrs)| {
            mrs.sort_by(|a, b| {
                (a.state != MrState::Opened)
                    .cmp(&(b.state != MrState::Opened))
                    .then(b.updated_at.cmp(&a.updated_at))
            });
            (key, mrs.into_iter().map(|mr| mr.id.clone()).collect())
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::domain::mr::GitlabUser;

    pub fn mr(iid: u64, branch: &str, title: &str) -> MergeRequest {
        MergeRequest {
            id: MrId::new("group/api", iid),
            project: "group/api".into(),
            iid,
            title: title.into(),
            source_branch: branch.into(),
            state: MrState::Opened,
            draft: false,
            pipeline: None,
            pipeline_id: None,
            approved: false,
            approvals_left: 1,
            approved_by: vec![],
            unresolved_threads: 0,
            conflicts: false,
            merge_status: "mergeable".into(),
            author: GitlabUser {
                username: "me".into(),
                name: "Me".into(),
            },
            reviewers: vec![],
            assignees: vec![],
            reviewer_ids: vec![],
            assignee_ids: vec![],
            web_url: format!("https://gitlab.example.com/group/api/-/merge_requests/{iid}"),
            updated_at: Timestamp::from_second(iid as i64).unwrap(),
            merged_at: None,
            mentions: vec![],
            sentry_refs: vec![],
            authored_by_me: true,
            review_requested: false,
            partial: false,
            my_review: crate::domain::MyReview::Open,
        }
    }

    #[test]
    fn finds_keys_in_branches_and_titles() {
        assert_eq!(
            keys_in("feature/orb-123-add-export"),
            [IssueKey::from("ORB-123")]
        );
        assert_eq!(
            keys_in("ORB-1: fix, see ORB-2 and ORB-1"),
            [IssueKey::from("ORB-1"), "ORB-2".into()]
        );
        assert!(keys_in("main").is_empty());
    }

    #[test]
    fn links_only_known_tickets_open_and_recent_first() {
        let known: HashSet<IssueKey> = ["ORB-1".into(), "ORB-2".into()].into();
        let mut merged = mr(5, "ORB-1-old-attempt", "Old attempt");
        merged.state = MrState::Merged;
        let mrs = [
            mr(3, "ORB-1-export", "Export"),
            merged,
            mr(7, "ORB-1-follow-up", "Follow up"),
            mr(8, "main", "Fix ORB-2 and UTF-8 handling"),
        ];
        let links = link(&mrs, &known);
        assert_eq!(
            links[&IssueKey::from("ORB-1")],
            [
                MrId::new("group/api", 7),
                MrId::new("group/api", 3),
                MrId::new("group/api", 5)
            ]
        );
        assert_eq!(links[&IssueKey::from("ORB-2")], [MrId::new("group/api", 8)]);
        assert!(!links.contains_key(&IssueKey::from("UTF-8")));
    }

    #[test]
    fn branch_tickets_win_over_description_mentions() {
        // Like !1222: the branch names ORB-18040, the description also
        // mentions the related ORB-18138, which is not this MR's ticket.
        let known: HashSet<IssueKey> = ["ORB-18040".into(), "ORB-18138".into()].into();
        let mut agents = mr(1222, "ORB-18040-agents-sync", "feat(cli): agents sync");
        agents.mentions = vec!["ORB-18040".into(), "ORB-18138".into()];
        let links = link(&[agents], &known);
        assert_eq!(
            links[&IssueKey::from("ORB-18040")],
            [MrId::new("group/api", 1222)]
        );
        assert!(!links.contains_key(&IssueKey::from("ORB-18138")));
    }

    #[test]
    fn description_mentions_link_when_the_branch_names_no_ticket() {
        let known: HashSet<IssueKey> = ["ORB-18138".into()].into();
        let mut chore = mr(1300, "chore/bump-deps", "Bump dependencies");
        chore.mentions = vec!["ORB-18138".into()];
        let links = link(&[chore], &known);
        assert_eq!(
            links[&IssueKey::from("ORB-18138")],
            [MrId::new("group/api", 1300)]
        );
    }
}
