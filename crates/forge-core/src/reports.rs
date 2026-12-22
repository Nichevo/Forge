//! Reports: schedules whose results read like news.
//!
//! Each schedule shows its results either as a Report (dated issues in
//! the Reports page, easy to read like news) or as a Task (the normal task
//! page). Your pick always wins. Starter schedules that are reports start
//! as Report; every other schedule stays a Task until you say. Forge may
//! suggest Report for a schedule whose ask reads like news, with its
//! reason, but never switches one by itself.
//!
//! What never goes to Reports: one-off tasks and epics, a watch
//! schedule's cheap checks (only the real run after one), and rounds
//! schedules. A run that failed or needs you still shows in the reader as
//! a short line, and stays on Home where it needs you.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use serde::Serialize;
use serde_json::{json, Value};

use crate::schedule_plan::Kind;
use crate::store::{Schedule, Store};

/// Setting: schedule name → `"report"` or `"task"`, for the ones you
/// picked. A schedule not in it follows the starter rule.
pub const SETTING: &str = "schedule_show_as";

/// Starter schedules that are reports, so they start as Report.
pub const STARTER_REPORTS: &[&str] = &[
    "starter-local-ai-news",
    "starter-nz-tech-news",
    "starter-forge-repo-check",
    "starter-power-vs-cloud",
    "starter-what-i-asked",
    "starter-week-wrap-up",
];

/// Words in an ask that make it read like news.
const NEWSY: &[&str] = &[
    "what's new",
    "what is new",
    "news",
    "summary",
    "summarise",
    "summarize",
    "digest",
    "report",
    "recap",
    "wrap-up",
    "round-up",
    "roundup",
    "check for updates",
    "new releases",
];

/// How a schedule shows its results, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Choice {
    /// Shown as a Report.
    pub report: bool,
    /// You picked it (rather than the starter rule).
    pub picked: bool,
    /// Why, in plain words.
    pub why: String,
    /// It is a Task, and Forge thinks it reads like news: why.
    pub suggest: Option<String>,
    /// It can't be a Report (a rounds schedule).
    pub never: Option<String>,
}

/// The schedules you picked Report or Task for.
pub fn picks(store: &Store) -> Result<HashMap<String, bool>> {
    Ok(match store.get_setting(SETTING)? {
        Some(Value::Object(m)) => m
            .into_iter()
            .filter_map(|(k, v)| match v.as_str()? {
                "report" => Some((k, true)),
                "task" => Some((k, false)),
                _ => None,
            })
            .collect(),
        _ => HashMap::new(),
    })
}

/// Pick Report (`Some(true)`), Task (`Some(false)`) or go back to the
/// starter rule (`None`) for one schedule.
pub fn set(store: &Store, name: &str, report: Option<bool>) -> Result<()> {
    let mut m = match store.get_setting(SETTING)? {
        Some(Value::Object(m)) => m,
        _ => Default::default(),
    };
    match report {
        Some(r) => {
            m.insert(name.to_string(), json!(if r { "report" } else { "task" }));
        }
        None => {
            m.remove(name);
        }
    }
    store.set_setting(SETTING, &Value::Object(m))
}

/// How one schedule shows its results.
pub fn choice(picks: &HashMap<String, bool>, s: &Schedule) -> Choice {
    if s.plan.kind == Kind::Rounds {
        return Choice {
            report: false,
            picked: false,
            why: "Rounds schedules keep working on one thing, so they stay tasks.".into(),
            suggest: None,
            never: Some("A rounds schedule works on one thing until it is good enough, so its results stay on the task page.".into()),
        };
    }
    if let Some(&r) = picks.get(&s.name) {
        return Choice {
            report: r,
            picked: true,
            why: if r {
                "You set this schedule to Report.".into()
            } else {
                "You set this schedule to Task.".into()
            },
            suggest: None,
            never: None,
        };
    }
    if STARTER_REPORTS.contains(&s.name.as_str()) {
        return Choice {
            report: true,
            picked: false,
            why: format!("Starter schedule \"{}\" is a report.", s.template.title),
            suggest: None,
            never: None,
        };
    }
    Choice {
        report: false,
        picked: false,
        why: "Schedules show as tasks unless you set them to Report.".into(),
        suggest: suggest(s),
        never: None,
    }
}

/// Why a schedule reads like news, if it does: it repeats and its ask
/// uses news words. Only a suggestion: Forge never switches by itself.
pub fn suggest(s: &Schedule) -> Option<String> {
    if !matches!(s.plan.kind, Kind::Timetable | Kind::Watch) || s.cron.trim().is_empty() {
        return None;
    }
    let ask = format!("{} {}", s.template.title, s.template.spec).to_lowercase();
    let word = NEWSY.iter().find(|w| has_word(&ask, w))?;
    Some(format!(
        "It repeats ({}) and its ask says \"{}\".",
        s.when_words(),
        word
    ))
}

/// `word` in `text` at word edges, so "reports" counts but "importantly"
/// doesn't count as "report"... nor "newsletter"-free "news" inside
/// another word.
fn has_word(text: &str, word: &str) -> bool {
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let at = from + i;
        let before = text[..at].chars().next_back();
        let rest = &text[at + word.len()..];
        // A plural or "-ed"/"-ing" still counts.
        let after = rest
            .trim_start_matches(|c: char| "sdeing".contains(c))
            .chars()
            .next();
        if edge(before) && (edge(rest.chars().next()) || edge(after)) {
            return true;
        }
        from = at + word.len();
    }
    false
}

/// Names of the schedules shown as Reports.
pub fn report_names(store: &Store) -> Result<HashSet<String>> {
    let picks = picks(store)?;
    Ok(store
        .list_schedules()?
        .iter()
        .filter(|s| choice(&picks, s).report)
        .map(|s| s.name.clone())
        .collect())
}

/// The schedule a task's batch name points at.
pub fn schedule_of(batch: Option<&str>) -> Option<&str> {
    batch?.strip_prefix("schedule:")
}

/// What a schedule set to Report is told, so its answer reads like an
/// issue of a newsletter.
pub const WRITE_GUIDE: &str = "Your answer is shown as one issue of a news report that the person reads like a newsletter. Write it like this:\n\
In short: one sentence on what changed since the last issue.\n\
Then one list item per topic, each starting with NEW: or NO CHANGE:, then the topic in **bold**, a dash, one to three plain sentences, and its links as [short name](url).\n\
Put real news first. Keep each NO CHANGE item to one short sentence.\n\
If you assumed something, end with a line starting Assumed:.\n\
If nothing at all is new, say \"Nothing new\" and one line on what you checked.\n\
No headings, no tables, no greeting.";

// ---------- reading an issue ----------

/// One link in an issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    pub text: String,
    pub url: String,
}

/// One item: a topic that is new, the same as before, or just a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    /// `new`, `same` or `note`.
    pub kind: &'static str,
    pub title: String,
    pub body: String,
    pub links: Vec<Link>,
}

/// An answer read as an issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct Issue {
    /// The one-line "In short".
    pub short: Option<String>,
    pub items: Vec<Item>,
    /// What the model assumed.
    pub assumed: Option<String>,
    /// Nothing in it is new.
    pub nothing_new: bool,
    /// It didn't have a shape Forge could read: show the text as it is.
    pub plain: bool,
    /// One line for lists: the first news, or the short line.
    pub headline: String,
}

/// Read a model's answer as an issue: an "In short" line, items that are
/// new or unchanged with their links, and what it assumed. An answer that
/// doesn't fit comes back `plain`, to show as text.
pub fn parse(text: &str) -> Issue {
    let mut issue = Issue::default();
    let mut paras: Vec<String> = Vec::new();
    let mut cur_item: Option<String> = None;
    let mut items_raw: Vec<String> = Vec::new();
    let mut in_assumed = false;
    let lines: Vec<&str> = text.lines().collect();
    let first_text = lines.iter().position(|l| !l.trim().is_empty());
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            if let Some(it) = cur_item.take() {
                items_raw.push(it);
            }
            in_assumed = false;
            continue;
        }
        if line.starts_with("```") || line.starts_with('|') {
            // Code or a table: not something to read as an issue.
            issue.plain = true;
            continue;
        }
        let bare = strip_marks(line);
        // A title line at the very top ("**Local AI news — new since…**"
        // or "# Local AI news"): the reader shows its own date instead.
        if Some(i) == first_text && is_title(line) {
            continue;
        }
        if let Some(rest) = label(&bare, &["in short", "tl;dr", "summary"]) {
            if let Some(it) = cur_item.take() {
                items_raw.push(it);
            }
            issue.short = Some(rest);
            continue;
        }
        if let Some(rest) = label(
            &bare,
            &["assumed", "assumption", "assumptions", "i assumed"],
        ) {
            if let Some(it) = cur_item.take() {
                items_raw.push(it);
            }
            issue.assumed = Some(rest);
            in_assumed = true;
            continue;
        }
        if let Some(rest) = list_item(raw) {
            if in_assumed {
                let a = issue.assumed.get_or_insert_with(String::new);
                if !a.is_empty() {
                    a.push(' ');
                }
                a.push_str(&strip_marks(&rest));
                continue;
            }
            if let Some(it) = cur_item.take() {
                items_raw.push(it);
            }
            cur_item = Some(rest);
            continue;
        }
        if in_assumed {
            let a = issue.assumed.get_or_insert_with(String::new);
            a.push(' ');
            a.push_str(&bare);
            continue;
        }
        if let Some(it) = cur_item.as_mut() {
            // A line that carries on the item above.
            it.push(' ');
            it.push_str(line);
            continue;
        }
        if is_title(line) && items_raw.is_empty() {
            continue;
        }
        paras.push(line.to_string());
    }
    if let Some(it) = cur_item.take() {
        items_raw.push(it);
    }
    issue.items = items_raw.iter().map(|r| item(r)).collect();
    // Paragraphs: the first is the short line when there is none; the
    // rest are notes.
    let mut paras = paras.into_iter();
    if issue.short.is_none() && !issue.items.is_empty() {
        if let Some(p) = paras.next() {
            issue.short = Some(clean(&strip_marks(&p)));
        }
    }
    let notes: Vec<Item> = paras.map(|p| item_from_text("note", &p)).collect();
    if issue.items.is_empty() {
        // No list: it may still be one short "nothing new" answer.
        let all = clean(&strip_marks(text.trim())).to_lowercase();
        if is_quiet(&all) && all.len() < 400 {
            issue.nothing_new = true;
            issue.short = Some(clean(&strip_marks(text.trim())));
            issue.headline = "Nothing new".into();
            issue.plain = false;
            return issue;
        }
        issue.plain = true;
    }
    issue.items.extend(notes);
    issue.nothing_new = !issue.items.is_empty() && issue.items.iter().all(|i| i.kind == "same");
    issue.headline = issue
        .items
        .iter()
        .find(|i| i.kind == "new" && !i.title.is_empty())
        .map(|i| i.title.clone())
        .or_else(|| issue.nothing_new.then(|| "Nothing new".to_string()))
        .or_else(|| issue.short.clone())
        .or_else(|| issue.items.first().map(|i| first_words(&i.body, 12)))
        .unwrap_or_else(|| first_words(&strip_marks(text.trim()), 12));
    issue
}

/// The text after a list marker, if the line is a list item.
fn list_item(line: &str) -> Option<String> {
    let t = line.trim_start();
    for m in ["- ", "* ", "• "] {
        if let Some(r) = t.strip_prefix(m) {
            return Some(r.trim().to_string());
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if (1..=3).contains(&digits) {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some(r.trim().to_string());
        }
    }
    None
}

/// A line that is a title: a heading, or bold all through.
fn is_title(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('#')
        || (t.starts_with("**")
            && t.trim_end_matches(':').ends_with("**")
            && t.matches("**").count() == 2)
}

/// "In short: …" → "…", for any of the labels.
fn label(bare: &str, labels: &[&str]) -> Option<String> {
    // ASCII only: `rest_at` must be a place in `bare` too.
    let low = bare.to_ascii_lowercase();
    for l in labels {
        if let Some(rest) = low.strip_prefix(l) {
            let rest_at = bare.len() - rest.len();
            let r = bare[rest_at..].trim_start();
            if let Some(r) = r
                .strip_prefix(':')
                .or_else(|| r.strip_prefix(" -"))
                .or_else(|| r.strip_prefix('—'))
            {
                return Some(clean(r));
            }
        }
    }
    None
}

/// Headings marks and bold taken off.
fn strip_marks(s: &str) -> String {
    s.trim()
        .trim_start_matches('#')
        .trim()
        .replace("**", "")
        .replace("__", "")
}

/// Spaces tidied, and a dangling dash or comma at the end taken off.
fn clean(s: &str) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    joined
        .trim()
        .trim_end_matches(['—', '-', '–', ',', ';', ':'])
        .trim()
        .replace(" .", ".")
        .replace("( ", "(")
        .replace(" )", ")")
        .replace("()", "")
        .trim()
        .to_string()
}

fn first_words(s: &str, n: usize) -> String {
    let w: Vec<&str> = s.split_whitespace().collect();
    if w.len() <= n {
        w.join(" ")
    } else {
        format!("{}…", w[..n].join(" "))
    }
}

/// Words that say a topic hasn't changed.
fn is_quiet(low: &str) -> bool {
    [
        "nothing new",
        "no change",
        "unchanged",
        "no new release",
        "no new ",
        "all quiet",
        "still v",
        "still the same",
        "already reported",
        "nothing notable",
    ]
    .iter()
    .any(|w| low.contains(w))
}

/// One list item read into a title, body, links and whether it is news.
fn item(raw: &str) -> Item {
    let mut text = raw.trim().to_string();
    // A tag at the start: NEW:, [NEW], NO CHANGE:, Unchanged —
    let mut kind: Option<&'static str> = None;
    let bare = text.replace("**", "");
    let low = bare.trim_start_matches('[').to_lowercase();
    for (tag, k) in [
        ("no change", "same"),
        ("nochange", "same"),
        ("unchanged", "same"),
        ("same", "same"),
        ("quiet", "same"),
        ("new", "new"),
    ] {
        if let Some(rest) = low.strip_prefix(tag) {
            let r = rest.trim_start_matches(']').trim_start();
            if r.starts_with(':') || r.starts_with('—') || r.starts_with("- ") || r.starts_with('–')
            {
                kind = Some(k);
                let cut = bare.len() - r.len() + 1;
                text = bare[cut.min(bare.len())..].trim().to_string();
                // Keep bold for the title when it was only around the tag.
                if let Some(b) = raw.find("**") {
                    let after_tag = raw[b + 2..].find("**").map(|e| b + 2 + e + 2);
                    if let Some(a) = after_tag {
                        let tag_part = raw[..a].replace("**", "").to_lowercase();
                        if !tag_part.trim_start_matches('[').starts_with(tag)
                            || tag_part.len() > tag.len() + 3
                        {
                            // Bold was around the topic: start from the raw text after the tag.
                            let raw_low = raw.to_lowercase();
                            if let Some(p) = raw_low.find(tag) {
                                let rest = raw[p + tag.len()..]
                                    .trim_start_matches([']', ' ', '*'])
                                    .trim_start_matches([':', '—', '–', '-'])
                                    .trim();
                                text = rest.to_string();
                            }
                        }
                    }
                }
                break;
            }
        }
    }
    let mut it = item_from_text(kind.unwrap_or("new"), &text);
    if kind.is_none() && is_quiet(&format!("{} {}", it.title, it.body).to_lowercase()) {
        it.kind = "same";
    }
    it
}

/// Title, body and links from an item's text.
fn item_from_text(kind: &'static str, text: &str) -> Item {
    let (rest, links) = take_links(text);
    let mut title = String::new();
    let mut body = rest.trim().to_string();
    if let Some(r) = body.strip_prefix("**") {
        if let Some(end) = r.find("**") {
            title = r[..end].trim().trim_end_matches(':').to_string();
            body = r[end + 2..].to_string();
        }
    }
    if title.is_empty() && kind != "note" {
        // "Ollama — nothing new" or "Ollama: nothing new".
        let plain = body.replace("**", "");
        for sep in [" — ", " – ", " - ", ": "] {
            if let Some(i) = plain.find(sep) {
                if i > 0 && i <= 80 {
                    title = plain[..i].trim().to_string();
                    body = plain[i + sep.len()..].to_string();
                    break;
                }
            }
        }
    }
    let body = body.replace("**", "");
    let body = body
        .trim_start()
        .trim_start_matches(['—', '–', ':', ';', ','])
        .trim_start_matches("- ");
    let mut body = clean(body);
    // "Ollama — nothing new" reads as a title and a sentence.
    if !title.is_empty() {
        if let Some(first) = body.chars().next() {
            body = first.to_uppercase().chain(body.chars().skip(1)).collect();
        }
    }
    Item {
        kind,
        title: clean(&title),
        body,
        links,
    }
}

/// Links taken out of text: `[name](url)` and bare web addresses.
fn take_links(text: &str) -> (String, Vec<Link>) {
    let mut links: Vec<Link> = Vec::new();
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let found = after.find("](").and_then(|close| {
            let url_part = &after[close + 2..];
            let end = url_part.find(')')?;
            let url = url_part[..end].trim();
            is_url(url).then(|| {
                (
                    after[..close].to_string(),
                    url.to_string(),
                    open + 1 + close + 2 + end + 1,
                )
            })
        });
        match found {
            Some((name, url, used)) => {
                out.push_str(&rest[..open]);
                push_link(&mut links, &name, &url);
                rest = &rest[used..];
            }
            None => {
                out.push_str(&rest[..open + 1]);
                rest = &rest[open + 1..];
            }
        }
    }
    out.push_str(rest);
    // Bare addresses.
    let mut plain = String::new();
    for word in out.split_inclusive(char::is_whitespace) {
        let w = word.trim();
        let core = w
            .trim_start_matches(['(', '<'])
            .trim_end_matches(['.', ',', ';', ')', '>']);
        if is_url(core) {
            push_link(&mut links, "", core);
            if word.ends_with(char::is_whitespace) {
                plain.push(' ');
            }
        } else {
            plain.push_str(word);
        }
    }
    (plain, links)
}

fn is_url(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://"))
        && !s.contains(char::is_whitespace)
        && s.len() > 10
}

fn push_link(links: &mut Vec<Link>, name: &str, url: &str) {
    if links.iter().any(|l| l.url == url) {
        return;
    }
    let name = name.trim().trim_matches('`');
    let text = if name.is_empty() || is_url(name) {
        link_name(url)
    } else {
        name.to_string()
    };
    links.push(Link {
        text,
        url: url.to_string(),
    });
}

/// A short name for a web address: "github.com · releases/tag/b13104".
pub fn link_name(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.trim_start_matches("www.");
    let path = path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let tail = if parts.len() > 2 {
        parts[parts.len() - 2..].join("/")
    } else {
        parts.join("/")
    };
    if tail.is_empty() {
        host.to_string()
    } else {
        format!("{host} · {tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "**Local AI news — new since Dec 9 (run 7, 10 Dec 07:00 NZ):**\n\n\
1. **llama.cpp pre-releases b13089–b13104** (all Dec 9) — nine new builds since the last report's b13077, up to **b13104**, which includes a Vulkan fix (#33234). [https://github.com/ggml-org/llama.cpp/releases/tag/b13104](https://github.com/ggml-org/llama.cpp/releases/tag/b13104)\n\
2. **Ollama** — nothing new; still v0.40.22 (pre-release, Dec 5). [https://github.com/ollama/ollama/releases](https://github.com/ollama/ollama/releases)\n\
3. **Open WebUI** — nothing new; still v0.14.0 (Dec 7, already reported). [https://github.com/open-webui/open-webui/releases](https://github.com/open-webui/open-webui/releases)\n\
4. **New open models** — nothing new fitting a 32 GB GPU. [https://benchlm.ai/model-updates](https://benchlm.ai/model-updates)\n\n\
**Assumption:** pre-releases count as in-scope, matching the prior six reports.";

    #[test]
    fn reads_the_local_ai_news_answer() {
        let i = parse(SAMPLE);
        assert!(!i.plain);
        assert_eq!(i.items.len(), 4);
        assert_eq!(i.items[0].kind, "new");
        assert_eq!(i.items[0].title, "llama.cpp pre-releases b13089–b13104");
        assert!(
            i.items[0].body.starts_with("(all Dec 9) — nine new builds"),
            "{}",
            i.items[0].body
        );
        assert_eq!(i.items[0].links[0].text, "github.com · tag/b13104");
        assert!(
            i.items[1..].iter().all(|x| x.kind == "same"),
            "{:?}",
            i.items
        );
        assert_eq!(i.items[1].title, "Ollama");
        assert_eq!(
            i.items[1].body,
            "Nothing new; still v0.40.22 (pre-release, Dec 5)."
        );
        assert_eq!(
            i.assumed.as_deref(),
            Some("pre-releases count as in-scope, matching the prior six reports.")
        );
        assert_eq!(i.headline, "llama.cpp pre-releases b13089–b13104");
        assert!(!i.nothing_new);
    }

    #[test]
    fn reads_the_written_shape() {
        let i = parse("In short: one real change.\n\n- NEW: **llama.cpp b13104** — Vulkan fix. [Release](https://github.com/x/y/releases/tag/b1)\n- NO CHANGE: **Ollama** — still v0.40.22.\n\nAssumed: pre-releases count.");
        assert_eq!(i.short.as_deref(), Some("one real change."));
        assert_eq!(i.items[0].kind, "new");
        assert_eq!(i.items[0].title, "llama.cpp b13104");
        assert_eq!(i.items[0].body, "Vulkan fix.");
        assert_eq!(
            i.items[0].links,
            vec![Link {
                text: "Release".into(),
                url: "https://github.com/x/y/releases/tag/b1".into()
            }]
        );
        assert_eq!(i.items[1].kind, "same");
        assert_eq!(i.items[1].title, "Ollama");
        assert_eq!(i.assumed.as_deref(), Some("pre-releases count."));
    }

    #[test]
    fn nothing_new_is_one_line() {
        let i = parse("Nothing new. Checked Ollama, llama.cpp and Open WebUI releases.");
        assert!(i.nothing_new);
        assert!(!i.plain);
        assert_eq!(i.headline, "Nothing new");
        let all_same = parse("- **Ollama** — no change\n- **Open WebUI** — still v0.14.0");
        assert!(all_same.nothing_new);
    }

    #[test]
    fn prose_with_no_list_stays_plain() {
        let i = parse("The week went well. Five tasks finished and one failed on a timeout.\n\nNext week: look at the 2080 PC.");
        assert!(i.plain);
        assert!(!i.nothing_new);
        assert!(i.headline.starts_with("The week went well."));
    }

    #[test]
    fn bare_links_are_named() {
        let (text, links) = take_links("See https://github.com/ollama/ollama/releases. Also (https://benchlm.ai/model-updates)");
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].text, "github.com · ollama/releases");
        assert_eq!(links[1].text, "benchlm.ai · model-updates");
        assert_eq!(clean(&text), "See Also");
    }

    #[test]
    fn suggests_only_for_news_words() {
        assert!(has_word("summarise what's new on nzx", "what's new"));
        assert!(has_word("weekly reports", "report"));
        assert!(!has_word("importantly", "report"));
        assert!(!has_word("newsletter helper", "news"));
        assert!(has_word("local ai news", "news"));
    }
}
