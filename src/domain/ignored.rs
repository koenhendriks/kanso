use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::issue::IssueKey;
use super::mr::MrId;

/// What `i` sets aside: kept off the dashboard, the board and the Merge
/// requests view, and out of notifications, until Settings brings it back.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum Target {
    Ticket(IssueKey),
    Mr(MrId),
}

impl Target {
    /// The store's key for it.
    pub fn id(&self) -> String {
        match self {
            Self::Ticket(key) => format!("ticket:{key}"),
            Self::Mr(id) => format!("mr:{id}"),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Ticket(_) => "ticket",
            Self::Mr(_) => "merge request",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ignored {
    pub target: Target,
    /// `SHOP-142` or `storefront!482`. Kept with the title so Settings can
    /// list it after Jira or GitLab stopped returning it.
    pub label: String,
    pub title: String,
    pub at: Timestamp,
}

impl Ignored {
    /// Every word of `query` appears in the label, title or kind, ignoring case.
    pub fn matches(&self, query: &str) -> bool {
        let haystack =
            format!("{} {} {}", self.label, self.title, self.target.kind()).to_lowercase();
        query
            .split_whitespace()
            .all(|word| haystack.contains(&word.to_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket() -> Ignored {
        Ignored {
            target: Target::Ticket("SHOP-142".into()),
            label: "SHOP-142".into(),
            title: "Export invoices as CSV".into(),
            at: Timestamp::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_query_matches_on_every_word_in_any_order() {
        let ignored = ticket();
        assert!(ignored.matches(""));
        assert!(ignored.matches("csv shop-142"));
        assert!(ignored.matches("Ticket EXPORT"));
        assert!(!ignored.matches("csv pdf"));
    }

    #[test]
    fn targets_keep_their_kind_in_json() {
        let json = serde_json::to_string(&ticket().target).unwrap();
        assert_eq!(json, r#"{"kind":"ticket","id":"SHOP-142"}"#);
        assert_eq!(Target::Mr(MrId::new("shop/web", 4)).id(), "mr:shop/web!4");
    }
}
