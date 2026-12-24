//! Managing the models on each PC: what is installed and whether it fits
//! the GPU, trying new models overnight on your past tasks, and suggesting
//! which ones to remove.
//!
//! Nothing here removes a model by itself: removal is always your call,
//! from the window or `forge models remove`.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use chrono::{DateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::backend::{Backend, BackendKind, ForgeConfig};
use crate::permissions::{find_profile, GitFreedom, Mode};
use crate::store::{ModelRecord, NewTask, Score, Store, Task, TaskStatus};

/// `[models]` in `forge.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ModelsConfig {
    /// Try new models on a few of your past tasks, overnight.
    pub trials: bool,
    /// When trials may start, as local hours "from-to", e.g. "1-6".
    pub trial_hours: String,
    /// Past tasks each new model is tried on.
    pub trial_tasks: usize,
    /// A model counts as new for this many days after it is installed.
    pub new_for_days: i64,
    /// Suggest removing a model unused for this many days.
    pub unused_days: i64,
    /// Context window, in tokens, a task gets on a local model (capped at
    /// what the model supports). Fit checks count the memory it takes.
    /// With `auto_context` it is the least a task gets.
    pub context: u32,
    /// Give each task the biggest window, up to `max_context`, that still
    /// fits the model and its context in the GPU's memory.
    pub auto_context: bool,
    /// The most `auto_context` gives.
    pub max_context: u32,
}

impl Default for ModelsConfig {
    fn default() -> Self {
        Self {
            trials: true,
            trial_hours: "1-6".into(),
            trial_tasks: 3,
            new_for_days: 14,
            unused_days: 30,
            context: 16_384,
            auto_context: true,
            max_context: 65_536,
        }
    }
}

impl ModelsConfig {
    /// The trial window as (from, to) hours, `to` excluded. Bad text falls
    /// back to 1-6.
    pub fn hours(&self) -> (u32, u32) {
        let parse = || -> Option<(u32, u32)> {
            let (a, b) = self.trial_hours.split_once('-')?;
            let a: u32 = a.trim().parse().ok()?;
            let b: u32 = b.trim().parse().ok()?;
            (a < 24 && b <= 24 && a != b).then_some((a, b))
        };
        parse().unwrap_or((1, 6))
    }

    /// True if `hour` (0-23, local) is inside the trial window. A window
    /// such as "22-5" runs over midnight.
    pub fn in_trial_hours(&self, hour: u32) -> bool {
        let (a, b) = self.hours();
        if a < b {
            hour >= a && hour < b
        } else {
            hour >= a || hour < b
        }
    }
}

/// Whether a model fits the GPU it would run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fit {
    /// Fits with room for its working memory.
    Fits,
    /// Fits, just: long prompts may push part of it into RAM.
    Tight,
    /// Bigger than the GPU, but the GPU and RAM together hold it: part
    /// runs from RAM, slower (much less so for a mixture-of-experts model).
    Spills,
    /// More than the GPU and RAM together: it can't run on this PC.
    TooBig,
    /// The GPU's size or the model's is not known.
    Unknown,
}

/// Room a loaded model needs beyond its file: working memory for a modest
/// context, and the runtime itself.
fn needed_mb(size_mb: u64) -> u64 {
    size_mb + size_mb / 7 + 600
}

/// KV cache bytes per token when a model's details do not say: about what
/// a mid-sized model with grouped attention takes.
pub const KV_GUESS: u64 = 128 * 1024;

/// GPU memory, in MB, a model needs with `ctx` tokens of context: its
/// file, the KV cache for that context, working memory and the runtime.
pub fn needed_mb_ctx(size_mb: u64, kv_per_token: Option<u64>, ctx: u32) -> u64 {
    let kv = kv_per_token.filter(|k| *k > 0).unwrap_or(KV_GUESS);
    size_mb + kv * ctx as u64 / 1_048_576 + size_mb / 20 + 600
}

/// The context a task gets on a model: what you set, capped at what the
/// model supports.
pub fn context_for(wanted: u32, model_max: Option<u64>) -> u32 {
    model_max.map_or(wanted, |m| wanted.min(m.min(u32::MAX as u64) as u32))
}

/// Windows `auto_context` tries, biggest first.
const AUTO_STEPS: [u32; 6] = [131_072, 65_536, 49_152, 32_768, 24_576, 16_384];

/// The biggest context window, at least `floor` and at most `most` (and
/// what the model supports), that fits the model and its context in
/// `vram_mb` with a gigabyte to spare. Unknown sizes get `floor`.
pub fn auto_context(
    size_mb: Option<u64>,
    kv_per_token: Option<u64>,
    model_max: Option<u64>,
    vram_mb: Option<u64>,
    floor: u32,
    most: u32,
) -> u32 {
    let floor = context_for(floor, model_max);
    let (Some(size), Some(vram)) = (size_mb, vram_mb) else {
        return floor;
    };
    AUTO_STEPS
        .iter()
        .copied()
        .filter(|c| *c <= most && *c > floor)
        .map(|c| context_for(c, model_max))
        .find(|c| needed_mb_ctx(size, kv_per_token, *c) + 1024 <= vram)
        .unwrap_or(floor)
        .max(floor)
}

/// RAM left for Windows and your programs when a model spills into RAM.
const RAM_KEEP_MB: u64 = 8 * 1024;

/// The window a model gets with auto_context, counting RAM for a
/// mixture-of-experts model that is bigger than the GPU anyway. Such a
/// model runs partly from RAM at little cost, so held to the floor it would
/// get a window too small for real work (a 35 GB `35b-a3b` model on a
/// 32 GB card got 16k and filled it before it could answer). It gets the
/// biggest window whose cache takes at most a quarter of the GPU and that
/// still fits GPU plus RAM, keeping RAM for Windows and your programs.
#[allow(clippy::too_many_arguments)]
pub fn auto_context_spill(
    moe: bool,
    size_mb: Option<u64>,
    kv_per_token: Option<u64>,
    model_max: Option<u64>,
    vram_mb: Option<u64>,
    ram_mb: Option<u64>,
    floor: u32,
    most: u32,
) -> u32 {
    let ctx = auto_context(size_mb, kv_per_token, model_max, vram_mb, floor, most);
    let (Some(size), Some(vram), Some(ram)) = (size_mb, vram_mb, ram_mb) else {
        return ctx;
    };
    let floor = context_for(floor, model_max);
    // Only a model that does not fit the GPU even at the floor spills.
    if !moe || ctx > floor || needed_mb_ctx(size, kv_per_token, floor) + 1024 <= vram {
        return ctx;
    }
    let kv = kv_per_token.filter(|k| *k > 0).unwrap_or(KV_GUESS);
    let room = vram + ram.saturating_sub(RAM_KEEP_MB);
    AUTO_STEPS
        .iter()
        .copied()
        .filter(|c| *c <= most && *c > floor)
        .map(|c| context_for(c, model_max))
        .find(|c| {
            kv * u64::from(*c) / 1_048_576 <= vram / 4
                && needed_mb_ctx(size, kv_per_token, *c) <= room
        })
        .unwrap_or(ctx)
        .max(ctx)
}

/// Does a model fit a GPU with `vram_mb`, counting `ctx` tokens of context?
/// `ram_mb` is the PC's RAM, when known: a model bigger than the GPU can
/// still run with part of it in RAM, unless even both are too small.
pub fn fit_ctx(
    size_mb: Option<u64>,
    kv_per_token: Option<u64>,
    ctx: u32,
    vram_mb: Option<u64>,
    ram_mb: Option<u64>,
) -> Fit {
    let (Some(size), Some(vram)) = (size_mb, vram_mb) else {
        return Fit::Unknown;
    };
    let need = needed_mb_ctx(size, kv_per_token, ctx);
    if need * 10 <= vram * 9 {
        Fit::Fits
    } else if need <= vram {
        Fit::Tight
    } else if ram_mb.is_some_and(|r| need > vram + r.saturating_sub(RAM_KEEP_MB)) {
        Fit::TooBig
    } else {
        Fit::Spills
    }
}

/// A mixture-of-experts model: only a few of its experts work on each
/// token (the `a3b` in `35b-a3b` is 3 billion active), so the part held
/// in RAM slows it far less than a dense model of the same size.
pub fn is_moe(name: &str, family: Option<&str>) -> bool {
    let n = name.to_ascii_lowercase();
    family.is_some_and(|f| f.to_ascii_lowercase().contains("moe"))
        || n.contains("moe")
        || n.split([':', '-', '_', '/']).any(|w| {
            w.len() > 2
                && w.starts_with('a')
                && w.ends_with('b')
                && w[1..w.len() - 1].parse::<f64>().is_ok()
        })
        || n.contains("mixtral")
}

/// This PC's RAM in MB.
pub fn ram_total_mb() -> Option<u64> {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    Some(sys.total_memory() / 1_048_576).filter(|m| *m > 0)
}

/// Does a model of `size_mb` fit a GPU with `vram_mb`?
pub fn fit(size_mb: Option<u64>, vram_mb: Option<u64>) -> Fit {
    let (Some(size), Some(vram)) = (size_mb, vram_mb) else {
        return Fit::Unknown;
    };
    let need = needed_mb(size);
    if need * 10 <= vram * 9 {
        Fit::Fits
    } else if size + 600 <= vram {
        Fit::Tight
    } else {
        Fit::Spills
    }
}

/// How each installed model has been used: runs and the last one.
#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub runs: i64,
    pub last: Option<DateTime<Utc>>,
}

/// One installed model, for the Models page.
#[derive(Debug, Clone, Serialize)]
pub struct ModelRow {
    pub name: String,
    pub size_mb: Option<u64>,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
    pub context_length: Option<u64>,
    pub capabilities: Vec<String>,
    pub fit: Fit,
    /// A mixture-of-experts model, which runs well partly from RAM.
    pub moe: bool,
    /// The context window the fit was worked out for, in tokens.
    pub fit_ctx: u32,
    /// GPU memory it needs with the usual context, in MB.
    pub needs_mb: Option<u64>,
    pub loaded: bool,
    pub runs: i64,
    pub last_used: Option<DateTime<Utc>>,
    pub installed: Option<DateTime<Utc>>,
    /// Kinds of work this model is the best at on this PC.
    pub leads: Vec<String>,
    /// Share of its runs that finished, with the usual small-sample prior.
    pub score: Option<f64>,
    pub tokens_per_second: Option<f64>,
    /// Runs that ran on the CPU because Ollama couldn't use the graphics
    /// card, kept apart from `runs`' figures as a benchmark.
    pub cpu: Option<crate::store::CpuRuns>,
    /// A model you or a role pinned, or the default: never suggested for removal.
    pub in_use: bool,
    pub trial: Option<Trial>,
    /// Why removing it might be worth it.
    pub remove: Option<String>,
}

/// A new model's trial: its tasks and how they went.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Trial {
    pub batch: String,
    pub tasks: usize,
    pub done: usize,
    pub failed: usize,
    pub waiting: usize,
}

/// One PC's (backend's) models.
#[derive(Debug, Clone, Serialize)]
pub struct BackendModels {
    pub backend: String,
    pub note: Option<String>,
    pub vram_mb: Option<u64>,
    pub reachable: bool,
    pub problem: Option<String>,
    /// Forge can download and remove models here (Ollama).
    pub manages: bool,
    pub models: Vec<ModelRow>,
    /// Space freed by removing every suggested model.
    pub reclaimable_mb: u64,
}

/// The batch name of a model's trial tasks.
pub fn trial_batch(backend: &str, model: &str) -> String {
    let clean: String = format!("{backend}-{model}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    format!("trial-{clean}")
}

/// Models nothing should suggest removing: the default, role models, and
/// any a task waiting to run is pinned to.
pub fn models_in_use(store: &Store, cfg: &ForgeConfig) -> Result<HashSet<String>> {
    let mut keep: HashSet<String> = HashSet::new();
    if let Some(m) = &cfg.default_model {
        keep.insert(m.clone());
    }
    for r in crate::roles::all_roles(&cfg.roles) {
        if let Some(m) = r.model {
            keep.insert(m);
        }
    }
    if let Some(m) = &cfg.memory.tidy_model {
        keep.insert(m.clone());
    }
    for t in store.list_tasks(None)? {
        let open = !matches!(
            t.status,
            TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
        );
        if open {
            if let Some(m) = t.model {
                keep.insert(m);
            }
        }
    }
    Ok(keep)
}

/// The kinds of work each model leads on a backend: the best score among
/// models with at least three runs of that kind.
pub fn leaders(scores: &[Score], backend: &str) -> HashMap<String, Vec<String>> {
    let mut best: HashMap<&str, (&str, f64)> = HashMap::new();
    for s in scores
        .iter()
        .filter(|s| s.backend == backend && s.runs >= 3)
    {
        let v = s.value();
        let e = best.entry(s.key.as_str()).or_insert((s.model.as_str(), v));
        if v > e.1 {
            *e = (s.model.as_str(), v);
        }
    }
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (key, (model, _)) in best {
        out.entry(model.to_string())
            .or_default()
            .push(key.to_string());
    }
    for v in out.values_mut() {
        v.sort();
    }
    out
}

/// Why a model might be worth removing, if it is.
pub fn removal_reason(
    row: &ModelRow,
    others_fit: bool,
    now: DateTime<Utc>,
    cfg: &ModelsConfig,
) -> Option<String> {
    if row.in_use || row.loaded {
        return None;
    }
    if row.trial.as_ref().is_some_and(|t| t.waiting > 0) {
        return None;
    }
    let days = |t: DateTime<Utc>| (now - t).num_days();
    let idle = days(row.last_used.or(row.installed)?);
    if !row.leads.is_empty() {
        return None;
    }
    if row.runs == 0 && idle >= cfg.unused_days {
        return Some(format!(
            "never used in the {idle} days since it was installed"
        ));
    }
    if row.runs > 0 && idle >= cfg.unused_days {
        return Some(format!(
            "not used for {idle} days, and other models do better at everything it has done"
        ));
    }
    if row.fit == Fit::TooBig {
        return Some("too big for this PC's GPU and RAM together, so it can't run".into());
    }
    if row.fit == Fit::Spills && !row.moe && others_fit && row.runs >= 3 {
        return Some(
            "too big for this GPU, so it runs slowly from RAM, and other models lead".into(),
        );
    }
    None
}

/// Runs and last use of every model, by backend.
pub fn usage(store: &Store) -> Result<HashMap<(String, String), Usage>> {
    let mut out: HashMap<(String, String), Usage> = HashMap::new();
    for r in store.list_runs(None)? {
        let u = out
            .entry((r.backend.clone().unwrap_or_default(), r.model.clone()))
            .or_default();
        u.runs += 1;
        if u.last.is_none_or(|l| r.started_at > l) {
            u.last = Some(r.started_at);
        }
    }
    Ok(out)
}

/// Trials, by batch name.
pub fn trials(store: &Store) -> Result<HashMap<String, Trial>> {
    let mut out: HashMap<String, Trial> = HashMap::new();
    for t in store.list_tasks(None)? {
        let Some(batch) = t.batch.filter(|b| b.starts_with("trial-")) else {
            continue;
        };
        let e = out.entry(batch.clone()).or_insert_with(|| Trial {
            batch,
            ..Default::default()
        });
        e.tasks += 1;
        match t.status {
            TaskStatus::Done => e.done += 1,
            TaskStatus::Failed | TaskStatus::Cancelled => e.failed += 1,
            _ => e.waiting += 1,
        }
    }
    Ok(out)
}

/// What one PC's model server said, gathered before anything is read
/// from or written to the database.
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub backend: String,
    pub note: Option<String>,
    pub vram_mb: Option<u64>,
    /// The PC's RAM, for a backend on this PC.
    pub ram_mb: Option<u64>,
    pub manages: bool,
    pub problem: Option<String>,
    pub installed: Vec<crate::backend::ModelEntry>,
    pub loaded: HashSet<String>,
    /// Details of models the registry does not know yet.
    pub facts: HashMap<String, crate::ollama::ModelFacts>,
}

/// Ask every local or network backend what it has installed and loaded.
pub async fn probe(cfg: &ForgeConfig, known: &[ModelRecord]) -> Vec<Live> {
    let mut out = Vec::new();
    for bc in &cfg.backends {
        if bc.kind == BackendKind::Human || bc.cloud {
            continue;
        }
        let mut live = Live {
            backend: bc.name.clone(),
            note: bc.note.clone(),
            ..Default::default()
        };
        let backend = match Backend::connect(bc) {
            Ok(b) => b,
            Err(e) => {
                live.problem = Some(format!("{e:#}"));
                out.push(live);
                continue;
            }
        };
        live.manages = backend.manages_models();
        live.vram_mb = crate::router::vram_mb(&backend);
        live.ram_mb = bc
            .ram_gb
            .map(|g| (g * 1024.0) as u64)
            .or_else(|| bc.is_local().then(ram_total_mb).flatten());
        match backend.list_models().await {
            Ok(m) => live.installed = m,
            Err(e) => {
                live.problem = Some(format!("{e:#}"));
                out.push(live);
                continue;
            }
        }
        live.loaded = backend
            .loaded_models()
            .await
            .ok()
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.name)
            .collect();
        for m in &live.installed {
            let seen = known
                .iter()
                .any(|r| r.backend == bc.name && r.name == m.name && !r.capabilities.is_empty());
            if !seen {
                if let Ok(Some(f)) = backend.model_facts(&m.name).await {
                    live.facts.insert(m.name.clone(), f);
                }
            }
        }
        out.push(live);
    }
    out
}

/// Every backend's installed models, with fit, use, scores and suggestions.
/// Models seen for the first time are added to the registry.
pub fn assemble(store: &Store, cfg: &ForgeConfig, lives: &[Live]) -> Result<Vec<BackendModels>> {
    for live in lives {
        for m in &live.installed {
            let facts = live.facts.get(&m.name);
            let new = !store
                .list_models(Some(&live.backend))?
                .iter()
                .any(|r| r.name == m.name);
            if new || facts.is_some() {
                store.upsert_model(
                    &live.backend,
                    &m.name,
                    m.size_bytes.map(|b| b / 1_048_576),
                    facts,
                )?;
            }
        }
    }
    let scores = store.scorecards(None)?;
    let cpu_runs = store.cpu_runs()?;
    let used = usage(store)?;
    let keep = models_in_use(store, cfg)?;
    let trials = trials(store)?;
    let registry = store.list_models(None)?;
    let small = crate::tuning::small_windows(store)?;
    let now = Utc::now();
    let mut out = Vec::new();
    for live in lives {
        let mut entry = BackendModels {
            backend: live.backend.clone(),
            note: live.note.clone(),
            vram_mb: live.vram_mb,
            reachable: live.problem.is_none(),
            problem: live.problem.clone(),
            manages: live.manages,
            models: Vec::new(),
            reclaimable_mb: 0,
        };
        let leads = leaders(&scores, &live.backend);
        let mut rows: Vec<ModelRow> = live
            .installed
            .iter()
            .map(|m| {
                let rec: Option<&ModelRecord> = registry
                    .iter()
                    .find(|r| r.backend == live.backend && r.name == m.name);
                let size_mb = m
                    .size_bytes
                    .map(|b| b / 1_048_576)
                    .or(rec.and_then(|r| r.size_mb));
                let u = used
                    .get(&(live.backend.clone(), m.name.clone()))
                    .cloned()
                    .unwrap_or_default();
                let mine: Vec<&Score> = scores
                    .iter()
                    .filter(|s| s.backend == live.backend && s.model == m.name)
                    .collect();
                let runs: i64 = mine.iter().map(|s| s.runs).sum();
                // The window a task really gets on this model: Forge sizes
                // it to the GPU when auto_context is on.
                let kv = rec.and_then(|r| r.kv_per_token);
                let max = rec.and_then(|r| r.context_length);
                let ctx = if cfg.models.auto_context {
                    auto_context_spill(
                        is_moe(&m.name, rec.and_then(|r| r.family.as_deref())),
                        size_mb,
                        kv,
                        max,
                        live.vram_mb,
                        live.ram_mb,
                        cfg.models.context,
                        cfg.models.max_context,
                    )
                } else {
                    context_for(cfg.models.context, max)
                };
                // Small-window mode: held to a smaller window, it may fit.
                let ctx = small.get(&m.name).map_or(ctx, |c| ctx.min(*c));
                let done: i64 = mine.iter().map(|s| s.done).sum();
                let speeds: Vec<f64> = mine.iter().filter_map(|s| s.tokens_per_second).collect();
                ModelRow {
                    name: m.name.clone(),
                    size_mb,
                    parameter_size: m
                        .parameter_size
                        .clone()
                        .or(rec.and_then(|r| r.parameter_size.clone())),
                    quantization: m
                        .quantization
                        .clone()
                        .or(rec.and_then(|r| r.quantization.clone())),
                    context_length: rec.and_then(|r| r.context_length),
                    capabilities: rec.map(|r| r.capabilities.clone()).unwrap_or_default(),
                    fit: fit_ctx(size_mb, kv, ctx, live.vram_mb, live.ram_mb),
                    moe: is_moe(&m.name, rec.and_then(|r| r.family.as_deref())),
                    fit_ctx: ctx,
                    needs_mb: size_mb.map(|s| needed_mb_ctx(s, kv, ctx)),
                    loaded: live.loaded.contains(&m.name),
                    runs: u.runs,
                    last_used: u.last,
                    installed: rec.map(|r| r.first_seen),
                    leads: leads.get(&m.name).cloned().unwrap_or_default(),
                    score: (runs > 0).then_some((done as f64 + 1.0) / (runs as f64 + 2.0)),
                    tokens_per_second: (!speeds.is_empty())
                        .then(|| speeds.iter().sum::<f64>() / speeds.len() as f64),
                    cpu: cpu_runs
                        .iter()
                        .find(|c| c.backend == live.backend && c.model == m.name)
                        .cloned(),
                    in_use: keep.contains(&m.name),
                    trial: trials.get(&trial_batch(&live.backend, &m.name)).cloned(),
                    remove: None,
                }
            })
            .collect();
        let any_fit = rows.iter().any(|r| r.fit == Fit::Fits);
        for r in &mut rows {
            r.remove = removal_reason(r, any_fit, now, &cfg.models);
        }
        rows.sort_by(|a, b| {
            b.leads
                .len()
                .cmp(&a.leads.len())
                .then(b.runs.cmp(&a.runs))
                .then(a.name.cmp(&b.name))
        });
        entry.reclaimable_mb = rows
            .iter()
            .filter(|r| r.remove.is_some())
            .filter_map(|r| r.size_mb)
            .sum();
        entry.models = rows;
        out.push(entry);
    }
    Ok(out)
}

/// `probe` then `assemble`, opening the database only around the parts
/// that need it.
pub async fn overview(db: &std::path::Path, cfg: &ForgeConfig) -> Result<Vec<BackendModels>> {
    let known = Store::open(db)?.list_models(None)?;
    let lives = probe(cfg, &known).await;
    assemble(&Store::open(db)?, cfg, &lives)
}

/// Can this finished task be run again without changing anything you rely
/// on? Not yours to do, and its profile cannot merge, push, act on the web
/// or use cloud models.
pub fn safe_to_rerun(cfg: &ForgeConfig, t: &Task) -> bool {
    let env_profile = t
        .profile
        .clone()
        .or_else(|| {
            t.role.as_ref().and_then(|r| {
                crate::roles::all_roles(&cfg.roles)
                    .into_iter()
                    .find(|x| &x.name == r)
                    .map(|x| x.profile)
            })
        })
        .or(cfg.default_profile.clone())
        .unwrap_or_else(|| "chat".into());
    let Ok(p) = find_profile(&cfg.profiles, &env_profile) else {
        return false;
    };
    if p.git_freedom > GitFreedom::Branch || p.act != Mode::Off || p.cloud != Mode::Off {
        return false;
    }
    if t.role.as_deref() == Some("you") {
        return false;
    }
    true
}

/// Past tasks that are safe to repeat with another model: finished, not
/// already a trial or bake-off, not yours to do, and with a profile that
/// cannot merge, push or act on the web, so a repeat changes nothing you
/// rely on (code work stays on the trial task's own branch).
pub fn trial_candidates(
    store: &Store,
    cfg: &ForgeConfig,
    backend: &str,
    n: usize,
) -> Result<Vec<Task>> {
    let mut seen_titles = HashSet::new();
    let mut out = Vec::new();
    for t in store.list_tasks(None)? {
        if out.len() >= n {
            break;
        }
        if t.status != TaskStatus::Done || t.batch.is_some() || t.epic_id.is_some() {
            continue;
        }
        if let Some(b) = &t.backend {
            if b != backend {
                continue;
            }
        }
        if !safe_to_rerun(cfg, &t) {
            continue;
        }
        if seen_titles.insert(t.title.clone()) {
            out.push(t);
        }
    }
    Ok(out)
}

/// Queue a trial of `model` on `backend`: a few past tasks, run again with
/// it pinned. Returns how many were queued.
pub fn queue_trial(store: &Store, cfg: &ForgeConfig, backend: &str, model: &str) -> Result<usize> {
    let batch = trial_batch(backend, model);
    let tasks = trial_candidates(store, cfg, backend, cfg.models.trial_tasks.max(1))?;
    for t in &tasks {
        store.add_task(&NewTask {
            project: t.project.clone(),
            title: format!("[trial] {}", t.title),
            spec: t.spec.clone(),
            kind: Some(t.kind.clone()),
            model: Some(model.to_string()),
            backend: Some(backend.to_string()),
            profile: t.profile.clone(),
            reviewer: t.reviewer.clone().filter(|r| r != model),
            role: t.role.clone(),
            batch: Some(batch.clone()),
            queued: true,
            ..Default::default()
        })?;
    }
    Ok(tasks.len())
}

/// The new models that should be tried now: installed within
/// `new_for_days`, never tried, with almost no runs, able to chat, and not
/// too big for the GPU. At most one, so a night's trials stay small.
pub fn due_trial(
    rows: &[ModelRow],
    tried: &HashSet<String>,
    backend: &str,
    now: DateTime<Utc>,
    cfg: &ModelsConfig,
) -> Option<String> {
    rows.iter()
        .filter(|r| {
            r.installed
                .is_some_and(|t| (now - t).num_days() < cfg.new_for_days)
        })
        .filter(|r| r.runs < 3)
        .filter(|r| !tried.contains(&trial_batch(backend, &r.name)))
        .filter(|r| r.fit != Fit::Spills)
        .filter(|r| r.capabilities.is_empty() || r.capabilities.iter().any(|c| c == "completion"))
        .map(|r| r.name.clone())
        .next()
}

/// Start overnight trials that are due: inside the trial hours, one new
/// model per backend at most, and only when no trial is still running.
/// Returns the (backend, model) pairs queued.
pub async fn queue_due_trials(
    db: &std::path::Path,
    cfg: &ForgeConfig,
) -> Result<Vec<(String, String)>> {
    if !cfg.models.trials {
        return Ok(Vec::new());
    }
    let zone = crate::everyday::local_zone(cfg.timezone.as_deref());
    let hour = Utc::now().with_timezone(&zone).hour();
    if !cfg.models.in_trial_hours(hour) {
        return Ok(Vec::new());
    }
    {
        let store = Store::open(db)?;
        if trials(&store)?.values().any(|t| t.waiting > 0) {
            return Ok(Vec::new());
        }
    }
    let list = overview(db, cfg).await?;
    let store = Store::open(db)?;
    let tried: HashSet<String> = trials(&store)?.into_keys().collect();
    let now = Utc::now();
    let mut queued = Vec::new();
    for b in list.iter().filter(|b| b.reachable) {
        if let Some(model) = due_trial(&b.models, &tried, &b.backend, now, &cfg.models) {
            if queue_trial(&store, cfg, &b.backend, &model)? > 0 {
                queued.push((b.backend.clone(), model));
            }
        }
    }
    Ok(queued)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str) -> ModelRow {
        ModelRow {
            name: name.into(),
            size_mb: Some(10_000),
            parameter_size: None,
            quantization: None,
            context_length: None,
            capabilities: vec!["completion".into(), "tools".into()],
            fit: Fit::Fits,
            moe: false,
            fit_ctx: 16_384,
            needs_mb: None,
            loaded: false,
            runs: 0,
            last_used: None,
            installed: None,
            leads: Vec::new(),
            score: None,
            tokens_per_second: None,
            cpu: None,
            in_use: false,
            trial: None,
            remove: None,
        }
    }

    #[test]
    fn models_fit_the_gpu_or_spill() {
        // A 20 GB model on a 32 GB 5090 fits; on an 8 GB 2080 it spills.
        // Context counts: a 21 GB model fits a 32 GB GPU at 16k, not at 128k.
        let kv = Some(98_304);
        assert_eq!(
            fit_ctx(Some(21_700), kv, 16_384, Some(32_768), None),
            Fit::Fits
        );
        assert_eq!(
            fit_ctx(Some(21_700), kv, 131_072, Some(32_768), None),
            Fit::Spills
        );
        // Bigger than the 5090 but within it and 94 GB of RAM: runs, slower.
        assert_eq!(
            fit_ctx(
                Some(35_226),
                Some(98_304),
                16_384,
                Some(32_607),
                Some(96_000)
            ),
            Fit::Spills
        );
        // More than both: it can't run.
        assert_eq!(
            fit_ctx(Some(140_000), kv, 16_384, Some(32_607), Some(96_000)),
            Fit::TooBig
        );
        assert!(is_moe("qwen4:35b-a3b", None) && is_moe("x", Some("qwen3moe")));
        assert!(!is_moe("gemma4:31b", Some("gemma4")) && !is_moe("llama3:70b", None));
        // Gemma-style sliding windows: only 1 layer in 6 grows with the
        // context, so 64k fits a 19 GB model where counting every layer
        // said it needed 50 GB.
        let gemma = serde_json::json!({
            "gemma4.block_count": 60, "gemma4.attention.head_count": 32,
            "gemma4.attention.head_count_kv": 16, "gemma4.embedding_length": 5376,
            "gemma4.attention.key_length": 512, "gemma4.attention.value_length": 512,
            "gemma4.attention.sliding_window": 1024
        });
        let g = crate::ollama::kv_bytes_per_token(&gemma);
        assert_eq!(g, Some(10 * 16 * 1024 * 2));
        assert_eq!(
            fit_ctx(Some(19_456), g, 16_384, Some(32_607), None),
            Fit::Fits
        );
        let pattern = serde_json::json!({
            "m.block_count": 4, "m.attention.head_count": 8, "m.attention.head_count_kv": [2, 2, 4, 4],
            "m.embedding_length": 1024, "m.attention.key_length": 128,
            "m.attention.sliding_window": 512, "m.attention.sliding_window_pattern": [true, false, true, false]
        });
        assert_eq!(
            crate::ollama::kv_bytes_per_token(&pattern),
            Some((2 + 4) * 256 * 2)
        );
        assert_eq!(context_for(16_384, Some(8_192)), 8_192);
        assert_eq!(context_for(16_384, None), 16_384);
        // A 19 GB model on a 32 GB card gets 64k; a 20 GB dense model with a
        // big cache gets less; a 2080 keeps the floor.
        assert_eq!(
            auto_context(
                Some(19_000),
                None,
                Some(262_144),
                Some(32_607),
                16_384,
                65_536
            ),
            65_536
        );
        assert_eq!(
            auto_context(
                Some(20_000),
                Some(256 * 1024),
                Some(40_960),
                Some(32_607),
                16_384,
                65_536
            ),
            32_768
        );
        assert_eq!(
            auto_context(Some(5_000), None, None, Some(8_192), 16_384, 65_536),
            16_384
        );
        assert_eq!(
            auto_context(None, None, None, Some(32_607), 16_384, 65_536),
            16_384
        );
        assert_eq!(
            auto_context(Some(5_000), None, Some(8_192), Some(32_607), 16_384, 65_536),
            8_192
        );
        // A 35 GB mixture-of-experts model on a 32 GB card spills into RAM
        // anyway: it gets 64k, not the 16k floor. A dense one keeps the
        // floor, and so does a PC without the RAM for it.
        let qwen = |moe, ram| {
            auto_context_spill(
                moe,
                Some(35_267),
                Some(83_968),
                Some(1_048_576),
                Some(32_607),
                ram,
                16_384,
                65_536,
            )
        };
        assert_eq!(qwen(true, Some(96_000)), 65_536);
        assert_eq!(qwen(false, Some(96_000)), 16_384);
        assert_eq!(qwen(true, Some(8_000)), 16_384);
        assert_eq!(qwen(true, None), 16_384);
        // A model that fits is sized to the GPU as before.
        assert_eq!(
            auto_context_spill(
                true,
                Some(19_000),
                None,
                Some(262_144),
                Some(32_607),
                Some(96_000),
                16_384,
                65_536
            ),
            65_536
        );
        let info = serde_json::json!({
            "qwen3moe.block_count": 48, "qwen3moe.attention.head_count": 32,
            "qwen3moe.attention.head_count_kv": 4, "qwen3moe.embedding_length": 2048,
            "qwen3moe.attention.key_length": 128, "qwen3moe.attention.value_length": 128
        });
        assert_eq!(
            crate::ollama::kv_bytes_per_token(&info),
            Some(48 * 4 * 256 * 2)
        );
        assert_eq!(
            crate::ollama::kv_bytes_per_token(&serde_json::json!({})),
            None
        );
        assert_eq!(fit(Some(20_000), Some(32_768)), Fit::Fits);
        assert_eq!(fit(Some(20_000), Some(8_192)), Fit::Spills);
        assert_eq!(fit(Some(28_000), Some(32_768)), Fit::Tight);
        assert_eq!(fit(Some(5_000), None), Fit::Unknown);
    }

    #[test]
    fn trial_hours_can_run_over_midnight() {
        let mut c = ModelsConfig::default();
        assert!(c.in_trial_hours(3) && !c.in_trial_hours(6) && !c.in_trial_hours(0));
        c.trial_hours = "22-5".into();
        assert!(c.in_trial_hours(23) && c.in_trial_hours(2) && !c.in_trial_hours(12));
        c.trial_hours = "nonsense".into();
        assert_eq!(c.hours(), (1, 6));
    }

    #[test]
    fn idle_models_that_lead_nothing_are_suggested_for_removal() {
        let now = Utc::now();
        let cfg = ModelsConfig::default();
        let mut r = row("old");
        r.installed = Some(now - chrono::Duration::days(60));
        assert!(removal_reason(&r, true, now, &cfg)
            .unwrap()
            .contains("never used"));
        r.runs = 5;
        r.last_used = Some(now - chrono::Duration::days(40));
        assert!(removal_reason(&r, true, now, &cfg)
            .unwrap()
            .contains("40 days"));
        // A leader, the default model, or a recent one is kept.
        r.leads = vec!["coder".into()];
        assert!(removal_reason(&r, true, now, &cfg).is_none());
        r.leads.clear();
        r.in_use = true;
        assert!(removal_reason(&r, true, now, &cfg).is_none());
        r.in_use = false;
        r.last_used = Some(now - chrono::Duration::days(2));
        assert!(removal_reason(&r, true, now, &cfg).is_none());
        // Too big for the GPU and beaten.
        r.fit = Fit::Spills;
        assert!(removal_reason(&r, true, now, &cfg)
            .unwrap()
            .contains("too big"));
    }

    #[test]
    fn one_new_untried_model_is_picked_for_a_trial() {
        let now = Utc::now();
        let cfg = ModelsConfig::default();
        let mut old = row("old");
        old.installed = Some(now - chrono::Duration::days(90));
        let mut big = row("big");
        big.installed = Some(now - chrono::Duration::days(1));
        big.fit = Fit::Spills;
        let mut embed = row("embed");
        embed.installed = Some(now - chrono::Duration::days(1));
        embed.capabilities = vec!["embedding".into()];
        let mut new = row("new:7b");
        new.installed = Some(now - chrono::Duration::days(1));
        let rows = vec![old, big, embed, new];
        let mut tried = HashSet::new();
        assert_eq!(
            due_trial(&rows, &tried, "main", now, &cfg).as_deref(),
            Some("new:7b")
        );
        tried.insert(trial_batch("main", "new:7b"));
        assert_eq!(due_trial(&rows, &tried, "main", now, &cfg), None);
    }

    #[test]
    fn leaders_need_three_runs() {
        let s = |model: &str, runs, done| Score {
            backend: "main".into(),
            model: model.into(),
            key: "coder".into(),
            runs,
            done,
            handed_back: 0,
            failed: runs - done,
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
        let l = leaders(&[s("a", 10, 9), s("b", 2, 2), s("c", 10, 5)], "main");
        assert_eq!(l.get("a"), Some(&vec!["coder".to_string()]));
        assert!(!l.contains_key("b"));
    }
}
