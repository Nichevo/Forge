//! How each model is asked: its sampling (temperature, top_p, top_k,
//! min_p) and whether its thinking is kept between tool calls within a
//! task. Decided per model by the bench.
//!
//! Each model starts "as Ollama sets it": Forge sends no sampling of its
//! own, so the model's own defaults apply, and a thinking model's thinking
//! is dropped after each turn. A tuning trial runs the bench once per
//! variant (the family's published settings, a steady low temperature,
//! thinking kept) with the model pinned, and the variant that passes the
//! most tasks becomes its tuning. A tie keeps what it has. A tuning you set
//! by hand is never changed by a trial: the trial only says what won.
//!
//! Kept as settings, so it needs no database change.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::store::Store;

const TUNING_KEY: &str = "model_tuning";
const TRIALS_KEY: &str = "tuning_trials";
/// Trials kept.
const MAX_TRIALS: usize = 20;

/// Where a model's sampling comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sampling {
    /// Send nothing: the model's own defaults (Ollama's Modelfile).
    #[default]
    Own,
    /// The settings its makers publish for its family.
    Family,
    /// A low temperature: fewer surprises, less variety.
    Steady,
}

impl Sampling {
    pub fn label(self) -> &'static str {
        match self {
            Sampling::Own => "its own defaults",
            Sampling::Family => "its family's settings",
            Sampling::Steady => "steady (temperature 0.2)",
        }
    }
}

/// Sampling values sent with each request. Unset ones are left to the
/// model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Profile {
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
    pub min_p: Option<f32>,
}

const STEADY: Profile = Profile {
    temperature: Some(0.2),
    top_p: Some(0.9),
    top_k: None,
    min_p: None,
};

/// The model's family, from its name.
pub fn family(model: &str) -> &'static str {
    let m = model.to_lowercase();
    let m = m.rsplit('/').next().unwrap_or(&m);
    const FAMILIES: [(&str, &str); 12] = [
        ("qwq", "qwen"),
        ("qwen", "qwen"),
        ("deepseek", "deepseek"),
        ("gpt-oss", "gpt-oss"),
        ("gemma", "gemma"),
        ("llama", "llama"),
        ("devstral", "mistral"),
        ("mistral", "mistral"),
        ("magistral", "mistral"),
        ("phi", "phi"),
        ("glm", "glm"),
        ("granite", "granite"),
    ];
    FAMILIES
        .iter()
        .find(|(p, _)| m.starts_with(p))
        .map_or("other", |(_, f)| f)
}

/// The settings a family's makers publish for it, where Forge knows them.
pub fn family_profile(model: &str) -> Option<Profile> {
    let p = |temperature: f32, top_p: f32, top_k: Option<u32>, min_p: Option<f32>| Profile {
        temperature: Some(temperature),
        top_p: Some(top_p),
        top_k,
        min_p,
    };
    Some(match family(model) {
        "qwen" | "deepseek" => p(0.6, 0.95, Some(20), Some(0.0)),
        "gemma" => p(1.0, 0.95, Some(64), Some(0.0)),
        "llama" => p(0.6, 0.9, None, None),
        "mistral" => p(0.15, 0.95, None, None),
        "phi" => p(0.8, 0.95, Some(50), None),
        "gpt-oss" => p(1.0, 1.0, None, None),
        "glm" => p(0.6, 0.95, None, None),
        "granite" => p(0.0, 1.0, None, None),
        _ => return None,
    })
}

/// How one model is asked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    pub sampling: Sampling,
    /// Send a thinking model's thinking back with its earlier turns within
    /// a task, so it builds on its own reasoning between tool calls.
    pub keep_thinking: bool,
    /// Run it freehand: a short prompt, the shell only and a meter
    /// (`freehand.rs`). Only strong models are tried this way.
    pub freehand: bool,
    /// Give it my_context, to see and manage its own history and budget
    /// (`selfview.rs`). Only strong models are tried this way.
    pub own_context: bool,
    /// You set it: trials only report.
    pub by_hand: bool,
    pub decided_at: Option<DateTime<Utc>>,
    /// Why it is set this way, in a sentence.
    pub why: String,
}

impl Tuning {
    /// The sampling to send for this model.
    pub fn profile(&self, model: &str) -> Profile {
        match self.sampling {
            Sampling::Own => Profile::default(),
            Sampling::Family => family_profile(model).unwrap_or_default(),
            Sampling::Steady => STEADY,
        }
    }

    /// Same way of asking (ignores who set it and why).
    fn same(&self, other: &Tuning) -> bool {
        self.sampling == other.sampling
            && self.keep_thinking == other.keep_thinking
            && self.freehand == other.freehand
            && self.own_context == other.own_context
    }

    pub fn describe(&self) -> String {
        format!(
            "{}{}{}{}",
            self.sampling.label(),
            if self.keep_thinking {
                ", thinking kept"
            } else {
                ""
            },
            if self.freehand { ", freehand" } else { "" },
            if self.own_context {
                ", manages its context"
            } else {
                ""
            }
        )
    }
}

pub fn all(store: &Store) -> Result<BTreeMap<String, Tuning>> {
    Ok(store
        .get_setting(TUNING_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// A model's tuning: the usual one until the bench or you decide.
pub fn get(store: &Store, model: &str) -> Result<Tuning> {
    Ok(all(store)?.remove(model).unwrap_or_default())
}

pub fn set(store: &Store, model: &str, t: Tuning) -> Result<()> {
    let mut m = all(store)?;
    if t == Tuning::default() {
        m.remove(model);
    } else {
        m.insert(model.to_string(), t);
    }
    store.set_setting(TUNING_KEY, &serde_json::to_value(m)?)
}

/// Set by you from the Models page.
pub fn set_by_hand(
    store: &Store,
    model: &str,
    sampling: Sampling,
    keep_thinking: bool,
    freehand: bool,
    own_context: bool,
) -> Result<Tuning> {
    let t = Tuning {
        sampling,
        keep_thinking,
        freehand,
        own_context,
        by_hand: true,
        decided_at: Some(Utc::now()),
        why: "Set by you.".into(),
    };
    set(store, model, t.clone())?;
    Ok(t)
}

const SMALL_KEY: &str = "small_window";

/// Windows a model can be held to, in tokens.
pub const SMALL_WINDOWS: [u32; 4] = [8_192, 16_384, 24_576, 32_768];

/// Small-window mode: models held to a smaller context window than Forge
/// would give them, so a bigger model fits the GPU (or a smaller card,
/// like the 2080, can run it). Older steps fold sooner, and recall_steps
/// brings them back.
pub fn small_windows(store: &Store) -> Result<BTreeMap<String, u32>> {
    Ok(store
        .get_setting(SMALL_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Hold `model` to `window` tokens, or (None) let Forge size it again.
pub fn set_small_window(store: &Store, model: &str, window: Option<u32>) -> Result<()> {
    let mut all = small_windows(store)?;
    match window {
        Some(w) if !SMALL_WINDOWS.contains(&w) => {
            anyhow::bail!(
                "a small window is one of {}",
                SMALL_WINDOWS.map(|w| w.to_string()).join(", ")
            )
        }
        Some(w) => {
            all.insert(model.to_string(), w);
        }
        None => {
            all.remove(model);
        }
    }
    store.set_setting(SMALL_KEY, &serde_json::to_value(all)?)
}

/// The window a task on `model` gets, after small-window mode.
pub fn capped(store: &Store, model: &str, window: u32) -> u32 {
    small_windows(store)
        .ok()
        .and_then(|m| m.get(model).copied())
        .map_or(window, |c| window.min(c))
}

/// Back to the usual tuning, open to trials again.
pub fn reset(store: &Store, model: &str) -> Result<()> {
    set(store, model, Tuning::default())
}

/// One way of asking the model, tried in its own bench round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Variant {
    pub tuning: Tuning,
    #[serde(default)]
    pub batch: Option<String>,
    #[serde(default)]
    pub passed: Option<usize>,
    #[serde(default)]
    pub passed_every: Option<usize>,
    #[serde(default)]
    pub judged: Option<usize>,
    /// Average seconds a task took.
    #[serde(default)]
    pub seconds: Option<f64>,
}

/// A/B test of one model's tuning on the bench.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub model: String,
    #[serde(default)]
    pub backend: Option<String>,
    /// The first is how it is asked now.
    pub variants: Vec<Variant>,
    /// Run its rounds as soon as the PC is free, not only at night.
    #[serde(default)]
    pub now: bool,
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub result: String,
}

impl Trial {
    pub fn open(&self) -> bool {
        self.finished_at.is_none()
    }
}

pub fn trials(store: &Store) -> Result<Vec<Trial>> {
    let mut list: Vec<Trial> = store
        .get_setting(TRIALS_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    list.sort_by_key(|t| std::cmp::Reverse(t.started_at));
    Ok(list)
}

fn save_trials(store: &Store, list: &[Trial]) -> Result<()> {
    let mut list = list.to_vec();
    list.sort_by_key(|t| std::cmp::Reverse(t.started_at));
    list.truncate(MAX_TRIALS);
    store.set_setting(TRIALS_KEY, &serde_json::to_value(list)?)
}

/// The trial still running, if any.
pub fn open_trial(store: &Store) -> Result<Option<Trial>> {
    Ok(trials(store)?.into_iter().find(Trial::open))
}

/// The ways worth trying for a model: how it is asked now first, then
/// each other sampling, then thinking kept (or dropped) for a model that
/// thinks, then freehand (or not) for a strong model.
pub fn variants_for(now: &Tuning, model: &str, thinks: bool, strong: bool) -> Vec<Variant> {
    let base = Tuning {
        sampling: now.sampling,
        keep_thinking: now.keep_thinking,
        freehand: now.freehand,
        own_context: now.own_context,
        ..Default::default()
    };
    let mut out = vec![base.clone()];
    for s in [Sampling::Own, Sampling::Family, Sampling::Steady] {
        if s == base.sampling || (s == Sampling::Family && family_profile(model).is_none()) {
            continue;
        }
        out.push(Tuning {
            sampling: s,
            ..base.clone()
        });
    }
    if thinks {
        out.push(Tuning {
            keep_thinking: !base.keep_thinking,
            ..base.clone()
        });
    }
    if strong || base.freehand {
        out.push(Tuning {
            freehand: !base.freehand,
            ..base.clone()
        });
    }
    if (strong || base.own_context) && !base.freehand {
        out.push(Tuning {
            own_context: !base.own_context,
            ..base.clone()
        });
    }
    out.into_iter()
        .map(|tuning| Variant {
            tuning,
            batch: None,
            passed: None,
            passed_every: None,
            judged: None,
            seconds: None,
        })
        .collect()
}

/// Queue a trial for a model. Its rounds run one after another: at night,
/// or as soon as the PC is free with `now`.
pub fn queue(
    store: &Store,
    model: &str,
    backend: Option<&str>,
    thinks: bool,
    strong: bool,
    now: bool,
) -> Result<Trial> {
    if let Some(t) = open_trial(store)? {
        bail!(
            "a tuning trial for {} is still running; wait for it or stop it first",
            t.model
        );
    }
    let variants = variants_for(&get(store, model)?, model, thinks, strong);
    if variants.len() < 2 {
        bail!("there is nothing else to try for {model}");
    }
    let t = Trial {
        model: model.to_string(),
        backend: backend.map(str::to_string),
        variants,
        now,
        started_at: Utc::now(),
        finished_at: None,
        result: String::new(),
    };
    let mut list = trials(store)?;
    list.push(t.clone());
    save_trials(store, &list)?;
    Ok(t)
}

/// Stop the open trial: a round it is running is stopped too.
pub fn stop(store: &Store) -> Result<()> {
    let mut list = trials(store)?;
    if let Some(t) = list.iter_mut().find(|t| t.open()) {
        for v in &t.variants {
            if let Some(b) = &v.batch {
                let running = crate::bench::rounds(store)?
                    .iter()
                    .any(|r| &r.batch == b && !r.done());
                if running {
                    crate::bench::stop_round(store, b)?;
                }
            }
        }
        t.finished_at = Some(Utc::now());
        t.result = "Stopped; the tuning was not changed.".into();
    }
    save_trials(store, &list)
}

/// Whether the open trial wants a round now (`now` trials), or only in the
/// night hours.
pub fn wants_round(store: &Store) -> Result<Option<bool>> {
    let Some(t) = open_trial(store)? else {
        return Ok(None);
    };
    let waiting = t.variants.iter().any(|v| v.batch.is_none());
    Ok(waiting.then_some(t.now))
}

/// Start the open trial's next round, if none of its rounds is running.
pub fn next_round(store: &Store, data_dir: &Path) -> Result<Option<crate::bench::Round>> {
    let mut list = trials(store)?;
    let Some(t) = list.iter_mut().find(|t| t.open()) else {
        return Ok(None);
    };
    let rounds = crate::bench::rounds(store)?;
    if rounds.iter().any(|r| !r.done()) {
        return Ok(None);
    }
    let Some(v) = t.variants.iter_mut().find(|v| v.batch.is_none()) else {
        return Ok(None);
    };
    let r = crate::bench::start_round_with(
        store,
        data_dir,
        "tuning",
        Some(&t.model),
        t.backend.as_deref(),
        Some(v.tuning.clone()),
    )?;
    v.batch = Some(r.batch.clone());
    save_trials(store, &list)?;
    Ok(Some(r))
}

/// Finish the open trial once all its rounds are done: the best variant
/// becomes the model's tuning when it passed more tasks than the way it
/// is asked now. Returns what happened, to tell you.
pub fn finish(store: &Store) -> Result<Option<String>> {
    let mut list = trials(store)?;
    let Some(t) = list.iter_mut().find(|t| t.open()) else {
        return Ok(None);
    };
    let rounds = crate::bench::rounds(store)?;
    for v in t.variants.iter_mut() {
        let Some(r) = v
            .batch
            .as_ref()
            .and_then(|b| rounds.iter().find(|r| &r.batch == b))
        else {
            return Ok(None);
        };
        if !r.done() {
            return Ok(None);
        }
        v.passed = Some(r.passed());
        v.passed_every = Some(r.passed_every());
        v.judged = Some(r.judged());
        let secs: Vec<f64> = r.outcomes.iter().filter_map(|o| o.seconds).collect();
        v.seconds = (!secs.is_empty()).then(|| secs.iter().sum::<f64>() / secs.len() as f64);
    }
    let key = |v: &Variant| {
        (
            v.passed.unwrap_or(0),
            v.passed_every.unwrap_or(0),
            // Faster wins a tie: fewer seconds, larger key.
            -(v.seconds.unwrap_or(f64::MAX / 2.0) as i64),
        )
    };
    let base = t.variants[0].clone();
    let best = t
        .variants
        .iter()
        .max_by_key(|v| key(v))
        .cloned()
        .unwrap_or_else(|| base.clone());
    let line = |v: &Variant| {
        format!(
            "{}: {} of {}",
            v.tuning.describe(),
            v.passed.unwrap_or(0),
            v.judged.unwrap_or(0)
        )
    };
    let tally: Vec<String> = t.variants.iter().map(line).collect();
    let current = get(store, &t.model)?;
    let better =
        best.passed.unwrap_or(0) > base.passed.unwrap_or(0) && !best.tuning.same(&base.tuning);
    let result = if !better {
        format!(
            "{} stays with {}: nothing passed more tasks ({}).",
            t.model,
            current.describe(),
            tally.join("; ")
        )
    } else if current.by_hand {
        format!(
            "{} did best with {}, but you set its tuning by hand, so it was left as it is ({}).",
            t.model,
            best.tuning.describe(),
            tally.join("; ")
        )
    } else {
        let won = Tuning {
            decided_at: Some(Utc::now()),
            why: format!("Won a bench trial: {}.", tally.join("; ")),
            by_hand: false,
            ..best.tuning.clone()
        };
        set(store, &t.model, won)?;
        format!(
            "{} now uses {}: it passed {} tasks against {} ({}).",
            t.model,
            best.tuning.describe(),
            best.passed.unwrap_or(0),
            base.passed.unwrap_or(0),
            tally.join("; ")
        )
    };
    t.finished_at = Some(Utc::now());
    t.result = result.clone();
    save_trials(store, &list)?;
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_window_caps_and_resets() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(capped(&store, "big:70b", 32_768), 32_768);
        set_small_window(&store, "big:70b", Some(8_192)).unwrap();
        assert_eq!(capped(&store, "big:70b", 32_768), 8_192);
        assert_eq!(capped(&store, "other:7b", 32_768), 32_768);
        assert!(set_small_window(&store, "big:70b", Some(1_000)).is_err());
        set_small_window(&store, "big:70b", None).unwrap();
        assert_eq!(capped(&store, "big:70b", 32_768), 32_768);
    }
    use crate::bench::{self, BenchTask, Check};

    #[test]
    fn families_and_their_settings() {
        assert_eq!(family("qwen3.8:27b"), "qwen");
        assert_eq!(family("hf.co/unsloth/Qwen3-32B-GGUF:Q4_K_XL"), "qwen");
        assert_eq!(family("deepseek-r1:32b"), "deepseek");
        assert_eq!(family("devstral:24b"), "mistral");
        assert_eq!(family("bonsai-2:27b"), "other");
        assert!(family_profile("bonsai-2:27b").is_none());
        assert_eq!(family_profile("gemma3:27b").unwrap().top_k, Some(64));
        let t = Tuning::default();
        assert_eq!(t.profile("qwen3:8b"), Profile::default());
        let fam = Tuning {
            sampling: Sampling::Family,
            ..Default::default()
        };
        assert_eq!(fam.profile("qwen3:8b").temperature, Some(0.6));
        // No published settings: send nothing rather than guess.
        assert_eq!(fam.profile("bonsai-2:27b"), Profile::default());
    }

    #[test]
    fn variants_start_with_how_it_is_asked_now() {
        let v = variants_for(&Tuning::default(), "qwen3:8b", true, false);
        assert_eq!(v.len(), 4);
        assert_eq!(v[0].tuning, Tuning::default());
        assert!(v[3].tuning.keep_thinking);
        // No family settings and no thinking: own vs steady only.
        let v = variants_for(&Tuning::default(), "bonsai-2:27b", false, false);
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].tuning.sampling, Sampling::Steady);
        // A strong model also tries freehand.
        let v = variants_for(&Tuning::default(), "bonsai-2:27b", false, true);
        assert_eq!(v.len(), 4);
        assert!(v[2].tuning.freehand);
        assert!(v[3].tuning.own_context);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("forge-tuning-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn bench_with_one_task(store: &Store) {
        let mut s = bench::settings(store).unwrap();
        s.locked = false;
        s.repeats = 1;
        bench::save_settings(store, &s).unwrap();
        bench::put_task(
            store,
            BenchTask {
                key: "k".into(),
                title: "T".into(),
                spec: "Say hi".into(),
                skill: "general".into(),
                profile: None,
                files: Default::default(),
                checks: vec![Check::Answer {
                    must: vec!["hi".into()],
                    must_not: vec![],
                }],
                from_task: None,
                active: true,
                built_in: false,
                joining: false,
            },
        )
        .unwrap();
    }

    /// Mark every task of a round as passed or failed and settle it.
    fn end_round(store: &Store, batch: &str, pass: bool) {
        let mut all = bench::rounds(store).unwrap();
        let r = all.iter_mut().find(|r| r.batch == batch).unwrap();
        for o in r.outcomes.iter_mut() {
            o.passed = Some(pass);
            o.settled = true;
        }
        r.finished_at = Some(Utc::now());
        store
            .set_setting("bench_rounds", &serde_json::to_value(&all).unwrap())
            .unwrap();
    }

    #[test]
    fn a_trial_runs_each_variant_and_keeps_the_winner() {
        let dir = scratch("trial");
        let store = Store::open_in_memory().unwrap();
        bench_with_one_task(&store);
        let t = queue(&store, "qwen3:8b", None, true, false, true).unwrap();
        assert_eq!(t.variants.len(), 4);
        assert!(queue(&store, "other", None, false, false, true).is_err());
        assert_eq!(wants_round(&store).unwrap(), Some(true));
        // One round at a time; the bench task knows the variant.
        let mut wins = [false, true, false, false];
        for (i, pass) in wins.iter_mut().enumerate() {
            let r = next_round(&store, &dir).unwrap().unwrap();
            assert!(next_round(&store, &dir).unwrap().is_none());
            let task = store.get_task(r.outcomes[0].task_id).unwrap().unwrap();
            let asked = bench::tuning_for(&store, &task).unwrap().unwrap();
            assert_eq!(asked, t.variants[i].tuning);
            assert_eq!(task.model.as_deref(), Some("qwen3:8b"));
            assert!(finish(&store).unwrap().is_none());
            end_round(&store, &r.batch, *pass);
        }
        assert_eq!(wants_round(&store).unwrap(), None);
        let said = finish(&store).unwrap().unwrap();
        assert!(said.contains("now uses its family's settings"), "{said}");
        let now = get(&store, "qwen3:8b").unwrap();
        assert_eq!(now.sampling, Sampling::Family);
        assert!(!now.keep_thinking);
        assert!(open_trial(&store).unwrap().is_none());
    }

    #[test]
    fn a_tie_or_a_tuning_set_by_hand_is_kept() {
        let dir = scratch("tie");
        let store = Store::open_in_memory().unwrap();
        bench_with_one_task(&store);
        set_by_hand(&store, "m", Sampling::Steady, false, false, false).unwrap();
        queue(&store, "m", None, false, false, false).unwrap();
        assert_eq!(wants_round(&store).unwrap(), Some(false));
        let a = next_round(&store, &dir).unwrap().unwrap();
        end_round(&store, &a.batch, false);
        let b = next_round(&store, &dir).unwrap().unwrap();
        end_round(&store, &b.batch, true);
        let said = finish(&store).unwrap().unwrap();
        assert!(said.contains("set its tuning by hand"), "{said}");
        assert_eq!(get(&store, "m").unwrap().sampling, Sampling::Steady);

        reset(&store, "m").unwrap();
        queue(&store, "m", None, false, false, false).unwrap();
        for pass in [true, true] {
            let r = next_round(&store, &dir).unwrap().unwrap();
            end_round(&store, &r.batch, pass);
        }
        assert!(finish(&store).unwrap().unwrap().contains("stays with"));
        assert_eq!(get(&store, "m").unwrap(), Tuning::default());
    }

    #[test]
    fn stopping_a_trial_stops_its_round() {
        let dir = scratch("stop");
        let store = Store::open_in_memory().unwrap();
        bench_with_one_task(&store);
        queue(&store, "m", None, false, false, true).unwrap();
        let r = next_round(&store, &dir).unwrap().unwrap();
        stop(&store).unwrap();
        assert!(open_trial(&store).unwrap().is_none());
        assert!(bench::rounds(&store)
            .unwrap()
            .iter()
            .all(|x| x.batch != r.batch || x.done()));
    }
}
