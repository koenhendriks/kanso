use crate::config::RepoConfig;

use super::issue::Issue;

/// Indices of the repos a ticket could be worked on in. Explicit `match`
/// rules win; without a hit the `default` repos are offered, and without
/// defaults every repo is.
pub fn candidates(issue: &Issue, repos: &[RepoConfig]) -> Vec<usize> {
    let project = issue.key.0.split('-').next().unwrap_or_default();
    let eq = |a: &String, b: &str| a.eq_ignore_ascii_case(b);

    let matched: Vec<usize> = repos
        .iter()
        .enumerate()
        .filter(|(_, repo)| {
            let m = &repo.matches;
            m.projects.iter().any(|p| eq(p, project))
                || m.components
                    .iter()
                    .any(|c| issue.components.iter().any(|ic| eq(c, ic)))
                || m.labels
                    .iter()
                    .any(|l| issue.labels.iter().any(|il| eq(l, il)))
        })
        .map(|(i, _)| i)
        .collect();
    if !matched.is_empty() {
        return matched;
    }

    let defaults: Vec<usize> = repos
        .iter()
        .enumerate()
        .filter(|(_, r)| r.default)
        .map(|(i, _)| i)
        .collect();
    if !defaults.is_empty() {
        return defaults;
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
        assert_eq!(candidates(&ticket, &repos), [1, 2]);

        let other = issue("WEB-1", "1", 0);
        assert_eq!(candidates(&other, &repos), [0]);

        let no_defaults: Vec<_> = repos
            .into_iter()
            .map(|mut r| {
                r.default = false;
                r
            })
            .collect();
        assert_eq!(candidates(&other, &no_defaults), [0, 1, 2]);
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
