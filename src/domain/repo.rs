use crate::config::RepoConfig;

use super::issue::Issue;

/// Indices of the repos a ticket could be worked on in, from the
/// strongest evidence that names any: explicit `match` rules, the repos of
/// its merge requests (`mr_repos`, by name), a component or label that is a
/// repo's name or alias, a repo's name or alias as a word in its summary,
/// then in its parent's. Without any, the `default` repos, and without those every repo.
pub fn candidates(issue: &Issue, repos: &[RepoConfig], mr_repos: &[String]) -> Vec<usize> {
    let project = issue.key.0.split('-').next().unwrap_or_default();
    let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mentions = |text: &str, name: &str| {
        text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
            .any(|word| eq(word, name))
    };
    let parent = issue.parent.as_ref().map_or("", |p| p.summary.as_str());
    let tiers: [&dyn Fn(&RepoConfig) -> bool; 6] = [
        &|repo| {
            let m = &repo.matches;
            m.projects.iter().any(|p| eq(p, project))
                || m.components
                    .iter()
                    .any(|c| issue.components.iter().any(|ic| eq(c, ic)))
                || m.labels
                    .iter()
                    .any(|l| issue.labels.iter().any(|il| eq(l, il)))
        },
        &|repo| mr_repos.contains(&repo.name),
        &|repo| {
            issue
                .components
                .iter()
                .chain(&issue.labels)
                .any(|c| repo.names().any(|name| eq(c, name)))
        },
        &|repo| repo.names().any(|name| mentions(&issue.summary, name)),
        &|repo| repo.names().any(|name| mentions(parent, name)),
        &|repo| repo.default,
    ];
    for tier in tiers {
        let hits: Vec<usize> = (0..repos.len()).filter(|&i| tier(&repos[i])).collect();
        if !hits.is_empty() {
            return hits;
        }
    }
    (0..repos.len()).collect()
}

/// Lowercase ASCII words joined by dashes, cut at a word boundary.
pub fn slugify(text: &str, max_len: usize) -> String {
    let mut slug = String::new();
    for word in text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let extra = if slug.is_empty() {
            word.len()
        } else {
            word.len() + 1
        };
        if slug.len() + extra > max_len {
            if slug.is_empty() {
                slug.push_str(&word[..max_len.min(word.len())].to_ascii_lowercase());
            }
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word.to_ascii_lowercase());
    }
    slug
}

pub fn branch_name(template: &str, issue: &Issue) -> String {
    let slug = slugify(&issue.summary, 40);
    let name = template
        .replace("{key}", &issue.key.0)
        .replace("{slug}", &slug);
    // An empty slug would leave a dangling separator, e.g. "PROJ-1-".
    name.trim_end_matches(['-', '_', '/']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RepoMatch;
    use crate::domain::board::tests::issue;

    fn repo(name: &str, matches: RepoMatch, default: bool) -> RepoConfig {
        RepoConfig {
            name: name.into(),
            path: format!("/tmp/{name}"),
            matches,
            default,
            strategy: None,
            post_worktree: vec![],
            aliases: vec![],
        }
    }

    #[test]
    fn match_rules_then_defaults_then_everything() {
        let mut ticket = issue("API-1", "1", 0);
        ticket.components = vec!["Billing".into()];
        let repos = vec![
            repo("web", RepoMatch::default(), true),
            repo(
                "billing",
                RepoMatch {
                    components: vec!["billing".into()],
                    ..Default::default()
                },
                false,
            ),
            repo(
                "api",
                RepoMatch {
                    projects: vec!["API".into()],
                    ..Default::default()
                },
                false,
            ),
        ];
        assert_eq!(candidates(&ticket, &repos, &[]), [1, 2]);

        let other = issue("WEB-1", "1", 0);
        assert_eq!(candidates(&other, &repos, &[]), [0]);

        let no_defaults: Vec<_> = repos
            .into_iter()
            .map(|mut r| {
                r.default = false;
                r
            })
            .collect();
        assert_eq!(candidates(&other, &no_defaults, &[]), [0, 1, 2]);
    }

    #[test]
    fn without_rules_the_ticket_names_its_repo() {
        let repos: Vec<_> = ["riverfront", "kestrel", "watchtower"]
            .into_iter()
            .map(|name| repo(name, RepoMatch::default(), false))
            .collect();
        let mut ticket = issue("ORB-1", "1", 0);
        ticket.summary = "Fix the invoice export".into();
        assert_eq!(candidates(&ticket, &repos, &[]), [0, 1, 2], "nothing says");

        ticket.parent = Some(crate::domain::issue::Parent {
            key: "ORB-2".into(),
            summary: "Make actions used in vega available in kestrel".into(),
            url: String::new(),
        });
        assert_eq!(candidates(&ticket, &repos, &[]), [1], "its epic");

        ticket.summary = "watchtower: fetch user per subscription".into();
        assert_eq!(candidates(&ticket, &repos, &[]), [2], "before the epic");
        ticket.summary = "Watchtowers are nice".into();
        assert_eq!(candidates(&ticket, &repos, &[]), [1], "whole words only");

        ticket.summary = "Rf: keep the customer when a profile is rejected".into();
        let mut aliased = repos.clone();
        aliased[0].aliases = vec!["rf".into()];
        assert_eq!(candidates(&ticket, &aliased, &[]), [0], "an alias");

        ticket.components = vec!["Riverfront".into()];
        assert_eq!(candidates(&ticket, &repos, &[]), [0], "a component");

        assert_eq!(
            candidates(&ticket, &repos, &["watchtower".into()]),
            [2],
            "its merge request's repo over anything the ticket says"
        );
    }

    #[test]
    fn slugs_are_ascii_and_cut_on_words() {
        assert_eq!(
            slugify("Fix: login fails for SSO users!", 40),
            "fix-login-fails-for-sso-users"
        );
        assert_eq!(
            slugify("Export invoices as CSV for finance", 20),
            "export-invoices-as"
        );
        assert_eq!(slugify("Crème brûlée", 40), "cr-me-br-l-e");
        assert_eq!(slugify("Supercalifragilistic", 5), "super");
        assert_eq!(slugify("!!!", 10), "");
    }

    #[test]
    fn branch_names_follow_template() {
        let mut ticket = issue("KAN-7", "1", 0);
        ticket.summary = "Add CSV export".into();
        assert_eq!(branch_name("{key}-{slug}", &ticket), "KAN-7-add-csv-export");
        assert_eq!(branch_name("feature/{key}", &ticket), "feature/KAN-7");
        ticket.summary = "???".into();
        assert_eq!(branch_name("{key}-{slug}", &ticket), "KAN-7");
    }
}
