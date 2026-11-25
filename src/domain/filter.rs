use super::issue::{Issue, Me};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Mine,
    All,
}

impl Scope {
    pub fn toggled(self) -> Self {
        match self {
            Self::Mine => Self::All,
            Self::All => Self::Mine,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mine => "Mine",
            Self::All => "All",
        }
    }

    /// Until we know who "me" is, Mine shows everything rather than an empty board.
    pub fn matches(self, issue: &Issue, me: Option<&Me>) -> bool {
        match (self, me) {
            (Self::All, _) | (Self::Mine, None) => true,
            (Self::Mine, Some(me)) => issue
                .assignee
                .as_ref()
                .is_some_and(|a| a.account_id == me.account_id),
        }
    }
}
