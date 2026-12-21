//! The daily summary on the Dashboard: what Claude says to focus on today,
//! from a snapshot of the tickets, merge requests, Slack, mail and calendar.

use jiff::Timestamp;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

/// The shape Claude must answer in (`claude -p --json-schema`).
pub const SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "headline": {"type": "string", "description": "One or two sentences: the shape of the day and the one thing that matters most."},
    "focus": {
      "type": "array",
      "description": "What to work on today, most important first; at most 7.",
      "items": {
        "type": "object",
        "properties": {
          "priority": {"type": "string", "enum": ["high", "medium", "low"]},
          "kind": {"type": "string", "enum": ["review", "mr", "dev", "jira", "mail", "slack", "meeting", "other"], "description": "What kind of work it is: review (someone else's merge request), mr (my own merge request: its pipeline, conflicts or threads), dev (building or fixing what a ticket asks), jira (ticket admin: refining, estimating, commenting, moving), mail (what a mail asks), slack (answering in Slack), meeting (preparing for one), other."},
          "title": {"type": "string", "description": "What to do, short and imperative."},
          "why": {"type": "string", "description": "Why it matters today, in one short line."},
          "refs": {"type": "array", "items": {"type": "string"}, "description": "At most three: the ticket keys, merge request references, a meeting's time, a Slack channel or a mail's sender it is most about, as given."}
        },
        "required": ["priority", "kind", "title", "why", "refs"]
      }
    },
    "meetings": {
      "type": "array",
      "description": "Today's meetings that are still to come, in order, with what to prepare.",
      "items": {
        "type": "object",
        "properties": {
          "time": {"type": "string"},
          "title": {"type": "string"},
          "note": {"type": "string", "description": "What to prepare or bring; empty when nothing."}
        },
        "required": ["time", "title", "note"]
      }
    },
    "later": {
      "type": "array",
      "items": {"type": "string"},
      "description": "What can wait until after today, each in a few words; at most 4."
    }
  },
  "required": ["headline", "focus", "meetings", "later"]
}"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    High,
    Medium,
    Low,
}

impl Priority {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MED",
            Self::Low => "LOW",
        }
    }
}

/// What kind of work a focus item is, as Claude labels it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Review,
    Mr,
    Dev,
    Jira,
    Mail,
    Slack,
    Meeting,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Mr => "mr",
            Self::Dev => "dev",
            Self::Jira => "jira",
            Self::Mail => "mail",
            Self::Slack => "slack",
            Self::Meeting => "meeting",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Focus {
    pub priority: Priority,
    /// `None` in a summary written before items had one.
    #[serde(default)]
    pub kind: Option<Kind>,
    pub title: String,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeetingNote {
    pub time: String,
    pub title: String,
    #[serde(default)]
    pub note: String,
}

/// Claude's answer, as `SCHEMA` has it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Answer {
    pub headline: String,
    pub focus: Vec<Focus>,
    #[serde(default)]
    pub meetings: Vec<MeetingNote>,
    #[serde(default)]
    pub later: Vec<String>,
}

/// A day's summary, as shown and as cached between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailySummary {
    pub day: Date,
    pub at: Timestamp,
    /// The model that wrote it, as Claude Code names it.
    pub model: String,
    pub headline: String,
    pub focus: Vec<Focus>,
    pub meetings: Vec<MeetingNote>,
    pub later: Vec<String>,
}

impl DailySummary {
    pub fn new(day: Date, at: Timestamp, model: String, answer: Answer) -> Self {
        let mut focus = answer.focus;
        // Claude orders by importance; the priorities group them, keeping
        // its order within each.
        focus.sort_by_key(|f| f.priority);
        Self {
            day,
            at,
            model,
            headline: answer.headline,
            focus,
            meetings: answer.meetings,
            later: answer.later,
        }
    }
}

/// What `claude -p --output-format json` printed: the structured answer and
/// the model that gave it, or why there is none.
pub fn parse_output(output: &str) -> Result<(Answer, String), String> {
    let value: serde_json::Value = serde_json::from_str(output.trim())
        .map_err(|err| format!("Claude's answer is not JSON: {err}"))?;
    if value["is_error"].as_bool() == Some(true) {
        let why = value["result"].as_str().unwrap_or("Claude failed");
        return Err(why.trim().to_owned());
    }
    let structured = match &value["structured_output"] {
        serde_json::Value::Null => value["result"]
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok())
            .ok_or("Claude gave no summary")?,
        found => found.clone(),
    };
    let answer: Answer = serde_json::from_value(structured)
        .map_err(|err| format!("the summary is not in the expected shape: {err}"))?;
    let model = value["modelUsage"]
        .as_object()
        .and_then(|usage| usage.keys().next().cloned())
        .unwrap_or_default();
    Ok((answer, model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_structured_answer_and_the_model() {
        let output = r#"{"is_error":false,"result":"","structured_output":{"headline":"A review day.","focus":[{"priority":"low","title":"Tidy KAN-3","why":"","refs":["KAN-3"]},{"priority":"high","kind":"mr","title":"Fix the pipeline of storefront!42","why":"It blocks the release","refs":["storefront!42"]}],"meetings":[{"time":"10:00","title":"Planning","note":"Bring estimates"}],"later":["Old mail"]},"modelUsage":{"claude-opus-5-5":{}}}"#;
        let (answer, model) = parse_output(output).unwrap();
        assert_eq!(model, "claude-opus-5-5");
        let day = Date::constant(2026, 6, 3);
        let summary = DailySummary::new(day, Timestamp::UNIX_EPOCH, model, answer);
        assert_eq!(summary.focus[0].priority, Priority::High);
        assert_eq!(summary.focus[0].kind, Some(Kind::Mr));
        assert_eq!(
            summary.focus[1].kind, None,
            "written before items had a kind"
        );
        assert_eq!(summary.focus[1].refs, ["KAN-3"]);
        assert_eq!(summary.meetings[0].note, "Bring estimates");
    }

    #[test]
    fn an_error_says_why() {
        let output = r#"{"is_error":true,"result":"Not logged in"}"#;
        assert_eq!(parse_output(output).unwrap_err(), "Not logged in");
        assert!(parse_output("oops").is_err());
    }
}
