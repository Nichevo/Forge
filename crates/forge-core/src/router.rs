//! Choosing a model for a task from measured results.
//!
//! The order is: a model pinned on the task, then one pinned by its role,
//! then the router, then `default_model`. The router takes the models
//! installed on the task's backend, keeps those that can use tools (when the
//! task needs them) and fit in the backend's VRAM, and ranks them by their
//! scorecard for this kind of work. About one run in ten tries a model with
//! too few runs to judge, so new models get a chance. When scores are close
//! it prefers a model that is already loaded, to save a reload. A model that
//! has failed this task twice is skipped, so a retry goes to the next best.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::backend::{Backend, BackendKind};
use crate::roles::Role;
use crate::runner::Env;
use crate::store::{ModelRecord, Score, Store, Task};

/// Router settings (`[router]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RouterConfig {
    /// Pick models from scorecards. Off means `default_model` is used.
    pub enabled: bool,
    /// Share of runs that try a model with too few results (0 to turn off).
    pub explore: f64,
    /// Prefer a loaded model when its score is this close to the best.
    pub prefer_loaded_within: f64,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            explore: 0.1,
            prefer_loaded_within: 0.05,
        }
    }
}

/// Runs below this count leave a model "untested" for that kind of work.
pub const MIN_RUNS: i64 = 3;

/// One model the router considered.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub model: String,
    pub size_mb: Option<u64>,
    pub loaded: bool,
    pub runs: i64,
    pub value: f64,
    pub tokens_per_second: Option<f64>,
    /// Why it was left out, if it was.
    pub excluded: Option<String>,
}

/// The model picked and why.
#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub model: String,
    pub why: String,
    pub ranking: Vec<Candidate>,
}

/// What the router needs to know about the task.
#[derive(Debug, Clone, Default)]
pub struct Need {
    /// The scorecard key: the role, or the task kind.
    pub key: String,
    pub tools: bool,
    /// Models to avoid (failed this task twice, or wrote the work a
    /// reviewer is checking).
    pub avoid: Vec<String>,
}

/// Rank installed models for a need. `roll` is a number in [0, 1) that
/// decides exploration, passed in so tests are repeatable.
#[allow(clippy::too_many_arguments)]
pub fn rank(
    cfg: &RouterConfig,
    backend: &str,
    models: &[ModelRecord],
    scores: &[Score],
    loaded: &[String],
    vram_mb: Option<u64>,
    need: &Need,
    roll: f64,
) -> Option<Choice> {
    let mut cands: Vec<Candidate> = models
        .iter()
        .map(|m| {
            let s = scores
                .iter()
                .find(|s| s.backend == backend && s.model == m.name && s.key == need.key);
            let excluded = if need.tools && !m.can_use_tools() {
                Some("cannot use tools".to_string())
            } else if let (Some(size), Some(vram)) = (m.size_mb, vram_mb) {
                (size + size / 5 > vram).then(|| {
                    format!(
                        "needs about {} GB of VRAM",
                        (size + size / 5).div_ceil(1024)
                    )
                })
            } else {
                None
            };
            Candidate {
                model: m.name.clone(),
                size_mb: m.size_mb,
                loaded: loaded.iter().any(|l| l == &m.name),
                runs: s.map(|s| s.runs).unwrap_or(0),
                value: s.map(Score::value).unwrap_or(0.5),
                tokens_per_second: s.and_then(|s| s.tokens_per_second),
                excluded,
            }
        })
        .collect();
    // Skip models to avoid, unless nothing else is left.
    let others = cands
        .iter()
        .any(|c| c.excluded.is_none() && !need.avoid.contains(&c.model));
    if others {
        for c in cands.iter_mut() {
            if c.excluded.is_none() && need.avoid.contains(&c.model) {
                c.excluded = Some("failed this task before, or did the work being reviewed".into());
            }
        }
    }
    let any_tested = cands
        .iter()
        .any(|c| c.excluded.is_none() && c.runs >= MIN_RUNS);
    cands.sort_by(|a, b| {
        let key = |c: &Candidate| {
            (
                c.excluded.is_none(),
                if any_tested { c.value } else { 0.0 },
                c.loaded,
                c.tokens_per_second.unwrap_or(0.0),
                c.size_mb.unwrap_or(0),
            )
        };
        key(b)
            .partial_cmp(&key(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let usable: Vec<&Candidate> = cands.iter().filter(|c| c.excluded.is_none()).collect();
    let best = (*usable.first()?).clone();

    let label = if need.key.is_empty() {
        "general"
    } else {
        &need.key
    };
    let (model, why) = if !any_tested {
        let why = if best.loaded {
            format!("no scores yet for {label}; using the loaded model")
        } else {
            format!("no scores yet for {label}; using the largest model that fits")
        };
        (best.model.clone(), why)
    } else if let Some(challenger) = usable
        .iter()
        .filter(|c| c.runs < MIN_RUNS)
        .find(|_| roll < cfg.explore)
    {
        (
            challenger.model.clone(),
            format!(
                "trying {} on {label} (only {} run(s) so far) instead of {}",
                challenger.model, challenger.runs, best.model
            ),
        )
    } else if let Some(loaded) = usable
        .iter()
        .find(|c| c.loaded && best.value - c.value <= cfg.prefer_loaded_within)
    {
        let why = if loaded.model == best.model {
            format!(
                "best for {label}: finishes {:.0}% (estimate), already loaded",
                loaded.value * 100.0
            )
        } else {
            format!(
                "{} is already loaded and scores within {:.0} points of {} for {label}",
                loaded.model,
                cfg.prefer_loaded_within * 100.0,
                best.model
            )
        };
        (loaded.model.clone(), why)
    } else {
        (
            best.model.clone(),
            format!(
                "best for {label}: finishes {:.0}% (estimate) over {} run(s)",
                best.value * 100.0,
                best.runs
            ),
        )
    };
    Some(Choice {
        model,
        why,
        ranking: cands,
    })
}

/// Pick the model for `task` on `backend`, or `None` if nothing is set
/// and the router has nothing to go on.
pub async fn pick_model(
    store: &mut Store,
    env: &Env,
    backend: &Backend,
    task: &Task,
) -> Result<Option<Choice>> {
    let fixed = |model: &str, why: &str| Choice {
        model: model.to_string(),
        why: why.to_string(),
        ranking: Vec::new(),
    };
    if let Some(m) = task.model.as_deref().filter(|m| !m.trim().is_empty()) {
        return Ok(Some(fixed(m, "set on the task")));
    }
    let role = task
        .role
        .as_deref()
        .and_then(|r| crate::roles::find_role(&env.config.roles, r).ok());
    if let Some(m) = role.as_ref().and_then(|r| r.model.clone()) {
        return Ok(Some(fixed(&m, "set by the role")));
    }
    if let Ok(m) = std::env::var("FORGE_MODEL") {
        if !m.trim().is_empty() {
            return Ok(Some(fixed(m.trim(), "set by FORGE_MODEL")));
        }
    }
    if env.config.router.enabled && !backend.is_human() {
        if let Some(c) = route(store, env, backend, task, role.as_ref()).await? {
            return Ok(Some(c));
        }
    }
    Ok(env
        .config
        .default_model
        .as_deref()
        .map(|m| fixed(m, "default_model in forge.toml")))
}

async fn route(
    store: &mut Store,
    env: &Env,
    backend: &Backend,
    task: &Task,
    role: Option<&Role>,
) -> Result<Option<Choice>> {
    let Ok(installed) = backend.list_models().await else {
        return Ok(None);
    };
    if installed.is_empty() {
        return Ok(None);
    }
    sync_registry(store, backend, &installed).await;
    let models = store.list_models(Some(backend.name()))?;
    let models: Vec<ModelRecord> = models
        .into_iter()
        .filter(|m| installed.iter().any(|i| i.name == m.name))
        .collect();
    let loaded: Vec<String> = backend
        .loaded_models()
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.name)
        .collect();
    let profile = env.profile_for(task)?;
    let mut need = Need {
        key: task.role.clone().unwrap_or_else(|| task.kind.clone()),
        tools: profile.any_tools(),
        avoid: store
            .failed_models_for_task(task.id)?
            .into_iter()
            .filter(|(_, n)| *n >= 2)
            .map(|(m, _)| m)
            .collect(),
    };
    // A reviewer never runs on the model that did the work it checks.
    if role.map(|r| r.name == "reviewer").unwrap_or(false) {
        if let Some(batch) = task.batch.as_deref() {
            for t in store.tasks_in_batch(batch)? {
                if t.id < task.id {
                    if let Some(r) = store.list_runs(Some(t.id))?.first() {
                        need.avoid.push(r.model.clone());
                    }
                }
            }
        }
    }
    let scores = store.scorecards(Some(&need.key))?;
    let roll = random_unit();
    Ok(rank(
        &env.config.router,
        backend.name(),
        &models,
        &scores,
        &loaded,
        vram_mb(backend),
        &need,
        roll,
    ))
}

/// VRAM the backend's GPU has: from `vram_gb` in forge.toml, or measured
/// for a local Ollama.
pub fn vram_mb(backend: &Backend) -> Option<u64> {
    let cfg = backend.config();
    if let Some(gb) = cfg.vram_gb {
        return Some((gb * 1024.0) as u64);
    }
    if cfg.is_local() && cfg.kind == BackendKind::Ollama {
        return crate::Monitor::new()
            .gpus()
            .iter()
            .map(|g| g.vram_total_mb)
            .max();
    }
    None
}

/// Record installed models, and look up details for new ones.
pub async fn sync_registry(
    store: &mut Store,
    backend: &Backend,
    installed: &[crate::backend::ModelEntry],
) {
    let known = store.list_models(Some(backend.name())).unwrap_or_default();
    for m in installed {
        let size_mb = m.size_bytes.map(|b| b / 1_048_576);
        let fresh = !known
            .iter()
            .any(|k| k.name == m.name && !k.capabilities.is_empty());
        let facts = if fresh {
            backend.model_facts(&m.name).await.ok().flatten()
        } else {
            None
        };
        let _ = store.upsert_model(backend.name(), &m.name, size_mb, facts.as_ref());
    }
}

fn random_unit() -> f64 {
    let mut b = [0u8; 8];
    if getrandom::getrandom(&mut b).is_err() {
        return 1.0;
    }
    (u64::from_le_bytes(b) >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn model(name: &str, size_mb: u64, caps: &[&str]) -> ModelRecord {
        ModelRecord {
            backend: "main".into(),
            name: name.into(),
            size_mb: Some(size_mb),
            family: None,
            parameter_size: None,
            quantization: None,
            context_length: None,
            capabilities: caps.iter().map(|c| c.to_string()).collect(),
            first_seen: Utc::now(),
            last_seen: Utc::now(),
        }
    }

    fn score(model: &str, key: &str, runs: i64, done: i64) -> Score {
        Score {
            backend: "main".into(),
            model: model.into(),
            key: key.into(),
            runs,
            done,
            handed_back: runs - done,
            failed: 0,
            thumbs_up: 0,
            thumbs_down: 0,
            tokens_per_second: Some(50.0),
            minutes: Some(1.0),
            checks_passed: done,
            checks_run: runs,
        }
    }

    fn need(key: &str) -> Need {
        Need {
            key: key.into(),
            tools: true,
            avoid: vec![],
        }
    }

    #[test]
    fn best_score_wins_and_models_that_do_not_fit_are_left_out() {
        let models = [
            model("small", 5_000, &["tools"]),
            model("mid", 18_000, &["tools"]),
            model("huge", 60_000, &["tools"]),
            model("notools", 4_000, &["completion"]),
        ];
        let scores = [
            score("small", "code-edit", 10, 4),
            score("mid", "code-edit", 10, 9),
        ];
        let c = rank(
            &RouterConfig::default(),
            "main",
            &models,
            &scores,
            &[],
            Some(32 * 1024),
            &need("code-edit"),
            0.99,
        )
        .unwrap();
        assert_eq!(c.model, "mid", "{}", c.why);
        let huge = c.ranking.iter().find(|r| r.model == "huge").unwrap();
        assert!(huge.excluded.as_deref().unwrap().contains("VRAM"));
        let nt = c.ranking.iter().find(|r| r.model == "notools").unwrap();
        assert_eq!(nt.excluded.as_deref(), Some("cannot use tools"));
    }

    #[test]
    fn a_challenger_gets_a_turn_now_and_then() {
        let models = [model("a", 5_000, &[]), model("b", 6_000, &[])];
        let scores = [score("a", "docs", 10, 8)];
        let cfg = RouterConfig::default();
        let pick = |roll| {
            rank(
                &cfg,
                "main",
                &models,
                &scores,
                &[],
                None,
                &need("docs"),
                roll,
            )
            .unwrap()
        };
        assert_eq!(pick(0.5).model, "a");
        let explore = pick(0.05);
        assert_eq!(explore.model, "b");
        assert!(explore.why.contains("trying b"), "{}", explore.why);
    }

    #[test]
    fn a_loaded_model_wins_a_close_call() {
        let models = [model("a", 5_000, &[]), model("b", 6_000, &[])];
        let scores = [score("a", "k", 20, 18), score("b", "k", 20, 17)];
        let c = rank(
            &RouterConfig::default(),
            "main",
            &models,
            &scores,
            &["b".into()],
            None,
            &need("k"),
            0.9,
        )
        .unwrap();
        assert_eq!(c.model, "b", "{}", c.why);
    }

    #[test]
    fn models_that_failed_the_task_are_skipped_unless_nothing_else_fits() {
        let models = [model("a", 5_000, &[]), model("b", 6_000, &[])];
        let scores = [score("a", "k", 20, 19), score("b", "k", 20, 10)];
        let mut n = need("k");
        n.avoid = vec!["a".into()];
        let c = rank(
            &RouterConfig::default(),
            "main",
            &models,
            &scores,
            &[],
            None,
            &n,
            0.9,
        )
        .unwrap();
        assert_eq!(c.model, "b");
        let only = [model("a", 5_000, &[])];
        let c = rank(
            &RouterConfig::default(),
            "main",
            &only,
            &scores,
            &[],
            None,
            &n,
            0.9,
        )
        .unwrap();
        assert_eq!(c.model, "a");
    }

    #[test]
    fn without_scores_the_largest_fitting_model_is_used() {
        let models = [
            model("a", 5_000, &[]),
            model("b", 20_000, &[]),
            model("c", 40_000, &[]),
        ];
        let c = rank(
            &RouterConfig::default(),
            "main",
            &models,
            &[],
            &[],
            Some(32 * 1024),
            &need("k"),
            0.0,
        )
        .unwrap();
        assert_eq!(c.model, "b", "{}", c.why);
    }
}
