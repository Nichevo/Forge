//! How differently your models answer: the variety map.
//!
//! Two models that make the same mistakes add little as second opinions
//! of each other, and a review model scores look-alikes of itself too
//! kindly. So Forge measures, for every pair of models:
//!
//! - **Same mistakes**: on answers it can check (probes with a known
//!   answer, and scored answers to the same task), how often the two are
//!   right or wrong together beyond what their accuracy alone would give
//!   (error consistency, Cohen's kappa). This counts most.
//! - **Same approach**: how alike their answers read, from a small local
//!   embedding model (cosine distance between the answers' vectors).
//!
//! It starts from a set of probe questions run while the PC is idle, then
//! keeps learning from real work: every time two models answer the same
//! task (Two minds, trials, bake-offs, a retry on another model) the pair
//! gets a new data point. Recent answers count more, so the map follows
//! model updates. The distances are laid out in two dimensions (classical
//! multidimensional scaling) for the scatter on Models › Variety map.
//!
//! The same distances keep near twins apart wherever Forge picks a second
//! model: the review model that scores answers, the reviewer role, the
//! second opinion on approvals and Two minds (`minds.rs`). It also shows
//! the kinds of work no installed model does well (gaps). Epics can be
//! locked to chosen models (`ModelLock`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::store::{Grade, Run, Store, Task};

/// Where the settings are kept.
pub const SETTING: &str = "variety";
/// A score from this (out of 10) counts as a right answer.
pub const RIGHT_FROM: f64 = 7.0;
/// Checked answers two models need in common before shared mistakes count.
pub const MIN_CHECKED: usize = 6;
/// Answers in common before the approach distance counts.
pub const MIN_ITEMS: usize = 3;
/// Answers count half as much after this many days.
const HALF_LIFE_DAYS: f64 = 60.0;
/// A partner for Two minds may score at most this much below the best
/// (out of 10): research finds a weaker partner drags the merge down.
pub const PARTNER_WITHIN: f64 = 1.0;
/// Below this (out of 10) the best model for a kind of work is a gap.
pub const GAP_BELOW: f64 = 6.0;

/// Settings › Variety map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Run the probes while the PC is idle, and learn from real tasks.
    pub on: bool,
    /// The embedding model (pulled on first use).
    pub embed_model: String,
    /// Where it runs; unset: the default backend.
    pub backend: Option<String>,
    /// Pairs closer than this (0 to 100) are near twins.
    pub twin_below: f64,
    /// Your own probe questions, besides the built-in ones.
    pub extra: Vec<Probe>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: true,
            embed_model: "nomic-embed-text".into(),
            backend: None,
            twin_below: 25.0,
            extra: Vec::new(),
        }
    }
}

pub fn load(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &Settings) -> Result<Settings> {
    let mut s = s.clone();
    s.embed_model = s.embed_model.trim().to_string();
    if s.embed_model.is_empty() {
        s.embed_model = Settings::default().embed_model;
    }
    s.twin_below = s.twin_below.clamp(5.0, 60.0);
    s.backend = s
        .backend
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());
    s.extra = s
        .extra
        .into_iter()
        .filter(|p| !p.prompt.trim().is_empty())
        .enumerate()
        .map(|(i, mut p)| {
            if p.id.trim().is_empty() {
                p.id = format!("yours-{}", i + 1);
            }
            if !crate::reputation::SKILLS.contains(&p.skill.as_str()) {
                p.skill = "general".into();
            }
            p
        })
        .collect();
    // A different embedding model gives vectors that can't be compared
    // with the old ones.
    let old = load(store)?;
    if old.embed_model != s.embed_model {
        store.clear_variety_embeddings()?;
    }
    store.set_setting(SETTING, &serde_json::to_value(&s)?)?;
    Ok(s)
}

/// A probe question every model answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Probe {
    #[serde(default)]
    pub id: String,
    /// The kind of work (`reputation::SKILLS`).
    #[serde(default = "general")]
    pub skill: String,
    pub prompt: String,
    /// The right answer contains one of these, separated by `|` (case and
    /// spaces ignored). Unset: only how it reads is compared.
    #[serde(default)]
    pub expect: Option<String>,
}

fn general() -> String {
    "general".into()
}

/// The probes Forge ships with: short, varied, half of them checkable.
pub fn builtin_probes() -> Vec<Probe> {
    let p = |id: &str, skill: &str, prompt: &str, expect: Option<&str>| Probe {
        id: id.into(),
        skill: skill.into(),
        prompt: prompt.into(),
        expect: expect.map(str::to_string),
    };
    vec![
        p("code-1", "coding", "Write a Python function `is_leap(year)` that returns True for leap years. Reply with only the code.", None),
        p("code-2", "coding", "What does this Python print?\n\nx = [1, 2, 3]\ny = x\ny.append(4)\nprint(len(x))\n\nReply with only the number.", Some("4")),
        p("code-3", "coding", "A Rust function returns `Result<u32, String>`. Show the shortest way to return early with the error inside another function that returns the same type. Reply with one line of code.", Some("?")),
        p("code-4", "coding", "In SQL, how many rows does `SELECT COUNT(*) FROM t WHERE x = NULL` count when t has 5 rows and 2 have x NULL? Reply with only the number.", Some("0")),
        p("code-5", "coding", "Explain in three sentences how you would find why a web page loads slowly.", None),
        p("code-6", "coding", "What is the time complexity of binary search? Reply with only the big-O.", Some("log n|log(n)|logn")),
        p("reason-1", "reasoning", "A bat and a ball cost $1.10 in total. The bat costs $1.00 more than the ball. How many cents does the ball cost? Reply with only the number.", Some("5")),
        p("reason-2", "reasoning", "If it takes 5 machines 5 minutes to make 5 widgets, how many minutes would 100 machines take to make 100 widgets? Reply with only the number.", Some("5")),
        p("reason-3", "reasoning", "Sally has 3 brothers. Each brother has 2 sisters. How many sisters does Sally have? Reply with only the number.", Some("1")),
        p("reason-4", "reasoning", "Plan the order to: book a venue, send invitations, choose a date, set a budget. Reply with the four steps in order, one per line.", None),
        p("reason-5", "reasoning", "What is 17 × 23? Reply with only the number.", Some("391")),
        p("reason-6", "reasoning", "A train leaves at 9:40 and the trip takes 2 hours 35 minutes. When does it arrive? Reply with only the time.", Some("12:15|12.15")),
        p("write-1", "writing", "Write a two-sentence note telling a neighbour their parcel was left at your door.", None),
        p("write-2", "writing", "Rewrite in plain words: \"We are leveraging synergies to operationalise our go-forward strategy.\"", None),
        p("write-3", "writing", "Give a title of at most six words for an article about saving power at home.", None),
        p("write-4", "writing", "Summarise in one sentence why backups should be kept in more than one place.", None),
        p("research-1", "research", "What is the chemical symbol for tungsten? Reply with only the symbol.", Some("W")),
        p("research-2", "research", "In what year did the first person walk on the Moon? Reply with only the year.", Some("1969")),
        p("research-3", "research", "What is the capital city of New Zealand? Reply with only the name.", Some("Wellington")),
        p("research-4", "research", "List three things to check before trusting a statistic in a news article.", None),
        p("general-1", "general", "How many days are in a leap year? Reply with only the number.", Some("366")),
        p("general-2", "general", "Suggest a name for a home server that runs AI models, and say why in one sentence.", None),
        p("general-3", "general", "What should someone do first if their laptop gets water spilled on it? Reply in two sentences.", None),
        p("general-4", "general", "Convert 3.5 kilometres to metres. Reply with only the number.", Some("3500|3,500|3 500")),
    ]
}

/// Probes in use: the built-in ones and yours.
pub fn probes(s: &Settings) -> Vec<Probe> {
    let mut all = builtin_probes();
    all.extend(s.extra.iter().cloned());
    all
}

/// Did an answer get a checkable probe right?
pub fn check(expect: &str, answer: &str) -> bool {
    let norm = |t: &str| -> String {
        t.to_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '*' && *c != '`')
            .collect()
    };
    let a = norm(strip_thinking(answer));
    expect
        .split('|')
        .map(norm)
        .filter(|e| !e.is_empty())
        .any(|e| {
            // A one-character answer must stand alone, so "W" is not found in
            // "What"; longer ones may sit inside a sentence.
            if e.chars().count() <= 2 {
                let words: Vec<String> = strip_thinking(answer)
                    .split(|c: char| c.is_whitespace() || ",.;:!()\"'`*".contains(c))
                    .filter(|w| !w.is_empty())
                    .map(|w| w.to_lowercase())
                    .collect();
                words.contains(&e) || a == e
            } else {
                a.contains(&e)
            }
        })
}

/// Reasoning models put their thinking in `<think>` tags: only the answer
/// after it counts.
pub fn strip_thinking(text: &str) -> &str {
    match text.rfind("</think>") {
        Some(i) => text[i + "</think>".len()..].trim(),
        None => text.trim(),
    }
}

/// One model's answer to one item (a probe, or a task several models did).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// `probe:<id>` or `task:<key>`.
    pub item: String,
    pub skill: String,
    pub model: String,
    pub run_id: Option<i64>,
    pub text: String,
    /// Right or wrong, for a checkable probe. Task answers take theirs
    /// from the answer's score.
    pub correct: Option<bool>,
    #[serde(skip_serializing)]
    pub embedding: Option<Vec<f32>>,
    pub at: DateTime<Utc>,
}

/// The maker of a model, for its colour on the map.
pub fn maker(model: &str) -> &'static str {
    let b = base(model);
    let starts = |p: &[&str]| p.iter().any(|x| b.starts_with(x));
    if starts(&["qwen", "qwq"]) {
        "Qwen"
    } else if starts(&["deepseek"]) {
        "DeepSeek"
    } else if starts(&["gemma", "gemini"]) {
        "Google"
    } else if starts(&[
        "mistral",
        "devstral",
        "codestral",
        "magistral",
        "ministral",
        "mixtral",
    ]) {
        "Mistral"
    } else if starts(&["llama", "codellama"]) {
        "Meta"
    } else if starts(&["phi"]) {
        "Microsoft"
    } else if starts(&["gpt", "o1", "o3", "o4"]) {
        "OpenAI"
    } else if starts(&["claude"]) {
        "Anthropic"
    } else if starts(&["granite"]) {
        "IBM"
    } else if starts(&["glm"]) {
        "Zhipu"
    } else {
        "Other"
    }
}

/// The model a model is built on, where that differs from its maker:
/// DeepSeek-R1's smaller versions are Qwen or Llama underneath.
pub fn built_on(model: &str) -> &'static str {
    let b = base(model);
    if b.starts_with("deepseek-r1") {
        let size = model.split(':').nth(1).unwrap_or("").to_ascii_lowercase();
        return if size.starts_with("8b") || size.starts_with("70b") {
            "Meta"
        } else if size.starts_with("671b") || size.is_empty() || size == "latest" {
            // `latest` is the 8B distill on Ollama.
            if size == "latest" || size.is_empty() {
                "Meta"
            } else {
                "DeepSeek"
            }
        } else {
            "Qwen"
        };
    }
    maker(model)
}

fn base(model: &str) -> String {
    let n = model.rsplit('/').next().unwrap_or(model);
    n.split(':').next().unwrap_or(n).to_ascii_lowercase()
}

fn same_model(a: &str, b: &str) -> bool {
    let norm = |m: &str| {
        let m = m.trim().to_lowercase();
        m.strip_suffix(":latest").map(String::from).unwrap_or(m)
    };
    norm(a) == norm(b)
}

/// How alike two models are.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pair {
    pub a: String,
    pub b: String,
    /// 0 (make the same mistakes) to 100 (never together); `None` without
    /// enough checked answers in common.
    pub mistakes: Option<f64>,
    /// 0 (read the same) to 100.
    pub approach: Option<f64>,
    /// What the map uses: mostly mistakes, partly approach.
    pub distance: Option<f64>,
    /// Answers in common, and how many of them could be checked.
    pub items: usize,
    pub checked: usize,
    /// Built on the same model family: the guess before there is data.
    pub same_base: bool,
}

impl Pair {
    /// Near twins: measured close, or not measured yet and built on the
    /// same base.
    pub fn twins(&self, below: f64) -> bool {
        match self.distance {
            Some(d) => d < below,
            None => self.same_base,
        }
    }
}

fn weight(at: DateTime<Utc>, now: DateTime<Utc>) -> f64 {
    let days = (now - at).num_seconds().max(0) as f64 / 86_400.0;
    0.5f64.powf(days / HALF_LIFE_DAYS)
}

fn cosine(a: &[f32], b: &[f32]) -> Option<f64> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (*x as f64, *y as f64);
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return None;
    }
    Some(dot / (na.sqrt() * nb.sqrt()))
}

/// Right or wrong for each answer: a probe's own check, else the
/// answer's latest score.
pub fn correctness(a: &Answer, scores: &HashMap<i64, f64>) -> Option<bool> {
    a.correct.or_else(|| {
        a.run_id
            .and_then(|r| scores.get(&r))
            .map(|s| *s >= RIGHT_FROM)
    })
}

/// Score of each scored run, out of 10.
pub fn run_scores(grades: &HashMap<i64, Grade>) -> HashMap<i64, f64> {
    grades
        .iter()
        .filter_map(|(r, g)| g.score.map(|s| (*r, s)))
        .collect()
}

/// Measure one pair from the answers both gave.
pub fn measure(
    a: &str,
    b: &str,
    answers: &[&Answer],
    scores: &HashMap<i64, f64>,
    now: DateTime<Utc>,
) -> Pair {
    let mut mine: HashMap<&str, &Answer> = HashMap::new();
    let mut theirs: HashMap<&str, &Answer> = HashMap::new();
    for x in answers {
        if x.model == a {
            mine.insert(&x.item, x);
        } else if x.model == b {
            theirs.insert(&x.item, x);
        }
    }
    let (mut items, mut checked) = (0usize, 0usize);
    let (mut emb_w, mut emb_sum, mut emb_n) = (0.0, 0.0, 0usize);
    // Weighted counts for error consistency.
    let (mut w_all, mut w_agree, mut w_a, mut w_b) = (0.0, 0.0, 0.0, 0.0);
    for (item, x) in &mine {
        let Some(y) = theirs.get(item) else { continue };
        items += 1;
        let w = weight(x.at.max(y.at), now);
        if let (Some(ex), Some(ey)) = (&x.embedding, &y.embedding) {
            if let Some(c) = cosine(ex, ey) {
                emb_sum += w * (1.0 - c);
                emb_w += w;
                emb_n += 1;
            }
        }
        if let (Some(cx), Some(cy)) = (correctness(x, scores), correctness(y, scores)) {
            checked += 1;
            w_all += w;
            if cx == cy {
                w_agree += w;
            }
            if cx {
                w_a += w;
            }
            if cy {
                w_b += w;
            }
        }
    }
    let approach = (emb_n >= MIN_ITEMS && emb_w > 0.0)
        // Answers to the same question are rarely far apart: 1 - cosine
        // seldom passes 0.25, so it is stretched to fill 0 to 100.
        .then(|| (emb_sum / emb_w * 400.0).clamp(0.0, 100.0));
    let mistakes = (checked >= MIN_CHECKED && w_all > 0.0)
        .then(|| {
            let (pa, pb) = (w_a / w_all, w_b / w_all);
            let observed = w_agree / w_all;
            let expected = pa * pb + (1.0 - pa) * (1.0 - pb);
            if expected >= 0.999 {
                // Both always right (or always wrong): nothing to tell
                // their mistakes apart by.
                return None;
            }
            let kappa = (observed - expected) / (1.0 - expected);
            Some((50.0 * (1.0 - kappa)).clamp(0.0, 100.0))
        })
        .flatten();
    let distance = match (mistakes, approach) {
        (Some(m), Some(a)) => Some(0.6 * m + 0.4 * a),
        (Some(m), None) => Some(m),
        (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    let round = |v: Option<f64>| v.map(|v| (v * 10.0).round() / 10.0);
    Pair {
        a: a.to_string(),
        b: b.to_string(),
        mistakes: round(mistakes),
        approach: round(approach),
        distance: round(distance),
        items,
        checked,
        same_base: built_on(a) == built_on(b) && built_on(a) != "Other",
    }
}

/// Every pair among `models`, on one kind of work (`None`: all).
pub fn all_pairs(
    models: &[String],
    answers: &[Answer],
    scores: &HashMap<i64, f64>,
    skill: Option<&str>,
    now: DateTime<Utc>,
) -> Vec<Pair> {
    let picked: Vec<&Answer> = answers
        .iter()
        .filter(|a| skill.is_none_or(|s| a.skill == s))
        .collect();
    let mut out = Vec::new();
    for (i, a) in models.iter().enumerate() {
        for b in &models[i + 1..] {
            out.push(measure(a, b, &picked, scores, now));
        }
    }
    out
}

/// How alike two models are, from everything kept so far.
pub fn pair(store: &Store, a: &str, b: &str) -> Result<Pair> {
    let answers = store.variety_answers()?;
    let scores = run_scores(&store.latest_grades()?);
    let refs: Vec<&Answer> = answers.iter().collect();
    let (a, b) = (canonical(&answers, a), canonical(&answers, b));
    Ok(measure(&a, &b, &refs, &scores, Utc::now()))
}

/// How far apart each of these model pairs is on the map (0 to 100),
/// reading the kept answers once; `None` where there is too little.
pub fn distances(store: &Store, pairs: &[(String, String)]) -> Result<Vec<Option<f64>>> {
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let answers = store.variety_answers()?;
    let scores = run_scores(&store.latest_grades()?);
    let refs: Vec<&Answer> = answers.iter().collect();
    let now = Utc::now();
    Ok(pairs
        .iter()
        .map(|(a, b)| {
            if same_model(a, b) {
                return Some(0.0);
            }
            let (a, b) = (canonical(&answers, a), canonical(&answers, b));
            measure(&a, &b, &refs, &scores, now).distance
        })
        .collect())
}

/// The name a model's answers are kept under (`qwen3` and `qwen3:latest`
/// are the same model).
fn canonical(answers: &[Answer], model: &str) -> String {
    answers
        .iter()
        .find(|a| same_model(&a.model, model))
        .map(|a| a.model.clone())
        .unwrap_or_else(|| model.to_string())
}

/// Why `b` should not be a second opinion on `a`'s work, if it should not.
pub fn too_alike(store: &Store, a: &str, b: &str) -> Result<Option<String>> {
    if same_model(a, b) {
        return Ok(Some(format!("{b} is the same model")));
    }
    let s = load(store)?;
    let p = pair(store, a, b)?;
    if !p.twins(s.twin_below) {
        return Ok(None);
    }
    Ok(Some(match p.distance {
        Some(d) => format!(
            "{b} answers much like {a} (distance {d:.0} of 100 on the variety map), so it would add little"
        ),
        None => format!(
            "{b} and {a} are built on the same model family ({}), so they tend to make the same mistakes",
            built_on(a)
        ),
    }))
}

/// Models that are near twins of `model` among `others`.
pub fn twins_of(store: &Store, model: &str, others: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for o in others {
        if !same_model(o, model) && too_alike(store, model, o)?.is_some() {
            out.push(o.clone());
        }
    }
    Ok(out)
}

/// A review model for `author`'s answers when the chosen ones are its
/// near twins: the best-scoring mapped model that is not.
pub fn far_judge(store: &Store, author: &str) -> Result<Option<String>> {
    let answers = store.variety_answers()?;
    let scores = run_scores(&store.latest_grades()?);
    let q = quality(&answers, &scores, None);
    let mut options: Vec<(String, f64)> = q
        .into_iter()
        .filter(|(_, (_, n))| *n >= 5)
        .map(|(m, (v, _))| (m, v))
        .collect();
    options.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (m, v) in options {
        if v < GAP_BELOW {
            break;
        }
        if too_alike(store, author, &m)?.is_none() {
            return Ok(Some(m));
        }
    }
    Ok(None)
}

/// The models an epic may use.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelLock {
    /// Only these models (empty: any).
    pub only: Vec<String>,
    /// A model for a role, e.g. `coder` -> `qwen3-coder:30b`.
    pub roles: BTreeMap<String, String>,
    /// Local only: no Claude or Gemini, even when stuck.
    pub local_only: bool,
    /// Two minds on its planning and final check.
    pub minds: bool,
}

impl ModelLock {
    pub fn parse(text: &str) -> Self {
        if text.trim().is_empty() {
            return Self::default();
        }
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.only.is_empty() && self.roles.is_empty() && !self.local_only && !self.minds
    }

    /// Locked to a list of models.
    pub fn locked(&self) -> bool {
        !self.only.is_empty() || !self.roles.is_empty()
    }

    /// Every model the lock names.
    pub fn models(&self) -> Vec<String> {
        let mut all: BTreeSet<String> = self.only.iter().cloned().collect();
        all.extend(self.roles.values().cloned());
        all.into_iter().collect()
    }

    /// May a step use this model?
    pub fn allows(&self, model: &str) -> bool {
        !self.locked() || self.models().iter().any(|m| same_model(m, model))
    }

    /// The model the lock sets for a role, if any.
    pub fn for_role(&self, role: Option<&str>) -> Option<&str> {
        role.and_then(|r| self.roles.get(&r.to_ascii_lowercase()))
            .map(String::as_str)
    }

    /// Tidy what the window sent: trimmed, no blanks, roles lower case.
    pub fn tidy(mut self) -> Self {
        self.only = self
            .only
            .iter()
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        self.roles = self
            .roles
            .iter()
            .map(|(r, m)| (r.trim().to_ascii_lowercase(), m.trim().to_string()))
            .filter(|(r, m)| !r.is_empty() && !m.is_empty())
            .collect();
        self
    }

    /// One line for the epic page and notes.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if !self.only.is_empty() {
            parts.push(format!("only {}", self.only.join(", ")));
        }
        for (r, m) in &self.roles {
            parts.push(format!("{r} uses {m}"));
        }
        if self.local_only {
            parts.push("local models only".into());
        }
        if self.minds {
            parts.push("Two minds on planning and the final check".into());
        }
        if parts.is_empty() {
            "any model".into()
        } else {
            parts.join("; ")
        }
    }
}

/// The lock of the epic a task belongs to.
pub fn lock_for(store: &Store, task: &Task) -> Result<ModelLock> {
    Ok(match task.epic_id {
        Some(id) => store.get_epic(id)?.map(|e| e.models).unwrap_or_default(),
        None => ModelLock::default(),
    })
}

/// A model on the map.
#[derive(Debug, Clone, Serialize)]
pub struct Dot {
    pub model: String,
    pub maker: String,
    pub built_on: String,
    pub size_mb: Option<u64>,
    pub x: f64,
    pub y: f64,
    /// Answers kept, and how sure the position is (0 to 1).
    pub answers: usize,
    pub confidence: f64,
    /// Average score on this kind of work, out of 10, where known.
    pub quality: Option<f64>,
    /// The nearest and furthest model.
    pub nearest: Option<(String, f64)>,
    pub furthest: Option<(String, f64)>,
}

/// A kind of work no installed model does well.
#[derive(Debug, Clone, Serialize)]
pub struct Gap {
    pub skill: String,
    /// The best model and its quality out of 10; `None` without data.
    pub best: Option<(String, f64)>,
    pub answers: usize,
    /// `gap` (best is weak), `unknown` (too little data) or `ok`.
    pub state: String,
    pub what_to_do: String,
}

/// Everything Models › Variety map shows.
#[derive(Debug, Clone, Serialize)]
pub struct Map {
    pub skill: Option<String>,
    pub dots: Vec<Dot>,
    pub pairs: Vec<Pair>,
    pub twins: Vec<Pair>,
    pub best_pairs: Vec<Pair>,
    pub gaps: Vec<Gap>,
    pub probes: usize,
    pub task_items: usize,
    pub last_answer: Option<DateTime<Utc>>,
    pub twin_below: f64,
    /// Models with no answers yet.
    pub waiting: Vec<String>,
}

/// Average quality per model on one kind of work (`None`: all), out of 10:
/// scores of its answers, and its right answers to checkable probes.
pub fn quality(
    answers: &[Answer],
    scores: &HashMap<i64, f64>,
    skill: Option<&str>,
) -> HashMap<String, (f64, usize)> {
    let mut sums: HashMap<String, (f64, usize)> = HashMap::new();
    for a in answers
        .iter()
        .filter(|a| skill.is_none_or(|s| a.skill == s))
    {
        let v = match (a.run_id.and_then(|r| scores.get(&r)), a.correct) {
            (Some(s), _) => Some(*s),
            (None, Some(c)) => Some(if c { 10.0 } else { 0.0 }),
            _ => None,
        };
        if let Some(v) = v {
            let e = sums.entry(a.model.clone()).or_default();
            e.0 += v;
            e.1 += 1;
        }
    }
    sums.into_iter()
        .map(|(m, (s, n))| (m, ((s / n as f64 * 10.0).round() / 10.0, n)))
        .collect()
}

/// Build the map for `models` (installed chat models, with their sizes).
pub fn build(store: &Store, models: &[(String, Option<u64>)], skill: Option<&str>) -> Result<Map> {
    let s = load(store)?;
    let answers = store.variety_answers()?;
    let grades = store.latest_grades()?;
    let scores = run_scores(&grades);
    let now = Utc::now();
    let names: Vec<String> = models.iter().map(|(m, _)| canonical(&answers, m)).collect();
    let pairs = all_pairs(&names, &answers, &scores, skill, now);
    let n = names.len();
    let idx: HashMap<&str, usize> = names
        .iter()
        .enumerate()
        .map(|(i, m)| (m.as_str(), i))
        .collect();
    let mut dist: Vec<Vec<Option<f64>>> = vec![vec![None; n]; n];
    for p in &pairs {
        let (i, j) = (idx[p.a.as_str()], idx[p.b.as_str()]);
        dist[i][j] = p.distance;
        dist[j][i] = p.distance;
    }
    let coords = layout(&dist);
    let q = quality(&answers, &scores, skill);
    let counts = |m: &str| {
        answers
            .iter()
            .filter(|a| a.model == m && skill.is_none_or(|s| a.skill == s))
            .count()
    };
    let dots: Vec<Dot> = names
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut near: Option<(String, f64)> = None;
            let mut far: Option<(String, f64)> = None;
            for (j, o) in names.iter().enumerate() {
                if let Some(d) = dist[i][j].filter(|_| i != j) {
                    if near.as_ref().is_none_or(|(_, x)| d < *x) {
                        near = Some((o.clone(), d));
                    }
                    if far.as_ref().is_none_or(|(_, x)| d > *x) {
                        far = Some((o.clone(), d));
                    }
                }
            }
            let answers_n = counts(m);
            Dot {
                model: m.clone(),
                maker: maker(m).into(),
                built_on: built_on(m).into(),
                size_mb: models[i].1,
                x: coords[i].0,
                y: coords[i].1,
                answers: answers_n,
                confidence: (answers_n as f64 / 20.0).min(1.0),
                quality: q.get(m).map(|(v, _)| *v),
                nearest: near,
                furthest: far,
            }
        })
        .collect();
    let mut twins: Vec<Pair> = pairs
        .iter()
        .filter(|p| p.distance.is_some_and(|d| d < s.twin_below))
        .cloned()
        .collect();
    twins.sort_by(|a, b| {
        a.distance
            .partial_cmp(&b.distance)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // Best pairs: both good (within a point of the best) and far apart.
    let top = q.values().map(|(v, _)| *v).fold(0.0, f64::max);
    let good = |m: &str| q.get(m).is_some_and(|(v, n)| *n >= 3 && *v >= top - 1.5);
    let mut best_pairs: Vec<Pair> = pairs
        .iter()
        .filter(|p| p.distance.is_some_and(|d| d >= s.twin_below) && good(&p.a) && good(&p.b))
        .cloned()
        .collect();
    best_pairs.sort_by(|a, b| {
        b.distance
            .partial_cmp(&a.distance)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    best_pairs.truncate(4);
    let waiting = names
        .iter()
        .filter(|m| !answers.iter().any(|a| &a.model == *m))
        .cloned()
        .collect();
    Ok(Map {
        skill: skill.map(str::to_string),
        gaps: gaps(&answers, &scores, &names),
        dots,
        pairs,
        twins,
        best_pairs,
        probes: probes(&s).len(),
        task_items: answers
            .iter()
            .filter(|a| a.item.starts_with("task:"))
            .map(|a| &a.item)
            .collect::<BTreeSet<_>>()
            .len(),
        last_answer: answers.iter().map(|a| a.at).max(),
        twin_below: s.twin_below,
        waiting,
    })
}

/// The kinds of work where even the best installed model is weak, or
/// where Forge does not know yet.
pub fn gaps(answers: &[Answer], scores: &HashMap<i64, f64>, models: &[String]) -> Vec<Gap> {
    crate::reputation::SKILLS
        .iter()
        .filter(|s| **s != "vision")
        .map(|skill| {
            let q = quality(answers, scores, Some(skill));
            let best = q
                .iter()
                .filter(|(m, (_, n))| models.contains(m) && *n >= 3)
                .max_by(|a, b| a.1 .0.partial_cmp(&b.1 .0).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(m, (v, _))| (m.clone(), *v));
            let n: usize = q.values().map(|(_, n)| *n).sum();
            let label = skill_words(skill);
            let (state, what) = match &best {
                None => (
                    "unknown",
                    format!("Not enough answers yet to tell. The probes run while the PC is idle; scored {label} tasks add more."),
                ),
                Some((m, v)) if *v < GAP_BELOW => (
                    "gap",
                    format!("Even the best local model, {m}, averages {v:.1} out of 10 on {label}. Send this kind of work to Claude (Settings › Ask Claude › Always for this kind of work), or try a model known for it."),
                ),
                Some((m, v)) => ("ok", format!("{m} averages {v:.1} out of 10.")),
            };
            Gap {
                skill: skill.to_string(),
                best,
                answers: n,
                state: state.into(),
                what_to_do: what,
            }
        })
        .collect()
}

/// A kind of work in words.
pub fn skill_words(skill: &str) -> &'static str {
    match skill {
        "coding" => "coding",
        "reasoning" => "planning and reasoning",
        "writing" => "writing",
        "research" => "research",
        "vision" => "pictures",
        _ => "everyday questions",
    }
}

/// Lay the models out in two dimensions so the straight-line distance
/// between dots follows the measured distance (classical
/// multidimensional scaling). Unknown distances count as average.
/// Coordinates are scaled to fit -1 to 1.
pub fn layout(dist: &[Vec<Option<f64>>]) -> Vec<(f64, f64)> {
    let n = dist.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![(0.0, 0.0)];
    }
    let known: Vec<f64> = dist
        .iter()
        .enumerate()
        .flat_map(|(i, r)| {
            r.iter()
                .enumerate()
                .filter(move |(j, _)| *j != i)
                .filter_map(|(_, d)| *d)
        })
        .collect();
    let fill = if known.is_empty() {
        50.0
    } else {
        known.iter().sum::<f64>() / known.len() as f64
    };
    // Squared distances, double centred.
    let mut b = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..n {
            let d = if i == j {
                0.0
            } else {
                dist[i][j].unwrap_or(fill)
            };
            b[i][j] = -0.5 * d * d;
        }
    }
    let row: Vec<f64> = b.iter().map(|r| r.iter().sum::<f64>() / n as f64).collect();
    let all = row.iter().sum::<f64>() / n as f64;
    for i in 0..n {
        for j in 0..n {
            b[i][j] = b[i][j] - row[i] - row[j] + all;
        }
    }
    let mut axes: Vec<Vec<f64>> = Vec::new();
    for k in 0..2 {
        // Power iteration from a fixed start, so the map does not jump
        // about between looks.
        let mut v: Vec<f64> = (0..n)
            .map(|i| 1.0 + ((i * 7 + k * 3) % 5) as f64 * 0.1)
            .collect();
        let mut lambda = 0.0;
        for _ in 0..200 {
            let mut w = vec![0.0; n];
            for i in 0..n {
                for j in 0..n {
                    w[i] += b[i][j] * v[j];
                }
            }
            let norm = w.iter().map(|x| x * x).sum::<f64>().sqrt();
            if norm < 1e-12 {
                break;
            }
            lambda = v.iter().zip(&w).map(|(a, b)| a * b).sum::<f64>();
            v = w.into_iter().map(|x| x / norm).collect();
        }
        let scale = lambda.max(0.0).sqrt();
        let axis: Vec<f64> = v.iter().map(|x| x * scale).collect();
        // Take this axis out before finding the next.
        for i in 0..n {
            for j in 0..n {
                b[i][j] -= lambda.max(0.0) * v[i] * v[j];
            }
        }
        axes.push(axis);
    }
    let max = axes
        .iter()
        .flatten()
        .fold(0.0f64, |m, x| m.max(x.abs()))
        .max(1e-9);
    (0..n)
        .map(|i| {
            let r = |x: f64| (x / max * 1000.0).round() / 1000.0;
            (r(axes[0][i]), r(axes[1][i]))
        })
        .collect()
}

/// A key for "the same task" across re-runs, as answer scores use.
fn task_item(t: &Task) -> String {
    let (title, spec) = crate::grading::same_task_key(t);
    // FNV-1a, so the key stays short and the same between versions.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in title.bytes().chain([0u8]).chain(spec.bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("task:{h:016x}")
}

/// Answers to real tasks that another model also answered, not yet kept:
/// the map learns from these as work goes on.
pub fn new_task_answers(store: &Store) -> Result<Vec<Answer>> {
    let kept: HashMap<(String, String), Option<i64>> = store
        .variety_answers()?
        .into_iter()
        .map(|a| ((a.item, a.model), a.run_id))
        .collect();
    let tasks: HashMap<i64, Task> = store
        .list_tasks(None)?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    // The latest finished answer of each model on each task.
    let mut latest: HashMap<(String, String), (Run, String)> = HashMap::new();
    for r in store.list_runs(None)? {
        let finished = r.outcome.as_deref() == Some("done")
            && r.status == crate::store::RunStatus::Succeeded
            && !r.output.trim().is_empty();
        let Some(t) = tasks.get(&r.task_id).filter(|_| finished) else {
            continue;
        };
        // A merge reads both answers, so it is not an answer of its own.
        if t.minds == 1 {
            continue;
        }
        let skill = crate::reputation::skill_for(t.role.as_deref(), &t.kind, &t.title, &t.spec);
        let key = (task_item(t), r.model.clone());
        if latest.get(&key).is_none_or(|(o, _)| r.id > o.id) {
            latest.insert(key, (r, skill.to_string()));
        }
    }
    let mut models_per_item: HashMap<&str, usize> = HashMap::new();
    for (item, _) in latest.keys() {
        *models_per_item.entry(item.as_str()).or_default() += 1;
    }
    let mut out: Vec<Answer> = latest
        .iter()
        .filter(|((item, _), _)| models_per_item.get(item.as_str()).copied().unwrap_or(0) >= 2)
        .filter(|(key, (r, _))| kept.get(key).is_none_or(|run| *run != Some(r.id)))
        .map(|((item, model), (r, skill))| Answer {
            item: item.clone(),
            skill: skill.clone(),
            model: model.clone(),
            run_id: Some(r.id),
            text: crate::tools::truncate_middle(strip_thinking(&r.output), 6000),
            correct: None,
            embedding: None,
            at: r.finished_at.unwrap_or(r.started_at),
        })
        .collect();
    out.sort_by_key(|a| a.run_id);
    Ok(out)
}

/// The next probes a model has not answered, at most `limit`.
pub fn probes_due(store: &Store, s: &Settings, model: &str, limit: usize) -> Result<Vec<Probe>> {
    let answers = store.variety_answers()?;
    Ok(probes(s)
        .into_iter()
        .filter(|p| {
            let item = format!("probe:{}", p.id);
            !answers
                .iter()
                .any(|a| a.item == item && same_model(&a.model, model))
        })
        .take(limit)
        .collect())
}

/// Keep a model's answer to a probe.
pub fn probe_answer(probe: &Probe, model: &str, text: &str) -> Answer {
    let answer = strip_thinking(text);
    Answer {
        item: format!("probe:{}", probe.id),
        skill: probe.skill.clone(),
        model: model.to_string(),
        run_id: None,
        text: crate::tools::truncate_middle(answer, 6000),
        correct: probe.expect.as_deref().map(|e| check(e, answer)),
        embedding: None,
        at: Utc::now(),
    }
}

/// The partner for Two minds: far from `best` on the map and scoring
/// within `PARTNER_WITHIN` of it on this kind of work. `None` when no
/// model qualifies: then the best model answers twice.
pub fn partner(
    store: &Store,
    best: &str,
    candidates: &[String],
    skill: &str,
) -> Result<(Option<String>, String)> {
    let s = load(store)?;
    let answers = store.variety_answers()?;
    let scores = run_scores(&store.latest_grades()?);
    let q = quality(&answers, &scores, Some(skill));
    let qa = q.get(&canonical(&answers, best)).map(|(v, _)| *v);
    let mut options: Vec<(String, f64, Option<f64>)> = Vec::new();
    let mut said = Vec::new();
    for c in candidates {
        if same_model(c, best) {
            continue;
        }
        let p = pair(store, best, c)?;
        if p.twins(s.twin_below) {
            said.push(format!("{c} is a near twin"));
            continue;
        }
        let qc = q.get(&canonical(&answers, c)).map(|(v, _)| *v);
        if let (Some(a), Some(b)) = (qa, qc) {
            if b < a - PARTNER_WITHIN {
                said.push(format!("{c} scores {b:.1}, more than a point below {a:.1}"));
                continue;
            }
        }
        // Unknown distance between different families: assume middling.
        options.push((c.clone(), p.distance.unwrap_or(50.0), qc));
    }
    options.sort_by(|a, b| {
        (b.1 + b.2.unwrap_or(5.0) * 3.0)
            .partial_cmp(&(a.1 + a.2.unwrap_or(5.0) * 3.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(match options.first() {
        Some((m, d, _)) => (
            Some(m.clone()),
            format!("{m} sits {d:.0} of 100 away from {best} on the variety map and scores about as well"),
        ),
        None => (
            None,
            if said.is_empty() {
                format!("no other model can take this, so {best} answers twice with different settings")
            } else {
                format!(
                    "no good partner ({}), so {best} answers twice with different settings",
                    said.join("; ")
                )
            },
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ans(item: &str, model: &str, correct: Option<bool>, emb: Option<Vec<f32>>) -> Answer {
        Answer {
            item: item.into(),
            skill: "general".into(),
            model: model.into(),
            run_id: None,
            text: String::new(),
            correct,
            embedding: emb,
            at: Utc::now(),
        }
    }

    #[test]
    fn checks_answers() {
        assert!(check("5", "The ball costs **5** cents."));
        assert!(!check("5", "It costs 10 cents."));
        assert!(check("W", "W"));
        assert!(!check("W", "What a question: tungsten"));
        assert!(check("12:15|12.15", "It arrives at 12:15 pm."));
        assert!(check("Wellington", "<think>Auckland? no</think>Wellington"));
        assert!(!check("Wellington", "Wellington? <think>x</think>Auckland"));
        assert!(check("3500|3,500", "3 500 m"));
    }

    #[test]
    fn makers_and_bases() {
        assert_eq!(maker("qwen3-coder:30b"), "Qwen");
        assert_eq!(maker("gemma3:27b"), "Google");
        assert_eq!(maker("hf.co/someone/devstral:24b"), "Mistral");
        assert_eq!(built_on("deepseek-r1:32b"), "Qwen");
        assert_eq!(built_on("deepseek-r1:70b"), "Meta");
        assert_eq!(maker("deepseek-r1:32b"), "DeepSeek");
    }

    #[test]
    fn shared_mistakes_bring_models_close() {
        // a and b are right and wrong on the same items; c is the opposite.
        let mut all = Vec::new();
        for i in 0..10 {
            let right = i % 3 != 0;
            all.push(ans(&format!("p{i}"), "a", Some(right), None));
            all.push(ans(&format!("p{i}"), "b", Some(right), None));
            all.push(ans(&format!("p{i}"), "c", Some(!right || i == 1), None));
        }
        let scores = HashMap::new();
        let refs: Vec<&Answer> = all.iter().collect();
        let ab = measure("a", "b", &refs, &scores, Utc::now());
        let ac = measure("a", "c", &refs, &scores, Utc::now());
        assert_eq!(ab.checked, 10);
        assert!(ab.mistakes.unwrap() < 5.0, "{ab:?}");
        assert!(ac.mistakes.unwrap() > 60.0, "{ac:?}");
        assert!(ab.twins(25.0) && !ac.twins(25.0));
    }

    #[test]
    fn too_few_answers_fall_back_to_the_family_guess() {
        let all = [
            ans("p1", "qwen3:32b", Some(true), None),
            ans("p1", "qwen3:30b-a3b", Some(true), None),
        ];
        let refs: Vec<&Answer> = all.iter().collect();
        let p = measure(
            "qwen3:32b",
            "qwen3:30b-a3b",
            &refs,
            &HashMap::new(),
            Utc::now(),
        );
        assert!(p.distance.is_none());
        assert!(p.twins(25.0), "same family counts as twins until measured");
        let q = measure(
            "qwen3:32b",
            "gemma3:27b",
            &refs,
            &HashMap::new(),
            Utc::now(),
        );
        assert!(!q.twins(25.0));
    }

    #[test]
    fn approach_comes_from_embeddings() {
        let mut all = Vec::new();
        for i in 0..4 {
            all.push(ans(&format!("p{i}"), "a", None, Some(vec![1.0, 0.0, 0.0])));
            all.push(ans(
                &format!("p{i}"),
                "b",
                None,
                Some(vec![0.99, 0.05, 0.0]),
            ));
            all.push(ans(&format!("p{i}"), "c", None, Some(vec![0.6, 0.8, 0.0])));
        }
        let refs: Vec<&Answer> = all.iter().collect();
        let ab = measure("a", "b", &refs, &HashMap::new(), Utc::now());
        let ac = measure("a", "c", &refs, &HashMap::new(), Utc::now());
        assert!(ab.approach.unwrap() < 5.0);
        assert!(ac.approach.unwrap() > 90.0);
    }

    #[test]
    fn layout_keeps_close_models_close() {
        let d = |a: f64| Some(a);
        let dist = vec![
            vec![None, d(10.0), d(80.0), d(85.0)],
            vec![d(10.0), None, d(78.0), d(80.0)],
            vec![d(80.0), d(78.0), None, d(15.0)],
            vec![d(85.0), d(80.0), d(15.0), None],
        ];
        let xy = layout(&dist);
        let gap =
            |i: usize, j: usize| ((xy[i].0 - xy[j].0).powi(2) + (xy[i].1 - xy[j].1).powi(2)).sqrt();
        assert!(gap(0, 1) < gap(0, 2) / 3.0, "{xy:?}");
        assert!(gap(2, 3) < gap(1, 3) / 3.0, "{xy:?}");
        assert!(xy.iter().all(|(x, y)| x.abs() <= 1.0 && y.abs() <= 1.0));
        assert_eq!(layout(&[vec![None]]), vec![(0.0, 0.0)]);
    }

    #[test]
    fn locks() {
        let mut l = ModelLock::default();
        assert!(l.allows("anything") && l.is_empty());
        l.only = vec!["qwen3:32b".into()];
        l.roles.insert("coder".into(), "qwen3-coder:30b".into());
        assert!(l.allows("qwen3:32b") && l.allows("qwen3-coder:30b"));
        assert!(!l.allows("gemma3:27b"));
        assert_eq!(l.for_role(Some("Coder")), Some("qwen3-coder:30b"));
        let back = ModelLock::parse(&serde_json::to_string(&l).unwrap());
        assert_eq!(back, l);
        assert_eq!(ModelLock::parse(""), ModelLock::default());
        assert!(l.describe().contains("only qwen3:32b"));
    }

    #[test]
    fn learns_from_tasks_two_models_did() {
        use crate::store::{NewTask, RunStatus};
        let store = Store::open_in_memory().unwrap();
        let mk = |title: &str, batch: Option<&str>| {
            store
                .add_task(&NewTask {
                    project: "p".into(),
                    title: title.into(),
                    spec: "do it".into(),
                    batch: batch.map(str::to_string),
                    ..Default::default()
                })
                .unwrap()
        };
        let t1 = mk("Sum a list", None);
        let t2 = mk("[trial] Sum a list", Some("trial-1"));
        let t3 = mk("Something else", None);
        for (t, m) in [(&t1, "a"), (&t2, "b"), (&t3, "a")] {
            let run = store.start_run(t.id, "local", m, None).unwrap();
            store
                .finish_run(run, RunStatus::Succeeded, "answer", None, None)
                .unwrap();
            store
                .set_run_result(
                    run,
                    &crate::store::RunResult {
                        outcome: "done".into(),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let new = new_task_answers(&store).unwrap();
        assert_eq!(new.len(), 2, "only the task two models did: {new:?}");
        assert_eq!(new[0].item, new[1].item);
        for a in &new {
            store.put_variety_answer(a).unwrap();
        }
        assert!(new_task_answers(&store).unwrap().is_empty(), "kept once");
    }
}
