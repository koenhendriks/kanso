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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Person;
    use crate::domain::board::tests::issue;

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
