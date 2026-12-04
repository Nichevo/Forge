//! The model scout: once a month, look at the newest models in Ollama's
//! library, pick the few most likely to help where your local models are
//! weak (the gaps on the variety map), and try each one on the bench
//! overnight. You get the results with Keep or Remove; a model nobody
//! keeps is removed again, so nothing stays on the PC without your yes.
//!
//! The library has no API, so Forge reads its search page loosely: the
//! model links, the capability words and the sizes next to each one. If
//! the page changes and nothing can be read, the scout says so rather
//! than guess.

use std::collections::BTreeSet;

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::store::Store;

const KEY: &str = "model_scout";
/// Where the newest models with tools are listed.
pub const SEARCH_URL: &str = "https://ollama.com/search?c=tools&o=newest";
/// A model's tags page: `{}` is its name.
pub const TAGS_URL: &str = "https://ollama.com/library/{}/tags";

/// One model on the library's search page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listing {
    pub name: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Sizes it comes in, in billions of parameters.
    #[serde(default)]
    pub sizes: Vec<f64>,
    /// Runs only on Ollama's cloud.
    #[serde(default)]
    pub cloud: bool,
    #[serde(default)]
    pub description: String,
}

/// A model the scout chose to try.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    /// As Ollama pulls it, e.g. `mimo-v2.6:9b`.
    pub model: String,
    /// Download size in GB, when the tags page said.
    #[serde(default)]
    pub gb: Option<f64>,
    /// Why it was picked.
    pub why: String,
    /// `waiting`, `downloading`, `on the bench`, `tried`, `failed`,
    /// `kept` or `removed`.
    pub state: String,
    #[serde(default)]
    pub batch: Option<String>,
    /// Its bench result: passed and judged.
    #[serde(default)]
    pub passed: Option<usize>,
    #[serde(default)]
    pub judged: Option<usize>,
    #[serde(default)]
    pub note: String,
    /// While downloading: how far, 0 to 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    /// When its bench round ended, so an undecided model can be mentioned
    /// again after a while.
    #[serde(default)]
    pub tried_at: Option<DateTime<Utc>>,
    /// You were reminded that it is still waiting for Keep or Remove.
    #[serde(default)]
    pub reminded: bool,
    /// You added it by name, rather than the scout picking it.
    #[serde(default)]
    pub by_you: bool,
}

impl Trial {
    /// A trial nobody picked yet: the scout's, or one you name.
    pub fn new(model: &str, gb: Option<f64>, why: &str) -> Self {
        Self {
            model: model.to_string(),
            gb,
            why: why.to_string(),
            state: "waiting".into(),
            batch: None,
            passed: None,
            judged: None,
            note: String::new(),
            progress: None,
            tried_at: None,
            reminded: false,
            by_you: false,
        }
    }
    /// Its bench round is over and it waits for your Keep or Remove.
    pub fn undecided(&self) -> bool {
        matches!(self.state.as_str(), "tried" | "failed")
    }
}

/// Days a tried model may wait for Keep or Remove before you are reminded.
pub const REMIND_AFTER_DAYS: i64 = 7;

/// The scout's settings and what it last did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub on: bool,
    pub every_days: i64,
    /// Models tried each time.
    pub try_at_most: usize,
    /// Largest download it will try, in GB.
    pub max_gb: f64,
    pub last_look: Option<DateTime<Utc>>,
    /// What the last look found, or why it found nothing.
    pub last_note: String,
    /// The bench result to beat when the trials started: the latest
    /// nightly round, passed of judged.
    pub to_beat: Option<(usize, usize)>,
    pub trials: Vec<Trial>,
    /// Models seen before, so a model is only suggested once.
    pub seen: BTreeSet<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            on: true,
            every_days: 30,
            try_at_most: 2,
            max_gb: 24.0,
            last_look: None,
            last_note: String::new(),
            to_beat: None,
            trials: Vec::new(),
            seen: BTreeSet::new(),
        }
    }
}

impl State {
    pub fn due(&self) -> bool {
        self.on
            && self.busy().is_none()
            && self
                .last_look
                .is_none_or(|t| Utc::now() - t > Duration::days(self.every_days.max(1)))
    }
    /// The trial in progress, if any.
    pub fn busy(&self) -> Option<&Trial> {
        self.trials
            .iter()
            .find(|t| matches!(t.state.as_str(), "waiting" | "downloading" | "on the bench"))
    }
}

pub fn load(store: &Store) -> Result<State> {
    Ok(store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &State) -> Result<()> {
    store.set_setting(KEY, &serde_json::to_value(s)?)
}

/// Text of an HTML page with tags turned into breaks, for loose reading.
fn text_of(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push('\n');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
}

/// Read the library's search page: each `/library/<name>` link, and the
/// capability words and sizes in its entry.
pub fn parse_search(html: &str) -> Vec<Listing> {
    let link = regex::Regex::new(r#"href="/library/([a-z0-9][a-z0-9._-]*)""#).unwrap();
    let size = regex::Regex::new(r"(?i)^\s*(\d+(?:\.\d+)?)\s*([bm])\s*$").unwrap();
    let starts: Vec<(usize, String)> = link
        .captures_iter(html)
        .map(|c| (c.get(0).unwrap().start(), c[1].to_string()))
        .collect();
    let mut out: Vec<Listing> = Vec::new();
    for (i, (at, name)) in starts.iter().enumerate() {
        if out.iter().any(|l| &l.name == name) {
            continue;
        }
        let end = starts.get(i + 1).map_or(html.len(), |(e, _)| *e);
        // Start after the link tag itself, so its attributes are not read.
        let from = html[*at..end].find('>').map_or(*at, |i| at + i + 1);
        let text = text_of(&html[from..end]);
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let mut caps = Vec::new();
        let mut sizes = Vec::new();
        let mut cloud = false;
        let mut description = String::new();
        for l in &lines {
            let lower = l.to_lowercase();
            match lower.as_str() {
                "tools" | "thinking" | "vision" | "embedding" | "audio" => caps.push(lower.clone()),
                "cloud" => cloud = true,
                _ => {
                    if let Some(c) = size.captures(l) {
                        let n: f64 = c[1].parse().unwrap_or(0.0);
                        sizes.push(if c[2].eq_ignore_ascii_case("m") {
                            n / 1000.0
                        } else {
                            n
                        });
                    } else if description.is_empty() && l.len() > 30 && l.contains(' ') {
                        description = l.chars().take(200).collect();
                    }
                }
            }
        }
        out.push(Listing {
            name: name.clone(),
            capabilities: caps,
            sizes,
            cloud,
            description,
        });
    }
    out
}

/// Read a model's tags page: `name:tag` and its download size in GB.
pub fn parse_tags(html: &str, name: &str) -> Vec<(String, f64)> {
    let text = text_of(html);
    let tag = regex::Regex::new(&format!(r"^{}:([a-z0-9._-]+)$", regex::escape(name))).unwrap();
    let gb = regex::Regex::new(r"(?i)^(\d+(?:\.\d+)?)\s*(GB|MB)$").unwrap();
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let mut out: Vec<(String, f64)> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = tag.captures(l) else { continue };
        let full = format!("{name}:{}", &c[1]);
        if out.iter().any(|(t, _)| *t == full) {
            continue;
        }
        let size = lines[i + 1..lines.len().min(i + 8)].iter().find_map(|x| {
            gb.captures(x).map(|g| {
                let n: f64 = g[1].parse().unwrap_or(0.0);
                if g[2].eq_ignore_ascii_case("mb") {
                    n / 1024.0
                } else {
                    n
                }
            })
        });
        if let Some(s) = size {
            out.push((full, s));
        }
    }
    out
}

/// The part of a model name before its tag.
fn base(name: &str) -> String {
    name.split(':').next().unwrap_or(name).to_lowercase()
}

/// Which listed models to try: local, with tools, not installed or seen
/// before, with a size that fits the GPU; coding models first when coding
/// is a gap. Returns `(name, size in billions, why)`, best first.
pub fn pick(
    listings: &[Listing],
    installed: &[String],
    seen: &BTreeSet<String>,
    gaps: &[String],
    vram_gb: f64,
    max_gb: f64,
    n: usize,
) -> Vec<(String, f64, String)> {
    let have: BTreeSet<String> = installed.iter().map(|m| base(m)).collect();
    // About 0.6 GB a billion at the usual 4-bit size, plus room for context.
    let fits = |b: f64| b * 0.6 <= (vram_gb - 6.0).min(max_gb);
    let mut out: Vec<(String, f64, String, i32)> = listings
        .iter()
        .filter(|l| !l.cloud && l.capabilities.iter().any(|c| c == "tools"))
        .filter(|l| !l.capabilities.iter().any(|c| c == "embedding"))
        .filter(|l| !have.contains(&l.name) && !seen.contains(&l.name))
        .filter_map(|l| {
            // The biggest size that fits: usually the best of the family.
            let b = l
                .sizes
                .iter()
                .copied()
                .filter(|b| *b >= 3.0 && fits(*b))
                .fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))))?;
            let coder = l.name.contains("coder")
                || l.name.contains("code")
                || l.name.contains("devstral")
                || l.description.to_lowercase().contains("coding");
            let mut score = (b.min(40.0) as i32) / 4;
            let mut why = format!("new in Ollama's library, with tools, {b}B fits your GPU");
            if coder && gaps.iter().any(|g| g == "coding") {
                score += 20;
                why = format!(
                    "a coding model, and coding is a gap for your local models; {b}B fits your GPU"
                );
            } else if !coder && gaps.iter().any(|g| g != "coding") {
                score += 10;
                why = format!(
                    "a general model, and {} {} a gap; {b}B fits your GPU",
                    gaps.iter()
                        .filter(|g| *g != "coding")
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" and "),
                    if gaps.iter().filter(|g| *g != "coding").count() == 1 {
                        "is"
                    } else {
                        "are"
                    }
                );
            }
            if l.capabilities.iter().any(|c| c == "thinking") {
                score += 2;
            }
            Some((l.name.clone(), b, why, score))
        })
        .collect();
    // Higher score first; the page lists newest first, so ties keep that.
    out.sort_by_key(|x| std::cmp::Reverse(x.3));
    out.truncate(n);
    out.into_iter().map(|(a, b, c, _)| (a, b, c)).collect()
}

/// The tag to pull for a size: the plain `<b>b` tag if listed, else the
/// smallest file of that size. Falls back to `<name>:<b>b`.
pub fn tag_for(name: &str, billions: f64, tags: &[(String, f64)]) -> (String, Option<f64>) {
    let label = if billions.fract() == 0.0 {
        format!("{}b", billions as i64)
    } else {
        format!("{billions}b")
    };
    let plain = format!("{name}:{label}");
    if let Some((t, gb)) = tags.iter().find(|(t, _)| *t == plain) {
        return (t.clone(), Some(*gb));
    }
    let mut same: Vec<&(String, f64)> = tags
        .iter()
        .filter(|(t, _)| t.split(':').nth(1).is_some_and(|x| x.starts_with(&label)))
        .collect();
    same.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    match same.first() {
        Some((t, gb)) => (t.clone(), Some(*gb)),
        None => (plain, None),
    }
}

/// Record a fresh look: the trials to run and what was found.
pub fn start_look(store: &Store, trials: Vec<Trial>, note: &str) -> Result<State> {
    let mut s = load(store)?;
    s.last_look = Some(Utc::now());
    s.last_note = note.to_string();
    s.to_beat = crate::bench::headline(store)?.and_then(|h| {
        Some((
            h.get("passed")?.as_u64()? as usize,
            h.get("judged")?.as_u64()? as usize,
        ))
    });
    for t in &trials {
        s.seen.insert(base(&t.model));
    }
    // Keep decided trials from earlier looks for the record, and the ones
    // still waiting for your answer or added by you; drop the rest.
    s.trials
        .retain(|t| t.state == "kept" || t.undecided() || (t.by_you && t.state == "waiting"));
    s.trials
        .retain(|t| !trials.iter().any(|n| n.model == t.model));
    s.trials.extend(trials);
    save(store, &s)?;
    Ok(s)
}

/// Change one trial.
pub fn update(store: &Store, model: &str, f: impl FnOnce(&mut Trial)) -> Result<Trial> {
    let mut s = load(store)?;
    let t = s
        .trials
        .iter_mut()
        .find(|t| t.model == model)
        .ok_or_else(|| anyhow!("the scout is not trying {model}"))?;
    f(t);
    let out = t.clone();
    save(store, &s)?;
    Ok(out)
}

/// Your answer on a tried model: keep it, or have it removed.
pub fn decide(store: &Store, model: &str, keep: bool) -> Result<Trial> {
    let s = load(store)?;
    let t = s
        .trials
        .iter()
        .find(|t| t.model == model)
        .ok_or_else(|| anyhow!("the scout is not trying {model}"))?;
    if t.state != "tried" && t.state != "failed" {
        bail!("{model} is still being tried; wait until its bench round ends");
    }
    update(store, model, |t| {
        t.state = if keep { "kept" } else { "removed" }.into();
    })
}

/// Add a model to try by name, as `ollama pull` takes it: from Ollama's
/// library (`qwen3:8b`) or a GGUF on Hugging Face
/// (`hf.co/unsloth/Some-Model-GGUF:UD-Q4_K_XL`). It waits for the next
/// night like the scout's own picks, or Try now.
pub fn add_by_name(store: &Store, model: &str) -> Result<Trial> {
    let model = model.trim();
    let model = model
        .strip_prefix("ollama pull ")
        .or_else(|| model.strip_prefix("ollama run "))
        .unwrap_or(model)
        .trim();
    let model = model
        .strip_prefix("https://")
        .unwrap_or(model)
        .replace("huggingface.co/", "hf.co/");
    if model.is_empty()
        || model.contains(char::is_whitespace)
        || !model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:/".contains(c))
    {
        bail!("give the model's name as Ollama pulls it, like qwen3:8b or hf.co/unsloth/Some-Model-GGUF:UD-Q4_K_XL");
    }
    let mut s = load(store)?;
    if let Some(t) = s.trials.iter().find(|t| t.model == model) {
        if !matches!(t.state.as_str(), "removed" | "skipped") {
            bail!("{model} is on the list already ({})", t.state);
        }
    }
    s.trials.retain(|t| t.model != model);
    let mut t = Trial::new(&model, None, "you asked to try it");
    t.by_you = true;
    s.seen.insert(base(&model));
    s.trials.push(t.clone());
    save(store, &s)?;
    Ok(t)
}

/// What Forge suggests for a tried model: keep it or not, and why, in
/// plain words.
pub fn advice(t: &Trial, to_beat: Option<(usize, usize)>) -> (bool, String) {
    if t.state == "failed" {
        return (
            false,
            format!("Remove: it didn't finish its test ({}).", t.note),
        );
    }
    match (t.passed, t.judged, to_beat) {
        (Some(p), Some(j), Some((bp, bj))) if j > 0 && bj > 0 => {
            let a = p as f64 / j as f64;
            let b = bp as f64 / bj as f64;
            if a > b + 0.05 {
                (
                    true,
                    "Keep: it did better on the bench than the models you use now.".into(),
                )
            } else if a + 0.05 < b {
                (
                    false,
                    "Remove: it did worse on the bench than the models you use now.".into(),
                )
            } else if t.by_you {
                (false, "About the same as your models: keep it only if you want it for something they can't do.".into())
            } else {
                (false, format!("About the same as your models: keep it only if you want it for what it was picked for ({}).", t.why))
            }
        }
        (Some(_), Some(j), _) if j > 0 => (
            false,
            "No earlier bench round to compare with: keep it if its score looks good to you."
                .into(),
        ),
        _ => (false, "Remove: it has no bench score.".into()),
    }
}

/// Skip a model the scout has not downloaded yet: it is not tried.
pub fn skip(store: &Store, model: &str) -> Result<Trial> {
    let s = load(store)?;
    let t = s
        .trials
        .iter()
        .find(|t| t.model == model)
        .ok_or_else(|| anyhow!("the scout is not trying {model}"))?;
    if t.state != "waiting" {
        bail!(
            "{model} is {} already; use Remove once its bench round ends",
            t.state
        );
    }
    update(store, model, |t| {
        t.state = "skipped".into();
        t.note = "you skipped it".into();
    })
}

/// One line on how a tried model did.
pub fn verdict(t: &Trial, to_beat: Option<(usize, usize)>) -> String {
    match (t.passed, t.judged) {
        (Some(p), Some(j)) if j > 0 => match to_beat {
            Some((bp, bj)) if bj > 0 => {
                let a = p as f64 / j as f64;
                let b = bp as f64 / bj as f64;
                let cmp = if a > b + 0.05 {
                    "better than"
                } else if a + 0.05 < b {
                    "worse than"
                } else {
                    "about the same as"
                };
                format!("{p} of {j} on the bench, {cmp} your models now ({bp} of {bj})")
            }
            _ => format!("{p} of {j} on the bench"),
        },
        _ => t.note.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<ul>
<li x-test-model><a href="/library/inkling-2-mini" class="group"><div><h2><span x-test-search-response-title>inkling-2-mini</span></h2>
<p class="max-w-lg">A small multimodal model with tools and thinking for agents.</p>
<div><span x-test-capability>vision</span><span x-test-capability>tools</span><span x-test-capability>thinking</span>
<span x-test-size>4b</span><span x-test-size>12b</span></div><p><span x-test-pull-count>246.5K</span> Pulls <span x-test-updated>4 days ago</span></p></div></a></li>
<li x-test-model><a href="/library/hy4" class="group"><span>hy4</span><p>A very large hosted model for long documents and agents.</p><span>tools</span><span>cloud</span></a></li>
<li x-test-model><a href="/library/ripple-coder" class="group"><span>ripple-coder</span><p>An open coding model for agentic coding in big repos.</p><span>tools</span><span>thinking</span><span>32b</span><span>65b</span></a></li>
<li x-test-model><a href="/library/qwen3" class="group"><span>qwen3</span><p>Already installed family that does many things well.</p><span>tools</span><span>30b</span></a></li>
<li x-test-model><a href="/library/nomic-embed" class="group"><span>nomic-embed</span><p>Embeddings for search and retrieval in local apps.</p><span>embedding</span><span>137m</span></a></li>
</ul>"#;

    #[test]
    fn the_search_page_is_read_loosely() {
        let l = parse_search(PAGE);
        assert_eq!(l.len(), 5);
        assert_eq!(l[0].name, "inkling-2-mini");
        assert_eq!(l[0].capabilities, vec!["vision", "tools", "thinking"]);
        assert_eq!(l[0].sizes, vec![4.0, 12.0]);
        assert!(l[0].description.starts_with("A small multimodal"));
        assert!(l[1].cloud);
        assert!((l[4].sizes[0] - 0.137).abs() < 1e-9);
        assert!(parse_search("<html>changed</html>").is_empty());
    }

    #[test]
    fn picks_fit_the_gpu_and_fill_gaps() {
        let l = parse_search(PAGE);
        let picks = pick(
            &l,
            &["qwen3:30b".into()],
            &BTreeSet::new(),
            &["coding".into()],
            32.0,
            24.0,
            2,
        );
        // ripple-coder at 32B (65B is too big) first, as coding is a gap.
        assert_eq!(picks[0].0, "ripple-coder");
        assert_eq!(picks[0].1, 32.0);
        assert!(picks[0].2.contains("coding is a gap"));
        assert_eq!(picks[1].0, "inkling-2-mini");
        assert_eq!(picks.len(), 2, "not cloud, installed or embedding models");
        // On an 8 GB card only the small one fits.
        let small = pick(&l, &[], &BTreeSet::new(), &[], 8.0, 24.0, 3);
        assert!(small.iter().all(|p| p.1 <= 4.0), "{small:?}");
    }

    #[test]
    fn tags_give_the_file_to_pull() {
        let html = "<a href=\"/library/ripple-coder:32b\"><span>ripple-coder:32b</span></a><p>20GB</p><p>128K</p>\
                    <a><span>ripple-coder:32b-q8_0</span></a><p>35GB</p>\
                    <a><span>ripple-coder:65b</span></a><p>41GB</p>";
        let tags = parse_tags(html, "ripple-coder");
        assert_eq!(tags.len(), 3);
        assert_eq!(
            tag_for("ripple-coder", 32.0, &tags),
            ("ripple-coder:32b".into(), Some(20.0))
        );
        assert_eq!(tag_for("other", 7.0, &[]), ("other:7b".into(), None));
    }

    #[test]
    fn verdicts_compare_with_the_bench() {
        let mut t = Trial::new("m", None, "");
        t.state = "tried".into();
        t.passed = Some(12);
        t.judged = Some(16);
        assert!(verdict(&t, Some((9, 16))).contains("better than"));
        assert!(verdict(&t, Some((12, 16))).contains("about the same"));
        assert!(advice(&t, Some((9, 16))).0, "better: keep");
        assert!(!advice(&t, Some((14, 16))).0, "worse: remove");
        let (keep, why) = advice(&t, Some((12, 16)));
        assert!(!keep && why.contains("About the same"));
        t.state = "failed".into();
        assert!(advice(&t, Some((9, 16))).1.starts_with("Remove"));
    }

    #[test]
    fn models_are_added_by_name() {
        let dir = std::env::temp_dir().join(format!("forge-scout-add-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("forge.db")).unwrap();
        let t = add_by_name(
            &store,
            " ollama pull https://huggingface.co/unsloth/Big-GGUF:UD-Q4_K_XL ",
        )
        .unwrap();
        assert_eq!(t.model, "hf.co/unsloth/Big-GGUF:UD-Q4_K_XL");
        assert!(t.by_you && t.state == "waiting");
        assert!(
            add_by_name(&store, "hf.co/unsloth/Big-GGUF:UD-Q4_K_XL").is_err(),
            "only once"
        );
        assert!(add_by_name(&store, "two words").is_err());
        assert!(add_by_name(&store, "").is_err());
        // A new look keeps what you added.
        start_look(&store, vec![Trial::new("other:7b", None, "gap")], "look").unwrap();
        let s = load(&store).unwrap();
        assert_eq!(s.trials.len(), 2);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
