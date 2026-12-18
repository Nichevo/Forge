//! Choosing a model for a task from measured results.
//!
//! The order is: a model pinned on the task, then one pinned by its role,
//! then the router, then `default_model`. The router takes the models
//! installed on the task's backend, keeps those that can use tools (when the
//! task needs them) and fit in the backend's VRAM, and ranks them by their
//! scorecard for this kind of work. On the bench, about one run in five tries
//! a model with too few runs to judge, so new models get a chance; your own
//! tasks get the best known model unless `explore_real_work` is set. When scores are close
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
    /// Share of runs that try a well-regarded model that has not had many
    /// runs yet, while it is not clear which is best (0 to turn off).
    pub explore: f64,
    /// Prefer a loaded model when its score is this close to the best.
    pub prefer_loaded_within: f64,
    /// Also try less-proven models on your own tasks, not only on the
    /// bench.
    pub explore_real_work: bool,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            explore: 0.2,
            prefer_loaded_within: 0.05,
            explore_real_work: false,
        }
    }
}

/// Runs below this count leave a model "untested" for that kind of work.
pub const MIN_RUNS: i64 = 3;
/// A model with fewer runs than this on a skill can still be tried.
pub const EXPLORE_UNTIL: i64 = 8;
/// Only models whose estimate is this close to the best are tried.
pub const EXPLORE_WITHIN: f64 = 0.15;

/// One model the router considered.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub model: String,
    pub size_mb: Option<u64>,
    pub loaded: bool,
    pub runs: i64,
    pub done: i64,
    /// Estimated chance it does this kind of work well.
    pub value: f64,
    /// The starting estimate from its reputation.
    pub prior: f64,
    /// Where the starting estimate came from, e.g. "Qwen3, 30B".
    pub basis: String,
    pub tokens_per_second: Option<f64>,
    /// Why it was left out, if it was.
    pub excluded: Option<String>,
}

/// The model picked and why.
#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub model: String,
    pub why: String,
    /// The skill the task needs.
    #[serde(default)]
    pub skill: String,
    /// True when this run tries a model to learn how it does.
    #[serde(default)]
    pub trying: bool,
    pub ranking: Vec<Candidate>,
}

/// What the router needs to know about the task.
#[derive(Debug, Clone, Default)]
pub struct Need {
    /// The skill the task needs (`reputation::SKILLS`).
    pub key: String,
    pub tools: bool,
    /// Models to avoid for this task (failed it twice, or wrote the work a
    /// reviewer is checking).
    pub avoid: Vec<String>,
    /// Models never to pick, with why (the avoid list).
    pub never: Vec<crate::reputation::Avoided>,
    /// Another task is running on this backend: no trying a new model,
    /// which would swap the loaded one out.
    pub busy: bool,
    /// Context the task gets, in tokens (0: the usual 16k), counted when
    /// judging whether a model fits.
    pub context: u32,
    /// Only these models (an epic locked to its models); empty: any.
    pub only: Vec<String>,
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
    let skill = if need.key.is_empty() {
        "general"
    } else {
        &need.key
    };
    let cands = candidates(backend, models, scores, loaded, vram_mb, need);
    rank_from(cfg, skill, cands, need, roll)
}

/// Every installed model for a need, usable ones first, each with why it
/// was left out if it was.
pub fn candidates(
    backend: &str,
    models: &[ModelRecord],
    scores: &[Score],
    loaded: &[String],
    vram_mb: Option<u64>,
    need: &Need,
) -> Vec<Candidate> {
    let skill = if need.key.is_empty() {
        "general"
    } else {
        &need.key
    };
    let mut cands: Vec<Candidate> = models
        .iter()
        .map(|m| {
            let s = scores
                .iter()
                .find(|s| s.backend == backend && s.model == m.name && s.key == need.key);
            let prior = crate::reputation::prior(m, skill);
            let never = need
                .never
                .iter()
                .find(|a| crate::reputation::names(&a.model, &m.name));
            let excluded = if !need.only.is_empty()
                && !need
                    .only
                    .iter()
                    .any(|o| crate::reputation::names(o, &m.name) || *o == m.name)
            {
                Some("not one of the models this epic is locked to".to_string())
            } else if let Some(a) = never {
                Some(format!("on the avoid list: {}", a.reason))
            } else if need.tools && !m.can_use_tools() {
                Some("cannot use tools".to_string())
            } else if let (Some(size), Some(vram)) = (m.size_mb, vram_mb) {
                let wanted = if need.context == 0 {
                    16_384
                } else {
                    need.context
                };
                let ctx = crate::models::context_for(wanted, m.context_length);
                let needs = crate::models::needed_mb_ctx(size, m.kv_per_token, ctx);
                (needs > vram).then(|| {
                    format!(
                        "needs about {} GB of VRAM with {}k of context",
                        needs.div_ceil(1024),
                        ctx / 1024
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
                done: s.map(|s| s.done).unwrap_or(0),
                value: s.map_or(prior.value, |s| s.estimate(prior.value)),
                prior: prior.value,
                basis: prior.basis,
                tokens_per_second: s.and_then(|s| s.tokens_per_second),
                excluded,
            }
        })
        .collect();
    // Skip models to avoid for this task, unless nothing else is left.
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
    cands.sort_by(|a, b| {
        let key = |c: &Candidate| {
            (
                c.excluded.is_none(),
                c.value,
                c.loaded,
                c.tokens_per_second.unwrap_or(0.0),
                c.size_mb.unwrap_or(0),
            )
        };
        key(b)
            .partial_cmp(&key(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    cands
}

fn rank_from(
    cfg: &RouterConfig,
    skill: &str,
    cands: Vec<Candidate>,
    need: &Need,
    roll: f64,
) -> Option<Choice> {
    let usable: Vec<&Candidate> = cands.iter().filter(|c| c.excluded.is_none()).collect();
    let best = (*usable.first()?).clone();
    let pct = |v: f64| (v * 100.0).round();
    let basis = |c: &Candidate| {
        if c.runs == 0 {
            format!("a starting estimate for {}; no runs here yet", c.basis)
        } else {
            format!("{} of {} runs here finished", c.done, c.runs)
        }
    };
    // While it is not clear which is best, now and then try a well-regarded
    // model that has had few runs, so Forge learns how it does.
    let challenger = usable
        .iter()
        .skip(1)
        .filter(|c| {
            c.runs < EXPLORE_UNTIL
                && c.prior >= crate::reputation::WELL_REGARDED
                && c.value >= best.value - EXPLORE_WITHIN
        })
        .max_by(|a, b| {
            (a.prior, -a.runs)
                .partial_cmp(&(b.prior, -b.runs))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .filter(|_| !need.busy && roll < cfg.explore);
    let mut trying = false;
    let (model, why) = if let Some(c) = challenger {
        trying = true;
        (
            c.model.clone(),
            format!(
                "trying {} for {skill}: well regarded ({}), {} run(s) here so far; the best so far is {} at {:.0}%",
                c.model,
                c.basis,
                c.runs,
                best.model,
                pct(best.value)
            ),
        )
    } else if let Some(loaded) = usable
        .iter()
        .find(|c| c.loaded && best.value - c.value <= cfg.prefer_loaded_within)
    {
        let why = if loaded.model == best.model {
            format!(
                "best for {skill}: {:.0}% ({}), already loaded",
                pct(loaded.value),
                basis(loaded)
            )
        } else {
            format!(
                "{} is already loaded and within {:.0} points of {} for {skill}",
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
                "best for {skill}: {:.0}% ({})",
                pct(best.value),
                basis(&best)
            ),
        )
    };
    Some(Choice {
        model,
        why,
        skill: skill.to_string(),
        trying,
        ranking: cands,
    })
}

/// Why the router picked nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum NoPick {
    /// The model list could not be read (the model server is starting,
    /// busy or off): trying again later may work.
    NoList(String),
    /// The server lists no models at all.
    NoModels,
    /// Models are installed but none could be used, with why for each.
    NoneUsable(String),
    /// The server lists far fewer models than it had lately: it was
    /// probably started without its usual settings (where the models are
    /// kept). Says which are missing and what to do.
    ModelsMissing(String),
    /// The router is off and nothing else names a model.
    NothingSet,
}

/// Pick the model for `task` on `backend`, or `None` if nothing is set
/// and the router has nothing to go on.
pub async fn pick_model(
    store: &mut Store,
    env: &Env,
    backend: &Backend,
    task: &Task,
) -> Result<Option<Choice>> {
    Ok(pick_model_explained(store, env, backend, task).await?.ok())
}

/// [`pick_model`], saying why when nothing was picked.
pub async fn pick_model_explained(
    store: &mut Store,
    env: &Env,
    backend: &Backend,
    task: &Task,
) -> Result<std::result::Result<Choice, NoPick>> {
    let fixed = |model: &str, why: &str| Choice {
        model: model.to_string(),
        why: why.to_string(),
        skill: String::new(),
        trying: false,
        ranking: Vec::new(),
    };
    // An epic locked to its models: local work stays on them. A cloud
    // backend (Ask Claude, when the epic allows it) is not limited.
    let lock = if backend.config().cloud {
        crate::variety::ModelLock::default()
    } else {
        crate::variety::lock_for(store, task)?
    };
    let allowed = |m: &str| lock.allows(m);
    if let Some(m) = task.model.as_deref().filter(|m| !m.trim().is_empty()) {
        if allowed(m) {
            return Ok(Ok(fixed(m, "set on the task")));
        }
    }
    if let Some(m) = crate::minds::merge_model(store, task).filter(|m| allowed(m)) {
        return Ok(Ok(fixed(
            &m,
            "merges the two answers (Settings › Two minds)",
        )));
    }
    if let Some(m) = crate::pair::finish_model(store, task).filter(|m| allowed(m)) {
        return Ok(Ok(fixed(
            &m,
            "writes the research pair's final answer (Settings › Research pair)",
        )));
    }
    if let Some(m) = lock.for_role(task.role.as_deref()) {
        return Ok(Ok(fixed(m, "set for this role by the epic")));
    }
    let role = task
        .role
        .as_deref()
        .and_then(|r| crate::roles::find_role(&env.config.roles, r).ok());
    if let Some(m) = role
        .as_ref()
        .and_then(|r| r.model.clone())
        .filter(|m| allowed(m))
    {
        return Ok(Ok(fixed(&m, "set by the role")));
    }
    if let Ok(m) = std::env::var("FORGE_MODEL") {
        if !m.trim().is_empty() && allowed(m.trim()) {
            return Ok(Ok(fixed(m.trim(), "set by FORGE_MODEL")));
        }
    }
    let mut none = NoPick::NothingSet;
    if env.config.router.enabled && !backend.is_human() {
        match route(store, env, backend, task, role.as_ref(), &lock).await? {
            Ok(c) => return Ok(Ok(c)),
            Err(why) => none = why,
        }
    }
    if let Some(m) = env.config.default_model.as_deref().filter(|m| allowed(m)) {
        return Ok(Ok(fixed(m, "default_model in forge.toml")));
    }
    Ok(lock
        .only
        .first()
        .map(|m| fixed(m, "the first of the models this epic is locked to"))
        .ok_or(none))
}

async fn route(
    store: &mut Store,
    env: &Env,
    backend: &Backend,
    task: &Task,
    role: Option<&Role>,
    lock: &crate::variety::ModelLock,
) -> Result<std::result::Result<Choice, NoPick>> {
    let installed = match backend.list_models().await {
        Ok(l) => l,
        Err(e) => return Ok(Err(NoPick::NoList(format!("{e:#}")))),
    };
    if installed.is_empty() {
        return Ok(Err(NoPick::NoModels));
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
    let skill =
        crate::reputation::skill_for(task.role.as_deref(), &task.kind, &task.title, &task.spec);
    let all_scores = store.scorecards(None)?;
    let busy = store.running_on(backend.name())? > 0;
    let lineup = crate::lineup::load(store)?;
    let trial = crate::lineup::on_trial(store)?;
    let mut need = Need {
        key: skill.to_string(),
        tools: profile.any_tools(),
        avoid: store
            .failed_models_for_task(task.id)?
            .into_iter()
            .filter(|(_, n)| *n >= 2)
            .map(|(m, _)| m)
            .collect(),
        never: crate::lineup::never(
            &lineup,
            &crate::reputation::avoided(
                &crate::reputation::load_avoid(store)?,
                &models,
                &all_scores,
            ),
            &trial,
        ),
        busy,
        context: env.config.models.context,
        only: lock.models(),
    };
    // A reviewer never runs on the model that did the work it checks.
    if role.map(|r| r.name == "reviewer").unwrap_or(false) {
        if let Some(batch) = task.batch.as_deref() {
            for t in store.tasks_in_batch(batch)? {
                if t.id < task.id {
                    if let Some(r) = store.list_runs(Some(t.id))?.first() {
                        need.avoid.push(r.model.clone());
                        // Nor on a near twin of it, which would miss the
                        // same mistakes.
                        let names: Vec<String> = models.iter().map(|m| m.name.clone()).collect();
                        need.avoid
                            .extend(crate::variety::twins_of(store, &r.model, &names)?);
                    }
                }
            }
        }
    }
    let scores = crate::reputation::scores_for_skill(&all_scores, skill);
    // Trying a less-proven model happens on the bench, not on your work,
    // unless `[router] explore_real_work` says otherwise.
    let roll = if crate::bench::is_bench(task) || env.config.router.explore_real_work {
        random_unit()
    } else {
        1.0
    };
    let vram = vram_mb(backend);
    let mut choice = rank(
        &env.config.router,
        backend.name(),
        &models,
        &scores,
        &loaded,
        vram,
        &need,
        roll,
    );
    if let Some(c) = choice.as_mut() {
        crate::lineup::steer(&lineup, c, Some(task), random_unit());
    }
    if choice.is_none() {
        let known = store.list_models(Some(backend.name()))?;
        if let Some(why) = models_missing(&known, &installed, chrono::Utc::now()) {
            return Ok(Err(NoPick::ModelsMissing(why)));
        }
    }
    Ok(choice.ok_or_else(|| {
        let cands = candidates(backend.name(), &models, &scores, &loaded, vram, &need);
        NoPick::NoneUsable(none_usable(&installed, &cands))
    }))
}

/// When the model server lists far fewer models than it had in the last
/// two weeks: which are missing and what to do. A server started without
/// its usual settings (a bare `ollama serve` instead of the Ollama app,
/// say) looks in another folder for models and sees few or none.
pub fn models_missing(
    known: &[ModelRecord],
    installed: &[crate::backend::ModelEntry],
    now: chrono::DateTime<chrono::Utc>,
) -> Option<String> {
    let recent: Vec<&ModelRecord> = known
        .iter()
        .filter(|m| now - m.last_seen < chrono::Duration::days(14))
        .collect();
    let missing: Vec<&str> = recent
        .iter()
        .filter(|m| !installed.iter().any(|i| i.name == m.name))
        .map(|m| m.name.as_str())
        .collect();
    if missing.len() < 3 || missing.len() * 2 < recent.len() {
        return None;
    }
    let mut names: Vec<&str> = missing.iter().take(5).copied().collect();
    if missing.len() > 5 {
        names.push("…");
    }
    Some(format!(
        "Ollama lists only {} of the {} models it had lately (missing: {}). It was probably started \
         without its usual settings, such as where your models are kept. Quit Ollama from its tray \
         icon and start it again from the Start menu",
        recent.len() - missing.len(),
        recent.len(),
        names.join(", ")
    ))
}

/// Why no installed model could be used, in plain words: each model and
/// what left it out.
pub fn none_usable(installed: &[crate::backend::ModelEntry], cands: &[Candidate]) -> String {
    if cands.is_empty() {
        let names: Vec<&str> = installed.iter().take(6).map(|m| m.name.as_str()).collect();
        return format!(
            "Forge has no details yet for the {} installed model(s) ({})",
            installed.len(),
            names.join(", ")
        );
    }
    let mut out: Vec<String> = cands
        .iter()
        .take(8)
        .map(|c| format!("{}: {}", c.model, c.excluded.as_deref().unwrap_or("usable")))
        .collect();
    if cands.len() > 8 {
        out.push(format!("and {} more", cands.len() - 8));
    }
    out.join("; ")
}

/// The router's pick for one skill on one backend.
#[derive(Debug, Clone, Serialize)]
pub struct SkillPick {
    pub skill: String,
    pub model: Option<String>,
    pub why: String,
    /// The usable models, best first.
    pub ranking: Vec<Candidate>,
}

/// What the router would pick for each skill on a backend, from the
/// installed models (no exploring): the Models page's "best for" table.
pub fn by_skill(
    store: &Store,
    cfg: &RouterConfig,
    backend: &str,
    installed: &[String],
    loaded: &[String],
    vram_mb: Option<u64>,
    context: u32,
) -> Result<Vec<SkillPick>> {
    let models: Vec<ModelRecord> = store
        .list_models(Some(backend))?
        .into_iter()
        .filter(|m| installed.contains(&m.name))
        .collect();
    let all = store.scorecards(None)?;
    let lineup = crate::lineup::load(store)?;
    let never = crate::lineup::never(
        &lineup,
        &crate::reputation::avoided(&crate::reputation::load_avoid(store)?, &models, &all),
        &crate::lineup::on_trial(store)?,
    );
    let mut out = Vec::new();
    for skill in crate::reputation::SKILLS {
        let scores = crate::reputation::scores_for_skill(&all, skill);
        let need = Need {
            key: skill.into(),
            never: never.clone(),
            context,
            ..Default::default()
        };
        let mut pick = rank(cfg, backend, &models, &scores, loaded, vram_mb, &need, 1.0);
        if let Some(c) = pick.as_mut() {
            // Promotions show; turns are by chance, so not here.
            crate::lineup::steer(&lineup, c, None, 1.0);
        }
        out.push(match pick {
            Some(c) => SkillPick {
                skill: skill.into(),
                model: Some(c.model),
                why: c.why,
                ranking: c
                    .ranking
                    .into_iter()
                    .filter(|r| r.excluded.is_none())
                    .collect(),
            },
            None => SkillPick {
                skill: skill.into(),
                model: None,
                why: "no installed model that fits and is not avoided".into(),
                ranking: Vec::new(),
            },
        });
    }
    Ok(out)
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
        // Look a model up when it is new, or when Forge has not yet asked
        // how much memory its context takes (Ollama only says on request).
        let fresh = !known.iter().any(|k| {
            k.name == m.name
                && !k.capabilities.is_empty()
                && (k.kv_per_token.is_some() || !backend.manages_models())
        });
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

    #[test]
    fn a_server_missing_most_models_is_spotted() {
        let now = chrono::Utc::now();
        let known: Vec<ModelRecord> = ["a:1", "b:1", "c:1", "d:1", "nomic-embed-text:latest"]
            .iter()
            .map(|n| ModelRecord {
                last_seen: now,
                ..model(n, 1000, &["tools"])
            })
            .collect();
        let entry = |n: &str| crate::backend::ModelEntry {
            name: n.into(),
            size_bytes: None,
            parameter_size: None,
            quantization: None,
        };
        let why = models_missing(&known, &[entry("nomic-embed-text:latest")], now).unwrap();
        assert!(why.contains("only 1 of the 5"), "{why}");
        assert!(why.contains("tray icon"), "{why}");
        // One model removed is not a broken server.
        let most: Vec<_> = ["a:1", "b:1", "c:1", "nomic-embed-text:latest"]
            .iter()
            .map(|n| entry(n))
            .collect();
        assert!(models_missing(&known, &most, now).is_none());
        // Models not seen for weeks don't count.
        let old: Vec<ModelRecord> = known
            .iter()
            .cloned()
            .map(|m| ModelRecord {
                last_seen: now - chrono::Duration::days(30),
                ..m
            })
            .collect();
        assert!(models_missing(&old, &[entry("nomic-embed-text:latest")], now).is_none());
    }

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
            kv_per_token: None,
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
            checks_run: done,
            reviews_passed: 0,
            reviews_failed: 0,
            graded: 0,
            grade_total: 0.0,
        }
    }

    fn need(key: &str) -> Need {
        Need {
            key: key.into(),
            tools: true,
            ..Default::default()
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
    fn an_epic_lock_keeps_to_its_models() {
        let models = [
            model("small", 5_000, &["tools"]),
            model("mid", 18_000, &["tools"]),
        ];
        let scores = [
            score("small", "code-edit", 10, 4),
            score("mid", "code-edit", 10, 9),
        ];
        let mut n = need("code-edit");
        n.only = vec!["small".into()];
        let c = rank(
            &RouterConfig::default(),
            "main",
            &models,
            &scores,
            &[],
            Some(32 * 1024),
            &n,
            0.99,
        )
        .unwrap();
        assert_eq!(c.model, "small", "{}", c.why);
        let mid = c.ranking.iter().find(|r| r.model == "mid").unwrap();
        assert!(mid.excluded.as_deref().unwrap().contains("locked"));
    }

    #[test]
    fn a_challenger_gets_a_turn_now_and_then() {
        // Only a well-regarded model is tried, and only while it is close.
        let models = [
            model("qwen3:30b", 18_000, &[]),
            model("gpt-oss:20b", 13_000, &[]),
            model("odd:7b", 4_000, &[]),
        ];
        let scores = [score("qwen3:30b", "general", 10, 8)];
        let cfg = RouterConfig::default();
        let pick = |roll, busy| {
            let mut n = need("general");
            n.busy = busy;
            rank(&cfg, "main", &models, &scores, &[], None, &n, roll).unwrap()
        };
        assert_eq!(pick(0.5, false).model, "qwen3:30b");
        let explore = pick(0.05, false);
        assert_eq!(explore.model, "gpt-oss:20b");
        assert!(explore.trying);
        assert!(
            explore.why.contains("trying gpt-oss:20b"),
            "{}",
            explore.why
        );
        // Not while another task is using the PC's GPU.
        assert_eq!(pick(0.05, true).model, "qwen3:30b");
    }

    #[test]
    fn reputation_decides_before_there_are_results_not_what_is_loaded() {
        let models = [
            model("qwen3.6:35b", 22_000, &["tools"]),
            model("qwen3-coder:30b", 18_000, &["tools"]),
            model("gemma3:27b", 17_000, &["completion", "vision"]),
        ];
        let pick = |skill: &str, loaded: &[String]| {
            let mut n = need(skill);
            n.tools = false;
            rank(
                &RouterConfig::default(),
                "main",
                &models,
                &[],
                loaded,
                Some(32 * 1024),
                &n,
                0.99,
            )
            .unwrap()
        };
        // The loaded general model does not win coding: the coder is clearly better.
        let c = pick("coding", &["qwen3.6:35b".to_string()]);
        assert_eq!(c.model, "qwen3-coder:30b", "{}", c.why);
        assert!(c.why.contains("starting estimate"), "{}", c.why);
        assert_eq!(pick("writing", &[]).model, "gemma3:27b");
        assert_eq!(pick("reasoning", &[]).model, "qwen3.6:35b");
    }

    #[test]
    fn models_on_the_avoid_list_are_never_picked() {
        let models = [
            model("qwen3-coder:30b", 18_000, &[]),
            model("llama3.1:8b", 5_000, &[]),
        ];
        let mut n = need("coding");
        n.never = vec![crate::reputation::Avoided {
            model: "qwen3-coder".into(),
            reason: "you added it".into(),
            by: "you".into(),
        }];
        let c = rank(
            &RouterConfig::default(),
            "main",
            &models,
            &[],
            &[],
            None,
            &n,
            0.0,
        )
        .unwrap();
        assert_eq!(c.model, "llama3.1:8b");
        let only = [model("qwen3-coder:30b", 18_000, &[])];
        assert!(rank(
            &RouterConfig::default(),
            "main",
            &only,
            &[],
            &[],
            None,
            &n,
            0.0
        )
        .is_none());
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
