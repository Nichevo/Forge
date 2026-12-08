//! What Forge knows about models before it has run them: the skill a task
//! needs (coding, writing…), a starting estimate of how well each model
//! family does at each skill, and the models to avoid.
//!
//! The starting estimates are rough, drawn from how each family is generally
//! regarded, and scaled by size. They count for only a few runs
//! (`store::PRIOR_RUNS`): after that a model's own results on your tasks
//! decide. Models on the avoid list are never picked by the router.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::store::{ModelRecord, Score, Store};

/// The skills Forge scores models on.
pub const SKILLS: [&str; 6] = [
    "coding",
    "reasoning",
    "writing",
    "research",
    "vision",
    "general",
];

/// A kind of work in plain words, as the window shows it.
pub fn skill_label(skill: &str) -> &str {
    match skill {
        "coding" => "coding",
        "reasoning" => "planning and reasoning",
        "writing" => "writing",
        "research" => "research",
        "vision" => "pictures",
        "general" => "everything else",
        other => other,
    }
}

/// A starting estimate counts as "well regarded" from this value: such
/// models are worth trying when it is not yet clear which is best.
pub const WELL_REGARDED: f64 = 0.6;

/// The skill a task needs: from its role, else its kind, else the words
/// in its title and details.
pub fn skill_for(role: Option<&str>, kind: &str, title: &str, spec: &str) -> &'static str {
    if let Some(role) = role {
        let s = skill_of_key(role);
        if s != "general" {
            return s;
        }
    }
    let s = skill_of_key(kind);
    if s != "general" {
        return s;
    }
    skill_from_words(&format!("{title}\n{spec}"))
}

/// The skill a scorecard key (a skill, role or task kind) belongs to.
pub fn skill_of_key(key: &str) -> &'static str {
    match key.trim().to_ascii_lowercase().as_str() {
        "coding" | "coder" | "tester" | "reviewer" | "designer" | "code" | "review" => "coding",
        "research" | "researcher" => "research",
        "writing" | "writer" => "writing",
        "reasoning" | "planner" | "plan" | "replan" | "verify" => "reasoning",
        "vision" | "image" => "vision",
        _ => "general",
    }
}

/// Guess the skill from what the task says.
pub fn skill_from_words(text: &str) -> &'static str {
    let lower = text.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '+' && c != '#')
        .filter(|w| !w.is_empty())
        .collect();
    let hits = |list: &[&str]| words.iter().filter(|w| list.contains(w)).count();
    let kinds: [(&'static str, usize); 5] = [
        (
            "coding",
            hits(&[
                "code",
                "bug",
                "bugs",
                "function",
                "compile",
                "compiler",
                "script",
                "test",
                "tests",
                "refactor",
                "rust",
                "python",
                "javascript",
                "typescript",
                "js",
                "ts",
                "sql",
                "api",
                "html",
                "css",
                "regex",
                "repo",
                "crate",
                "cargo",
                "npm",
                "class",
                "method",
                "c#",
                "c++",
                "go",
                "java",
                "kotlin",
                "php",
                "debug",
                "fix",
                "build",
                "unit",
            ]),
        ),
        (
            "research",
            hits(&[
                "research",
                "compare",
                "comparison",
                "find",
                "sources",
                "news",
                "latest",
                "options",
                "alternatives",
                "best",
                "review",
                "reviews",
                "market",
                "prices",
            ]),
        ),
        (
            "reasoning",
            hits(&[
                "plan",
                "why",
                "prove",
                "math",
                "maths",
                "calculate",
                "decide",
                "analyse",
                "analyze",
                "logic",
                "puzzle",
                "estimate",
                "reason",
                "trade",
                "tradeoffs",
                "strategy",
                "solve",
            ]),
        ),
        (
            "writing",
            hits(&[
                "write",
                "draft",
                "email",
                "letter",
                "rewrite",
                "summarise",
                "summarize",
                "summary",
                "blog",
                "post",
                "story",
                "essay",
                "poem",
                "translate",
                "tone",
                "proofread",
                "edit",
                "wording",
                "message",
            ]),
        ),
        (
            "vision",
            hits(&[
                "image",
                "images",
                "photo",
                "photos",
                "picture",
                "pictures",
                "screenshot",
            ]),
        ),
    ];
    kinds
        .iter()
        .filter(|(_, n)| *n > 0)
        // The first listed wins a tie.
        .fold(None::<(&'static str, usize)>, |best, &(k, n)| match best {
            Some((_, b)) if b >= n => best,
            _ => Some((k, n)),
        })
        .map_or("general", |(k, _)| k)
}

/// A model family's standing: general, coding, reasoning and writing
/// (research is between general and reasoning), whether it sees pictures,
/// and a reason to avoid it, if any.
struct Family {
    pattern: &'static str,
    name: &'static str,
    scores: [f64; 4],
    vision: bool,
    avoid: Option<&'static str>,
}

const fn fam(pattern: &'static str, name: &'static str, scores: [f64; 4], vision: bool) -> Family {
    Family {
        pattern,
        name,
        scores,
        vision,
        avoid: None,
    }
}

const fn old(pattern: &'static str, name: &'static str, why: &'static str) -> Family {
    Family {
        pattern,
        name,
        scores: [0.4, 0.35, 0.35, 0.4],
        vision: false,
        avoid: Some(why),
    }
}

/// Families by the start of the model's name. The longest match wins, so
/// `qwen3-coder` is not taken for `qwen3`.
const FAMILIES: &[Family] = &[
    fam(
        "qwen3-coder",
        "Qwen3 Coder",
        [0.66, 0.82, 0.68, 0.58],
        false,
    ),
    fam(
        "qwen2.5-coder",
        "Qwen2.5 Coder",
        [0.58, 0.74, 0.58, 0.52],
        false,
    ),
    fam("devstral", "Devstral", [0.6, 0.8, 0.62, 0.55], false),
    fam("codestral", "Codestral", [0.55, 0.72, 0.55, 0.5], false),
    fam("qwen3-vl", "Qwen3 VL", [0.7, 0.66, 0.7, 0.66], true),
    fam("qwen3", "Qwen3", [0.76, 0.74, 0.78, 0.7], false),
    fam("qwen2.5vl", "Qwen2.5 VL", [0.62, 0.56, 0.6, 0.6], true),
    fam("qwen2.5", "Qwen2.5", [0.66, 0.62, 0.64, 0.62], false),
    fam("gpt-oss", "gpt-oss", [0.74, 0.72, 0.8, 0.66], false),
    fam(
        "deepseek-r1",
        "DeepSeek-R1",
        [0.64, 0.64, 0.78, 0.58],
        false,
    ),
    fam("gemma3", "Gemma 3", [0.7, 0.58, 0.64, 0.74], true),
    fam("gemma", "Gemma", [0.66, 0.55, 0.6, 0.7], false),
    fam(
        "mistral-small",
        "Mistral Small",
        [0.68, 0.62, 0.64, 0.7],
        true,
    ),
    fam("magistral", "Magistral", [0.66, 0.6, 0.74, 0.66], false),
    fam(
        "mistral-nemo",
        "Mistral NeMo",
        [0.58, 0.5, 0.52, 0.64],
        false,
    ),
    fam("llama4", "Llama 4", [0.68, 0.6, 0.64, 0.7], true),
    fam("llama3.3", "Llama 3.3", [0.66, 0.6, 0.62, 0.7], false),
    fam(
        "llama3.2-vision",
        "Llama 3.2 Vision",
        [0.56, 0.45, 0.5, 0.6],
        true,
    ),
    fam("llama3.2", "Llama 3.2", [0.52, 0.45, 0.48, 0.58], false),
    fam("llama3.1", "Llama 3.1", [0.58, 0.5, 0.52, 0.64], false),
    fam("phi4", "Phi-4", [0.64, 0.6, 0.7, 0.6], false),
    fam("granite", "Granite", [0.58, 0.58, 0.56, 0.56], false),
    old(
        "llama2",
        "Llama 2",
        "an older model; newer ones of the same size do much better",
    ),
    old(
        "codellama",
        "Code Llama",
        "an older coding model; Qwen Coder or Devstral do much better",
    ),
    old(
        "tinyllama",
        "TinyLlama",
        "too small to follow Forge's instructions and tools",
    ),
    old(
        "orca-mini",
        "Orca Mini",
        "an older model; newer ones of the same size do much better",
    ),
    old(
        "vicuna",
        "Vicuna",
        "an older model; newer ones of the same size do much better",
    ),
    old(
        "phi3",
        "Phi-3",
        "an older model; Phi-4 and others of its size do much better",
    ),
    old(
        "llava",
        "LLaVA",
        "an older picture model; Gemma 3 or Qwen VL see pictures much better",
    ),
];

/// The part of a model name before its tag: `qwen3:30b` -> `qwen3`.
fn base(name: &str) -> String {
    let n = name.rsplit('/').next().unwrap_or(name);
    n.split(':').next().unwrap_or(n).to_ascii_lowercase()
}

fn family(name: &str) -> Option<&'static Family> {
    let b = base(name);
    // A bare `mistral` is the old 7B; `mistral-small` and others are not.
    if b == "mistral" {
        static OLD_MISTRAL: Family = Family {
            pattern: "mistral",
            name: "Mistral 7B",
            scores: [0.45, 0.38, 0.4, 0.5],
            vision: false,
            avoid: Some("an older 7B model; newer ones of the same size do much better"),
        };
        return Some(&OLD_MISTRAL);
    }
    FAMILIES
        .iter()
        .filter(|f| b.starts_with(f.pattern))
        .max_by_key(|f| f.pattern.len())
}

/// Billions of parameters, from Ollama's details, the tag, or the size.
pub fn billions(m: &ModelRecord) -> Option<f64> {
    let parse = |s: &str| -> Option<f64> {
        let s = s.trim().to_ascii_lowercase();
        let s = s.strip_suffix('b')?;
        // "8x7" style mixtures: count the whole.
        if let Some((a, b)) = s.split_once('x') {
            return Some(a.parse::<f64>().ok()? * b.parse::<f64>().ok()?);
        }
        s.parse().ok()
    };
    m.parameter_size
        .as_deref()
        .and_then(parse)
        .or_else(|| {
            m.name
                .split(':')
                .nth(1)
                .and_then(|t| t.split('-').next())
                .and_then(parse)
        })
        // About 0.6 GB per billion at the usual 4-bit size.
        .or_else(|| m.size_mb.map(|mb| mb as f64 / 1024.0 / 0.6))
}

/// A model's starting estimate for a skill, and where it came from.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Prior {
    pub value: f64,
    /// e.g. "Qwen3, 30B".
    pub basis: String,
}

/// The starting estimate for `m` at `skill`.
pub fn prior(m: &ModelRecord, skill: &str) -> Prior {
    let fam = family(&m.name);
    let [general, coding, reasoning, writing] = fam.map_or([0.55, 0.5, 0.52, 0.55], |f| f.scores);
    let sees = m.has_vision() || fam.is_some_and(|f| f.vision);
    let mut value = match skill {
        "coding" => coding,
        "reasoning" => reasoning,
        "writing" => writing,
        "research" => (general + reasoning) / 2.0,
        "vision" if sees => general,
        "vision" => general - 0.25,
        _ => general,
    };
    let size = billions(m);
    value += match size {
        Some(b) if b >= 60.0 => 0.06,
        Some(b) if b >= 25.0 => 0.04,
        Some(b) if b >= 12.0 => 0.0,
        Some(b) if b >= 6.0 => -0.05,
        Some(b) if b >= 3.0 => -0.1,
        Some(_) => -0.18,
        None => 0.0,
    };
    let mut basis = fam.map_or("not in Forge's list".to_string(), |f| f.name.to_string());
    if let Some(b) = size {
        basis.push_str(&format!(", {}B", (b * 10.0).round() / 10.0));
    }
    Prior {
        value: value.clamp(0.05, 0.95),
        basis,
    }
}

/// Why Forge would avoid a model on its own, if it would.
pub fn known_weak(m: &ModelRecord) -> Option<String> {
    if m.capabilities.iter().any(|c| c == "embedding")
        && !m.capabilities.iter().any(|c| c == "completion")
    {
        return Some("an embedding model; it cannot chat".into());
    }
    if let Some(why) = family(&m.name).and_then(|f| f.avoid) {
        return Some(why.into());
    }
    if billions(m).is_some_and(|b| b < 3.0) {
        return Some("too small to follow Forge's instructions and tools reliably".into());
    }
    None
}

/// Scores for one skill: every scorecard whose key belongs to it, added
/// up per backend and model.
pub fn scores_for_skill(scores: &[Score], skill: &str) -> Vec<Score> {
    let mut out: Vec<Score> = Vec::new();
    for s in scores.iter().filter(|s| skill_of_key(&s.key) == skill) {
        match out
            .iter_mut()
            .find(|o| o.backend == s.backend && o.model == s.model)
        {
            Some(o) => add(o, s),
            None => out.push(Score {
                key: skill.to_string(),
                ..s.clone()
            }),
        }
    }
    out
}

fn add(o: &mut Score, s: &Score) {
    let tps = match (o.tokens_per_second, s.tokens_per_second) {
        (Some(a), Some(b)) => {
            Some((a * o.runs as f64 + b * s.runs as f64) / (o.runs + s.runs).max(1) as f64)
        }
        (a, b) => a.or(b),
    };
    o.runs += s.runs;
    o.done += s.done;
    o.handed_back += s.handed_back;
    o.failed += s.failed;
    o.thumbs_up += s.thumbs_up;
    o.thumbs_down += s.thumbs_down;
    o.checks_passed += s.checks_passed;
    o.checks_run += s.checks_run;
    o.reviews_passed += s.reviews_passed;
    o.reviews_failed += s.reviews_failed;
    o.graded += s.graded;
    o.grade_total += s.grade_total;
    o.tokens_per_second = tps;
}

/// The avoid list as you set it: models you added, and ones Forge would
/// avoid on its own that you allowed anyway.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AvoidSettings {
    #[serde(default)]
    pub avoid: Vec<AvoidEntry>,
    #[serde(default)]
    pub allow: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AvoidEntry {
    /// A model (`llama3.1:8b`), or every tag of one (`llama3.1`).
    pub model: String,
    #[serde(default)]
    pub reason: String,
}

/// One model the router will not pick.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Avoided {
    pub model: String,
    pub reason: String,
    /// "you", "reputation" (known weak, too small, cannot chat) or
    /// "results" (poor results on your tasks).
    pub by: String,
}

const AVOID_KEY: &str = "model_avoid";

pub fn load_avoid(store: &Store) -> Result<AvoidSettings> {
    Ok(store
        .get_setting(AVOID_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save_avoid(store: &Store, s: &AvoidSettings) -> Result<()> {
    store.set_setting(AVOID_KEY, &serde_json::to_value(s)?)
}

/// Whether a list entry names this model: the exact name, or every tag of
/// a name given without one.
pub fn names(entry: &str, model: &str) -> bool {
    let e = entry.trim().to_ascii_lowercase();
    let m = model.to_ascii_lowercase();
    e == m || (!e.contains(':') && base(&m) == e) || m == format!("{e}:latest")
}

/// Runs below this many do not show a model is poor.
const POOR_AFTER: i64 = 6;
/// Below this share of good runs, a model is avoided for its results.
const POOR_BELOW: f64 = 0.3;

/// Every model the router avoids, with why. `models` are the installed
/// ones; `scores` are all scorecards.
pub fn avoided(settings: &AvoidSettings, models: &[ModelRecord], scores: &[Score]) -> Vec<Avoided> {
    let mut out: Vec<Avoided> = settings
        .avoid
        .iter()
        .map(|e| Avoided {
            model: e.model.trim().to_string(),
            reason: if e.reason.trim().is_empty() {
                "you added it".into()
            } else {
                e.reason.trim().to_string()
            },
            by: "you".into(),
        })
        .collect();
    let allowed = |m: &str| settings.allow.iter().any(|a| names(a, m));
    let listed = |out: &[Avoided], m: &str| out.iter().any(|a| names(&a.model, m));
    let mut seen = Vec::new();
    for m in models {
        if seen.contains(&m.name) || allowed(&m.name) || listed(&out, &m.name) {
            continue;
        }
        seen.push(m.name.clone());
        if let Some(why) = known_weak(m) {
            out.push(Avoided {
                model: m.name.clone(),
                reason: why,
                by: "reputation".into(),
            });
            continue;
        }
        let mut all: Option<Score> = None;
        for s in scores.iter().filter(|s| s.model == m.name) {
            match all.as_mut() {
                Some(a) => add(a, s),
                None => all = Some(s.clone()),
            }
        }
        if let Some(a) = all.filter(|a| a.runs >= POOR_AFTER) {
            let rate = a.estimate(0.5);
            if rate < POOR_BELOW {
                out.push(Avoided {
                    model: m.name.clone(),
                    reason: format!("poor results here: {} of {} runs finished", a.done, a.runs),
                    by: "results".into(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn model(name: &str, params: Option<&str>, caps: &[&str]) -> ModelRecord {
        ModelRecord {
            backend: "main".into(),
            name: name.into(),
            size_mb: None,
            family: None,
            parameter_size: params.map(str::to_string),
            quantization: None,
            context_length: None,
            capabilities: caps.iter().map(|c| c.to_string()).collect(),
            first_seen: Utc::now(),
            last_seen: Utc::now(),
            kv_per_token: None,
        }
    }

    #[test]
    fn a_task_says_what_skill_it_needs() {
        assert_eq!(skill_for(Some("coder"), "general", "", ""), "coding");
        assert_eq!(skill_for(Some("researcher"), "general", "", ""), "research");
        assert_eq!(skill_for(None, "plan", "A recipe app", ""), "reasoning");
        assert_eq!(
            skill_for(None, "general", "Fix the bug in the Python script", ""),
            "coding"
        );
        assert_eq!(
            skill_for(None, "general", "Draft an email to the landlord", ""),
            "writing"
        );
        assert_eq!(
            skill_for(None, "general", "Compare SQLite and DuckDB", ""),
            "research"
        );
        assert_eq!(skill_for(None, "general", "Hello there", ""), "general");
        assert_eq!(skill_of_key("tester"), "coding");
    }

    #[test]
    fn known_families_start_from_their_reputation() {
        let coder = model("qwen3-coder:30b", Some("30.5B"), &["completion", "tools"]);
        let general = model("qwen3.6:35b", Some("35.0B"), &["completion", "tools"]);
        let gemma = model("gemma3:27b", Some("27.4B"), &["completion", "vision"]);
        assert!(prior(&coder, "coding").value > prior(&general, "coding").value);
        assert!(prior(&general, "reasoning").value > prior(&coder, "reasoning").value);
        assert!(prior(&gemma, "writing").value > prior(&coder, "writing").value);
        assert!(prior(&gemma, "vision").value > prior(&general, "vision").value);
        assert_eq!(prior(&coder, "coding").basis, "Qwen3 Coder, 30.5B");
        // Bigger is better within a family.
        let small = model("qwen3:4b", None, &[]);
        assert!(prior(&small, "general").value < prior(&general, "general").value);
        // Unknown families start in the middle.
        let odd = model("something-new:14b", None, &[]);
        assert!((prior(&odd, "general").value - 0.55).abs() < 0.01);
    }

    #[test]
    fn weak_models_and_your_list_are_avoided_unless_allowed() {
        let models = vec![
            model("llama2:13b", None, &[]),
            model("mistral:7b", None, &[]),
            model("mistral-small:24b", None, &[]),
            model("nomic-embed-text:latest", None, &["embedding"]),
            model("qwen3:0.6b", None, &[]),
            model("gemma3:27b", None, &[]),
            model("phi4:14b", None, &[]),
            model("qwen3.6:35b", None, &[]),
        ];
        let bad = Score {
            backend: "main".into(),
            model: "phi4:14b".into(),
            key: "coder".into(),
            runs: 8,
            done: 1,
            handed_back: 7,
            failed: 0,
            thumbs_up: 0,
            thumbs_down: 0,
            tokens_per_second: None,
            minutes: None,
            checks_passed: 0,
            checks_run: 0,
            reviews_passed: 0,
            reviews_failed: 0,
            graded: 0,
            grade_total: 0.0,
        };
        let mut settings = AvoidSettings {
            avoid: vec![AvoidEntry {
                model: "gemma3".into(),
                reason: String::new(),
            }],
            allow: vec![],
        };
        let a = avoided(&settings, &models, std::slice::from_ref(&bad));
        let by = |m: &str| a.iter().find(|x| names(&x.model, m)).map(|x| x.by.clone());
        assert_eq!(by("llama2:13b").as_deref(), Some("reputation"));
        assert_eq!(by("mistral:7b").as_deref(), Some("reputation"));
        assert_eq!(by("mistral-small:24b"), None);
        assert_eq!(by("nomic-embed-text:latest").as_deref(), Some("reputation"));
        assert_eq!(by("qwen3:0.6b").as_deref(), Some("reputation"));
        assert_eq!(by("gemma3:27b").as_deref(), Some("you"));
        assert_eq!(by("phi4:14b").as_deref(), Some("results"));
        assert_eq!(by("qwen3.6:35b"), None);
        settings.allow.push("llama2".into());
        let a = avoided(&settings, &models, &[bad]);
        assert!(!a.iter().any(|x| x.model == "llama2:13b"));
    }

    #[test]
    fn scores_from_roles_and_kinds_add_up_per_skill() {
        let s = |key: &str, runs, done| Score {
            backend: "main".into(),
            model: "m".into(),
            key: key.into(),
            runs,
            done,
            handed_back: runs - done,
            failed: 0,
            thumbs_up: 0,
            thumbs_down: 0,
            tokens_per_second: Some(10.0),
            minutes: None,
            checks_passed: 0,
            checks_run: 0,
            reviews_passed: 0,
            reviews_failed: 0,
            graded: 0,
            grade_total: 0.0,
        };
        let merged = scores_for_skill(
            &[s("coder", 2, 2), s("coding", 3, 1), s("writer", 4, 4)],
            "coding",
        );
        assert_eq!(merged.len(), 1);
        assert_eq!((merged[0].runs, merged[0].done), (5, 3));
        assert_eq!(merged[0].key, "coding");
    }
}
