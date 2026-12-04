//! Recall for long tasks: the steps folded into a summary to save room are
//! kept whole, in a small word index, so the model can look them up again
//! (the `recall_steps` tool) and Forge can bring back the few that match
//! what the model is doing now.
//!
//! The index is plain word matching weighted by how rare each word is
//! (IDF), which is cheap, needs no model and works with any backend. The
//! same scoring ranks past tasks for the brief (see `brief.rs`).

use std::collections::{HashMap, HashSet};

use crate::chat::ChatMessage;

/// Pieces of a folded message are about this many characters, so a hit
/// brings back the part that matters, not a whole page.
pub const CHUNK_CHARS: usize = 1_200;

/// A piece comes back without being asked for only when it shares at
/// least this many distinctive words (rare in the folded steps, four
/// letters or more, or names like `max_size` and `v2`) with what the model
/// is doing now.
pub const AUTO_MIN_SHARED: usize = 2;

/// At most this many pieces are brought back without being asked for in
/// one run, so recall never fills the room it was meant to save.
pub const AUTO_MAX_PER_RUN: usize = 8;

/// Short, common words that say nothing about what a step was about.
const STOP: &[&str] = &[
    "the", "and", "for", "that", "this", "with", "from", "was", "are", "you", "your", "not", "but",
    "have", "has", "had", "its", "it's", "can", "will", "would", "should", "could", "into", "then",
    "than", "there", "their", "they", "them", "what", "when", "which", "who", "how", "all", "any",
    "one", "two", "use", "used", "using", "now", "out", "about", "just", "also", "been", "were",
    "here", "some", "more", "only", "other", "such", "these", "those", "error", "true", "false",
    "null", "none", "let", "fn", "pub",
];

/// The words of `text` worth matching on: lower case, letters, digits and
/// `_`, two characters or more, common words left out.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| w.chars().count() >= 2)
        .map(|w| w.to_lowercase())
        .filter(|w| !STOP.contains(&w.as_str()))
        .collect()
}

/// A piece of text in the index.
#[derive(Debug, Clone)]
pub struct Piece {
    /// Which item it came from (a folded message, or a past task), counted
    /// from 1.
    pub item: usize,
    /// What kind of item: "your step", "tool result", "Forge".
    pub label: String,
    pub text: String,
    words: HashSet<String>,
}

/// A word index over pieces of text.
#[derive(Debug, Clone, Default)]
pub struct WordIndex {
    pieces: Vec<Piece>,
    /// In how many pieces each word appears.
    df: HashMap<String, usize>,
    items: usize,
}

/// A match: which piece, and how much of the query's weight it covers,
/// from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub piece: usize,
    pub score: f64,
}

impl WordIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// How many items (messages, tasks) have been added.
    pub fn items(&self) -> usize {
        self.items
    }

    pub fn piece(&self, i: usize) -> &Piece {
        &self.pieces[i]
    }

    /// Add one item, cut into pieces of about `CHUNK_CHARS`. Returns its
    /// number.
    pub fn add(&mut self, label: &str, text: &str) -> usize {
        self.items += 1;
        let item = self.items;
        for part in split(text, CHUNK_CHARS) {
            let ws: HashSet<String> = words(&part).into_iter().collect();
            if ws.is_empty() {
                continue;
            }
            for w in &ws {
                *self.df.entry(w.clone()).or_default() += 1;
            }
            self.pieces.push(Piece {
                item,
                label: label.to_string(),
                text: part,
                words: ws,
            });
        }
        item
    }

    fn idf(&self, word: &str) -> f64 {
        let n = self.pieces.len() as f64;
        let df = self.df.get(word).copied().unwrap_or(0) as f64;
        // Smoothed, so a word every piece has still counts a little.
        (1.0 + (n + 1.0) / (df + 0.5)).ln()
    }

    /// The best `k` pieces for `query`, best first, leaving out pieces in
    /// `skip`. A piece scores the share of the query's word weight it holds.
    pub fn search(&self, query: &str, k: usize, skip: &HashSet<usize>) -> Vec<Hit> {
        let q: HashSet<String> = words(query).into_iter().collect();
        // Words no piece has still count against the query: a query about
        // something never seen should not match strongly.
        let n = self.pieces.len() as f64;
        let weight = |w: &str| {
            if self.df.contains_key(w) {
                self.idf(w)
            } else {
                (1.0 + (n + 1.0) / 0.5).ln()
            }
        };
        let total: f64 = q.iter().map(|w| weight(w)).sum();
        if total <= 0.0 {
            return Vec::new();
        }
        let mut hits: Vec<Hit> = self
            .pieces
            .iter()
            .enumerate()
            .filter(|(i, _)| !skip.contains(i))
            .map(|(i, p)| Hit {
                piece: i,
                score: q
                    .iter()
                    .filter(|w| p.words.contains(*w))
                    .map(|w| self.idf(w))
                    .sum::<f64>()
                    / total,
            })
            .filter(|h| h.score > 0.0)
            .collect();
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.piece.cmp(&b.piece)));
        hits.truncate(k);
        hits
    }
}

impl WordIndex {
    /// Pieces that share at least `min` distinctive words with `text`,
    /// most shared weight first, leaving out pieces in `skip`. Unlike
    /// `search`, a long text full of other words does not water it down.
    pub fn sharing(&self, text: &str, min: usize, k: usize, skip: &HashSet<usize>) -> Vec<Hit> {
        let q: HashSet<String> = words(text).into_iter().collect();
        let rare = (self.pieces.len() / 10).max(2);
        let distinctive = |w: &String| {
            self.df.get(w).is_some_and(|d| *d <= rare)
                && (w.chars().count() >= 4
                    || w.contains('_')
                    || w.chars().any(|c| c.is_ascii_digit()))
        };
        let mut hits: Vec<Hit> = self
            .pieces
            .iter()
            .enumerate()
            .filter(|(i, _)| !skip.contains(i))
            .filter_map(|(i, p)| {
                let shared: Vec<&String> = q
                    .iter()
                    .filter(|w| p.words.contains(*w) && distinctive(w))
                    .collect();
                (shared.len() >= min).then(|| Hit {
                    piece: i,
                    score: shared.iter().map(|w| self.idf(w)).sum(),
                })
            })
            .collect();
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.piece.cmp(&b.piece)));
        hits.truncate(k);
        hits
    }
}

/// Cut `text` into pieces of about `max` characters, at line ends where
/// there are some.
fn split(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for line in text.lines() {
        let mut line = line;
        while line.chars().count() > max {
            let cut = line
                .char_indices()
                .nth(max)
                .map(|(i, _)| i)
                .unwrap_or(line.len());
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(line[..cut].to_string());
            line = &line[cut..];
        }
        if cur.chars().count() + line.chars().count() + 1 > max && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push('\n');
        }
        cur.push_str(line);
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// The folded steps of one run, and what has been brought back from them.
#[derive(Debug, Default)]
pub struct Folded {
    index: WordIndex,
    /// Pieces already brought back without being asked, so none comes back
    /// twice.
    pulled: HashSet<usize>,
    /// Pieces brought back in all (asked for or not).
    pub recalled: usize,
    /// About how many tokens the folded messages took.
    pub tokens: u64,
}

impl Folded {
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Keep messages that are about to be folded into a summary.
    pub fn keep(&mut self, messages: &[ChatMessage]) {
        self.tokens += crate::runner::estimate_tokens(messages);
        for m in messages {
            let mut text = m.content.trim().to_string();
            for c in &m.tool_calls {
                text.push_str(&format!("\n{}({})", c.name, c.arguments));
            }
            if text.trim().is_empty() {
                continue;
            }
            let label = match m.role.as_str() {
                "assistant" => "your step",
                "tool" => "tool result",
                _ => "Forge",
            };
            self.index.add(label, &text);
        }
    }

    /// The `recall_steps` answer for `query`.
    pub fn answer(&mut self, query: &str) -> String {
        if self.is_empty() {
            return "Nothing has been folded away yet: all of this task's steps are still in the \
                    conversation above."
                .into();
        }
        if query.trim().is_empty() {
            return "Error: say what to look for, such as a file name, a number or an error."
                .into();
        }
        let hits = self.index.search(query, 4, &HashSet::new());
        if hits.is_empty() {
            return format!(
                "No folded step mentions that. {} earlier messages were folded; try other words \
                 (a file name, a function, an error).",
                self.index.items()
            );
        }
        self.recalled += hits.len();
        let mut out = format!(
            "From the steps folded away, best match first ({}):",
            hits.len()
        );
        for h in hits {
            out.push_str(&self.show(h.piece));
        }
        out
    }

    /// Pieces that match what the model is doing now well enough to bring
    /// back without being asked: at most two, never one already brought
    /// back, and none once the run has had `AUTO_MAX_PER_RUN`.
    pub fn bring_back(&mut self, now: &str) -> Option<String> {
        if self.is_empty() || self.pulled.len() >= AUTO_MAX_PER_RUN {
            return None;
        }
        let room = (AUTO_MAX_PER_RUN - self.pulled.len()).min(2);
        let hits = self.index.sharing(now, AUTO_MIN_SHARED, room, &self.pulled);
        if hits.is_empty() {
            return None;
        }
        let mut out = String::from(
            "[Forge: from earlier steps that were folded away, these may matter for what you are \
             doing now. Call recall_steps to look up more.]",
        );
        for h in &hits {
            self.pulled.insert(h.piece);
            out.push_str(&self.show(h.piece));
        }
        self.recalled += hits.len();
        Some(out)
    }

    fn show(&self, i: usize) -> String {
        let p = self.index.piece(i);
        format!(
            "\n--- message {} of the folded steps ({}) ---\n{}",
            p.item, p.label, p.text
        )
    }
}

/// What the model is doing now, as a query: its last words and calls, and
/// the start of the newest tool result.
pub fn now_query(messages: &[ChatMessage]) -> String {
    let mut q = String::new();
    if let Some(m) = messages.iter().rev().find(|m| m.role == "assistant") {
        q.push_str(&m.content.chars().take(1_500).collect::<String>());
        for c in &m.tool_calls {
            q.push_str(&format!(" {} {}", c.name, c.arguments));
        }
    }
    if let Some(m) = messages.last().filter(|m| m.role == "tool") {
        q.push(' ');
        q.push_str(&m.content.chars().take(500).collect::<String>());
    }
    q
}

/// The `recall_steps` tool's description, offered once something is folded.
pub const TOOL_NOTE: &str =
    "Look up the full text of earlier steps of this task that Forge folded \
    into a summary to save room: what a tool returned, a file's contents, an error, a number. \
    Search by words such as a file name, a function or an error.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ToolCall;
    use serde_json::json;

    fn folded() -> Folded {
        let call = ToolCall {
            id: "1".into(),
            name: "read_file".into(),
            arguments: json!({"path": "src/importer.rs"}),
        };
        let mut f = Folded::default();
        f.keep(&[
            ChatMessage::assistant("Let me read the importer.", vec![call.clone()]),
            ChatMessage::tool_result(
                &call,
                "fn import(path: &Path) {\n    let max_size = 100 * MB;\n    retry_limit = 3;\n}",
            ),
            ChatMessage::assistant("The weather API returns kelvin.", vec![]),
        ]);
        f
    }

    #[test]
    fn words_skip_common_ones_and_punctuation() {
        assert_eq!(
            words("The importer's max_size, and THE retry"),
            vec!["importer", "max_size", "retry"]
        );
    }

    #[test]
    fn recall_finds_the_step_that_mentions_it() {
        let mut f = folded();
        let a = f.answer("what was max_size in the import function");
        assert!(a.starts_with("From the steps folded away"), "{a}");
        let best = a.split("--- message").nth(1).unwrap_or("");
        assert!(best.contains("100 * MB"), "the best match comes first: {a}");
        assert!(
            !a.contains("kelvin"),
            "a step that does not match stays out: {a}"
        );
        let none = f.answer("database migration schema");
        assert!(none.starts_with("No folded step mentions that"), "{none}");
    }

    #[test]
    fn nothing_folded_says_so() {
        let mut f = Folded::default();
        assert!(f.answer("anything").starts_with("Nothing has been folded"));
        assert!(f.bring_back("anything").is_none());
    }

    #[test]
    fn strong_matches_come_back_once_weak_ones_never() {
        let mut f = folded();
        let back = f
            .bring_back("Now set max_size and retry_limit in the importer")
            .expect("strong match");
        assert!(back.contains("100 * MB"), "{back}");
        assert!(
            f.bring_back("Now set max_size and retry_limit in the importer")
                .is_none(),
            "a piece is brought back once"
        );
        assert!(f.bring_back("write the release notes").is_none());
    }

    #[test]
    fn long_text_is_cut_into_pieces() {
        let text = "line of words here\n".repeat(200);
        let parts = split(&text, CHUNK_CHARS);
        assert!(parts.len() > 2);
        assert!(parts.iter().all(|p| p.chars().count() <= CHUNK_CHARS));
        let one = "x".repeat(3_000);
        assert_eq!(split(&one, 1_000).len(), 3);
    }
}
