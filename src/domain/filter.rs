use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::issue::{Issue, Me};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// My tickets, with unassigned ones in a lane below them.
    MineAndUnassigned,
    Mine,
    All,
}

impl Scope {
    pub fn next(self) -> Self {
        match self {
            Self::MineAndUnassigned => Self::Mine,
            Self::Mine => Self::All,
            Self::All => Self::MineAndUnassigned,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MineAndUnassigned => "Mine + unassigned",
            Self::Mine => "Mine",
            Self::All => "All",
        }
    }

    pub fn matches(self, issue: &Issue, me: Option<&Me>) -> bool {
        match self {
            Self::All => true,
            Self::Mine => is_mine(issue, me),
            Self::MineAndUnassigned => is_mine(issue, me) || issue.assignee.is_none(),
        }
    }
}

/// Until we know who "me" is, every assigned ticket counts as mine rather
/// than showing an empty board.
pub fn is_mine(issue: &Issue, me: Option<&Me>) -> bool {
    match (&issue.assignee, me) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(assignee), Some(me)) => assignee.account_id == me.account_id,
    }
}

/// The `/` filter: fuzzy, case-insensitive, over the key, summary, labels,
/// components and assignee. Words separated by spaces must all match,
/// anywhere, as in fzf.
pub struct TextFilter {
    pattern: Pattern,
    matcher: Matcher,
    buf: Vec<char>,
}

impl TextFilter {
    /// `None` for a blank query, which filters nothing.
    pub fn new(query: &str) -> Option<Self> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        Some(Self {
            pattern: Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart),
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
        })
    }

    pub fn matches(&mut self, issue: &Issue) -> bool {
        let mut haystack = format!("{} {}", issue.key, issue.summary);
        for word in issue.labels.iter().chain(&issue.components) {
            haystack.push(' ');
            haystack.push_str(word);
        }
        if let Some(assignee) = &issue.assignee {
            haystack.push(' ');
            haystack.push_str(&assignee.display_name);
        }
        self.matches_text(&haystack)
    }

    /// Words that must each appear as typed, in any order. For the lists
    /// other than the board: their rows hold long text (setting names,
    /// session labels, reasons), where letters spread out match too much.
    pub fn words(query: &str) -> Option<Self> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        Some(Self {
            pattern: Pattern::new(
                query,
                CaseMatching::Ignore,
                Normalization::Smart,
                AtomKind::Substring,
            ),
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
        })
    }

    /// For lists of other things than tickets: `text` holds what a row
    /// shows, its parts separated by spaces.
    pub fn matches_text(&mut self, text: &str) -> bool {
        self.pattern
            .score(Utf32Str::new(text, &mut self.buf), &mut self.matcher)
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Person;
    use crate::domain::board::tests::issue;

    #[test]
    fn text_filter_matches_fuzzy_across_fields() {
        let mut export = issue("KAN-7", "1", 0);
        export.summary = "Allow exporting invoices as CSV".into();
        export.labels = vec!["billing".into()];
        export.assignee = Some(Person {
            account_id: "1".into(),
            display_name: "Ada Lovelace".into(),
        });
        let other = issue("KAN-8", "1", 1);

        let matches = |query: &str| TextFilter::new(query).unwrap().matches(&export);
        assert!(matches("kan-7"));
        assert!(matches("exp csv"), "words match anywhere");
        assert!(matches("expcsv"), "fuzzy");
        assert!(matches("BILLING"));
        assert!(matches("ada"));
        assert!(!matches("refund"));
        assert!(!TextFilter::new("exp csv").unwrap().matches(&other));
        assert!(TextFilter::new("  ").is_none());
    }

    fn assigned(account: Option<&str>) -> Issue {
        let mut issue = issue("A-1", "1", 0);
        issue.assignee = account.map(|a| Person {
            account_id: a.into(),
            display_name: a.into(),
        });
        issue
    }

    #[test]
    fn scopes_by_assignee() {
        let me = Me {
            account_id: "me".into(),
            display_name: "Me".into(),
        };
        let cases = [
            (Some("me"), [true, true, true]),
            (None, [true, false, true]),
            (Some("other"), [false, false, true]),
        ];
        for (account, expected) in cases {
            let issue = assigned(account);
            let got = [Scope::MineAndUnassigned, Scope::Mine, Scope::All]
                .map(|scope| scope.matches(&issue, Some(&me)));
            assert_eq!(got, expected, "assignee {account:?}");
        }
    }

    #[test]
    fn scope_cycles_through_all_three() {
        let start = Scope::MineAndUnassigned;
        assert_eq!(start.next().next().next(), start);
    }
}
