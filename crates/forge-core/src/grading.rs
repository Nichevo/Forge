//! Answer scores. A review model reads a task and one run's answer and
//! scores it out of 10 on a few points (correct, complete, followed the
//! instructions, clear), with a short reason, so model trials, bake-offs and
//! prompt A/B tests say how good the answers were, not only whether the
//! task finished.
//!
//! The review model can be local or a cloud model. A model never scores
//! its own answer, cloud scoring stops at the monthly `[cloud]` cap, and a
//! score never changes a task's outcome. Settings live in the database
//! (Settings > Scoring answers in the window).

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::backend::{Backend, BackendKind, ForgeConfig};
use crate::chat::{ChatMessage, ChatOptions};
use crate::secrets::Secrets;
use crate::store::{Grade, NewGrade, Note, Run, RunStatus, Store, Task};

/// The settings key.
pub const SETTING: &str = "grading";
/// Runs you asked to have scored (Score past answers), waiting their turn.
const QUEUE: &str = "grading_queue";
/// How far back automatic scoring looks, so turning it on does not score
/// months of old work.
const AUTO_DAYS: i64 = 3;
/// Scored answers a model needs before it gets a badge.
pub const BADGE_MIN: usize = 5;

/// One point answers are scored on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Criterion {
    pub name: String,
    /// What it means, for the review model.
    #[serde(default)]
    pub about: String,
    /// How much it counts towards the overall score.
    #[serde(default = "one")]
    pub weight: f64,
}

fn one() -> f64 {
    1.0
}

pub fn default_criteria() -> Vec<Criterion> {
    let c = |name: &str, about: &str, weight: f64| Criterion {
        name: name.into(),
        about: about.into(),
        weight,
    };
    vec![
        c(
            "Correct",
            "Facts, sums and code are right. Nothing is made up.",
            3.0,
        ),
        c("Complete", "Covers every part of the ask.", 2.0),
        c(
            "Followed instructions",
            "Kept to the format, limits and corrections the person gave.",
            2.0,
        ),
        c(
            "Clear",
            "Easy to read and act on; says what it assumed.",
            1.0,
        ),
    ]
}

/// Settings > Scoring answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GradingSettings {
    /// The review model and where it runs. Unset: nothing is scored.
    pub backend: Option<String>,
    pub model: Option<String>,
    /// Used when the first choice wrote the answer itself, or the cloud cap
    /// is reached.
    pub second_backend: Option<String>,
    pub second_model: Option<String>,
    /// Score these automatically.
    pub trials: bool,
    pub ab_tests: bool,
    pub try_forge: bool,
    pub everything: bool,
    pub criteria: Vec<Criterion>,
}

impl Default for GradingSettings {
    fn default() -> Self {
        Self {
            backend: None,
            model: None,
            second_backend: None,
            second_model: None,
            trials: true,
            ab_tests: true,
            try_forge: true,
            everything: false,
            criteria: default_criteria(),
        }
    }
}

impl GradingSettings {
    /// A review model is chosen.
    pub fn on(&self) -> bool {
        self.model.as_deref().is_some_and(|m| !m.trim().is_empty())
    }
}

pub fn load(store: &Store) -> Result<GradingSettings> {
    Ok(store
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Check and save the settings.
pub fn save(store: &Store, cfg: &ForgeConfig, s: &GradingSettings) -> Result<GradingSettings> {
    let mut s = s.clone();
    let tidy = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(String::from)
    };
    s.backend = tidy(&s.backend);
    s.model = tidy(&s.model);
    s.second_backend = tidy(&s.second_backend);
    s.second_model = tidy(&s.second_model);
    for b in [&s.backend, &s.second_backend].into_iter().flatten() {
        match cfg.find(b) {
            None => bail!("there is no backend called '{b}'"),
            Some(bc) if bc.kind == BackendKind::Human => {
                bail!("'{b}' is a person, not a model; pick a model to score answers")
            }
            _ => {}
        }
    }
    if s.criteria.is_empty() {
        s.criteria = default_criteria();
    }
    if s.criteria.len() > 8 {
        bail!("keep it to 8 points or fewer, so the review model can weigh them all");
    }
    let mut names = HashSet::new();
    for c in &mut s.criteria {
        c.name = c.name.trim().to_string();
        c.about = c.about.trim().to_string();
        if c.name.is_empty() {
            bail!("every point needs a name");
        }
        if !names.insert(c.name.to_lowercase()) {
            bail!("'{}' is listed twice", c.name);
        }
        if !(c.weight > 0.0 && c.weight <= 10.0) {
            bail!(
                "the weight of '{}' must be more than 0 and at most 10",
                c.name
            );
        }
    }
    store.set_setting(SETTING, &serde_json::to_value(&s)?)?;
    Ok(s)
}

/// A score on one point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub score: f64,
}

/// The messages for the review model.
#[allow(clippy::too_many_arguments)]
pub fn messages(
    task: &Task,
    notes: &[Note],
    answer: &str,
    changes: Option<&str>,
    checks: (Option<bool>, Option<bool>),
    criteria: &[Criterion],
    prompt: &str,
) -> Vec<ChatMessage> {
    messages_for(
        &task.title,
        &task.spec,
        notes,
        answer,
        changes,
        checks,
        criteria,
        prompt,
    )
}

/// [`messages`] from a task's title and spec.
#[allow(clippy::too_many_arguments)]
pub fn messages_for(
    title: &str,
    spec: &str,
    notes: &[Note],
    answer: &str,
    changes: Option<&str>,
    checks: (Option<bool>, Option<bool>),
    criteria: &[Criterion],
    prompt: &str,
) -> Vec<ChatMessage> {
    let title = strip_test_prefix(title);
    let mut user = format!("## Task\n{}\n\n{}\n", title.trim(), spec.trim());
    let said: Vec<&Note> = notes
        .iter()
        .filter(|n| n.author == "you")
        .filter(|n| matches!(n.kind.as_str(), "correction" | "answer" | "message"))
        .collect();
    if !said.is_empty() {
        user.push_str("\n## Notes from the person\n");
        for n in said {
            user.push_str(&format!("- ({}) {}\n", n.kind, n.body.trim()));
        }
    }
    user.push_str(&format!(
        "\n## Answer\n{}\n",
        crate::tools::truncate_middle(answer.trim(), 16_000)
    ));
    if let Some(c) = changes.filter(|c| !c.trim().is_empty()) {
        user.push_str(&format!(
            "\n## File changes\n{}\n",
            crate::tools::truncate_middle(c.trim(), 16_000)
        ));
    }
    match checks.0 {
        Some(true) => user.push_str("\nThe project's check (build and tests) passed.\n"),
        Some(false) => user.push_str("\nThe project's check (build and tests) FAILED.\n"),
        None => {}
    }
    user.push_str("\n## Points to score, each 0 to 10\n");
    for c in criteria {
        if c.about.is_empty() {
            user.push_str(&format!("- {}\n", c.name));
        } else {
            user.push_str(&format!("- {}: {}\n", c.name, c.about));
        }
    }
    vec![ChatMessage::system(prompt), ChatMessage::user(user)]
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    scores: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    reason: String,
}

/// Read the review model's reply: a score for each point (matched without
/// regard to case), clamped to 0..10, and the reason. Points it left out
/// are left out of the overall score; a reply that scores none is an error.
pub fn parse(reply: &str, criteria: &[Criterion]) -> Result<(Vec<Part>, String)> {
    let (Some(s), Some(e)) = (reply.find('{'), reply.rfind('}')) else {
        bail!("the review model did not reply with JSON: {}", short(reply));
    };
    let raw: Raw = serde_json::from_str(&reply[s..=e]).map_err(|err| {
        anyhow!(
            "the review model's JSON could not be read ({err}): {}",
            short(reply)
        )
    })?;
    let wanted = |name: &str| name.trim().to_lowercase().replace(['_', '-'], " ");
    let mut parts = Vec::new();
    for c in criteria {
        let found = raw
            .scores
            .iter()
            .find(|(k, _)| wanted(k) == wanted(&c.name))
            .and_then(|(_, v)| match v {
                serde_json::Value::Number(n) => n.as_f64(),
                serde_json::Value::String(s) => s.trim().split('/').next()?.trim().parse().ok(),
                _ => None,
            });
        if let Some(score) = found.filter(|s| s.is_finite()) {
            parts.push(Part {
                name: c.name.clone(),
                score: score.clamp(0.0, 10.0),
            });
        }
    }
    if parts.is_empty() {
        bail!(
            "the review model gave no score for any of the points: {}",
            short(reply)
        );
    }
    let reason: String = raw.reason.trim().chars().take(600).collect();
    Ok((parts, reason))
}

fn short(text: &str) -> String {
    let t = text.trim();
    if t.chars().count() > 300 {
        format!("{}…", t.chars().take(300).collect::<String>())
    } else {
        t.to_string()
    }
}

/// The overall score: the weighted average of the parts, to one decimal.
pub fn overall(parts: &[Part], criteria: &[Criterion]) -> f64 {
    let mut total = 0.0;
    let mut weights = 0.0;
    for p in parts {
        let w = criteria
            .iter()
            .find(|c| c.name == p.name)
            .map(|c| c.weight)
            .unwrap_or(1.0);
        total += p.score * w;
        weights += w;
    }
    if weights <= 0.0 {
        return 0.0;
    }
    (total / weights * 10.0).round() / 10.0
}

/// The review model chosen for one answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Judge {
    pub backend: String,
    pub model: String,
    pub cloud: bool,
}

fn same_model(a: &str, b: &str) -> bool {
    let norm = |m: &str| {
        let m = m.trim().to_lowercase();
        m.strip_suffix(":latest").map(String::from).unwrap_or(m)
    };
    norm(a) == norm(b)
}

/// Pick the review model for an answer written by `author`: `wanted`, else
/// the first choice, else the second. A model never scores its own answer,
/// and a cloud model is skipped once this month's cloud spend reaches its
/// cap or when Forge does not know its price.
pub fn pick_judge(
    cfg: &ForgeConfig,
    s: &GradingSettings,
    store: &Store,
    author: &str,
    wanted: Option<(&str, &str)>,
) -> Result<Judge, String> {
    let default_backend = cfg.pick(None).ok().map(|b| b.name.clone());
    let choices: Vec<(Option<String>, String)> = match wanted {
        Some((b, m)) => vec![(Some(b.to_string()), m.to_string())],
        None => [
            (s.backend.clone(), s.model.clone()),
            (s.second_backend.clone(), s.second_model.clone()),
        ]
        .into_iter()
        .filter_map(|(b, m)| m.filter(|m| !m.trim().is_empty()).map(|m| (b, m)))
        .collect(),
    };
    if choices.is_empty() {
        return Err(
            "no review model is chosen yet: pick one under Settings > Scoring answers".into(),
        );
    }
    let mut why = Vec::new();
    for (backend, model) in choices {
        let Some(name) = backend.or_else(|| default_backend.clone()) else {
            why.push("no backend is set up".to_string());
            continue;
        };
        let Some(bc) = cfg.find(&name) else {
            why.push(format!("there is no backend called '{name}'"));
            continue;
        };
        if bc.kind == BackendKind::Human {
            why.push(format!("'{name}' is a person, not a model"));
            continue;
        }
        if same_model(&model, author) {
            why.push(format!(
                "{model} wrote this answer, and a model never scores its own work"
            ));
            continue;
        }
        // A look-alike scores its twin too kindly. Only for the settings'
        // choices: a review model you pick for one answer is used as asked.
        if wanted.is_none() {
            if let Ok(Some(twin)) = crate::variety::too_alike(store, author, &model) {
                why.push(twin);
                continue;
            }
            // On the avoid list, or too kind when tested on bad answers.
            if let Ok(Some(no)) = crate::judge::barred(store, &name, &model) {
                why.push(no);
                continue;
            }
        }
        if bc.cloud {
            if cfg.cloud.price(&model).is_none() {
                why.push(format!(
                    "Forge does not know what {model} costs, so it will not use it; add it under [cloud] prices"
                ));
                continue;
            }
            let month = store
                .spend_since(crate::cloud::month_start(Utc::now()))
                .map_err(|e| format!("{e:#}"))?;
            if month >= cfg.cloud.monthly_usd {
                why.push(format!(
                    "this month's cloud spend (${month:.2}) has reached its cap of ${:.2}",
                    cfg.cloud.monthly_usd
                ));
                continue;
            }
        }
        return Ok(Judge {
            backend: name,
            model,
            cloud: bc.cloud,
        });
    }
    // Both choices are near twins of the author: the best-scoring local
    // model far from it on the variety map, if there is one.
    if wanted.is_none() {
        if let (Some(model), Some(name)) = (
            crate::variety::far_judge(store, author).ok().flatten(),
            default_backend,
        ) {
            if cfg
                .find(&name)
                .is_some_and(|b| !b.cloud && b.kind != BackendKind::Human)
                && !matches!(crate::judge::barred(store, &name, &model), Ok(Some(_)))
            {
                return Ok(Judge {
                    backend: name,
                    model,
                    cloud: false,
                });
            }
        }
    }
    Err(why.join("; "))
}

/// Titles of re-runs carry a marker; scoring and matching ignore it.
pub fn strip_test_prefix(title: &str) -> &str {
    let t = title.trim_start();
    for p in [
        "[trial] ",
        "[bake-off] ",
        "[replay] ",
        crate::minds::MARKS[0],
        crate::minds::MARKS[1],
    ] {
        if let Some(rest) = t.strip_prefix(p) {
            return rest;
        }
    }
    t
}

/// Re-runs of the same task (trials, bake-offs, the original) share this.
pub(crate) fn same_task_key(t: &Task) -> (String, String) {
    (
        strip_test_prefix(&t.title).trim().to_lowercase(),
        t.spec.trim().to_string(),
    )
}

/// A re-run to test a model (trial, bake-off, replay), not your own work.
pub(crate) fn is_test_batch(t: &Task) -> bool {
    t.batch.as_deref().is_some_and(|b| {
        b.starts_with("trial-") || b.starts_with("bakeoff-") || b.starts_with("replay-")
    })
}

fn is_try_forge(t: &Task) -> bool {
    t.project == "try-forge" || t.project == "try-forge-repo"
}

/// Should this finished run be scored without being asked?
pub fn wanted_automatically(
    s: &GradingSettings,
    task: &Task,
    run_used_prompts: bool,
    prompt_test_running: bool,
) -> bool {
    // A replay exists to be scored.
    let replay = task
        .batch
        .as_deref()
        .is_some_and(|b| b.starts_with("replay-") || b.starts_with(crate::bench::BATCH_PREFIX));
    s.everything
        || replay
        || (s.trials && is_test_batch(task))
        // Two minds' answers: their scores teach the variety map.
        || (s.trials && task.minds == 2)
        || (s.try_forge && is_try_forge(task))
        || (s.ab_tests && prompt_test_running && run_used_prompts)
}

/// A run that ended with an answer worth scoring.
fn answered(r: &Run) -> bool {
    r.status == RunStatus::Succeeded
        && r.outcome.as_deref() == Some("done")
        && !r.output.trim().is_empty()
}

/// Runs to score now, oldest first: ones you asked for, then ones the
/// settings score automatically, with no score (or failed attempt) yet.
pub fn due(store: &Store, cfg: &ForgeConfig, s: &GradingSettings) -> Result<Vec<Run>> {
    let graded = store.latest_grades()?;
    let asked: Vec<i64> = queue(store)?;
    let tasks: HashMap<i64, Task> = store
        .list_tasks(None)?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let labels = store.run_prompt_labels()?;
    let testing = crate::prompts::any_trial(store)?;
    let since = Utc::now() - Duration::days(AUTO_DAYS);
    let human = |r: &Run| {
        r.backend
            .as_deref()
            .and_then(|b| cfg.find(b))
            .is_some_and(|b| b.kind == BackendKind::Human)
    };
    let mut runs: Vec<Run> = store
        .list_runs(None)?
        .into_iter()
        .filter(|r| answered(r) && !graded.contains_key(&r.id) && !human(r))
        .filter(|r| {
            asked.contains(&r.id)
                || (r.finished_at.is_some_and(|f| f >= since)
                    && tasks.get(&r.task_id).is_some_and(|t| {
                        wanted_automatically(s, t, labels.contains_key(&r.id), testing)
                    }))
        })
        .collect();
    runs.sort_by_key(|r| (!asked.contains(&r.id), r.id));
    Ok(runs)
}

fn queue(store: &Store) -> Result<Vec<i64>> {
    Ok(store
        .get_setting(QUEUE)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Ask for past answers to be scored: up to `limit` finished, unscored runs
/// from the last `days` days (newest first). Returns how many were added.
pub fn queue_past(store: &Store, days: i64, limit: usize) -> Result<usize> {
    let graded = store.latest_grades()?;
    let mut q = queue(store)?;
    let since = Utc::now() - Duration::days(days.max(1));
    let mut runs: Vec<Run> = store
        .list_runs(None)?
        .into_iter()
        .filter(|r| answered(r) && !graded.contains_key(&r.id) && !q.contains(&r.id))
        .filter(|r| r.finished_at.is_some_and(|f| f >= since))
        .collect();
    runs.sort_by_key(|r| std::cmp::Reverse(r.id));
    let added: Vec<i64> = runs.iter().take(limit).map(|r| r.id).collect();
    q.extend(&added);
    store.set_setting(QUEUE, &serde_json::to_value(&q)?)?;
    Ok(added.len())
}

/// Take scored runs off the queue.
fn tidy_queue(store: &Store) -> Result<()> {
    let graded = store.latest_grades()?;
    let q: Vec<i64> = queue(store)?
        .into_iter()
        .filter(|id| !graded.contains_key(id))
        .collect();
    store.set_setting(QUEUE, &serde_json::to_value(&q)?)
}

/// Runs still waiting for a score, for the window.
pub fn waiting(store: &Store, cfg: &ForgeConfig, s: &GradingSettings) -> Result<usize> {
    Ok(due(store, cfg, s)?.len())
}

/// Score one run's answer and record the result. A failure is recorded
/// too (so it is not tried again and again) and returned as an error.
pub async fn score_run(
    db: &std::path::Path,
    cfg: &ForgeConfig,
    secrets: &Secrets,
    run_id: i64,
    wanted: Option<(&str, &str)>,
) -> Result<Grade> {
    let (task, run, notes, settings, judge, prompt, root, checks) = {
        let store = Store::open(db)?;
        let run = store
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("there is no run {run_id}"))?;
        if run.output.trim().is_empty() {
            bail!("run {run_id} has no answer to score");
        }
        let task = store
            .get_task(run.task_id)?
            .ok_or_else(|| anyhow!("there is no task {}", run.task_id))?;
        let settings = load(&store)?;
        let judge =
            pick_judge(cfg, &settings, &store, &run.model, wanted).map_err(|e| anyhow!(e))?;
        let notes = store.list_notes(task.id)?;
        let prompt = crate::prompts::current(&store, "score")?.text;
        // Its epic's space, else its project's folder. The data folder
        // holds the database.
        let data_dir = db.parent().unwrap_or(std::path::Path::new("."));
        let root = crate::space::root_for(&store, data_dir, &task)?;
        let checks = store.run_checks(run_id)?;
        (task, run, notes, settings, judge, prompt, root, checks)
    };
    // A review model nobody has tested lately is tried on plainly bad
    // answers first; one too kind to them is passed over.
    let mut judge = judge;
    if wanted.is_none() && crate::judge::needs_test(&Store::open(db)?, &judge.model)? {
        let c = crate::judge::calibrate(db, cfg, secrets, &judge).await?;
        if c.too_kind() {
            let store = Store::open(db)?;
            judge = pick_judge(cfg, &settings, &store, &run.model, None).map_err(|e| {
                anyhow!(
                    "{} scored plainly bad answers {:.1} out of 10, so it can't judge; {e}",
                    c.model,
                    c.bad_avg
                )
            })?;
        }
    }
    let changes = match (&root, &task.branch) {
        (Some(root), Some(branch)) => crate::workspace::changes(
            root,
            branch,
            task.workspace.as_deref().map(std::path::Path::new),
        )
        .await
        .ok()
        .map(|c| c.diff),
        _ => None,
    };
    let messages = messages(
        &task,
        &notes,
        &run.output,
        changes.as_deref(),
        checks,
        &settings.criteria,
        &prompt,
    );
    let result = ask(cfg, secrets, &judge, &messages).await;
    let store = Store::open(db)?;
    let mut g = NewGrade {
        run_id,
        task_id: task.id,
        judge_backend: Some(judge.backend.clone()),
        judge: judge.model.clone(),
        ..Default::default()
    };
    match result {
        Ok((reply, stats)) => {
            if judge.cloud {
                if let Ok(usd) = cfg.cloud.cost(&judge.model, &stats) {
                    store.add_spend(
                        Some(task.id),
                        None,
                        &judge.backend,
                        &judge.model,
                        stats.prompt_tokens,
                        stats.completion_tokens,
                        usd,
                    )?;
                    g.usd = Some(usd);
                }
            }
            match parse(&reply, &settings.criteria) {
                Ok((parts, reason)) => {
                    // The evidence caps the score.
                    let (score, capped) = crate::judge::cap(
                        overall(&parts, &settings.criteria),
                        checks.0,
                        run.outcome.as_deref(),
                    );
                    g.score = Some(score);
                    g.parts = parts;
                    g.reason = match capped {
                        Some(c) => format!("{c} {reason}").trim().to_string(),
                        None => reason,
                    };
                }
                Err(e) => g.error = Some(format!("{e:#}")),
            }
        }
        Err(e) => g.error = Some(format!("{e:#}")),
    }
    let id = store.add_grade(&g)?;
    tidy_queue(&store)?;
    // A low score on a local model's answer suggests asking Claude.
    if let Some(score) = g.score {
        let _ = crate::feedback::after_score(&store, cfg, &task, &run, score);
    }
    if let Some(e) = &g.error {
        bail!("{e}");
    }
    store
        .grades_for_task(task.id)?
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| anyhow!("the score was not saved"))
}

pub(crate) async fn ask(
    cfg: &ForgeConfig,
    secrets: &Secrets,
    judge: &Judge,
    messages: &[ChatMessage],
) -> Result<(String, crate::chat::ChatStats)> {
    let bc = cfg
        .find(&judge.backend)
        .ok_or_else(|| anyhow!("there is no backend called '{}'", judge.backend))?;
    let backend = Backend::connect_with(bc, Some(secrets))?;
    let opts = ChatOptions {
        num_ctx: Some(16_384),
        temperature: Some(0.0),
        ..Default::default()
    };
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(600),
        backend.chat_json(
            &judge.model,
            messages,
            &opts,
            // The reason first: the model reasons, then scores.
            serde_json::json!({"type": "object", "properties": {
                "reason": {"type": "string"},
                "scores": {"type": "object", "additionalProperties": {"type": "number"}}},
                "required": ["reason", "scores"]}),
        ),
    )
    .await
    .map_err(|_| anyhow!("the review model took more than 10 minutes"))??;
    Ok((reply.content, reply.stats))
}

/// Record your own score for an answer. It counts over the review model's.
pub fn your_score(store: &Store, run_id: i64, score: f64, reason: &str) -> Result<Grade> {
    if !(0.0..=10.0).contains(&score) {
        bail!("a score is from 0 to 10");
    }
    let run = store
        .get_run(run_id)?
        .ok_or_else(|| anyhow!("there is no run {run_id}"))?;
    let id = store.add_grade(&NewGrade {
        run_id,
        task_id: run.task_id,
        judge_backend: None,
        judge: "you".into(),
        score: Some((score * 10.0).round() / 10.0),
        reason: reason.trim().chars().take(600).collect(),
        ..Default::default()
    })?;
    tidy_queue(store)?;
    store
        .grades_for_task(run.task_id)?
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| anyhow!("the score was not saved"))
}

/// One model's scored answers added up.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ModelQuality {
    pub backend: Option<String>,
    pub model: String,
    pub cloud: bool,
    pub scored: usize,
    pub avg_score: f64,
    /// Average time per answer, in seconds.
    pub seconds: Option<f64>,
    /// Average cost per answer, in your currency.
    pub cost: Option<f64>,
    /// Average score per cent (hundredth of your currency) spent.
    pub per_cent: Option<f64>,
    /// `best answers`, `best value` or `fastest`.
    pub badges: Vec<String>,
}

/// A model trial or bake-off, scored.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TestQuality {
    pub batch: String,
    /// The model tried (trials) or the models compared (bake-offs).
    pub models: Vec<String>,
    pub tasks: usize,
    pub scored: usize,
    pub avg_score: Option<f64>,
    /// The scores of the first runs of the same tasks, by other models.
    pub before: Option<f64>,
    pub better: usize,
    pub same: usize,
    pub worse: usize,
    /// The lowest-scored answer and why.
    pub weakest: Option<Weakest>,
    /// Each model's average in this test (a bake-off has several).
    pub per_model: Vec<ModelScore>,
    pub judges: Vec<String>,
    pub usd: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelScore {
    pub model: String,
    pub avg_score: f64,
    pub scored: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Weakest {
    pub task_id: i64,
    pub title: String,
    pub score: f64,
    pub reason: String,
}

/// The Models page's quality view.
#[derive(Debug, Clone, Serialize)]
pub struct Quality {
    pub settings: GradingSettings,
    pub currency: String,
    pub since: DateTime<Utc>,
    pub models: Vec<ModelQuality>,
    pub tests: Vec<TestQuality>,
    /// Review models behind these scores.
    pub judges: Vec<String>,
    /// Answers waiting to be scored.
    pub waiting: usize,
    /// Scoring attempts that failed, with the newest error.
    pub failed: usize,
    pub last_error: Option<String>,
    /// Kinds of work the filter offers.
    pub skills: Vec<String>,
}

/// Scores, cost and speed per model since `since`, for one kind of work
/// (`skill`) or all, plus each trial and bake-off.
pub fn quality(
    store: &Store,
    cfg: &ForgeConfig,
    since: DateTime<Utc>,
    skill: Option<&str>,
) -> Result<Quality> {
    let settings = load(store)?;
    let costs = crate::costs::effective(store, &cfg.costs)?;
    let grades = store.latest_grades()?;
    let tasks: HashMap<i64, Task> = store
        .list_tasks(None)?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let priced: HashMap<i64, crate::costs::RunCost> = crate::costs::runs(store, cfg, since, None)?
        .into_iter()
        .map(|r| (r.run_id, r))
        .collect();
    let runs = store.list_runs(None)?;
    let skill_of =
        |t: &Task| crate::reputation::skill_for(t.role.as_deref(), &t.kind, &t.title, &t.spec);
    let mut skills: Vec<String> = Vec::new();
    let mut judges: Vec<String> = Vec::new();
    let mut failed = 0;
    let mut last_error: Option<(i64, String)> = None;
    #[derive(Default)]
    struct Acc {
        cloud: bool,
        n: usize,
        score: f64,
        secs: f64,
        secs_n: usize,
        cost: f64,
        cost_n: usize,
    }
    let mut acc: BTreeMap<(Option<String>, String), Acc> = BTreeMap::new();
    for r in &runs {
        let Some(g) = grades.get(&r.id) else { continue };
        if r.finished_at.is_none_or_before(since) {
            continue;
        }
        if let Some(e) = &g.error {
            failed += 1;
            if last_error.as_ref().is_none_or(|(id, _)| g.id > *id) {
                last_error = Some((g.id, e.clone()));
            }
            continue;
        }
        let Some(score) = g.score else { continue };
        let Some(task) = tasks.get(&r.task_id) else {
            continue;
        };
        let sk = skill_of(task).to_string();
        if !skills.contains(&sk) {
            skills.push(sk.clone());
        }
        if skill.is_some_and(|w| w != sk) {
            continue;
        }
        if !judges.contains(&g.judge) {
            judges.push(g.judge.clone());
        }
        let a = acc.entry((r.backend.clone(), r.model.clone())).or_default();
        a.n += 1;
        a.score += score;
        if let Some(c) = priced.get(&r.id) {
            a.cloud = c.cloud;
            if c.model_seconds > 0.0 {
                a.secs += c.model_seconds;
                a.secs_n += 1;
            }
            if let Some(cost) = c.cost {
                a.cost += cost;
                a.cost_n += 1;
            }
        }
    }
    let mut models: Vec<ModelQuality> = acc
        .into_iter()
        .map(|((backend, model), a)| {
            let avg_score = a.score / a.n as f64;
            let cost = (a.cost_n > 0).then_some(a.cost / a.cost_n as f64);
            ModelQuality {
                backend,
                model,
                cloud: a.cloud,
                scored: a.n,
                avg_score: (avg_score * 10.0).round() / 10.0,
                seconds: (a.secs_n > 0).then_some(a.secs / a.secs_n as f64),
                cost,
                per_cent: cost.filter(|c| *c > 0.0).map(|c| avg_score / (c * 100.0)),
                badges: Vec::new(),
            }
        })
        .collect();
    models.sort_by(|a, b| {
        b.avg_score
            .total_cmp(&a.avg_score)
            .then(b.scored.cmp(&a.scored))
    });
    give_badges(&mut models);
    skills.sort();
    let tests = tests(store, &tasks, &runs, &grades)?;
    Ok(Quality {
        waiting: waiting(store, cfg, &settings)?,
        settings,
        currency: costs.currency,
        since,
        models,
        tests,
        judges,
        failed,
        last_error: last_error.map(|(_, e)| e),
        skills,
    })
}

fn give_badges(models: &mut [ModelQuality]) {
    let enough: Vec<usize> = (0..models.len())
        .filter(|&i| models[i].scored >= BADGE_MIN)
        .collect();
    if enough.len() < 2 {
        return;
    }
    let best = |key: &dyn Fn(&ModelQuality) -> Option<f64>| {
        enough
            .iter()
            .copied()
            .filter_map(|i| key(&models[i]).map(|v| (i, v)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    let answers = best(&|m| Some(m.avg_score));
    let value = best(&|m| m.per_cent);
    let fastest = best(&|m| m.seconds.map(|s| -s));
    if let Some(i) = answers {
        models[i].badges.push("best answers".into());
    }
    if let Some(i) = value.filter(|v| Some(*v) != answers) {
        models[i].badges.push("best value".into());
    }
    if let Some(i) = fastest.filter(|v| Some(*v) != answers) {
        models[i].badges.push("fastest".into());
    }
}

/// The newest scored run of each task.
fn scored_runs<'a>(
    runs: &'a [Run],
    grades: &'a HashMap<i64, Grade>,
) -> HashMap<i64, (&'a Run, &'a Grade)> {
    let mut out: HashMap<i64, (&Run, &Grade)> = HashMap::new();
    for r in runs {
        let Some(g) = grades.get(&r.id).filter(|g| g.score.is_some()) else {
            continue;
        };
        match out.get(&r.task_id) {
            Some((old, _)) if old.id > r.id => {}
            _ => {
                out.insert(r.task_id, (r, g));
            }
        }
    }
    out
}

fn tests(
    store: &Store,
    tasks: &HashMap<i64, Task>,
    runs: &[Run],
    grades: &HashMap<i64, Grade>,
) -> Result<Vec<TestQuality>> {
    let _ = store;
    let scored = scored_runs(runs, grades);
    // Scores of tasks that are not re-runs, by what they asked.
    let mut first: HashMap<(String, String), Vec<f64>> = HashMap::new();
    for t in tasks.values().filter(|t| !is_test_batch(t)) {
        if let Some((_, g)) = scored.get(&t.id) {
            first
                .entry(same_task_key(t))
                .or_default()
                .push(g.score.unwrap_or(0.0));
        }
    }
    let mut by_batch: BTreeMap<String, Vec<&Task>> = BTreeMap::new();
    for t in tasks.values().filter(|t| is_test_batch(t)) {
        by_batch
            .entry(t.batch.clone().unwrap_or_default())
            .or_default()
            .push(t);
    }
    let mut out = Vec::new();
    for (batch, list) in by_batch {
        let mut q = TestQuality {
            batch: batch.clone(),
            tasks: list.len(),
            ..Default::default()
        };
        let mut total = 0.0;
        let mut before_total = 0.0;
        let mut before_n = 0;
        let mut per: BTreeMap<String, (f64, usize)> = BTreeMap::new();
        for t in &list {
            if let Some(m) = &t.model {
                if !q.models.contains(m) {
                    q.models.push(m.clone());
                }
            }
            let Some((r, g)) = scored.get(&t.id) else {
                continue;
            };
            let score = g.score.unwrap_or(0.0);
            let e = per.entry(r.model.clone()).or_default();
            e.0 += score;
            e.1 += 1;
            q.scored += 1;
            total += score;
            q.usd += g.usd.unwrap_or(0.0);
            if !q.judges.contains(&g.judge) {
                q.judges.push(g.judge.clone());
            }
            if q.weakest.as_ref().is_none_or(|w| score < w.score) {
                q.weakest = Some(Weakest {
                    task_id: t.id,
                    title: strip_test_prefix(&t.title).to_string(),
                    score,
                    reason: g.reason.clone(),
                });
            }
            if let Some(prev) = first.get(&same_task_key(t)) {
                let p = prev.iter().sum::<f64>() / prev.len() as f64;
                before_total += p;
                before_n += 1;
                if score > p + 0.5 {
                    q.better += 1;
                } else if score < p - 0.5 {
                    q.worse += 1;
                } else {
                    q.same += 1;
                }
            }
        }
        if q.scored > 0 {
            q.avg_score = Some(((total / q.scored as f64) * 10.0).round() / 10.0);
        }
        if before_n > 0 {
            q.before = Some(((before_total / before_n as f64) * 10.0).round() / 10.0);
        }
        q.models.sort();
        q.per_model = per
            .into_iter()
            .map(|(model, (sum, n))| ModelScore {
                model,
                avg_score: ((sum / n as f64) * 10.0).round() / 10.0,
                scored: n,
            })
            .collect();
        q.per_model
            .sort_by(|a, b| b.avg_score.total_cmp(&a.avg_score));
        out.push(q);
    }
    // Newest first: batches made later have higher task ids.
    out.sort_by_key(|q| {
        std::cmp::Reverse(
            tasks
                .values()
                .filter(|t| t.batch.as_deref() == Some(q.batch.as_str()))
                .map(|t| t.id)
                .max()
                .unwrap_or(0),
        )
    });
    Ok(out)
}

/// The same task done by other models (trials, bake-offs and the
/// original), with their scores, for a task's page.
#[derive(Debug, Clone, Serialize)]
pub struct Sibling {
    pub task_id: i64,
    pub run_id: Option<i64>,
    pub model: Option<String>,
    pub score: Option<f64>,
    pub status: String,
    /// `this one`, `first run`, or the batch.
    pub note: String,
    pub at: DateTime<Utc>,
}

pub fn same_task(store: &Store, task_id: i64) -> Result<Vec<Sibling>> {
    let Some(me) = store.get_task(task_id)? else {
        bail!("there is no task {task_id}");
    };
    let key = same_task_key(&me);
    let runs = store.list_runs(None)?;
    let grades = store.latest_grades()?;
    let scored = scored_runs(&runs, &grades);
    let mut last_run: HashMap<i64, &Run> = HashMap::new();
    for r in &runs {
        if last_run.get(&r.task_id).is_none_or(|o| r.id > o.id) {
            last_run.insert(r.task_id, r);
        }
    }
    let mut out: Vec<Sibling> = store
        .list_tasks(None)?
        .into_iter()
        // Re-runs only: a trial, bake-off or replay of it, or the task one
        // of those re-ran. Two ordinary tasks that happen to share a title
        // and ask (a schedule's daily run, a question asked twice) are not
        // the same task done by other models.
        .filter(|t| {
            same_task_key(t) == key && (t.id == me.id || is_test_batch(t) || is_test_batch(&me))
        })
        .map(|t| {
            let (run, score) = match scored.get(&t.id) {
                Some((r, g)) => (Some(*r), g.score),
                None => (last_run.get(&t.id).copied(), None),
            };
            Sibling {
                task_id: t.id,
                run_id: run.map(|r| r.id),
                model: run.map(|r| r.model.clone()).or(t.model.clone()),
                score,
                status: t.status.as_str().to_string(),
                note: if t.id == task_id {
                    "this one".into()
                } else if let Some(b) = t.batch.as_deref().filter(|_| is_test_batch(&t)) {
                    if b.starts_with("trial-") {
                        "trial".into()
                    } else if b.starts_with("replay-") {
                        "replay".into()
                    } else {
                        "bake-off".into()
                    }
                } else {
                    "first run".into()
                },
                at: run.map(|r| r.started_at).unwrap_or(t.created_at),
            }
        })
        .collect();
    if out.len() < 2 {
        return Ok(Vec::new());
    }
    out.sort_by(|a, b| {
        b.score
            .unwrap_or(-1.0)
            .total_cmp(&a.score.unwrap_or(-1.0))
            .then(a.task_id.cmp(&b.task_id))
    });
    Ok(out)
}

/// When every finished task of a trial or bake-off has been scored, a
/// sentence on how it went; `None` while scores are still to come.
pub fn test_summary(store: &Store, cfg: &ForgeConfig, batch: &str) -> Result<Option<String>> {
    let s = load(store)?;
    let due_ids: HashSet<i64> = due(store, cfg, &s)?.iter().map(|r| r.task_id).collect();
    let list = store.tasks_in_batch(batch)?;
    if list.is_empty() || list.iter().any(|t| due_ids.contains(&t.id)) {
        return Ok(None);
    }
    let open = list.iter().any(|t| {
        !matches!(
            t.status,
            crate::store::TaskStatus::Done
                | crate::store::TaskStatus::Failed
                | crate::store::TaskStatus::Cancelled
        )
    });
    if open {
        return Ok(None);
    }
    let since = Utc::now() - Duration::days(365);
    let q = quality(store, cfg, since, None)?;
    let Some(t) = q.tests.into_iter().find(|t| t.batch == batch) else {
        return Ok(None);
    };
    let Some(avg) = t.avg_score else {
        return Ok(None);
    };
    let mut line = format!(
        "{} scored {avg:.1}/10 on average over {} answers",
        t.models.join(", "),
        t.scored
    );
    if let Some(b) = t.before {
        line.push_str(&format!(
            "; the first runs of the same tasks scored {b:.1}. Better on {}, the same on {}, worse on {}",
            t.better, t.same, t.worse
        ));
    }
    line.push('.');
    Ok(Some(line))
}

trait BeforeOr {
    fn is_none_or_before(&self, t: DateTime<Utc>) -> bool;
}

impl BeforeOr for Option<DateTime<Utc>> {
    fn is_none_or_before(&self, t: DateTime<Utc>) -> bool {
        self.is_none_or(|f| f < t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crit() -> Vec<Criterion> {
        default_criteria()
    }

    #[test]
    fn replies_are_read_leniently_and_weighted() {
        let (parts, reason) = parse(
            "Here you go:\n```json\n{\"scores\": {\"correct\": 9, \"Complete\": \"5/10\", \"followed_instructions\": 5, \"Clear\": 12}, \"reason\": \"Skipped a test.\"}\n```",
            &crit(),
        )
        .unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[3].score, 10.0, "clamped");
        assert_eq!(reason, "Skipped a test.");
        // (9*3 + 5*2 + 5*2 + 10*1) / 8 = 7.125
        assert_eq!(overall(&parts, &crit()), 7.1);
        assert!(parse("great answer", &crit()).is_err());
        assert!(parse("{\"scores\": {\"style\": 3}}", &crit()).is_err());
    }

    #[test]
    fn the_prompt_carries_the_task_answer_and_points() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&crate::store::NewTask {
                project: "p".into(),
                title: "[trial] Sum the CSV".into(),
                spec: "Total by customer, with 3 tests.".into(),
                ..Default::default()
            })
            .unwrap();
        let m = messages(
            &t,
            &[],
            "Totals: A 10",
            None,
            (Some(false), None),
            &crit(),
            crate::prompts::SCORE,
        );
        let user = &m[1].content;
        assert!(user.contains("## Task\nSum the CSV"));
        assert!(user.contains("Totals: A 10"));
        assert!(user.contains("FAILED"));
        assert!(user.contains("- Followed instructions:"));
    }

    #[test]
    fn a_model_never_scores_itself_and_caps_hold() {
        let cfg = ForgeConfig::parse(
            r#"
            [[backends]]
            name = "local"
            kind = "ollama"
            url = "http://127.0.0.1:1"
            [[backends]]
            name = "claude"
            kind = "anthropic"
            url = "https://api.anthropic.com"
            cloud = true
            "#,
        )
        .unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut s = GradingSettings::default();
        assert!(pick_judge(&cfg, &s, &store, "qwen3:8b", None).is_err());
        s.backend = Some("claude".into());
        s.model = Some("claude-sonnet-5-5".into());
        s.second_backend = Some("local".into());
        s.second_model = Some("gpt-oss:20b".into());
        let j = pick_judge(&cfg, &s, &store, "qwen3:8b", None).unwrap();
        assert_eq!((j.backend.as_str(), j.cloud), ("claude", true));
        let j = pick_judge(&cfg, &s, &store, "claude-sonnet-5-5", None).unwrap();
        assert_eq!(j.model, "gpt-oss:20b");
        store
            .add_spend(None, None, "claude", "claude-opus-5-5", 0, 0, 1000.0)
            .unwrap();
        let j = pick_judge(&cfg, &s, &store, "qwen3:8b", None).unwrap();
        assert_eq!(j.model, "gpt-oss:20b", "over the cap: the local one");
        let e = pick_judge(&cfg, &s, &store, "gpt-oss:20b:latest", None).unwrap_err();
        assert!(
            e.contains("cap") && e.contains("never scores its own"),
            "{e}"
        );
    }

    #[test]
    fn a_near_twin_does_not_score() {
        let cfg = ForgeConfig::parse("").unwrap();
        let store = Store::open_in_memory().unwrap();
        let s = GradingSettings {
            model: Some("qwen3:32b".into()),
            second_model: Some("gemma3:27b".into()),
            ..Default::default()
        };
        // Same family, not measured yet: counts as a twin.
        let j = pick_judge(&cfg, &s, &store, "qwen3:30b-a3b", None).unwrap();
        assert_eq!(j.model, "gemma3:27b");
        // You picked it for this answer: used as asked.
        let j = pick_judge(
            &cfg,
            &s,
            &store,
            "qwen3:30b-a3b",
            Some(("local", "qwen3:32b")),
        )
        .unwrap();
        assert_eq!(j.model, "qwen3:32b");
        let j = pick_judge(&cfg, &s, &store, "mistral-small3.2:24b", None).unwrap();
        assert_eq!(j.model, "qwen3:32b");
    }

    #[test]
    fn settings_are_checked() {
        let cfg = ForgeConfig::parse("").unwrap();
        let store = Store::open_in_memory().unwrap();
        assert!(!load(&store).unwrap().on());
        let mut s = GradingSettings {
            model: Some("qwen3:32b".into()),
            ..Default::default()
        };
        s.criteria.push(Criterion {
            name: "correct".into(),
            about: String::new(),
            weight: 1.0,
        });
        assert!(save(&store, &cfg, &s).is_err(), "twice");
        s.criteria.pop();
        s.backend = Some("nowhere".into());
        assert!(save(&store, &cfg, &s).is_err());
        s.backend = None;
        save(&store, &cfg, &s).unwrap();
        assert!(load(&store).unwrap().on());
    }

    #[test]
    fn trials_are_compared_with_the_first_runs() {
        use crate::store::{NewTask, RunResult};
        let cfg = ForgeConfig::parse("").unwrap();
        let store = Store::open_in_memory().unwrap();
        let add = |title: &str, model: &str, batch: Option<&str>, score: f64| {
            let t = store
                .add_task(&NewTask {
                    project: "p".into(),
                    title: title.into(),
                    spec: "Do it.".into(),
                    model: Some(model.into()),
                    batch: batch.map(String::from),
                    ..Default::default()
                })
                .unwrap();
            let run = store.start_run(t.id, "local", model, None).unwrap();
            store
                .finish_run(run, RunStatus::Succeeded, "answer", None, None)
                .unwrap();
            store
                .set_task_status(t.id, crate::store::TaskStatus::Done)
                .unwrap();
            store
                .set_run_result(
                    run,
                    &RunResult {
                        outcome: "done".into(),
                        kind: "general".into(),
                        ..Default::default()
                    },
                )
                .unwrap();
            store
                .add_grade(&NewGrade {
                    run_id: run,
                    task_id: t.id,
                    judge: "judge".into(),
                    score: Some(score),
                    reason: format!("{title} reason"),
                    ..Default::default()
                })
                .unwrap();
            t.id
        };
        add("Sum A", "old", None, 6.0);
        add("Sum B", "old", None, 8.0);
        let ta = add("[trial] Sum A", "new", Some("trial-x-new"), 9.0);
        add("[trial] Sum B", "new", Some("trial-x-new"), 5.0);
        let q = quality(&store, &cfg, Utc::now() - Duration::days(1), None).unwrap();
        let t = &q.tests[0];
        assert_eq!((t.scored, t.avg_score, t.before), (2, Some(7.0), Some(7.0)));
        assert_eq!((t.better, t.same, t.worse), (1, 0, 1));
        assert_eq!(t.weakest.as_ref().unwrap().title, "Sum B");
        assert_eq!(t.per_model.len(), 1);
        assert_eq!(t.per_model[0].avg_score, 7.0);
        assert_eq!(q.models.len(), 2);
        let sib = same_task(&store, ta).unwrap();
        assert_eq!(sib.len(), 2);
        // The same ask run again by itself, not as a trial, is not a sibling.
        let again = add("Sum A", "old", None, 7.0);
        assert!(
            same_task(&store, again).unwrap().len() == 2,
            "only the trial, and itself"
        );
        assert!(same_task(&store, ta).unwrap().len() == 3);
        assert_eq!(sib[0].note, "this one");
        assert_eq!(sib[1].note, "first run");
        assert!(test_summary(&store, &cfg, "trial-x-new")
            .unwrap()
            .unwrap()
            .contains("new scored 7.0/10"));
    }
}
