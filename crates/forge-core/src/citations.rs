//! Checked sources: every quotation in an answer is looked for in what the
//! run actually read, and every link is matched to the pages it opened.
//!
//! Nothing here asks a model. The run keeps the words of each tool result
//! as it comes (so folding older steps loses nothing), and when the model
//! finishes, Forge looks for each quotation of six words or more in them. A
//! link is **opened** (the run went to that page), **seen** (its address
//! came up, in search results or on another page, but nobody opened it), or
//! **unknown** (no page, file or message the run read has it: it may be
//! made up). What is not found goes back to the model once.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chat::ChatMessage;

/// A quotation this short may be a phrase anyone writes: not looked for.
const MIN_QUOTE_WORDS: usize = 6;
/// A piece of a quotation cut with "…" shorter than this is not looked for.
const MIN_PIECE_WORDS: usize = 3;
/// Text kept from one run, in bytes; past it the check says it is partial.
const MAX_KEPT: usize = 12_000_000;
/// Most quotations and links kept in the report.
const MAX_LISTED: usize = 40;

/// Tools that read something an answer can quote.
const READS: &[&str] = &[
    "web_fetch",
    "web_search",
    "use_browser",
    "use_specialist",
    "get_repo",
    "look_into",
    "read_connection",
    "search_docs",
    "read_doc",
    "read_document",
];

/// Where a link in the answer stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    /// The run opened this page.
    Opened,
    /// It came up in what the run read, but was not opened.
    Seen,
    /// It was in your ask, or in what Forge gave the task.
    Given,
    /// Nothing the run read has it.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub text: String,
    pub found: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub url: String,
    pub standing: Standing,
}

/// What the check of one answer found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub quotes: Vec<Quote>,
    pub links: Vec<Link>,
    /// The run read something an answer can quote.
    pub read: bool,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.quotes.is_empty() && self.links.is_empty()
    }

    /// Quotations found nowhere in what the run read.
    pub fn lost_quotes(&self) -> Vec<&str> {
        self.quotes
            .iter()
            .filter(|q| !q.found)
            .map(|q| q.text.as_str())
            .collect()
    }

    pub fn links_at(&self, s: Standing) -> Vec<&str> {
        self.links
            .iter()
            .filter(|l| l.standing == s)
            .map(|l| l.url.as_str())
            .collect()
    }

    /// What the model is asked to put right, if anything. A run that read
    /// nothing is left alone: its links come from the model's memory, and
    /// the task page says so.
    pub fn ask(&self) -> Option<String> {
        if !self.read {
            return None;
        }
        let quotes = self.lost_quotes();
        let links = self.links_at(Standing::Unknown);
        if quotes.is_empty() && links.is_empty() {
            return None;
        }
        let list = |items: &[&str]| {
            items
                .iter()
                .take(8)
                .map(|i| format!("- {}", crate::tools::truncate_middle(i, 240)))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let mut out = String::new();
        if !quotes.is_empty() {
            out.push_str(&format!(
                "These quotations are not in anything you read in this task:\n{}\n\
                 Copy the exact words from the page, or say it in your own words without quotation marks \
                 (a translation is not a quotation).\n",
                list(&quotes)
            ));
        }
        if !links.is_empty() {
            out.push_str(&format!(
                "These links did not come up in anything you read:\n{}\n\
                 Open each one to check it, or leave it out.\n",
                list(&links)
            ));
        }
        Some(out)
    }

    /// Lines for "Not checked".
    pub fn not_checked(&self) -> Vec<String> {
        let mut out = Vec::new();
        let some = |items: &[&str]| {
            let shown: Vec<String> = items
                .iter()
                .take(3)
                .map(|i| crate::tools::truncate_middle(i, 120))
                .collect();
            let more = items.len().saturating_sub(shown.len());
            if more > 0 {
                format!("{} and {more} more", shown.join("; "))
            } else {
                shown.join("; ")
            }
        };
        let quotes = self.lost_quotes();
        if self.read && !quotes.is_empty() {
            out.push(format!(
                "Quoted, but not found on anything the run read: {}.",
                some(&quotes)
            ));
        }
        let unknown = self.links_at(Standing::Unknown);
        if !unknown.is_empty() {
            out.push(format!(
                "Links that came from the model's memory, so they may not exist: {}.",
                some(&unknown)
            ));
        }
        let seen = self.links_at(Standing::Seen);
        if !seen.is_empty() {
            out.push(format!(
                "Links that came up but were never opened: {}.",
                some(&seen)
            ));
        }
        out
    }
}

/// What a run has read so far.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// Each text as plain words with single spaces, for finding quotations.
    texts: Vec<String>,
    kept: usize,
    opened: BTreeSet<String>,
    seen: BTreeSet<String>,
    given: BTreeSet<String>,
    read: bool,
}

impl Seen {
    /// From the messages a run starts with: your ask, the brief, and the
    /// steps of an earlier run it carries on from.
    pub fn from_messages(messages: &[ChatMessage]) -> Self {
        let mut s = Self::default();
        let mut calls: std::collections::HashMap<&str, (&str, &Value)> = Default::default();
        for m in messages {
            match m.role.as_str() {
                "tool" => match m.tool_call_id.as_deref().and_then(|id| calls.get(id)) {
                    Some((name, args)) => s.note(name, args, &m.content),
                    None => s.keep_result(&m.content),
                },
                "assistant" => {
                    for c in &m.tool_calls {
                        calls.insert(c.id.as_str(), (c.name.as_str(), &c.arguments));
                    }
                }
                _ => {
                    s.keep(&m.content);
                    s.given.extend(links(&m.content).iter().map(|u| key(u)));
                }
            }
        }
        s
    }

    /// A finished tool call: what it opened, and what came back.
    pub fn note(&mut self, tool: &str, args: &Value, result: &str) {
        if result.starts_with("Error") || result.starts_with("Not allowed") {
            return;
        }
        self.note_call(tool, args);
        // A helper opened the pages its report names.
        if tool == "look_into" {
            self.opened.extend(links(result).iter().map(|u| key(u)));
        }
        self.keep_result(result);
    }

    fn note_call(&mut self, tool: &str, args: &Value) {
        if READS.contains(&tool) || tool.starts_with("mcp_") {
            self.read = true;
        }
        if tool == "web_search" {
            return;
        }
        if let Some(u) = args.get("url").and_then(Value::as_str) {
            self.opened.insert(key(u));
        }
    }

    fn keep_result(&mut self, text: &str) {
        // The browser says where it ended up after a redirect.
        if let Some(u) = text
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("Page: "))
            .filter(|u| u.starts_with("http"))
        {
            self.opened.insert(key(u));
        }
        self.seen.extend(links(text).iter().map(|u| key(u)));
        self.keep(text);
    }

    fn keep(&mut self, text: &str) {
        let t = plain_words(text);
        if t.trim().is_empty() || self.kept + t.len() > MAX_KEPT {
            return;
        }
        self.kept += t.len();
        self.texts.push(t);
    }

    fn has(&self, words: &str) -> bool {
        self.texts.iter().any(|t| t.contains(words))
    }

    fn standing(&self, url: &str) -> Standing {
        let k = key(url);
        // A site's front page counts once any page of it was opened.
        let front = !k.contains('/');
        let under = |set: &BTreeSet<String>| {
            set.contains(&k)
                || (front
                    && set
                        .iter()
                        .any(|o| o.split(['/', '?']).next() == Some(k.as_str())))
        };
        if under(&self.opened) {
            Standing::Opened
        } else if self.given.contains(&k) {
            Standing::Given
        } else if under(&self.seen) {
            Standing::Seen
        } else {
            Standing::Unknown
        }
    }

    /// Check an answer against what the run read.
    pub fn check(&self, answer: &str) -> Report {
        let prose = without_code(answer);
        let mut quotes: Vec<Quote> = Vec::new();
        if self.read {
            for q in quotations(&prose) {
                if quotes.len() >= MAX_LISTED || quotes.iter().any(|o| o.text == q) {
                    continue;
                }
                let found = pieces(&q).iter().all(|p| self.has(p));
                quotes.push(Quote { text: q, found });
            }
        }
        let mut listed: Vec<Link> = Vec::new();
        for u in links(&prose) {
            if listed.len() >= MAX_LISTED || is_local(&u) || listed.iter().any(|l| l.url == u) {
                continue;
            }
            let standing = self.standing(&u);
            listed.push(Link { url: u, standing });
        }
        Report {
            quotes,
            links: listed,
            read: self.read,
        }
    }
}

/// The answer without its code: fenced blocks and `code`.
fn without_code(text: &str) -> String {
    let mut out = String::new();
    let mut fenced = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        for (i, part) in line.split('`').enumerate() {
            // Odd parts are between backticks. An address in them is still
            // a link the reader may follow.
            if i % 2 == 0 || part.starts_with("http") {
                out.push_str(part);
            } else {
                out.push(' ');
            }
        }
        out.push('\n');
    }
    out
}

/// Quotations of six words or more, in “…”, «…» or "…".
fn quotations(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split("\n\n") {
        let chars: Vec<char> = para.chars().collect();
        let mut open: Option<(usize, char)> = None;
        for (i, c) in chars.iter().enumerate() {
            let before = i.checked_sub(1).and_then(|p| chars.get(p));
            let after = chars.get(i + 1);
            let close = match open {
                Some((_, '“')) => *c == '”',
                Some((_, '«')) => *c == '»',
                // A straight quote closes after a word or its punctuation.
                Some(_) => *c == '"' && before.is_some_and(|b| !b.is_whitespace()),
                None => false,
            };
            if close {
                if let Some((from, _)) = open.take() {
                    let q: String = chars[from + 1..i].iter().collect();
                    let q = q.split_whitespace().collect::<Vec<_>>().join(" ");
                    if plain_words(&q).split_whitespace().count() >= MIN_QUOTE_WORDS {
                        out.push(q);
                    }
                }
                continue;
            }
            let opens = match c {
                '“' | '«' => true,
                '"' => {
                    before.is_none_or(|b| b.is_whitespace() || "([{*_>—–:".contains(*b))
                        && after.is_some_and(|a| !a.is_whitespace())
                }
                _ => false,
            };
            if opens {
                open = Some((i, *c));
            }
        }
    }
    out
}

/// A quotation's pieces around "…" and "[words added]", as plain words.
fn pieces(quote: &str) -> Vec<String> {
    let mut text = String::new();
    let mut depth = 0usize;
    for c in quote.chars() {
        match c {
            '[' => {
                depth += 1;
                text.push('…');
            }
            ']' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            c => text.push(c),
        }
    }
    let text = text.replace("...", "…");
    let all: Vec<String> = text
        .split('…')
        .map(|p| plain_words(p).trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    let long: Vec<String> = all
        .iter()
        .filter(|p| p.split_whitespace().count() >= MIN_PIECE_WORDS)
        .cloned()
        .collect();
    if long.is_empty() {
        all
    } else {
        long
    }
}

/// Letters and numbers only, in lower case with single spaces, so quote
/// marks, dashes, bold and line breaks make no difference. The address of a
/// Markdown link goes, its words stay.
pub(crate) fn plain_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut gap = true;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("](") {
            if let Some(end) = after.find([')', '\n']) {
                rest = &after[end..];
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
            gap = false;
        } else if matches!(c, '\'' | '’' | '‘' | '\u{ad}' | '*') {
            // "don’t" and "don't" are one word; bold inside a word too.
        } else if !gap {
            out.push(' ');
            gap = true;
        }
    }
    out
}

/// Web addresses in a text, as written.
fn links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("http") {
        let tail = &rest[at..];
        if !(tail.starts_with("https://") || tail.starts_with("http://")) {
            rest = &tail[4..];
            continue;
        }
        let end = tail
            .find(|c: char| c.is_whitespace() || "<>\"'`|\\^{}”“»]".contains(c))
            .unwrap_or(tail.len());
        let mut url = &tail[..end];
        rest = &tail[end..];
        loop {
            let open = url.matches('(').count();
            let shut = url.matches(')').count();
            let last = url.chars().last();
            if last.is_some_and(|c| ".,;:!?*_~…".contains(c)) || (last == Some(')') && shut > open)
            {
                let cut = last.map_or(0, char::len_utf8);
                url = &url[..url.len() - cut];
            } else {
                break;
            }
        }
        // `](https://a) and (https://b)` runs on when nothing splits it.
        if let Some(i) = url.find(")").filter(|_| !url.contains('(')) {
            url = &url[..i];
        }
        if url.split("://").nth(1).is_some_and(|h| h.contains('.')) {
            out.push(url.to_string());
        }
    }
    out
}

/// An address in the form two of them are compared in: no scheme, `www.`,
/// `#part`, tracking or last slash.
fn key(url: &str) -> String {
    let u = url.trim();
    let u = u.split_once("://").map_or(u, |(_, r)| r);
    let u = u.split('#').next().unwrap_or(u);
    let (path, query) = u.split_once('?').unwrap_or((u, ""));
    let path = path.strip_prefix("www.").unwrap_or(path);
    let (host, rest) = path.split_once('/').unwrap_or((path, ""));
    let mut k = host.to_ascii_lowercase();
    let rest = rest.trim_end_matches('/');
    if !rest.is_empty() {
        k.push('/');
        k.push_str(rest);
    }
    let query: Vec<&str> = query
        .split('&')
        .filter(|p| {
            !p.is_empty()
                && !p.starts_with("utm_")
                && !p.starts_with("gclid=")
                && !p.starts_with("fbclid=")
        })
        .collect();
    if !query.is_empty() {
        k.push('?');
        k.push_str(&query.join("&"));
    }
    k
}

/// This PC, your network and the addresses kept for examples: not sources.
fn is_local(url: &str) -> bool {
    let k = key(url);
    let host = k
        .split(['/', '?', ':'])
        .next()
        .unwrap_or_default()
        .to_string();
    host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".localhost")
        || ["example.com", "example.org", "example.net"]
            .iter()
            .any(|e| host == *e || host.ends_with(&format!(".{e}")))
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_private() || ip.is_unspecified())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read() -> Seen {
        let mut s = Seen::from_messages(&[ChatMessage::user(
            "Compare them. Start at https://given.nz/start",
        )]);
        s.note(
            "web_search",
            &json!({"query": "ollama context"}),
            "1. Ollama FAQ\n   https://docs.ollama.com/faq\n2. A blog\n   https://blog.nz/post?utm_source=x",
        );
        s.note(
            "web_fetch",
            &json!({"url": "https://docs.ollama.com/faq/"}),
            "By default, Ollama uses a **context window** size of 4096 tokens.\nThis can be\noverridden with the [environment variable](https://x.nz/y) named OLLAMA_CONTEXT_LENGTH, and it doesn’t need a restart.",
        );
        s
    }

    #[test]
    fn quotations_are_found_whatever_their_marks_and_line_breaks() {
        let r = read().check(
            "It says “by default, Ollama uses a context window size of 4096 tokens” and \
             \"This can be overridden with the environment variable named OLLAMA_CONTEXT_LENGTH\". \
             Also “it doesn't need a restart … ever, on any computer at all”.",
        );
        assert_eq!(r.quotes.len(), 3, "{r:?}");
        assert!(r.quotes[0].found && r.quotes[1].found, "{r:?}");
        assert!(!r.quotes[2].found);
        assert!(r.ask().unwrap().contains("ever, on any computer"));
    }

    #[test]
    fn a_cut_quotation_is_looked_for_in_pieces() {
        let r = read().check(
            "“Ollama uses a context window … overridden with the [given] environment variable”",
        );
        assert!(r.quotes[0].found, "{r:?}");
    }

    #[test]
    fn short_phrases_and_code_are_left_alone() {
        let r = read().check(
            "A \"context window\" is memory.\n```\nprint(\"this is a long string in some code here\")\n```\nUse `echo \"one two three four five six seven\"`.",
        );
        assert!(r.quotes.is_empty(), "{r:?}");
        assert!(r.ask().is_none());
    }

    #[test]
    fn links_are_opened_seen_given_or_unknown() {
        let r = read().check(
            "[FAQ](https://docs.ollama.com/faq#how), [blog](https://www.blog.nz/post), https://given.nz/start. \
             See https://madeup.nz/page_(one), https://docs.ollama.com and http://localhost:3000/x.",
        );
        let at = |s| r.links_at(s);
        assert_eq!(
            at(Standing::Opened),
            vec!["https://docs.ollama.com/faq#how", "https://docs.ollama.com"]
        );
        assert_eq!(at(Standing::Seen), vec!["https://www.blog.nz/post"]);
        assert_eq!(at(Standing::Given), vec!["https://given.nz/start"]);
        assert_eq!(at(Standing::Unknown), vec!["https://madeup.nz/page_(one)"]);
        assert!(r.ask().unwrap().contains("madeup.nz"));
        let said = r.not_checked().join("\n");
        assert!(said.contains("never opened: https://www.blog.nz/post"));
    }

    #[test]
    fn a_run_that_read_nothing_is_not_asked_again() {
        let s = Seen::from_messages(&[ChatMessage::user("What is Rust?")]);
        let r = s.check(
            "See https://www.rust-lang.org. “This is a longer quotation of someone’s words”.",
        );
        assert!(r.quotes.is_empty());
        assert!(r.ask().is_none());
        assert!(r.not_checked()[0].contains("from the model's memory"));
    }

    #[test]
    fn a_failed_page_does_not_count_as_opened() {
        let mut s = read();
        s.note(
            "web_fetch",
            &json!({"url": "https://gone.nz/a"}),
            "Error: 404 not found",
        );
        let r = s.check("From https://gone.nz/a");
        assert_eq!(r.links[0].standing, Standing::Unknown);
    }

    #[test]
    fn carrying_on_keeps_what_the_run_before_read() {
        let call = crate::chat::ToolCall {
            id: "1".into(),
            name: "web_fetch".into(),
            arguments: json!({"url": "https://a.nz/b"}),
        };
        let s = Seen::from_messages(&[
            ChatMessage::user("Go"),
            ChatMessage::assistant(String::new(), vec![call.clone()]),
            ChatMessage::tool_result(&call, "Nine tall ships sailed out of the harbour today"),
        ]);
        let r = s.check("“Nine tall ships sailed out of the harbour” https://a.nz/b");
        assert!(r.quotes[0].found);
        assert_eq!(r.links[0].standing, Standing::Opened);
    }
}
