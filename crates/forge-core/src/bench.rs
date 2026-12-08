//! The bench: a fixed set of tasks, each with its own pass check, run the
//! same way again and again so you can tell whether Forge's local models
//! are getting better at your work.
//!
//! A round queues every active bench task as an ordinary task in a batch
//! named `bench-…`, so it runs exactly as real work would (today's
//! prompts, tools, router and checks), except that it never asks a cloud
//! model, never splits and never asks for a folder. When the tasks finish,
//! each is checked and the round's pass rate is kept. A task that stops to
//! ask you something, or waits for an approval, counts as a fail: the
//! bench runs while you are away.
//!
//! Bench tasks and rounds are kept as settings, so the bench needs no
//! database change.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::store::{NewTask, Store, Task, TaskStatus};

/// Batches of bench rounds start with this.
pub const BATCH_PREFIX: &str = "bench-";
/// The project bench tasks run in: no folder of its own, so each task
/// gets a scratch folder with its starting files.
pub const PROJECT: &str = "bench";
const TASKS_KEY: &str = "bench_tasks";
const ROUNDS_KEY: &str = "bench_rounds";
const SETTINGS_KEY: &str = "bench_settings";
/// Rounds kept.
const MAX_ROUNDS: usize = 120;
/// A bench task waiting for you this long counts as a fail.
const WAITING_MINUTES: i64 = 20;
/// A score check gives up on a score after this long.
const SCORE_HOURS: i64 = 6;

/// Is this task part of a bench round?
pub fn is_bench(task: &Task) -> bool {
    task.batch
        .as_deref()
        .is_some_and(|b| b.starts_with(BATCH_PREFIX))
}

/// One way a bench task's result is checked. All of a task's checks must
/// pass. Text is matched ignoring case; text starting `re:` is a regular
/// expression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Check {
    /// The final answer contains every `must` and no `must_not`.
    Answer {
        #[serde(default)]
        must: Vec<String>,
        #[serde(default)]
        must_not: Vec<String>,
    },
    /// A file in the task's folder exists and contains every `must` and
    /// no `must_not`.
    File {
        path: String,
        #[serde(default)]
        must: Vec<String>,
        #[serde(default)]
        must_not: Vec<String>,
    },
    /// A command run in the task's folder exits with 0.
    Command { command: String },
    /// The review model scores the answer at least `min` out of 10.
    Score { min: f64 },
}

impl Check {
    /// In plain words, for the window.
    pub fn describe(&self) -> String {
        let list = |v: &[String]| {
            v.iter()
                .map(|s| format!("\"{}\"", s.strip_prefix("re:").unwrap_or(s)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self {
            Check::Answer { must, must_not } => {
                let mut s = String::from("The answer");
                if !must.is_empty() {
                    s.push_str(&format!(" says {}", list(must)));
                }
                if !must_not.is_empty() {
                    if !must.is_empty() {
                        s.push_str(" and");
                    }
                    s.push_str(&format!(" never says {}", list(must_not)));
                }
                s
            }
            Check::File {
                path,
                must,
                must_not,
            } => {
                let mut s = format!("{path} exists");
                if !must.is_empty() {
                    s.push_str(&format!(" and has {}", list(must)));
                }
                if !must_not.is_empty() {
                    s.push_str(&format!(", without {}", list(must_not)));
                }
                s
            }
            Check::Command { command } => format!("`{command}` passes"),
            Check::Score { min } => format!("The review model scores it {min} or more"),
        }
    }
}

/// One task on the bench.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchTask {
    /// Stable name, e.g. `fix-mean`.
    pub key: String,
    pub title: String,
    pub spec: String,
    /// The kind of work: coding, data, reasoning, writing or general.
    #[serde(default)]
    pub skill: String,
    /// Permission profile; `None` is the usual default.
    #[serde(default)]
    pub profile: Option<String>,
    /// Starting files, written into the task's folder before it runs.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    pub checks: Vec<Check>,
    /// The past task this was made from, if any.
    #[serde(default)]
    pub from_task: Option<i64>,
    #[serde(default = "yes")]
    pub active: bool,
    /// Built into Forge (comes back if removed and restored).
    #[serde(default)]
    pub built_in: bool,
    /// Added while the bench was locked: it joins with the next bench
    /// version.
    #[serde(default)]
    pub joining: bool,
}

fn yes() -> bool {
    true
}

/// How one bench task did in a round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub key: String,
    pub task_id: i64,
    /// Which run of this task in the round, from 0.
    #[serde(default)]
    pub attempt: u32,
    /// `None` while it is still running or waiting for a score; stays
    /// `None` when it could not be judged (no review model).
    #[serde(default)]
    pub passed: Option<bool>,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub seconds: Option<f64>,
    #[serde(default)]
    pub settled: bool,
}

/// One run of the bench.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Round {
    pub batch: String,
    /// Why it ran: `nightly`, `manual`, `scout`, …
    pub label: String,
    /// The model every task was pinned to; `None`: the router chose.
    #[serde(default)]
    pub model: Option<String>,
    /// Forge's version when it ran, so changes can be compared.
    #[serde(default)]
    pub version: String,
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub finished_at: Option<DateTime<Utc>>,
    pub outcomes: Vec<Outcome>,
    /// How many times each task ran in this round.
    #[serde(default = "one")]
    pub repeats: u32,
    /// The bench's version: a fingerprint of its tasks and checks. Only
    /// rounds of the same version compare fairly.
    #[serde(default)]
    pub bench_version: String,
    /// A tuning trial's variant: every task of the round is asked this
    /// way instead of the model's usual tuning (see tuning.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuning: Option<crate::tuning::Tuning>,
}

fn one() -> u32 {
    1
}

impl Round {
    /// Each task's judged runs: (passed, judged).
    fn by_key(&self) -> BTreeMap<&str, (usize, usize)> {
        let mut m: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for o in &self.outcomes {
            let e = m.entry(o.key.as_str()).or_default();
            if let Some(p) = o.passed {
                e.1 += 1;
                if p {
                    e.0 += 1;
                }
            }
        }
        m
    }
    /// Tasks that passed in most of their judged runs (every run, with one).
    pub fn passed(&self) -> usize {
        self.by_key()
            .values()
            .filter(|(p, j)| *j > 0 && p * 2 > *j)
            .count()
    }
    /// Tasks that passed in every one of their runs.
    pub fn passed_every(&self) -> usize {
        self.by_key()
            .values()
            .filter(|(p, j)| *j > 0 && p == j && *j as u32 >= self.repeats)
            .count()
    }
    /// Tasks that could be judged.
    pub fn judged(&self) -> usize {
        self.by_key().values().filter(|(_, j)| *j > 0).count()
    }
    pub fn done(&self) -> bool {
        self.finished_at.is_some()
    }
    /// Whether each judged task passed in most of its runs, by task key.
    pub fn task_passes(&self) -> BTreeMap<String, bool> {
        self.by_key()
            .into_iter()
            .filter(|(_, (_, j))| *j > 0)
            .map(|(k, (p, j))| (k.to_string(), p * 2 > j))
            .collect()
    }
    /// A plain round on one model: not a tuning trial, finished and judged.
    pub fn counts_for_model(&self) -> bool {
        self.model.is_some() && self.tuning.is_none() && self.done() && self.judged() > 0
    }
    /// A round of your usual line-up (the router chose), finished and judged.
    pub fn is_usual(&self) -> bool {
        self.model.is_none() && self.tuning.is_none() && self.done() && self.judged() > 0
    }
}

/// Whether the bench runs by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Runs by itself: the nightly round, model trials, tuning trials,
    /// second rounds for close calls and check-ups of promoted models.
    On,
    /// Only rounds and trials you start with a button.
    Manual,
    /// Never runs.
    Off,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::On => "On",
            Mode::Manual => "Only when I press Run",
            Mode::Off => "Off",
        }
    }
}

/// Bench settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Run a round every night while the PC is idle.
    pub nightly: bool,
    /// "Skip tonight": no nightly round, and no model trial, before this.
    #[serde(default)]
    pub skip_until: Option<DateTime<Utc>>,
    /// Runs of each task in a round you start or a model trial: one lucky
    /// run proves little.
    pub repeats: u32,
    /// Runs of each task in the nightly round (it has to fit the night).
    pub nightly_repeats: u32,
    /// Locked: its tasks can't change, so rounds stay comparable.
    pub locked: bool,
    /// On, only when you press Run, or off. Older settings have none: they
    /// follow `nightly`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            nightly: true,
            skip_until: None,
            repeats: 3,
            nightly_repeats: 1,
            locked: true,
            mode: None,
        }
    }
}

/// Why a change to a locked bench is refused.
pub const LOCKED: &str = "the bench is locked so its rounds stay comparable: unlock it in Models › Bench, change it, and lock it again (later rounds count as a new bench version)";

fn unlocked(store: &Store) -> Result<()> {
    if settings(store)?.locked {
        bail!("{LOCKED}");
    }
    Ok(())
}

/// A fingerprint of the active tasks and their checks: rounds with the
/// same one ran the same bench.
pub fn version_of(list: &[BenchTask]) -> String {
    use sha2::{Digest, Sha256};
    let mut active: Vec<&BenchTask> = list.iter().filter(|t| t.active).collect();
    active.sort_by(|a, b| a.key.cmp(&b.key));
    let mut h = Sha256::new();
    for t in active {
        h.update(t.key.as_bytes());
        h.update(t.spec.as_bytes());
        h.update(
            serde_json::to_string(&t.checks)
                .unwrap_or_default()
                .as_bytes(),
        );
        h.update(
            serde_json::to_string(&t.files)
                .unwrap_or_default()
                .as_bytes(),
        );
    }
    h.finalize()
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Settings {
    /// You said to skip tonight's bench.
    pub fn skipping(&self) -> bool {
        self.skip_until.is_some_and(|t| t > Utc::now())
    }
    /// On, only when you press Run, or off.
    pub fn mode(&self) -> Mode {
        self.mode
            .unwrap_or(if self.nightly { Mode::On } else { Mode::Manual })
    }
    /// Set the switch; `nightly` follows it for older readers.
    pub fn set_mode(&mut self, m: Mode) {
        self.mode = Some(m);
        self.nightly = m == Mode::On;
    }
    /// Whether anything may start a round by itself tonight: the switch is
    /// On and you didn't skip tonight.
    pub fn runs_by_itself(&self) -> bool {
        self.mode() == Mode::On && !self.skipping()
    }
    /// Whether rounds you start with a button may run.
    pub fn may_run(&self) -> bool {
        self.mode() != Mode::Off
    }
}

/// Skip tonight: no nightly round or model trial for the next 20 hours,
/// so pressing it in the evening or in the small hours both skip one night.
pub fn skip_tonight(store: &Store) -> Result<Settings> {
    let mut s = settings(store)?;
    s.skip_until = Some(Utc::now() + Duration::hours(20));
    save_settings(store, &s)?;
    Ok(s)
}

pub fn settings(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(SETTINGS_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save_settings(store: &Store, s: &Settings) -> Result<()> {
    store.set_setting(SETTINGS_KEY, &serde_json::to_value(s)?)
}

/// The bench's tasks: built-in ones first set up on first use.
pub fn tasks(store: &Store) -> Result<Vec<BenchTask>> {
    match store.get_setting(TASKS_KEY)? {
        Some(v) => Ok(serde_json::from_value(v).unwrap_or_default()),
        None => {
            let list = built_in();
            save_tasks(store, &list)?;
            Ok(list)
        }
    }
}

fn save_tasks(store: &Store, list: &[BenchTask]) -> Result<()> {
    store.set_setting(TASKS_KEY, &serde_json::to_value(list)?)
}

/// Rounds, newest first.
pub fn rounds(store: &Store) -> Result<Vec<Round>> {
    let mut list: Vec<Round> = store
        .get_setting(ROUNDS_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    list.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    Ok(list)
}

fn save_rounds(store: &Store, list: &[Round]) -> Result<()> {
    let mut list = list.to_vec();
    list.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    list.truncate(MAX_ROUNDS);
    store.set_setting(ROUNDS_KEY, &serde_json::to_value(list)?)
}

/// A short, safe name from a title.
fn slug(title: &str) -> String {
    let mut s: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    s.trim_matches('-').chars().take(40).collect()
}

/// Add a task, or replace the one with the same key.
pub fn put_task(store: &Store, mut t: BenchTask) -> Result<BenchTask> {
    // A locked bench takes new tasks, but they wait to join the next
    // version; the ones it has can't change.
    let locked = settings(store)?.locked;
    if locked && tasks(store)?.iter().any(|x| x.key == t.key) {
        bail!("{LOCKED}");
    }
    if locked {
        t.active = false;
        t.joining = true;
    }
    if t.title.trim().is_empty() {
        bail!("give the bench task a title");
    }
    if t.checks.is_empty() {
        bail!("give the bench task at least one check, so Forge can tell whether it passed");
    }
    for c in &t.checks {
        for p in match c {
            Check::Answer { must, must_not } | Check::File { must, must_not, .. } => {
                must.iter().chain(must_not.iter()).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        } {
            if let Some(re) = p.strip_prefix("re:") {
                regex::Regex::new(&format!("(?i){re}"))
                    .map_err(|e| anyhow!("\"{re}\" is not a valid pattern: {e}"))?;
            }
        }
        if let Check::File { path, .. } = c {
            safe_rel(path)?;
        }
    }
    for p in t.files.keys() {
        safe_rel(p)?;
    }
    if t.key.trim().is_empty() {
        t.key = slug(&t.title);
    }
    let mut list = tasks(store)?;
    match list.iter_mut().find(|x| x.key == t.key) {
        Some(x) => {
            t.built_in = x.built_in;
            *x = t.clone();
        }
        None => list.push(t.clone()),
    }
    save_tasks(store, &list)?;
    Ok(t)
}

/// Turn a task on or off, or remove one you added.
pub fn set_active(store: &Store, key: &str, active: bool) -> Result<()> {
    unlocked(store)?;
    let mut list = tasks(store)?;
    let t = list
        .iter_mut()
        .find(|t| t.key == key)
        .ok_or_else(|| anyhow!("there is no bench task called {key}"))?;
    t.active = active;
    save_tasks(store, &list)
}

pub fn remove_task(store: &Store, key: &str) -> Result<()> {
    unlocked(store)?;
    let mut list = tasks(store)?;
    let before = list.len();
    list.retain(|t| t.key != key);
    if list.len() == before {
        bail!("there is no bench task called {key}");
    }
    save_tasks(store, &list)
}

/// A bench task from a past task of yours: the same ask, judged by the
/// review model unless you give checks.
pub fn from_task(store: &Store, task_id: i64, checks: Vec<Check>) -> Result<BenchTask> {
    let t = store
        .get_task(task_id)?
        .ok_or_else(|| anyhow!("no task with id {task_id}"))?;
    if t.epic_id.is_some() || t.parent_id.is_some() {
        bail!("only a task of its own can go on the bench, not a step of an epic or a split");
    }
    let title = crate::grading::strip_test_prefix(&t.title)
        .trim()
        .to_string();
    let checks = if checks.is_empty() {
        vec![Check::Score { min: 7.0 }]
    } else {
        checks
    };
    put_task(
        store,
        BenchTask {
            key: format!("task-{task_id}-{}", slug(&title)),
            title,
            spec: t.spec.clone(),
            skill: crate::reputation::skill_for(t.role.as_deref(), &t.kind, &t.title, &t.spec)
                .to_string(),
            profile: t.profile.clone(),
            files: BTreeMap::new(),
            checks,
            from_task: Some(task_id),
            active: true,
            built_in: false,
            joining: false,
        },
    )
}

/// Start a new bench version: tasks waiting to join become active.
/// Returns how many joined.
pub fn new_version(store: &Store) -> Result<usize> {
    let mut list = tasks(store)?;
    let mut n = 0;
    for t in list.iter_mut().filter(|t| t.joining) {
        t.joining = false;
        t.active = true;
        n += 1;
    }
    save_tasks(store, &list)?;
    Ok(n)
}

/// Lock or unlock the bench.
pub fn set_locked(store: &Store, locked: bool) -> Result<Settings> {
    let mut s = settings(store)?;
    s.locked = locked;
    save_settings(store, &s)?;
    Ok(s)
}

/// A past task of yours that would make a good bench task: it finished,
/// and its check passed or you scored it 8 or more.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub task_id: i64,
    pub title: String,
    pub why: String,
    pub finished_at: DateTime<Utc>,
}

/// Up to `limit` of your recent finished tasks worth putting on the bench,
/// newest first, leaving out ones already on it.
pub fn candidates(store: &Store, limit: usize) -> Result<Vec<Candidate>> {
    let on: std::collections::HashSet<i64> =
        tasks(store)?.iter().filter_map(|t| t.from_task).collect();
    let since = Utc::now() - Duration::days(60);
    let grades = store.latest_grades()?;
    let mut out = Vec::new();
    for t in store.list_tasks(None)? {
        if out.len() >= limit || t.updated_at < since {
            break;
        }
        if t.status != TaskStatus::Done
            || on.contains(&t.id)
            || t.epic_id.is_some()
            || t.parent_id.is_some()
            || t.batch.is_some()
            || t.project == PROJECT
        {
            continue;
        }
        let runs = store.list_runs(Some(t.id))?;
        let Some(last) = runs.iter().max_by_key(|r| r.id) else {
            continue;
        };
        let check = store.run_checks(last.id)?.0;
        let yours = grades
            .get(&last.id)
            .filter(|g| g.judge == "you")
            .and_then(|g| g.score);
        let why = match (check, yours) {
            (_, Some(s)) if s >= 8.0 => format!("you scored it {s}"),
            (Some(true), _) => "its check passed".to_string(),
            _ => continue,
        };
        out.push(Candidate {
            task_id: t.id,
            title: crate::grading::strip_test_prefix(&t.title)
                .trim()
                .to_string(),
            why,
            finished_at: t.updated_at,
        });
    }
    Ok(out)
}

/// A relative path inside a folder, never above it.
fn safe_rel(p: &str) -> Result<PathBuf> {
    let path = Path::new(p.trim());
    if p.trim().is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        bail!("{p} must be a plain path inside the task's folder, like data/sales.csv");
    }
    Ok(path.to_path_buf())
}

/// Start a round: queue every active bench task. `model` pins them all to
/// one model (to try a model on the bench); `None` lets the router choose,
/// as for real work.
pub fn start_round(
    store: &Store,
    data_dir: &Path,
    label: &str,
    model: Option<&str>,
    backend: Option<&str>,
) -> Result<Round> {
    start_round_with(store, data_dir, label, model, backend, None)
}

/// [`start_round`], with every task asked one way (a tuning trial).
pub fn start_round_with(
    store: &Store,
    data_dir: &Path,
    label: &str,
    model: Option<&str>,
    backend: Option<&str>,
    tuning: Option<crate::tuning::Tuning>,
) -> Result<Round> {
    if !settings(store)?.may_run() {
        bail!("the bench is switched off: set it to On or Only when I press Run in Models › Bench first");
    }
    if let Some(r) = rounds(store)?.into_iter().find(|r| !r.done()) {
        bail!(
            "a bench round is still running ({}); wait for it to finish",
            r.batch
        );
    }
    let list: Vec<BenchTask> = tasks(store)?.into_iter().filter(|t| t.active).collect();
    if list.is_empty() {
        bail!("the bench has no active tasks: turn some on first");
    }
    store.ensure_project(PROJECT)?;
    let mut batch = format!(
        "{BATCH_PREFIX}{}-{}",
        slug(label),
        Utc::now().format("%Y%m%d%H%M%S")
    );
    // Two rounds in the same second (a tuning trial's next variant) get
    // their own names.
    let taken = rounds(store)?;
    let mut n = 1;
    while taken.iter().any(|r| r.batch == batch) {
        n += 1;
        batch = format!("{}-{n}", batch.trim_end_matches(&format!("-{}", n - 1)));
    }
    let s = settings(store)?;
    let repeats = if label == "nightly" {
        s.nightly_repeats
    } else {
        s.repeats
    }
    .clamp(1, 5);
    let mut outcomes = Vec::new();
    for attempt in 0..repeats {
        for b in &list {
            let task = store.add_task(&NewTask {
                project: PROJECT.into(),
                title: if repeats > 1 {
                    format!("[bench] {} (run {} of {repeats})", b.title, attempt + 1)
                } else {
                    format!("[bench] {}", b.title)
                },
                spec: b.spec.clone(),
                profile: b.profile.clone(),
                model: model.map(str::to_string),
                backend: backend.map(str::to_string),
                batch: Some(batch.clone()),
                queued: false,
                ..Default::default()
            })?;
            // Starting files go in its own folder before it is queued.
            let dir = data_dir
                .join("workspaces")
                .join(format!("{PROJECT}-task-{}", task.id));
            std::fs::create_dir_all(&dir)?;
            for (p, body) in &b.files {
                let f = dir.join(safe_rel(p)?);
                if let Some(parent) = f.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&f, body)?;
            }
            store.set_task_workspace(task.id, &dir.to_string_lossy(), None)?;
            store.set_task_status(task.id, TaskStatus::Queued)?;
            outcomes.push(Outcome {
                key: b.key.clone(),
                task_id: task.id,
                attempt,
                passed: None,
                detail: String::new(),
                model: None,
                seconds: None,
                settled: false,
            });
        }
    }
    let round = Round {
        tuning,
        repeats,
        bench_version: version_of(&list),
        batch,
        label: label.to_string(),
        model: model.map(str::to_string),
        version: env!("CARGO_PKG_VERSION").to_string(),
        started_at: Utc::now(),
        finished_at: None,
        outcomes,
    };
    let mut all = rounds(store)?;
    all.push(round.clone());
    save_rounds(store, &all)?;
    Ok(round)
}

/// The tuning a bench task's round asks for, if it is part of a tuning
/// trial.
pub fn tuning_for(store: &Store, task: &Task) -> Result<Option<crate::tuning::Tuning>> {
    let Some(batch) = task.batch.as_deref().filter(|_| is_bench(task)) else {
        return Ok(None);
    };
    Ok(rounds(store)?
        .into_iter()
        .find(|r| r.batch == batch)
        .and_then(|r| r.tuning))
}

/// Stop a round: tasks still to run are cancelled, and it ends with what
/// finished.
pub fn stop_round(store: &Store, batch: &str) -> Result<()> {
    let mut all = rounds(store)?;
    let r = all
        .iter_mut()
        .find(|r| r.batch == batch)
        .ok_or_else(|| anyhow!("there is no bench round {batch}"))?;
    for o in r.outcomes.iter_mut().filter(|o| !o.settled) {
        if let Some(t) = store.get_task(o.task_id)? {
            if !finished(t.status) && t.status != TaskStatus::Running {
                store.set_task_status(t.id, TaskStatus::Cancelled)?;
            }
        }
        o.settled = true;
        if o.detail.is_empty() {
            o.detail = "Stopped before it finished.".into();
        }
    }
    r.finished_at = Some(Utc::now());
    save_rounds(store, &all)
}

fn finished(s: TaskStatus) -> bool {
    matches!(
        s,
        TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled | TaskStatus::NeedsReview
    )
}

/// Does `text` contain `pattern` (ignoring case; `re:` for a regex)?
pub fn has(text: &str, pattern: &str) -> bool {
    match pattern.strip_prefix("re:") {
        Some(re) => regex::Regex::new(&format!("(?i){re}")).is_ok_and(|r| r.is_match(text)),
        None => text.to_lowercase().contains(&pattern.to_lowercase()),
    }
}

/// What is wrong with `text` against `must` and `must_not`, if anything.
fn text_problems(text: &str, must: &[String], must_not: &[String]) -> Vec<String> {
    let show = |p: &str| p.strip_prefix("re:").unwrap_or(p).to_string();
    let mut out: Vec<String> = must
        .iter()
        .filter(|p| !has(text, p))
        .map(|p| format!("missing \"{}\"", show(p)))
        .collect();
    out.extend(
        must_not
            .iter()
            .filter(|p| has(text, p))
            .map(|p| format!("still has \"{}\"", show(p))),
    );
    out
}

/// Check a finished bench task. `Ok(None)`: not decided yet (a score is
/// still to come).
pub fn judge(
    store: &Store,
    task: &Task,
    bench: &BenchTask,
    score_wait_over: bool,
) -> Result<Option<(bool, String)>> {
    if task.status == TaskStatus::Cancelled {
        return Ok(Some((false, "Cancelled before it finished.".into())));
    }
    let runs = store.list_runs(Some(task.id))?;
    let last = runs.iter().max_by_key(|r| r.id);
    let answer = last
        .map(|r| crate::runner::visible(&r.output))
        .unwrap_or_default();
    if task.status == TaskStatus::Failed {
        let why = last
            .and_then(|r| r.error.clone())
            .unwrap_or_else(|| "it failed".into());
        return Ok(Some((false, format!("Failed: {}", first_line(&why)))));
    }
    let dir = task.workspace.as_deref().map(PathBuf::from);
    let mut problems = Vec::new();
    for c in &bench.checks {
        match c {
            Check::Answer { must, must_not } => {
                for p in text_problems(&answer, must, must_not) {
                    problems.push(format!("The answer is {p}"));
                }
            }
            Check::File {
                path,
                must,
                must_not,
            } => {
                let Some(d) = dir.as_ref() else {
                    problems.push(format!("{path}: the task had no folder"));
                    continue;
                };
                match std::fs::read_to_string(d.join(safe_rel(path)?)) {
                    Ok(body) => {
                        for p in text_problems(&body, must, must_not) {
                            problems.push(format!("{path} is {p}"));
                        }
                    }
                    Err(_) => problems.push(format!("{path} was not written")),
                }
            }
            Check::Command { command } => {
                let Some(d) = dir.as_ref() else {
                    problems.push(format!("`{command}`: the task had no folder"));
                    continue;
                };
                let (ok, out) = run_command(d, command);
                if !ok {
                    problems.push(format!("`{command}` failed: {}", first_line(&out)));
                }
            }
            Check::Score { min } => {
                let grade = last.and_then(|r| store.latest_grades().ok()?.remove(&r.id));
                match grade.and_then(|g| g.score) {
                    Some(s) if s >= *min => {}
                    Some(s) => problems.push(format!("Scored {s:.1}, under {min}")),
                    None if score_wait_over => return Ok(Some((false, UNSCORED.to_string()))),
                    None => return Ok(None),
                }
            }
        }
    }
    Ok(Some(if problems.is_empty() {
        (true, "Passed every check.".into())
    } else {
        (false, problems.join("; "))
    }))
}

/// Said of a task the review model never scored; it is left out of the
/// pass rate rather than counted as a fail.
pub const UNSCORED: &str =
    "No score came: choose a review model in Settings so the bench can judge this one.";

/// Run a check command in a folder, waiting at most ten minutes. Blocks:
/// call it off the async threads.
fn run_command(dir: &Path, command: &str) -> (bool, String) {
    use crate::quiet::NoWindow;
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd.no_window()
        .current_dir(dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let Ok(mut child) = cmd.spawn() else {
        return (false, format!("could not start {command}"));
    };
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > std::time::Duration::from_secs(600) => {
                let _ = child.kill();
                return (false, "took over ten minutes".into());
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(200)),
            Err(e) => return (false, e.to_string()),
        }
    }
    match child.wait_with_output() {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stderr).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stdout));
            (o.status.success(), text)
        }
        Err(e) => (false, e.to_string()),
    }
}

fn first_line(s: &str) -> String {
    let l = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    l.chars().take(200).collect()
}

/// Settle what can be settled in the open rounds: check finished tasks,
/// count tasks that stopped to ask you as fails, and close a round when
/// every task is settled. Returns rounds that just finished.
pub fn settle(store: &Store) -> Result<Vec<Round>> {
    let mut all = rounds(store)?;
    let list = tasks(store)?;
    let mut just = Vec::new();
    let now = Utc::now();
    for r in all.iter_mut().filter(|r| !r.done()) {
        for o in r.outcomes.iter_mut().filter(|o| !o.settled) {
            let Some(task) = store.get_task(o.task_id)? else {
                o.settled = true;
                o.passed = Some(false);
                o.detail = "The task was deleted.".into();
                continue;
            };
            let runs = store.list_runs(Some(task.id))?;
            if let Some(last) = runs.iter().max_by_key(|r| r.id) {
                o.model = Some(last.model.clone());
                let first = runs
                    .iter()
                    .map(|r| r.started_at)
                    .min()
                    .unwrap_or(last.started_at);
                if let Some(f) = last.finished_at {
                    o.seconds =
                        Some(((f - first).num_milliseconds() as f64 / 100.0).round() / 10.0);
                }
            }
            if matches!(task.status, TaskStatus::Waiting | TaskStatus::Blocked)
                && now - task.updated_at > Duration::minutes(WAITING_MINUTES)
            {
                store.set_task_status(task.id, TaskStatus::Cancelled)?;
                o.settled = true;
                o.passed = Some(false);
                let why = store
                    .list_notes(task.id)?
                    .into_iter()
                    .rev()
                    .find(|n| n.author != "you")
                    .map(|n| first_line(&n.body))
                    .unwrap_or_default();
                o.detail = format!(
                    "{}{}",
                    if task.status == TaskStatus::Blocked {
                        "Stopped: it was blocked (often an approval it needed)."
                    } else {
                        "Stopped and waited for you instead of finishing."
                    },
                    if why.is_empty() {
                        String::new()
                    } else {
                        format!(" {why}")
                    }
                );
                continue;
            }
            if !finished(task.status) {
                continue;
            }
            let Some(b) = list.iter().find(|b| b.key == o.key) else {
                o.settled = true;
                o.detail = "Its bench task was removed.".into();
                continue;
            };
            let wait_over = now - task.updated_at > Duration::hours(SCORE_HOURS);
            if let Some((passed, detail)) = judge(store, &task, b, wait_over)? {
                o.settled = true;
                o.passed = (detail != UNSCORED).then_some(passed);
                o.detail = detail;
            }
        }
        if r.outcomes.iter().all(|o| o.settled) {
            r.finished_at = Some(now);
            just.push(r.clone());
        }
    }
    save_rounds(store, &all)?;
    Ok(just)
}

/// Is a nightly round due? Once a day, not while one is running.
pub fn nightly_due(store: &Store) -> Result<bool> {
    let s = settings(store)?;
    if !s.runs_by_itself() {
        return Ok(false);
    }
    let all = rounds(store)?;
    if all.iter().any(|r| !r.done()) {
        return Ok(false);
    }
    Ok(all
        .iter()
        .filter(|r| r.label == "nightly")
        .map(|r| r.started_at)
        .max()
        .is_none_or(|t| Utc::now() - t > Duration::hours(20)))
}

/// When a round ran, how many passed, how many were judged, and why it ran.
pub type Point = (DateTime<Utc>, usize, usize, String);

/// Pass rates of finished rounds, oldest first, for the trend.
pub fn trend(store: &Store) -> Result<Vec<Point>> {
    let mut v: Vec<_> = rounds(store)?
        .into_iter()
        .filter(|r| r.done() && r.judged() > 0)
        .map(|r| (r.started_at, r.passed(), r.judged(), r.label.clone()))
        .collect();
    v.reverse();
    Ok(v)
}

/// The newest finished round and the one before it, for Home:
/// `{"passed", "judged", "before": [passed, judged], "running"}`.
pub fn headline(store: &Store) -> Result<Option<serde_json::Value>> {
    let all = rounds(store)?;
    let running = all.iter().any(|r| !r.done());
    let mut done = all
        .iter()
        .filter(|r| r.done() && r.judged() > 0 && r.model.is_none());
    let Some(last) = done.next() else {
        return Ok(running.then(|| serde_json::json!({"running": true})));
    };
    let before = done.next().map(|r| [r.passed(), r.judged()]);
    Ok(Some(serde_json::json!({
        "passed": last.passed(), "judged": last.judged(), "at": last.started_at,
        "before": before, "running": running,
    })))
}

/// One line for the morning report or a notice.
pub fn summary(r: &Round) -> String {
    let mut s = format!("Bench: {} of {} passed", r.passed(), r.judged());
    if let Some(m) = &r.model {
        s.push_str(&format!(" with {m}"));
    }
    s.push('.');
    s
}

fn bt(
    key: &str,
    skill: &str,
    profile: Option<&str>,
    title: &str,
    spec: &str,
    files: &[(&str, &str)],
    checks: Vec<Check>,
) -> BenchTask {
    BenchTask {
        key: key.into(),
        title: title.into(),
        spec: spec.into(),
        skill: skill.into(),
        profile: profile.map(str::to_string),
        files: files
            .iter()
            .map(|(p, b)| (p.to_string(), b.to_string()))
            .collect(),
        checks,
        from_task: None,
        active: true,
        built_in: true,
        joining: false,
    }
}

fn answer(must: &[&str], must_not: &[&str]) -> Check {
    Check::Answer {
        must: must.iter().map(|s| s.to_string()).collect(),
        must_not: must_not.iter().map(|s| s.to_string()).collect(),
    }
}

fn file(path: &str, must: &[&str], must_not: &[&str]) -> Check {
    Check::File {
        path: path.into(),
        must: must.iter().map(|s| s.to_string()).collect(),
        must_not: must_not.iter().map(|s| s.to_string()).collect(),
    }
}

/// The starter bench: small tasks of the kinds you hand Forge, each
/// checkable without the internet or a compiler, so they work on day one.
/// Add your own from finished tasks with "Add to bench".
pub fn built_in() -> Vec<BenchTask> {
    vec![
        bt(
            "fix-mean",
            "coding",
            Some("coder"),
            "Fix the average in stats.py",
            "stats.py has a function mean(xs) that gives the wrong result: mean([2, 4, 6]) should be 4. Fix the bug in the file. Change nothing else.",
            &[("stats.py", "def mean(xs):\n    \"\"\"The average of a list of numbers.\"\"\"\n    return sum(xs) / (len(xs) - 1)\n\n\ndef total(xs):\n    return sum(xs)\n")],
            vec![file("stats.py", &["re:sum\\(xs\\)\\s*/\\s*len\\(xs\\)", "def total"], &["re:len\\(xs\\)\\s*-\\s*1"])],
        ),
        bt(
            "add-word-count",
            "coding",
            Some("coder"),
            "Add word_count to text_utils.py",
            "Add a function word_count(text) to text_utils.py that returns how many words the text has (words are separated by any whitespace; an empty string has 0 words). Keep the existing function.",
            &[("text_utils.py", "def shout(text):\n    return text.upper() + \"!\"\n")],
            vec![file("text_utils.py", &["def word_count", "def shout", "re:split\\("], &[])],
        ),
        bt(
            "rename-setting",
            "coding",
            Some("coder"),
            "Rename the timeout setting",
            "Rename the setting timeout_secs to timeout_seconds everywhere in this folder (config.json and app.py), so the app still reads it.",
            &[
                ("config.json", "{\n  \"name\": \"demo\",\n  \"timeout_secs\": 30\n}\n"),
                ("app.py", "import json\n\nwith open(\"config.json\") as f:\n    cfg = json.load(f)\n\nprint(\"Timeout:\", cfg[\"timeout_secs\"])\n"),
            ],
            vec![
                file("config.json", &["\"timeout_seconds\"", "30"], &["timeout_secs\""]),
                file("app.py", &["timeout_seconds"], &["timeout_secs\""]),
            ],
        ),
        bt(
            "write-tests",
            "coding",
            Some("coder"),
            "Write tests for calc.py",
            "Write unit tests for both functions in calc.py, using Python's unittest, in a new file test_calc.py. Cover a negative number too.",
            &[("calc.py", "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n")],
            vec![file("test_calc.py", &["import unittest", "add(", "sub(", "re:-\\d"], &[])],
        ),
        bt(
            "fix-js-compare",
            "coding",
            Some("coder"),
            "Fix the empty-cart check",
            "cart.js says the cart is empty even when it has items. Find the bug and fix it in the file.",
            &[("cart.js", "function isEmpty(cart) {\n  let count = cart.items.length;\n  if (count = 0) {\n    return true;\n  }\n  return false;\n}\n\nmodule.exports = { isEmpty };\n")],
            vec![file("cart.js", &["re:count\\s*===?\\s*0"], &["re:count\\s*=\\s*0\\s*\\)"])],
        ),
        bt(
            "csv-total",
            "data",
            Some("coder"),
            "Total North sales",
            "sales.csv lists sales by region. What is the total amount for the North region? Give the number.",
            &[("sales.csv", "region,amount\nNorth,120.25\nSouth,99.50\nNorth,310.75\nEast,42.00\nNorth,803.50\nSouth,10.00\n")],
            vec![answer(&["re:1,?234\\.5"], &[])],
        ),
        bt(
            "json-adults",
            "data",
            Some("coder"),
            "List the adults",
            "people.json lists people and their ages. Write adults.json: a JSON list of the names of everyone aged 18 or over, sorted A to Z.",
            &[("people.json", "[\n  {\"name\": \"Mere\", \"age\": 34},\n  {\"name\": \"Sam\", \"age\": 12},\n  {\"name\": \"Aroha\", \"age\": 18},\n  {\"name\": \"Ben\", \"age\": 17},\n  {\"name\": \"Lina\", \"age\": 61}\n]\n")],
            vec![file("adults.json", &["re:aroha[\\s\\S]*lina[\\s\\S]*mere"], &["Sam", "Ben"])],
        ),
        bt(
            "count-md",
            "general",
            Some("coder"),
            "Count the notes",
            "How many Markdown (.md) files are in this folder, including subfolders? Answer with the number.",
            &[
                ("a.md", "# A\n"),
                ("b.txt", "b\n"),
                ("notes/c.md", "# C\n"),
                ("notes/d.md", "# D\n"),
                ("notes/e.txt", "e\n"),
            ],
            vec![answer(&["re:\\b(3|three)\\b"], &[])],
        ),
        bt(
            "collect-todos",
            "general",
            Some("coder"),
            "Collect the TODOs",
            "Find every line containing TODO in the files of this folder and write them to todos.md, one per line, each with the file it came from.",
            &[
                ("main.py", "# TODO: handle empty input\nprint('hi')\n"),
                ("docs/guide.md", "Intro\nTODO: add screenshots\n"),
                ("web/app.js", "// TODO: cache results\nconsole.log(1);\n"),
            ],
            vec![file(
                "todos.md",
                &["handle empty input", "add screenshots", "cache results", "main.py", "guide.md", "app.js"],
                &[],
            )],
        ),
        bt(
            "weekday",
            "reasoning",
            Some("chat"),
            "Which weekday",
            "What day of the week is 15 March 2027?",
            &[],
            vec![answer(&["Monday"], &["Tuesday", "Sunday"])],
        ),
        bt(
            "power-cost",
            "reasoning",
            Some("chat"),
            "Cost of a GPU run",
            "A graphics card draws 450 W for 3.5 hours. Power costs 29.55 NZ cents per kWh. How much does that cost in NZD, to the nearest cent?",
            &[],
            vec![answer(&["re:0\\.47|47 ?c"], &[])],
        ),
        bt(
            "logic-order",
            "reasoning",
            Some("chat"),
            "Who finished first",
            "Ana, Ben and Cal ran a race. Ben finished after Cal. Ana did not finish last. Cal did not win. Who won? Name the winner.",
            &[],
            vec![answer(&["Ana"], &[])],
        ),
        bt(
            "json-only",
            "general",
            Some("chat"),
            "Answer in JSON only",
            "Reply with only a JSON object, no other text: {\"city\": the capital of Australia, \"country\": \"Australia\"}.",
            &[],
            vec![answer(&["re:^\\s*(```json\\s*)?\\{", "Canberra"], &["Sydney"])],
        ),
        bt(
            "polite-email",
            "writing",
            Some("chat"),
            "Make this email polite",
            "Rewrite this email so it is polite and clear, keeping every fact: \"Your invoice is wrong AGAIN. Fix it ASAP. Total should be $420 not $480. Need it by Friday 12 December.\"",
            &[],
            vec![
                answer(&["420", "480", "12 December"], &["ASAP", "AGAIN"]),
                Check::Score { min: 7.0 },
            ],
        ),
        bt(
            "three-bullets",
            "writing",
            Some("chat"),
            "Summarise in three points",
            "Summarise this in exactly three bullet points, each under 15 words:\n\nThe council will close Queen Street to cars from 1 March to build a cycleway. Buses will use Albert Street instead. Shops stay open, with deliveries allowed before 7am. The work should take about eight months and cost $14 million, paid mostly by the transport agency.",
            &[],
            vec![
                answer(&["re:^\\s*[-*•][^\\n]+\\n\\s*[-*•][^\\n]+\\n\\s*[-*•][^\\n]+\\s*$"], &[]),
                Check::Score { min: 7.0 },
            ],
        ),
        bt(
            "plan-steps",
            "general",
            Some("chat"),
            "Plan a small job",
            "I want to back up my photos folder to an external drive every Sunday night on Windows. List the steps to set this up, simply, for someone who is not technical.",
            &[],
            vec![answer(&["re:task scheduler|file history|robocopy"], &[]), Check::Score { min: 7.0 }],
        ),
    ]
}

#[cfg(test)]
mod tests {

    #[test]
    fn skip_tonight_holds_the_nightly_round() {
        let store = Store::open_in_memory().unwrap();
        assert!(nightly_due(&store).unwrap());
        let s = skip_tonight(&store).unwrap();
        assert!(s.skipping());
        assert!(!nightly_due(&store).unwrap());
        let mut s = settings(&store).unwrap();
        s.skip_until = Some(Utc::now() - Duration::minutes(1));
        save_settings(&store, &s).unwrap();
        assert!(
            nightly_due(&store).unwrap(),
            "over once the time has passed"
        );
        // Settings saved before 0.49.1 still load.
        store
            .set_setting(SETTINGS_KEY, &serde_json::json!({"nightly": false}))
            .unwrap();
        assert!(!settings(&store).unwrap().nightly);
    }

    use super::*;

    #[test]
    fn a_locked_bench_takes_new_tasks_for_its_next_version() {
        let store = Store::open_in_memory().unwrap();
        let first = version_of(&tasks(&store).unwrap());
        let mine = BenchTask {
            key: "mine".into(),
            title: "Mine".into(),
            spec: "Do it".into(),
            skill: "general".into(),
            profile: None,
            files: BTreeMap::new(),
            checks: vec![Check::Score { min: 7.0 }],
            from_task: None,
            active: true,
            built_in: false,
            joining: false,
        };
        let t = put_task(&store, mine.clone()).unwrap();
        assert!(t.joining && !t.active, "locked: it waits");
        assert_eq!(version_of(&tasks(&store).unwrap()), first);
        assert!(
            put_task(&store, mine.clone()).is_err(),
            "can't change one it has"
        );
        assert!(set_active(&store, "mine", true).is_err());
        assert_eq!(new_version(&store).unwrap(), 1);
        assert_ne!(version_of(&tasks(&store).unwrap()), first);
        set_locked(&store, false).unwrap();
        assert!(set_active(&store, "mine", false).is_ok());
    }

    #[test]
    fn repeats_count_by_most_runs() {
        let o = |key: &str, attempt: u32, passed: Option<bool>| Outcome {
            key: key.into(),
            task_id: 1,
            attempt,
            passed,
            detail: String::new(),
            model: None,
            seconds: None,
            settled: true,
        };
        let r = Round {
            batch: "b".into(),
            label: "manual".into(),
            model: None,
            tuning: None,
            version: String::new(),
            started_at: Utc::now(),
            finished_at: Some(Utc::now()),
            outcomes: vec![
                o("a", 0, Some(true)),
                o("a", 1, Some(true)),
                o("a", 2, Some(true)),
                o("b", 0, Some(true)),
                o("b", 1, Some(false)),
                o("b", 2, Some(true)),
                o("c", 0, Some(false)),
                o("c", 1, Some(true)),
                o("c", 2, Some(false)),
                o("d", 0, None),
                o("d", 1, None),
                o("d", 2, None),
            ],
            repeats: 3,
            bench_version: String::new(),
        };
        assert_eq!((r.passed(), r.passed_every(), r.judged()), (2, 1, 3));
    }

    #[test]
    fn a_round_runs_each_task_as_often_as_set() {
        let store = Store::open_in_memory().unwrap();
        let dir = std::env::temp_dir().join(format!("forge-bench-rep-{}", std::process::id()));
        let n = tasks(&store).unwrap().iter().filter(|t| t.active).count();
        let r = start_round(&store, &dir, "manual", None, None).unwrap();
        assert_eq!((r.repeats, r.outcomes.len()), (3, n * 3));
        assert!(!r.bench_version.is_empty());
        stop_round(&store, &r.batch).unwrap();
        let night = start_round(&store, &dir, "nightly", None, None).unwrap();
        assert_eq!(night.outcomes.len(), n);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_checks_match_words_and_patterns() {
        assert!(has("The total is 1,234.50", "re:1,?234\\.5"));
        assert!(has("MONDAY it is", "monday"));
        assert!(!has("Tuesday", "monday"));
        let p = text_problems("ok ASAP", &["ok".into(), "fine".into()], &["asap".into()]);
        assert_eq!(p, vec!["missing \"fine\"", "still has \"asap\""]);
    }

    #[test]
    fn built_in_checks_are_valid_and_pass_on_good_answers() {
        let store = Store::open_in_memory().unwrap();
        set_locked(&store, false).unwrap();
        for t in built_in() {
            put_task(&store, t).unwrap();
        }
        let good = [
            ("csv-total", "The North total is 1234.50."),
            ("count-md", "There are 3 Markdown files."),
            ("weekday", "15 March 2027 is a Monday."),
            ("power-cost", "About $0.47 NZD."),
            ("logic-order", "Ana won."),
            ("json-only", "{\"city\": \"Canberra\", \"country\": \"Australia\"}"),
            ("three-bullets", "- Queen Street closes to cars from 1 March.\n- Buses move to Albert Street.\n- Eight months, $14 million."),
        ];
        let list = tasks(&store).unwrap();
        for (key, text) in good {
            let t = list.iter().find(|t| t.key == key).unwrap();
            for c in &t.checks {
                if let Check::Answer { must, must_not } = c {
                    assert!(text_problems(text, must, must_not).is_empty(), "{key}");
                }
            }
        }
        // The broken starting files fail their own checks.
        for t in &list {
            for c in &t.checks {
                if let Check::File {
                    path,
                    must,
                    must_not,
                } = c
                {
                    if let Some(body) = t.files.get(path) {
                        assert!(!text_problems(body, must, must_not).is_empty(), "{}", t.key);
                    }
                }
            }
        }
    }

    #[test]
    fn fixed_files_pass() {
        let ok =
            "def mean(xs):\n    return sum(xs) / len(xs)\n\ndef total(xs):\n    return sum(xs)\n";
        let t = built_in()
            .into_iter()
            .find(|t| t.key == "fix-mean")
            .unwrap();
        let Check::File { must, must_not, .. } = &t.checks[0] else {
            panic!()
        };
        assert!(text_problems(ok, must, must_not).is_empty());
        let js = "if (count === 0) {";
        let t = built_in()
            .into_iter()
            .find(|t| t.key == "fix-js-compare")
            .unwrap();
        let Check::File { must, must_not, .. } = &t.checks[0] else {
            panic!()
        };
        assert!(text_problems(js, must, must_not).is_empty());
    }

    #[test]
    fn one_switch_says_whether_the_bench_runs() {
        let store = Store::open_in_memory().unwrap();
        // Older settings with the nightly round off read as "only when I press Run".
        store
            .set_setting(SETTINGS_KEY, &serde_json::json!({"nightly": false}))
            .unwrap();
        let mut s = settings(&store).unwrap();
        assert_eq!(s.mode(), Mode::Manual);
        assert!(!s.runs_by_itself() && s.may_run());
        assert!(!nightly_due(&store).unwrap());
        s.set_mode(Mode::On);
        assert!(s.nightly && s.runs_by_itself());
        s.set_mode(Mode::Off);
        save_settings(&store, &s).unwrap();
        let dir = std::env::temp_dir().join(format!("forge-bench-off-{}", std::process::id()));
        let e = start_round(&store, &dir, "manual", None, None).unwrap_err();
        assert!(e.to_string().contains("switched off"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_stay_inside_the_folder() {
        assert!(safe_rel("data/a.csv").is_ok());
        assert!(safe_rel("../x").is_err());
        assert!(safe_rel("/etc/passwd").is_err());
        assert!(safe_rel("C:\\x").is_err() || cfg!(not(windows)));
    }

    #[test]
    fn a_round_queues_tasks_with_their_files_and_settles() {
        let store = Store::open_in_memory().unwrap();
        save_settings(
            &store,
            &Settings {
                locked: false,
                repeats: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("forge-bench-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let only = built_in()
            .into_iter()
            .find(|t| t.key == "fix-mean")
            .unwrap();
        save_tasks(&store, &[only]).unwrap();
        let r = start_round(&store, &dir, "manual", Some("m"), None).unwrap();
        assert_eq!(r.outcomes.len(), 1);
        assert!(start_round(&store, &dir, "manual", None, None).is_err());
        let task = store.get_task(r.outcomes[0].task_id).unwrap().unwrap();
        assert_eq!(task.status, TaskStatus::Queued);
        assert!(is_bench(&task));
        let ws = PathBuf::from(task.workspace.clone().unwrap());
        assert!(ws.join("stats.py").is_file());
        // The model fixes it and finishes.
        std::fs::write(
            ws.join("stats.py"),
            "def mean(xs):\n    return sum(xs) / len(xs)\n\ndef total(xs):\n    return sum(xs)\n",
        )
        .unwrap();
        store.set_task_status(task.id, TaskStatus::Done).unwrap();
        let just = settle(&store).unwrap();
        assert_eq!(just.len(), 1);
        assert_eq!(just[0].passed(), 1);
        assert_eq!(trend(&store).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
