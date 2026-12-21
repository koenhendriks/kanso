//! Every Claude Code session on this PC, from its transcript, for the
//! Claude view's `/` search: what a session is called, where it ran, what
//! was asked in it and (for deep search) what Claude answered. Reading
//! the transcripts is `claude::index`; this ranks them against a query.

use std::collections::HashMap;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

/// What the index keeps of one transcript.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSession {
    pub id: String,
    pub cwd: Option<String>,
    /// Set with `/rename`; wins over every other title.
    pub custom_title: Option<String>,
    pub agent_name: Option<String>,
    pub ai_title: Option<String>,
    pub first_prompt: Option<String>,
    /// The first slash command (`/review 214`), for a session that
    /// started with one.
    pub first_command: Option<String>,
    pub last_prompt: Option<String>,
    /// Every prompt typed, a line each, capped.
    pub prompts: String,
    /// Claude's text replies (no tool calls or their output), a line
    /// each, capped; searched only by deep search.
    pub chat: String,
    pub prs: Vec<String>,
    /// The transcript's modification time in seconds, and its size: the
    /// index rescans a transcript only when either changed.
    pub mtime: u64,
    pub size: u64,
}

impl LocalSession {
    pub fn title(&self) -> String {
        self.custom_title
            .as_deref()
            .or(self.agent_name.as_deref())
            .or(self.ai_title.as_deref())
            .or(self.first_prompt.as_deref())
            .or(self.first_command.as_deref())
            .map(first_line)
            .unwrap_or_else(|| "(untitled)".to_owned())
    }

    /// A transcript that can be continued: it ran somewhere and says what
    /// it was about. Title-only stubs exist without either.
    pub fn listable(&self) -> bool {
        self.cwd.is_some()
            && (self.first_prompt.is_some()
                || self.first_command.is_some()
                || self.custom_title.is_some()
                || self.ai_title.is_some())
    }
}

/// A session with its text lowercased once, so a query does not lowercase
/// megabytes of chat at every key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexed {
    pub session: LocalSession,
    pub title: String,
    /// The titles and the folder: matched by word, then fuzzily for typos.
    short: String,
    short_lower: String,
    /// Prompts, PR links and the id: matched by word only, since fuzzy
    /// matching long text matches nearly anything.
    long_lower: String,
    chat_lower: String,
}

impl Indexed {
    pub fn new(session: LocalSession) -> Self {
        let title = session.title();
        let mut short = vec![title.as_str()];
        short.extend(session.cwd.as_deref());
        short.extend(session.custom_title.as_deref());
        short.extend(session.agent_name.as_deref());
        short.extend(session.ai_title.as_deref());
        let short = short.join(" ");
        let long_lower = format!(
            "{}\n{}\n{}\n{}",
            session.prompts,
            session.last_prompt.as_deref().unwrap_or(""),
            session.prs.join(" "),
            session.id
        )
        .to_lowercase();
        Self {
            short_lower: short.to_lowercase(),
            chat_lower: session.chat.to_lowercase(),
            long_lower,
            short,
            title,
            session,
        }
    }
}

/// What the index found on this PC: its sessions newest first, and the
/// short id `claude attach` takes for each that runs or ran in the
/// background, by session id.
#[derive(Debug, Clone, Default)]
pub struct LocalSessions {
    pub sessions: Vec<Indexed>,
    pub jobs: HashMap<String, String>,
    by_id: HashMap<String, usize>,
}

impl LocalSessions {
    pub fn new(sessions: Vec<Indexed>, jobs: HashMap<String, String>) -> Self {
        let by_id = sessions
            .iter()
            .enumerate()
            .map(|(at, s)| (s.session.id.clone(), at))
            .collect();
        Self {
            sessions,
            jobs,
            by_id,
        }
    }

    pub fn get(&self, id: &str) -> Option<&Indexed> {
        self.by_id.get(id).map(|&at| &self.sessions[at])
    }
}

/// Where a session matched, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// Fuzzily on its title or folder, for a typo.
    Fuzzy,
    /// Every word somewhere in Claude's replies (deep search).
    Chat,
    /// Every word in its prompts, PR links or id.
    Prompts,
    /// Every word in its title or folder.
    Title,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub tier: Tier,
}

/// The sessions that match `query`, best tier first and newest first
/// within a tier. Chat is looked through only when `deep`.
pub fn search<'a>(
    sessions: impl IntoIterator<Item = &'a Indexed>,
    query: &str,
    deep: bool,
) -> Vec<Found> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return vec![];
    }
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();
    let all_in = |hay: &[&str]| words.iter().all(|w| hay.iter().any(|h| h.contains(w)));
    let mut found: Vec<(Tier, u32, &Indexed)> = Vec::new();
    for s in sessions {
        let rank = if all_in(&[&s.short_lower]) {
            Some((Tier::Title, 0))
        } else if all_in(&[&s.short_lower, &s.long_lower]) {
            Some((Tier::Prompts, 0))
        } else if deep && all_in(&[&s.short_lower, &s.long_lower, &s.chat_lower]) {
            Some((Tier::Chat, 0))
        } else {
            pattern
                .score(Utf32Str::new(&s.short, &mut buf), &mut matcher)
                .map(|score| (Tier::Fuzzy, score))
        };
        if let Some((tier, score)) = rank {
            found.push((tier, score, s));
        }
    }
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.cmp(&a.1))
            .then(b.2.session.mtime.cmp(&a.2.session.mtime))
            .then(a.2.session.id.cmp(&b.2.session.id))
    });
    found
        .into_iter()
        .map(|(tier, _, s)| Found {
            id: s.session.id.clone(),
            tier,
        })
        .collect()
}

/// The first line of `text` holding one of the query's words, cut to
/// about `width` characters around it: why a session matched, when not by
/// its title.
pub fn snippet(text: &str, query: &str, width: usize) -> Option<String> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    for line in text.lines() {
        let lower = line.to_lowercase();
        let Some(at) = words.iter().filter_map(|w| lower.find(w.as_str())).min() else {
            continue;
        };
        // Lowercasing can change byte lengths; then the line shows from its start.
        let at = if lower.len() == line.len() && line.is_char_boundary(at) {
            at
        } else {
            0
        };
        let start = line[..at]
            .char_indices()
            .rev()
            .nth(width / 4)
            .map_or(0, |(i, _)| i);
        let cut: String = line[start..].chars().take(width).collect();
        let more = line[start..].chars().count() > width;
        return Some(format!(
            "{}{}{}",
            if start > 0 { "…" } else { "" },
            cut.trim(),
            if more { "…" } else { "" }
        ));
    }
    None
}

fn first_line(text: &str) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_owned()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn local(id: &str, title: &str, cwd: &str, prompts: &str, chat: &str) -> LocalSession {
        LocalSession {
            id: id.into(),
            cwd: Some(cwd.into()),
            ai_title: Some(title.into()),
            first_prompt: prompts.lines().next().map(str::to_owned),
            prompts: prompts.into(),
            chat: chat.into(),
            ..Default::default()
        }
    }

    fn tiers(query: &str, deep: bool, sessions: &[Indexed]) -> Vec<(String, Tier)> {
        search(sessions, query, deep)
            .into_iter()
            .map(|found| (found.id, found.tier))
            .collect()
    }

    #[test]
    fn title_ranks_above_prompts_above_chat_above_typos() {
        let sessions: Vec<Indexed> = [
            local(
                "chat",
                "Invoices",
                "/srv/shop",
                "export them",
                "rounding of totals",
            ),
            local("prompt", "Payments", "/srv/shop", "the rounding is off", ""),
            local("title", "Rounding of totals", "/srv/shop", "", ""),
        ]
        .into_iter()
        .map(Indexed::new)
        .collect();
        assert_eq!(
            tiers("rounding", true, &sessions),
            [
                ("title".to_owned(), Tier::Title),
                ("prompt".to_owned(), Tier::Prompts),
                ("chat".to_owned(), Tier::Chat),
            ]
        );
        assert_eq!(
            tiers("rounding", false, &sessions).len(),
            2,
            "Claude's replies only with deep search"
        );
        assert_eq!(
            tiers("roundng", false, &sessions),
            [("title".to_owned(), Tier::Fuzzy)],
            "a typo still finds a title, but not a prompt"
        );
    }

    #[test]
    fn every_word_must_match_and_newest_comes_first() {
        let mut older = local("older", "Export invoices", "/srv/shop", "", "");
        older.mtime = 1;
        let mut newer = local("newer", "Export orders", "/srv/shop", "invoices too", "");
        newer.mtime = 2;
        let mut newest = local("newest", "Export invoices again", "/srv/shop", "", "");
        newest.mtime = 3;
        let sessions: Vec<Indexed> = [older, newer, newest]
            .into_iter()
            .map(Indexed::new)
            .collect();
        let ids: Vec<String> = search(&sessions, "export invoices", false)
            .into_iter()
            .filter(|found| found.tier != Tier::Fuzzy)
            .map(|found| found.id)
            .collect();
        assert_eq!(ids, ["newest", "older", "newer"]);
        assert!(search(&sessions, "  ", false).is_empty());
    }

    #[test]
    fn the_title_follows_a_rename_then_claudes_own() {
        let mut s = LocalSession {
            first_prompt: Some("first prompt\nsecond line".into()),
            ..Default::default()
        };
        assert_eq!(s.title(), "first prompt");
        s.ai_title = Some("ai".into());
        assert_eq!(s.title(), "ai");
        s.custom_title = Some("custom".into());
        assert_eq!(s.title(), "custom");
    }

    #[test]
    fn a_snippet_is_cut_around_the_first_word_found() {
        let text =
            "nothing here\nthe totals are rounded per line, which loses a cent on every invoice";
        assert_eq!(
            snippet(text, "cent", 30).as_deref(),
            Some("…loses a cent on every invoice")
        );
        assert_eq!(snippet(text, "absent", 30), None);
        assert_eq!(
            snippet("short line", "short", 30).as_deref(),
            Some("short line")
        );
    }
}
