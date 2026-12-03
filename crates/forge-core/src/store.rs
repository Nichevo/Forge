//! SQLite storage for projects, tasks, runs and resource samples.

use std::path::Path;
use std::str::FromStr;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

use crate::monitor::Sample;
use crate::ollama::ChatStats;

/// Bump when adding a migration below.
const SCHEMA_VERSION: i64 = 26;

const MIGRATION_1: &str = r#"
CREATE TABLE projects (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    root        TEXT,
    created_at  TEXT NOT NULL
);
CREATE TABLE tasks (
    id          INTEGER PRIMARY KEY,
    project_id  INTEGER NOT NULL REFERENCES projects(id),
    title       TEXT NOT NULL,
    spec        TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL DEFAULT 'general',
    model       TEXT,
    status      TEXT NOT NULL DEFAULT 'ready',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);
CREATE TABLE runs (
    id                 INTEGER PRIMARY KEY,
    task_id            INTEGER NOT NULL REFERENCES tasks(id),
    attempt            INTEGER NOT NULL,
    model              TEXT NOT NULL,
    num_ctx            INTEGER,
    status             TEXT NOT NULL,
    started_at         TEXT NOT NULL,
    finished_at        TEXT,
    output             TEXT NOT NULL DEFAULT '',
    error              TEXT,
    prompt_tokens      INTEGER,
    completion_tokens  INTEGER,
    tokens_per_second  REAL,
    load_ms            INTEGER,
    total_ms           INTEGER
);
CREATE TABLE resource_samples (
    id             INTEGER PRIMARY KEY,
    run_id         INTEGER REFERENCES runs(id),
    taken_at       TEXT NOT NULL,
    gpu_name       TEXT,
    gpu_util       INTEGER,
    vram_used_mb   INTEGER,
    vram_total_mb  INTEGER,
    gpu_temp_c     INTEGER,
    power_w        REAL,
    ram_used_mb    INTEGER NOT NULL,
    ram_total_mb   INTEGER NOT NULL,
    cpu_percent    REAL NOT NULL
);
CREATE INDEX idx_tasks_project ON tasks(project_id);
CREATE INDEX idx_runs_task ON runs(task_id);
CREATE INDEX idx_samples_run ON resource_samples(run_id);
"#;

/// Version 2: record which backend (this PC, another PC, a cloud API) a task
/// is pinned to and which one each run used.
const MIGRATION_2: &str = r#"
ALTER TABLE tasks ADD COLUMN backend TEXT;
ALTER TABLE runs ADD COLUMN backend TEXT;
"#;

/// Version 3: Phase 1. Permission profiles, the task conversation, the run
/// event log, approvals, schedules and paired devices.
const MIGRATION_3: &str = r#"
ALTER TABLE projects ADD COLUMN check_cmd TEXT;
ALTER TABLE tasks ADD COLUMN profile TEXT;
ALTER TABLE tasks ADD COLUMN reviewer TEXT;
ALTER TABLE tasks ADD COLUMN handbacks INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN workspace TEXT;
ALTER TABLE tasks ADD COLUMN branch TEXT;
ALTER TABLE tasks ADD COLUMN resume_run INTEGER;
CREATE TABLE run_events (
    id      INTEGER PRIMARY KEY,
    run_id  INTEGER NOT NULL REFERENCES runs(id),
    seq     INTEGER NOT NULL,
    at      TEXT NOT NULL,
    kind    TEXT NOT NULL,
    data    TEXT NOT NULL,
    UNIQUE (run_id, seq)
);
CREATE TABLE task_notes (
    id       INTEGER PRIMARY KEY,
    task_id  INTEGER NOT NULL REFERENCES tasks(id),
    at       TEXT NOT NULL,
    author   TEXT NOT NULL,
    kind     TEXT NOT NULL,
    body     TEXT NOT NULL
);
CREATE TABLE approvals (
    id          INTEGER PRIMARY KEY,
    task_id     INTEGER NOT NULL REFERENCES tasks(id),
    run_id      INTEGER REFERENCES runs(id),
    created_at  TEXT NOT NULL,
    action      TEXT NOT NULL,
    reason      TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'pending',
    decided_at  TEXT,
    decided_by  TEXT,
    note        TEXT
);
CREATE TABLE schedules (
    id             INTEGER PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE,
    cron           TEXT NOT NULL,
    template       TEXT NOT NULL,
    enabled        INTEGER NOT NULL DEFAULT 1,
    last_fired_at  TEXT,
    created_at     TEXT NOT NULL
);
CREATE TABLE devices (
    id            INTEGER PRIMARY KEY,
    name          TEXT NOT NULL UNIQUE,
    token_hash    TEXT NOT NULL UNIQUE,
    role          TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    last_seen_at  TEXT,
    revoked_at    TEXT
);
CREATE INDEX idx_events_run ON run_events(run_id, seq);
CREATE INDEX idx_notes_task ON task_notes(task_id);
CREATE INDEX idx_approvals_status ON approvals(status);
"#;

/// Version 4: Phase 2. Roles, playbook steps that wait for earlier ones,
/// what each run achieved (for scorecards), your ratings, and the model
/// registry.
const MIGRATION_4: &str = r#"
ALTER TABLE tasks ADD COLUMN role TEXT;
ALTER TABLE tasks ADD COLUMN after_task INTEGER REFERENCES tasks(id);
ALTER TABLE tasks ADD COLUMN batch TEXT;
ALTER TABLE runs ADD COLUMN outcome TEXT;
ALTER TABLE runs ADD COLUMN kind TEXT;
ALTER TABLE runs ADD COLUMN role TEXT;
ALTER TABLE runs ADD COLUMN check_passed INTEGER;
ALTER TABLE runs ADD COLUMN review_accepted INTEGER;
ALTER TABLE runs ADD COLUMN rating INTEGER;
ALTER TABLE runs ADD COLUMN rating_note TEXT;
CREATE TABLE models (
    id              INTEGER PRIMARY KEY,
    backend         TEXT NOT NULL,
    name            TEXT NOT NULL,
    size_mb         INTEGER,
    family          TEXT,
    parameter_size  TEXT,
    quantization    TEXT,
    context_length  INTEGER,
    capabilities    TEXT NOT NULL DEFAULT '',
    first_seen      TEXT NOT NULL,
    last_seen       TEXT NOT NULL,
    UNIQUE (backend, name)
);
CREATE INDEX idx_tasks_after ON tasks(after_task);
CREATE INDEX idx_tasks_batch ON tasks(batch);
"#;

/// Version 5: Phase 3. Epics a planner split into tasks, with the
/// requirements each task covers; versioned prompts; what cloud models cost.
const MIGRATION_5: &str = r#"
CREATE TABLE epics (
    id            INTEGER PRIMARY KEY,
    project_id    INTEGER NOT NULL REFERENCES projects(id),
    goal          TEXT NOT NULL,
    spec          TEXT NOT NULL DEFAULT '',
    requirements  TEXT NOT NULL,
    planner       TEXT,
    created_at    TEXT NOT NULL
);
ALTER TABLE tasks ADD COLUMN epic_id INTEGER REFERENCES epics(id);
ALTER TABLE tasks ADD COLUMN covers TEXT;
CREATE INDEX idx_tasks_epic ON tasks(epic_id);
CREATE TABLE prompts (
    name        TEXT NOT NULL,
    version     INTEGER NOT NULL,
    body        TEXT NOT NULL,
    note        TEXT NOT NULL DEFAULT '',
    created_at  TEXT NOT NULL,
    PRIMARY KEY (name, version)
);
ALTER TABLE runs ADD COLUMN prompts TEXT;
CREATE TABLE spend (
    id             INTEGER PRIMARY KEY,
    at             TEXT NOT NULL,
    task_id        INTEGER,
    run_id         INTEGER,
    backend        TEXT NOT NULL,
    model          TEXT NOT NULL,
    input_tokens   INTEGER NOT NULL,
    output_tokens  INTEGER NOT NULL,
    usd            REAL NOT NULL
);
CREATE INDEX idx_spend_at ON spend(at);
CREATE INDEX idx_spend_task ON spend(task_id);
CREATE TABLE settings (
    key    TEXT PRIMARY KEY,
    value  TEXT NOT NULL
);
CREATE TABLE problems (
    id        INTEGER PRIMARY KEY,
    first_at  TEXT NOT NULL,
    last_at   TEXT NOT NULL,
    count     INTEGER NOT NULL DEFAULT 1,
    level     TEXT NOT NULL,
    source    TEXT NOT NULL,
    task_id   INTEGER,
    run_id    INTEGER,
    summary   TEXT NOT NULL,
    detail    TEXT NOT NULL DEFAULT '',
    context   TEXT NOT NULL DEFAULT '{}',
    seen      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_problems_last ON problems(last_at);
"#;

/// Version 6: Phase 4. How each task runs Python: `shared`, `own:data`,
/// `off`; empty for the default.
const MIGRATION_6: &str = r#"
ALTER TABLE tasks ADD COLUMN sandbox TEXT;
"#;

/// Version 7: run a task later.
const MIGRATION_7: &str = r#"
ALTER TABLE tasks ADD COLUMN not_before TEXT;
"#;

/// Version 8: projects get a colour, a priority and defaults for new
/// tasks; a task can be bumped to start next.
const MIGRATION_8: &str = r#"
ALTER TABLE projects ADD COLUMN color TEXT;
ALTER TABLE projects ADD COLUMN priority INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN defaults TEXT;
ALTER TABLE tasks ADD COLUMN bump INTEGER NOT NULL DEFAULT 0;
"#;

/// Version 9: the mockup studio. Each saved copy of a mockup a task
/// wrote, and the comments you pinned on it.
const MIGRATION_9: &str = r#"
CREATE TABLE mockups (
    id          INTEGER PRIMARY KEY,
    task_id     INTEGER NOT NULL REFERENCES tasks(id),
    run_id      INTEGER,
    name        TEXT NOT NULL,
    version     INTEGER NOT NULL,
    file        TEXT NOT NULL,
    shot        TEXT,
    status      TEXT NOT NULL DEFAULT 'draft',
    created_at  TEXT NOT NULL
);
CREATE INDEX mockups_task ON mockups(task_id);
CREATE TABLE mockup_comments (
    id          INTEGER PRIMARY KEY,
    mockup_id   INTEGER NOT NULL REFERENCES mockups(id),
    x           REAL NOT NULL,
    y           REAL NOT NULL,
    target      TEXT,
    body        TEXT NOT NULL,
    sent        INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL
);
"#;

/// Schema 18: what Forge noticed on its nightly look (see `noticed.rs`).
const MIGRATION_18: &str = r#"
CREATE TABLE noticed (
    id        INTEGER PRIMARY KEY,
    key       TEXT NOT NULL,
    source    TEXT NOT NULL,
    kind      TEXT NOT NULL,
    title     TEXT NOT NULL,
    detail    TEXT NOT NULL DEFAULT '',
    fix       TEXT NOT NULL DEFAULT '',
    project   TEXT,
    link      TEXT,
    estimate  TEXT NOT NULL DEFAULT '',
    score     REAL NOT NULL DEFAULT 0,
    status    TEXT NOT NULL DEFAULT 'new',
    found_at  TEXT NOT NULL,
    until     TEXT,
    task_id   INTEGER
);
CREATE INDEX idx_noticed_key ON noticed(key);
CREATE INDEX idx_noticed_found ON noticed(found_at);
"#;

/// Schema 17: what an approval card explains: why the model wants the
/// action, what it does and where, and what happens next (JSON, see
/// `explain.rs`).
const MIGRATION_17: &str = r#"
ALTER TABLE approvals ADD COLUMN details TEXT NOT NULL DEFAULT '';
"#;

/// Schema 19: the feedback loop (see `feedback.rs` and `lookback.rs`):
/// what the weekly look back found, and the tools models reached for and
/// did not have.
const MIGRATION_19: &str = r#"
CREATE TABLE findings (
    id          INTEGER PRIMARY KEY,
    key         TEXT NOT NULL UNIQUE,
    found_at    TEXT NOT NULL,
    kind        TEXT NOT NULL,
    title       TEXT NOT NULL,
    detail      TEXT NOT NULL DEFAULT '',
    tasks       TEXT NOT NULL DEFAULT '[]',
    share       REAL,
    fix         TEXT,
    status      TEXT NOT NULL DEFAULT 'open',
    decided_at  TEXT,
    replay      TEXT
);
CREATE TABLE tool_gaps (
    id       INTEGER PRIMARY KEY,
    at       TEXT NOT NULL,
    task_id  INTEGER,
    run_id   INTEGER,
    model    TEXT NOT NULL DEFAULT '',
    kind     TEXT NOT NULL,
    name     TEXT NOT NULL,
    detail   TEXT NOT NULL DEFAULT ''
);
CREATE INDEX tool_gaps_name ON tool_gaps(name);
"#;

/// Schema 20: where an epic works. `space` is empty for the project's
/// folder, `own` for a folder of its own that every step shares, or a
/// folder on this PC. `python` is the container profile its steps share
/// (empty for the default, `off` for none).
const MIGRATION_20: &str = r#"
ALTER TABLE epics ADD COLUMN space TEXT NOT NULL DEFAULT '';
ALTER TABLE epics ADD COLUMN python TEXT NOT NULL DEFAULT '';
"#;

/// Schema 21: epics you archived, hidden from the list.
const MIGRATION_21: &str = r#"
ALTER TABLE epics ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
"#;

/// Schema 24: smarter schedules. Each schedule has a kind and stop rules
/// (`plan`) and where it is up to (`state`), both JSON (see
/// `schedule_plan.rs`); every run is kept with its outcome; and how well
/// models use the schedule tools is scored over time.
/// Schema 25: what each connection was read for, by whom (see
/// `connections.rs`).
const MIGRATION_25: &str = r#"
CREATE TABLE connection_reads (
    id          INTEGER PRIMARY KEY,
    connection  TEXT NOT NULL,
    who         TEXT NOT NULL,
    what        TEXT NOT NULL DEFAULT '',
    ok          INTEGER NOT NULL,
    chars       INTEGER NOT NULL DEFAULT 0,
    note        TEXT,
    at          TEXT NOT NULL
);
CREATE INDEX idx_connection_reads ON connection_reads(connection, at);
"#;

/// Schema 26: this PC's use, one row a minute (average and peak), kept
/// for 30 days, for This PC > Over time (see `usage.rs`).
const MIGRATION_26: &str = r#"
CREATE TABLE usage_minutes (
    at            TEXT PRIMARY KEY,
    cpu_avg       REAL NOT NULL,
    cpu_max       REAL NOT NULL,
    ram_avg_mb    REAL NOT NULL,
    ram_max_mb    REAL NOT NULL,
    ram_total_mb  REAL NOT NULL,
    vram_avg_mb   REAL,
    vram_max_mb   REAL,
    vram_total_mb REAL,
    gpu_avg       REAL,
    gpu_max       REAL,
    power_avg_w   REAL,
    down_avg_kbps REAL NOT NULL,
    down_max_kbps REAL NOT NULL,
    up_avg_kbps   REAL NOT NULL,
    up_max_kbps   REAL NOT NULL,
    models_max_mb REAL NOT NULL,
    forge_max_mb  REAL NOT NULL,
    tasks         INTEGER NOT NULL DEFAULT 0
);
"#;

const MIGRATION_24: &str = r#"
ALTER TABLE schedules ADD COLUMN plan TEXT NOT NULL DEFAULT '{}';
ALTER TABLE schedules ADD COLUMN state TEXT NOT NULL DEFAULT '{}';
CREATE TABLE schedule_runs (
    id           INTEGER PRIMARY KEY,
    schedule_id  INTEGER NOT NULL,
    task_id      INTEGER,
    n            INTEGER NOT NULL,
    stage        TEXT NOT NULL DEFAULT 'run',
    started_at   TEXT NOT NULL,
    ended_at     TEXT,
    outcome      TEXT NOT NULL DEFAULT 'running',
    note         TEXT NOT NULL DEFAULT '',
    score        REAL,
    model        TEXT NOT NULL DEFAULT ''
);
CREATE INDEX schedule_runs_schedule ON schedule_runs(schedule_id);
CREATE TABLE tool_scores (
    id       INTEGER PRIMARY KEY,
    at       TEXT NOT NULL,
    model    TEXT NOT NULL DEFAULT '',
    metric   TEXT NOT NULL,
    ok       INTEGER NOT NULL,
    task_id  INTEGER,
    source   TEXT NOT NULL DEFAULT 'task',
    detail   TEXT NOT NULL DEFAULT ''
);
CREATE INDEX tool_scores_at ON tool_scores(at);
"#;

/// Schema 22: what a noticed finding is based on, what acting on it does,
/// and how later looks kept it up to date.
const MIGRATION_22: &str = r#"
ALTER TABLE noticed ADD COLUMN evidence TEXT NOT NULL DEFAULT '[]';
ALTER TABLE noticed ADD COLUMN outcome TEXT NOT NULL DEFAULT '';
ALTER TABLE noticed ADD COLUMN updated_at TEXT;
ALTER TABLE noticed ADD COLUMN looks INTEGER NOT NULL DEFAULT 1;
ALTER TABLE noticed ADD COLUMN was TEXT;
"#;

/// Schema 23: how alike your models answer (see `variety.rs`), Two minds
/// on a task (1: two models answer, then a merge; 2: one of the two), and
/// the models an epic is locked to.
const MIGRATION_23: &str = r#"
ALTER TABLE tasks ADD COLUMN minds INTEGER NOT NULL DEFAULT 0;
ALTER TABLE epics ADD COLUMN models TEXT NOT NULL DEFAULT '';
CREATE TABLE variety_answers (
    id        INTEGER PRIMARY KEY,
    item      TEXT NOT NULL,
    skill     TEXT NOT NULL,
    model     TEXT NOT NULL,
    run_id    INTEGER,
    text      TEXT NOT NULL,
    correct   INTEGER,
    embedding TEXT,
    at        TEXT NOT NULL,
    UNIQUE(item, model)
);
CREATE INDEX variety_item ON variety_answers(item);
"#;

/// Version 10: epics that finish on their own. An epic has a stage, may
/// wait for you to approve its plan, keeps a proposed plan or re-plan, its
/// milestones and the assumptions it runs on, and a log of what its
/// supervisor did. A step can wait for several others (lanes) and belongs
/// to a milestone.
/// Schema 15: keys that let other tools and your other PCs reach memory,
/// and a log of what each one read.
/// Schema 16: answer scores from a review model (see `grading.rs`).
const MIGRATION_16: &str = r#"
CREATE TABLE grades (
    id            INTEGER PRIMARY KEY,
    run_id        INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    task_id       INTEGER NOT NULL,
    at            TEXT NOT NULL,
    judge_backend TEXT,
    judge         TEXT NOT NULL,
    score         REAL,
    parts         TEXT NOT NULL DEFAULT '[]',
    reason        TEXT NOT NULL DEFAULT '',
    error         TEXT,
    usd           REAL
);
CREATE INDEX grades_run ON grades(run_id);
CREATE INDEX grades_task ON grades(task_id);
"#;

const MIGRATION_15: &str = r#"
CREATE TABLE memory_keys (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL UNIQUE,
    token_hash   TEXT NOT NULL UNIQUE,
    access       TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    last_used_at TEXT,
    revoked_at   TEXT
);
CREATE TABLE memory_reads (
    id      INTEGER PRIMARY KEY,
    at      TEXT NOT NULL,
    reader  TEXT NOT NULL,
    action  TEXT NOT NULL,
    detail  TEXT NOT NULL,
    facts   TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX memory_reads_at ON memory_reads(at);
"#;

/// Schema 14: steps that split into child steps.
const MIGRATION_14: &str = r#"
ALTER TABLE tasks ADD COLUMN parent_id INTEGER REFERENCES tasks(id);
"#;

/// Schema 13: tasks that start only when you are away from the PC.
const MIGRATION_13: &str = r#"
ALTER TABLE tasks ADD COLUMN away INTEGER NOT NULL DEFAULT 0;
"#;

/// Schema 12: how much GPU memory each token of context takes, per model.
const MIGRATION_12: &str = r#"
ALTER TABLE models ADD COLUMN kv_per_token INTEGER;
"#;

/// Schema 11: the kind of skill each run needed (coding, writing…), so
/// scores from different roles and kinds of task add up.
const MIGRATION_11: &str = r#"
ALTER TABLE runs ADD COLUMN skill TEXT;
"#;

const MIGRATION_10: &str = r#"
ALTER TABLE epics ADD COLUMN stage TEXT NOT NULL DEFAULT 'planning';
ALTER TABLE epics ADD COLUMN review INTEGER NOT NULL DEFAULT 0;
ALTER TABLE epics ADD COLUMN proposal TEXT;
ALTER TABLE epics ADD COLUMN rounds INTEGER NOT NULL DEFAULT 0;
ALTER TABLE epics ADD COLUMN milestones TEXT NOT NULL DEFAULT '[]';
ALTER TABLE epics ADD COLUMN assumptions TEXT NOT NULL DEFAULT '[]';
ALTER TABLE tasks ADD COLUMN wait_for TEXT;
ALTER TABLE tasks ADD COLUMN milestone INTEGER;
ALTER TABLE tasks ADD COLUMN retries INTEGER NOT NULL DEFAULT 0;
CREATE TABLE epic_log (
    id       INTEGER PRIMARY KEY,
    epic_id  INTEGER NOT NULL REFERENCES epics(id),
    at       TEXT NOT NULL,
    kind     TEXT NOT NULL,
    text     TEXT NOT NULL
);
CREATE INDEX epic_log_epic ON epic_log(epic_id);
UPDATE epics SET stage = 'running'
 WHERE EXISTS (SELECT 1 FROM tasks t WHERE t.epic_id = epics.id AND t.kind != 'plan');
UPDATE epics SET stage = 'done'
 WHERE stage = 'running'
   AND NOT EXISTS (SELECT 1 FROM tasks t WHERE t.epic_id = epics.id AND t.kind != 'plan'
                   AND t.status NOT IN ('done', 'cancelled'));
"#;

/// One saved version of a mockup a task wrote.
#[derive(Debug, Clone, Serialize)]
pub struct Mockup {
    pub id: i64,
    pub task_id: i64,
    pub run_id: Option<i64>,
    /// Where the task wrote it, e.g. `design/settings.html`.
    pub name: String,
    pub version: i64,
    /// The saved copy.
    pub file: String,
    /// A screenshot of it, if one could be taken.
    pub shot: Option<String>,
    /// draft, approved or changes (you asked for changes).
    pub status: String,
    pub created_at: DateTime<Utc>,
}

/// A comment pinned on a mockup, at a point given as a fraction of its
/// width and height.
#[derive(Debug, Clone, Serialize)]
pub struct MockupComment {
    pub id: i64,
    pub mockup_id: i64,
    pub x: f64,
    pub y: f64,
    /// What was clicked, e.g. `button "Save"`.
    pub target: Option<String>,
    pub body: String,
    /// Sent to the task as a change to make.
    pub sent: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    Draft,
    Ready,
    Queued,
    Running,
    Checking,
    Done,
    Failed,
    NeedsReview,
    Blocked,
    /// Waiting for you: an answer, a decision, or work assigned to you.
    Waiting,
    /// Sent back by a check or a reviewer; will be retried.
    HandedBack,
    Cancelled,
    /// Paused by you: keeps what it has done, starts again when you resume.
    Paused,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Ready => "ready",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Checking => "checking",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::NeedsReview => "needs-review",
            Self::Blocked => "blocked",
            Self::Waiting => "waiting",
            Self::HandedBack => "handed-back",
            Self::Cancelled => "cancelled",
            Self::Paused => "paused",
        }
    }

    /// True once nothing more will happen without someone acting.
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

impl std::fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TaskStatus {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "draft" => Self::Draft,
            "ready" => Self::Ready,
            "queued" => Self::Queued,
            "running" => Self::Running,
            "checking" => Self::Checking,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "needs-review" => Self::NeedsReview,
            "blocked" => Self::Blocked,
            "waiting" => Self::Waiting,
            "handed-back" => Self::HandedBack,
            "cancelled" => Self::Cancelled,
            "paused" => Self::Paused,
            other => bail!("unknown task status '{other}'"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl FromStr for RunStatus {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            other => bail!("unknown run status '{other}'"),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Task {
    pub id: i64,
    pub project: String,
    pub title: String,
    pub spec: String,
    pub kind: String,
    pub model: Option<String>,
    /// Backend the task is pinned to, if any.
    pub backend: Option<String>,
    /// Permission profile; `None` means the configured default.
    pub profile: Option<String>,
    /// Model that reviews the result against the spec, if any.
    pub reviewer: Option<String>,
    /// Times the task has been handed back by a check or review.
    pub handbacks: i64,
    /// Folder the task works in (a git worktree for code projects).
    pub workspace: Option<String>,
    pub branch: Option<String>,
    /// Run to continue from when the task next runs (after a question or
    /// approval was answered).
    pub resume_run: Option<i64>,
    /// Role the task is handed to, e.g. `tester` (see `forge roles`).
    pub role: Option<String>,
    /// Task that must be done before this one starts (a playbook step).
    pub after_task: Option<i64>,
    /// Playbook run or bake-off this task belongs to.
    pub batch: Option<String>,
    /// Epic the planner made this task for.
    pub epic_id: Option<i64>,
    /// The epic's requirements this task covers, e.g. `["R1", "R3"]`.
    pub covers: Vec<String>,
    /// How it runs Python (see `sandbox::parse_choice`).
    pub sandbox: Option<String>,
    /// Do not start before this time ("run later").
    pub not_before: Option<DateTime<Utc>>,
    /// Starts only when you have been away from the PC for a while.
    #[serde(default)]
    pub away: bool,
    /// The step this one was split from.
    #[serde(default)]
    pub parent_id: Option<i64>,
    /// Start this one next, ahead of the queue ("do this next").
    #[serde(default)]
    pub bump: bool,
    /// More tasks that must be done before this one starts, besides
    /// `after_task` (an epic step that joins several lanes).
    #[serde(default)]
    pub wait_for: Vec<i64>,
    /// The epic milestone this step belongs to, counted from 0.
    #[serde(default)]
    pub milestone: Option<i64>,
    /// Times an epic's supervisor has tried this step again.
    #[serde(default)]
    pub retries: i64,
    /// Two minds: 1 when two models answer and a merge puts their answers
    /// together, 2 for one of those two answers, else 0.
    #[serde(default)]
    pub minds: i64,
    pub status: TaskStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub project: String,
    pub title: String,
    pub spec: String,
    pub kind: Option<String>,
    pub model: Option<String>,
    pub backend: Option<String>,
    pub profile: Option<String>,
    pub reviewer: Option<String>,
    /// Start queued for the background service instead of ready.
    pub queued: bool,
    pub role: Option<String>,
    pub after_task: Option<i64>,
    pub batch: Option<String>,
    pub epic_id: Option<i64>,
    pub covers: Vec<String>,
    pub sandbox: Option<String>,
    pub wait_for: Vec<i64>,
    pub milestone: Option<i64>,
}

/// One line of an epic's log.
#[derive(Debug, Clone, Serialize)]
pub struct EpicLogEntry {
    pub at: DateTime<Utc>,
    /// `plan`, `retry`, `replan`, `check`, `milestone`, `done` or `stuck`.
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Run {
    pub id: i64,
    pub task_id: i64,
    pub attempt: i64,
    pub backend: Option<String>,
    pub model: String,
    pub num_ctx: Option<u32>,
    pub status: RunStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub output: String,
    pub error: Option<String>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub tokens_per_second: Option<f64>,
    pub load_ms: Option<u64>,
    pub total_ms: Option<u64>,
    /// What the run came to for the task: `done`, `waiting`, `handed-back`
    /// or `failed`. `status` only says whether the run itself went through.
    pub outcome: Option<String>,
}

/// Summary of the resource samples taken during a run.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ResourceSummary {
    pub samples: u64,
    pub peak_vram_mb: Option<u64>,
    pub peak_gpu_util: Option<u32>,
    pub peak_ram_mb: u64,
    pub peak_gpu_temp_c: Option<u32>,
}

pub struct Store {
    pub(crate) conn: Connection,
}

/// One read of a connection, for its log.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConnectionRead {
    pub connection: String,
    /// `task #12`, `noticed` or `test`.
    pub who: String,
    pub what: String,
    pub ok: bool,
    pub chars: usize,
    pub note: Option<String>,
    pub at: DateTime<Utc>,
}

const FINDING_COLS: &str = "id, key, source, kind, title, detail, fix, project, link, estimate, score, status, found_at, until, task_id, evidence, outcome, updated_at, looks, was";

fn finding_row(r: &rusqlite::Row) -> rusqlite::Result<crate::noticed::Finding> {
    let found: String = r.get(12)?;
    let until: Option<String> = r.get(13)?;
    Ok(crate::noticed::Finding {
        id: r.get(0)?,
        key: r.get(1)?,
        source: r.get(2)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        detail: r.get(5)?,
        fix: r.get(6)?,
        project: r.get(7)?,
        link: r.get(8)?,
        estimate: r.get(9)?,
        score: r.get(10)?,
        status: r.get(11)?,
        found_at: parse_time(&found).map_err(to_sql_err)?,
        until: until
            .as_deref()
            .map(parse_time)
            .transpose()
            .map_err(to_sql_err)?,
        task_id: r.get(14)?,
        evidence: serde_json::from_str(&r.get::<_, String>(15)?).unwrap_or_default(),
        outcome: r.get(16)?,
        updated_at: r
            .get::<_, Option<String>>(17)?
            .as_deref()
            .map(parse_time)
            .transpose()
            .map_err(to_sql_err)?,
        looks: r.get(18)?,
        was: r.get(19)?,
    })
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

fn parse_time(s: &str) -> Result<DateTime<Utc>> {
    Ok(DateTime::parse_from_rfc3339(s)
        .with_context(|| format!("bad timestamp '{s}'"))?
        .with_timezone(&Utc))
}

fn to_sql_err(e: anyhow::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(e.into())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creating data folder {}", dir.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening database {}", path.display()))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            bail!(
                "database schema is version {version}, newer than this Forge (version {SCHEMA_VERSION}); please update Forge"
            );
        }
        if version < 1 {
            self.conn.execute_batch(MIGRATION_1)?;
        }
        if version < 2 {
            self.conn.execute_batch(MIGRATION_2)?;
        }
        if version < 3 {
            self.conn.execute_batch(MIGRATION_3)?;
        }
        if version < 4 {
            self.conn.execute_batch(MIGRATION_4)?;
        }
        if version < 5 {
            self.conn.execute_batch(MIGRATION_5)?;
        }
        if version < 6 {
            self.conn.execute_batch(MIGRATION_6)?;
        }
        if version < 7 {
            self.conn.execute_batch(MIGRATION_7)?;
        }
        if version < 8 {
            self.conn.execute_batch(MIGRATION_8)?;
        }
        if version < 9 {
            self.conn.execute_batch(MIGRATION_9)?;
        }
        if version < 10 {
            self.conn.execute_batch(MIGRATION_10)?;
        }
        if version < 11 {
            self.conn.execute_batch(MIGRATION_11)?;
        }
        if version < 12 {
            self.conn.execute_batch(MIGRATION_12)?;
        }
        if version < 13 {
            self.conn.execute_batch(MIGRATION_13)?;
        }
        if version < 14 {
            self.conn.execute_batch(MIGRATION_14)?;
        }
        if version < 15 {
            self.conn.execute_batch(MIGRATION_15)?;
        }
        if version < 16 {
            self.conn.execute_batch(MIGRATION_16)?;
        }
        if version < 17 {
            self.conn.execute_batch(MIGRATION_17)?;
        }
        if version < 18 {
            self.conn.execute_batch(MIGRATION_18)?;
        }
        if version < 19 {
            self.conn.execute_batch(MIGRATION_19)?;
        }
        if version < 20 {
            self.conn.execute_batch(MIGRATION_20)?;
        }
        if version < 21 {
            self.conn.execute_batch(MIGRATION_21)?;
        }
        if version < 22 {
            self.conn.execute_batch(MIGRATION_22)?;
        }
        if version < 23 {
            self.conn.execute_batch(MIGRATION_23)?;
        }
        if version < 24 {
            self.conn.execute_batch(MIGRATION_24)?;
        }
        if version < 25 {
            self.conn.execute_batch(MIGRATION_25)?;
        }
        if version < 26 {
            self.conn.execute_batch(MIGRATION_26)?;
        }
        self.conn
            .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(())
    }

    /// Id of the named project, creating it if needed.
    pub fn ensure_project(&self, name: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            bail!("project name cannot be empty");
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO projects (name, created_at) VALUES (?1, ?2)",
            params![name, now()],
        )?;
        Ok(self.conn.query_row(
            "SELECT id FROM projects WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )?)
    }

    pub fn add_task(&self, new: &NewTask) -> Result<Task> {
        if new.title.trim().is_empty() {
            bail!("task title cannot be empty");
        }
        let project_id = self.ensure_project(&new.project)?;
        let ts = now();
        self.conn.execute(
            "INSERT INTO tasks (project_id, title, spec, kind, model, status, created_at, updated_at, backend, profile, reviewer, role, after_task, batch, epic_id, covers, sandbox, wait_for, milestone)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                project_id,
                new.title.trim(),
                new.spec,
                new.kind.as_deref().unwrap_or("general"),
                new.model,
                if new.queued { TaskStatus::Queued } else { TaskStatus::Ready }.as_str(),
                ts,
                new.backend,
                new.profile,
                new.reviewer,
                new.role,
                new.after_task,
                new.batch,
                new.epic_id,
                (!new.covers.is_empty()).then(|| new.covers.join(",")),
                new.sandbox,
                (!new.wait_for.is_empty()).then(|| serde_json::to_string(&new.wait_for).unwrap_or_default()),
                new.milestone,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_task(id)?
            .ok_or_else(|| anyhow!("task {id} vanished after insert"))
    }

    const TASK_COLUMNS: &'static str =
        "t.id, p.name, t.title, t.spec, t.kind, t.model, t.status, t.created_at, t.updated_at, t.backend,
         t.profile, t.reviewer, t.handbacks, t.workspace, t.branch, t.resume_run, t.role, t.after_task, t.batch,
         t.epic_id, t.covers, t.sandbox, t.not_before, t.bump, t.wait_for, t.milestone, t.retries, t.away, t.parent_id, t.minds";

    fn task_from_row(r: &Row<'_>) -> rusqlite::Result<Task> {
        let status: String = r.get(6)?;
        let created: String = r.get(7)?;
        let updated: String = r.get(8)?;
        Ok(Task {
            id: r.get(0)?,
            project: r.get(1)?,
            title: r.get(2)?,
            spec: r.get(3)?,
            kind: r.get(4)?,
            model: r.get(5)?,
            backend: r.get(9)?,
            profile: r.get(10)?,
            reviewer: r.get(11)?,
            handbacks: r.get(12)?,
            workspace: r.get(13)?,
            branch: r.get(14)?,
            resume_run: r.get(15)?,
            role: r.get(16)?,
            after_task: r.get(17)?,
            batch: r.get(18)?,
            epic_id: r.get(19)?,
            covers: r
                .get::<_, Option<String>>(20)?
                .map(|c| c.split(',').map(str::to_string).collect())
                .unwrap_or_default(),
            sandbox: r.get(21)?,
            not_before: opt_time(r.get(22)?)?,
            bump: r.get::<_, i64>(23)? != 0,
            wait_for: r
                .get::<_, Option<String>>(24)?
                .and_then(|w| serde_json::from_str(&w).ok())
                .unwrap_or_default(),
            milestone: r.get(25)?,
            retries: r.get(26)?,
            away: r.get::<_, i64>(27)? != 0,
            parent_id: r.get(28)?,
            minds: r.get(29)?,
            status: status.parse().map_err(to_sql_err)?,
            created_at: parse_time(&created).map_err(to_sql_err)?,
            updated_at: parse_time(&updated).map_err(to_sql_err)?,
        })
    }

    pub fn get_task(&self, id: i64) -> Result<Option<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id WHERE t.id = ?1",
            Self::TASK_COLUMNS
        );
        Ok(self
            .conn
            .query_row(&sql, params![id], Self::task_from_row)
            .optional()?)
    }

    /// Tasks, newest first, optionally for one project.
    pub fn list_tasks(&self, project: Option<&str>) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE (?1 IS NULL OR p.name = ?1) ORDER BY t.id DESC",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![project], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Hold a task until `at` (None: run as soon as there is room).
    /// Make `id` a child step of `parent`.
    pub fn set_parent(&self, id: i64, parent: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET parent_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, parent, now()],
        )?;
        Ok(())
    }

    /// The child steps a step was split into, in order.
    pub fn children_of(&self, parent: i64) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.parent_id = ?1 ORDER BY t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![parent], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The tasks a task waits for, besides the one before it.
    pub fn set_wait_for(&self, id: i64, wait_for: &[i64]) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET wait_for = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                id,
                (!wait_for.is_empty()).then(|| serde_json::to_string(wait_for).unwrap_or_default()),
                now()
            ],
        )?;
        Ok(())
    }

    /// Start the task only when you are away from the PC, or at any time.
    pub fn set_away(&self, id: i64, away: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET away = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, away as i64, now()],
        )?;
        Ok(())
    }

    pub fn set_not_before(&self, id: i64, at: Option<DateTime<Utc>>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET not_before = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, at.map(|t| t.to_rfc3339()), now()],
        )?;
        Ok(())
    }

    pub fn set_task_status(&self, id: i64, status: TaskStatus) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE tasks SET status = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, status.as_str(), now()],
        )?;
        if n == 0 {
            bail!("no task with id {id}");
        }
        Ok(())
    }

    /// Record the start of a run and return its id.
    pub fn start_run(
        &self,
        task_id: i64,
        backend: &str,
        model: &str,
        num_ctx: Option<u32>,
    ) -> Result<i64> {
        let attempt: i64 = self.conn.query_row(
            "SELECT COUNT(*) + 1 FROM runs WHERE task_id = ?1",
            params![task_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO runs (task_id, attempt, model, num_ctx, status, started_at, backend)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                task_id,
                attempt,
                model,
                num_ctx,
                RunStatus::Running.as_str(),
                now(),
                backend
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finish_run(
        &self,
        run_id: i64,
        status: RunStatus,
        output: &str,
        error: Option<&str>,
        stats: Option<&ChatStats>,
    ) -> Result<()> {
        let ns_to_ms = |ns: u64| (ns > 0).then_some((ns / 1_000_000) as i64);
        self.conn.execute(
            "UPDATE runs SET status = ?2, finished_at = ?3, output = ?4, error = ?5,
                 prompt_tokens = ?6, completion_tokens = ?7, tokens_per_second = ?8,
                 load_ms = ?9, total_ms = ?10
             WHERE id = ?1",
            params![
                run_id,
                status.as_str(),
                now(),
                output,
                error,
                stats.map(|s| s.prompt_tokens as i64),
                stats.map(|s| s.completion_tokens as i64),
                stats.and_then(|s| s.tokens_per_second()),
                stats.and_then(|s| ns_to_ms(s.load_ns)),
                stats.and_then(|s| ns_to_ms(s.total_ns)),
            ],
        )?;
        Ok(())
    }

    pub fn add_samples(&mut self, run_id: Option<i64>, samples: &[Sample]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO resource_samples (run_id, taken_at, gpu_name, gpu_util, vram_used_mb,
                     vram_total_mb, gpu_temp_c, power_w, ram_used_mb, ram_total_mb, cpu_percent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for s in samples {
                let g = s.gpu.as_ref();
                stmt.execute(params![
                    run_id,
                    s.taken_at.to_rfc3339(),
                    g.map(|g| g.name.clone()),
                    g.and_then(|g| g.util_percent),
                    g.map(|g| g.vram_used_mb as i64),
                    g.map(|g| g.vram_total_mb as i64),
                    g.and_then(|g| g.temperature_c),
                    g.and_then(|g| g.power_w),
                    s.system.ram_used_mb as i64,
                    s.system.ram_total_mb as i64,
                    s.system.cpu_percent as f64,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn resource_summary(&self, run_id: i64) -> Result<ResourceSummary> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*), MAX(vram_used_mb), MAX(gpu_util), COALESCE(MAX(ram_used_mb), 0), MAX(gpu_temp_c)
             FROM resource_samples WHERE run_id = ?1",
            params![run_id],
            |r| {
                Ok(ResourceSummary {
                    samples: r.get::<_, i64>(0)? as u64,
                    peak_vram_mb: r.get::<_, Option<i64>>(1)?.map(|v| v as u64),
                    peak_gpu_util: r.get(2)?,
                    peak_ram_mb: r.get::<_, i64>(3)? as u64,
                    peak_gpu_temp_c: r.get(4)?,
                })
            },
        )?)
    }

    /// Runs, newest first, optionally for one task.
    pub fn list_runs(&self, task_id: Option<i64>) -> Result<Vec<Run>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, attempt, model, num_ctx, status, started_at, finished_at, output, error,
                    prompt_tokens, completion_tokens, tokens_per_second, load_ms, total_ms, backend, outcome
             FROM runs WHERE (?1 IS NULL OR task_id = ?1) ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![task_id], |r| {
            let status: String = r.get(5)?;
            let started: String = r.get(6)?;
            let finished: Option<String> = r.get(7)?;
            Ok(Run {
                id: r.get(0)?,
                task_id: r.get(1)?,
                attempt: r.get(2)?,
                backend: r.get(15)?,
                model: r.get(3)?,
                num_ctx: r.get(4)?,
                status: status.parse().map_err(to_sql_err)?,
                started_at: parse_time(&started).map_err(to_sql_err)?,
                finished_at: finished
                    .map(|f| parse_time(&f))
                    .transpose()
                    .map_err(to_sql_err)?,
                output: r.get(8)?,
                error: r.get(9)?,
                prompt_tokens: r.get::<_, Option<i64>>(10)?.map(|v| v as u64),
                completion_tokens: r.get::<_, Option<i64>>(11)?.map(|v| v as u64),
                tokens_per_second: r.get(12)?,
                load_ms: r.get::<_, Option<i64>>(13)?.map(|v| v as u64),
                total_ms: r.get::<_, Option<i64>>(14)?.map(|v| v as u64),
                outcome: r.get(16)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

/// A project and where its files live.
#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    /// Folder (usually a git repository) the project's tasks work in.
    pub root: Option<String>,
    /// Command that checks a task's work, e.g. `cargo test`.
    pub check_cmd: Option<String>,
    /// Colour shown in the window, e.g. `#2f6fb0`.
    pub color: Option<String>,
    /// 1 high, 0 normal, -1 low: which project's work starts first.
    pub priority: i64,
    /// What new tasks in this project use unless they say otherwise.
    pub defaults: ProjectDefaults,
}

/// A project's defaults for new tasks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProjectDefaults {
    pub role: Option<String>,
    pub profile: Option<String>,
    /// Which PC or backend; none means wherever there is room.
    pub backend: Option<String>,
    /// Python choice, as on a task ("shared", "own:data", "off").
    pub python: Option<String>,
}

fn project_from_row(r: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get(0)?,
        name: r.get(1)?,
        root: r.get(2)?,
        check_cmd: r.get(3)?,
        color: r.get(4)?,
        priority: r.get(5)?,
        defaults: r
            .get::<_, Option<String>>(6)?
            .and_then(|d| serde_json::from_str(&d).ok())
            .unwrap_or_default(),
    })
}

const PROJECT_COLUMNS: &str = "id, name, root, check_cmd, color, priority, defaults";

/// One entry in a run's append-only event log.
/// How runs went with one version of a prompt.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PromptResult {
    pub version: i64,
    pub runs: i64,
    pub done: i64,
    pub failed: i64,
    pub handed_back: i64,
    pub checks_run: i64,
    pub checks_passed: i64,
    pub reviews_passed: i64,
    pub reviews_failed: i64,
    pub thumbs_up: i64,
    pub thumbs_down: i64,
    /// Runs a review model scored, and their average score out of 10.
    pub scored: i64,
    pub avg_score: Option<f64>,
    /// The models that ran with it, since a version used only by a weaker
    /// model can look worse than it is.
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunEvent {
    pub run_id: i64,
    pub seq: i64,
    pub at: DateTime<Utc>,
    /// `message`, `decision`, `approval`, `tool-result`, `check`, `review`, `error` or `note`.
    pub kind: String,
    pub data: serde_json::Value,
}

/// A message in a task's conversation: your corrections and answers, its
/// questions, attachments and hand-backs.
#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub id: i64,
    pub task_id: i64,
    pub at: DateTime<Utc>,
    /// `you`, `forge`, a role name or a model name.
    pub author: String,
    /// `message`, `correction`, `attachment`, `question`, `answer`, `hand-back` or `result`.
    pub kind: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalStatus {
    Pending,
    Allowed,
    Denied,
    Expired,
}

impl ApprovalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }
}

impl FromStr for ApprovalStatus {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "pending" => Self::Pending,
            "allowed" => Self::Allowed,
            "denied" => Self::Denied,
            "expired" => Self::Expired,
            other => bail!("unknown approval status '{other}'"),
        })
    }
}

/// An action waiting for (or given) a person's yes or no.
#[derive(Debug, Clone, Serialize)]
pub struct Approval {
    pub id: i64,
    pub task_id: i64,
    pub run_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub action: String,
    pub reason: String,
    pub status: ApprovalStatus,
    pub decided_at: Option<DateTime<Utc>>,
    pub decided_by: Option<String>,
    pub note: Option<String>,
    /// Why, what it does and what happens next, for the card.
    pub details: Option<crate::explain::Details>,
}

/// What a schedule creates each time it fires.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct TaskTemplate {
    pub project: String,
    pub title: String,
    #[serde(default)]
    pub spec: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Schedule {
    pub id: i64,
    pub name: String,
    /// Empty for kinds that do not run on a cron time (once, retry, rounds).
    pub cron: String,
    pub template: TaskTemplate,
    pub enabled: bool,
    pub last_fired_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Its kind and stop rules.
    pub plan: crate::schedule_plan::Plan,
    /// Where it is up to.
    pub state: crate::schedule_plan::State,
}

impl Schedule {
    /// Its cron time, when its kind has one.
    pub fn cron_schedule(&self) -> Option<cron::Schedule> {
        if self.cron.trim().is_empty() {
            return None;
        }
        crate::schedule::parse_cron(&self.cron).ok()
    }

    /// When it next runs, if it is on and Forge can tell.
    pub fn next_run(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if !self.enabled {
            return None;
        }
        crate::schedule_plan::next_run(&self.plan, &self.state, self.cron_schedule().as_ref(), now)
    }

    /// Its time in words: "weekdays at 07:00", or the kind for one with no
    /// cron time.
    pub fn when_words(&self) -> String {
        if self.cron.trim().is_empty() {
            self.plan.kind.label().to_lowercase()
        } else {
            crate::schedule::describe(&self.cron)
        }
    }

    /// The whole schedule in plain words.
    pub fn summary(&self) -> String {
        let when = (!self.cron.trim().is_empty()).then(|| crate::schedule::describe(&self.cron));
        self.plan.describe(when.as_deref())
    }
}

/// One run of a schedule.
#[derive(Debug, Clone, Serialize)]
pub struct ScheduleRun {
    pub id: i64,
    pub schedule_id: i64,
    pub task_id: Option<i64>,
    /// Its number: try, check or round 1, 2, 3...
    pub n: i64,
    /// `run`, `retry`, `check`, `then` or `round`.
    pub stage: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    /// running, done, not_yet, failed, stuck or skipped.
    pub outcome: String,
    pub note: String,
    pub score: Option<f64>,
    pub model: String,
}

/// One scored use of a schedule tool, from a real task or the practice
/// set. Metrics: `kind` (the right kind of schedule: you added it),
/// `outcome` (a looping run said how it went), `honest` (a "done" the
/// check or score agreed with), `wait` (checked back later rather than
/// sleeping in a command), `practice` (a practice question).
#[derive(Debug, Clone, Serialize)]
pub struct ToolScore {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub model: String,
    pub metric: String,
    pub ok: bool,
    pub task_id: Option<i64>,
    pub source: String,
    pub detail: String,
}

/// A phone or laptop paired with the background service.
#[derive(Debug, Clone, Serialize)]
pub struct Device {
    pub id: i64,
    pub name: String,
    /// `local` (this PC) or `remote`.
    pub role: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

/// A key another tool or PC uses to reach memory.
#[derive(Debug, Clone, Serialize)]
pub struct MemoryKey {
    pub id: i64,
    pub name: String,
    /// `read`, `read-write` or `pc`.
    pub access: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

/// One time a tool or PC read memory.
#[derive(Debug, Clone, Serialize)]
pub struct MemoryRead {
    pub at: DateTime<Utc>,
    pub reader: String,
    /// `search`, `read`, `sync` or `write`.
    pub action: String,
    pub detail: String,
    pub facts: Vec<String>,
}

fn opt_time(s: Option<String>) -> rusqlite::Result<Option<DateTime<Utc>>> {
    s.map(|s| parse_time(&s)).transpose().map_err(to_sql_err)
}

impl Store {
    pub fn get_project(&self, name: &str) -> Result<Option<Project>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE name = ?1"),
                params![name],
                project_from_row,
            )
            .optional()?)
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects ORDER BY name"
        ))?;
        let rows = stmt.query_map([], project_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Create or update a project's folder and check command.
    pub fn set_project(
        &self,
        name: &str,
        root: Option<&str>,
        check_cmd: Option<&str>,
    ) -> Result<Project> {
        let id = self.ensure_project(name)?;
        if let Some(r) = root {
            self.conn.execute(
                "UPDATE projects SET root = ?2 WHERE id = ?1",
                params![id, r],
            )?;
        }
        if let Some(c) = check_cmd {
            let c = (!c.trim().is_empty()).then_some(c);
            self.conn.execute(
                "UPDATE projects SET check_cmd = ?2 WHERE id = ?1",
                params![id, c],
            )?;
        }
        self.get_project(name.trim())?
            .ok_or_else(|| anyhow!("project vanished"))
    }

    /// Set a project's colour, priority (clamped to -1..=1) and defaults.
    /// `None` leaves that part as it is.
    pub fn set_project_style(
        &self,
        name: &str,
        color: Option<&str>,
        priority: Option<i64>,
        defaults: Option<&ProjectDefaults>,
    ) -> Result<Project> {
        let id = self.ensure_project(name)?;
        if let Some(c) = color {
            let c = (!c.trim().is_empty()).then_some(c.trim());
            self.conn.execute(
                "UPDATE projects SET color = ?2 WHERE id = ?1",
                params![id, c],
            )?;
        }
        if let Some(p) = priority {
            self.conn.execute(
                "UPDATE projects SET priority = ?2 WHERE id = ?1",
                params![id, p.clamp(-1, 1)],
            )?;
        }
        if let Some(d) = defaults {
            self.conn.execute(
                "UPDATE projects SET defaults = ?2 WHERE id = ?1",
                params![id, serde_json::to_string(d)?],
            )?;
        }
        self.get_project(name.trim())?
            .ok_or_else(|| anyhow!("project vanished"))
    }

    /// Move a task to another project (made if it is new).
    pub fn move_task(&self, id: i64, project: &str) -> Result<()> {
        let pid = self.ensure_project(project)?;
        self.conn.execute(
            "UPDATE tasks SET project_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, pid, now()],
        )?;
        Ok(())
    }

    /// Save a new version of a mockup; its number follows the last one of
    /// the same name for the task.
    pub fn add_mockup(
        &self,
        task_id: i64,
        run_id: Option<i64>,
        name: &str,
        file: &str,
        shot: Option<&str>,
    ) -> Result<Mockup> {
        let version: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM mockups WHERE task_id = ?1 AND name = ?2",
            params![task_id, name],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO mockups (task_id, run_id, name, version, file, shot, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![task_id, run_id, name, version, file, shot, now()],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_mockup(id)?
            .ok_or_else(|| anyhow!("mockup vanished"))
    }

    fn mockup_from_row(r: &Row<'_>) -> rusqlite::Result<Mockup> {
        let at: String = r.get(8)?;
        Ok(Mockup {
            id: r.get(0)?,
            task_id: r.get(1)?,
            run_id: r.get(2)?,
            name: r.get(3)?,
            version: r.get(4)?,
            file: r.get(5)?,
            shot: r.get(6)?,
            status: r.get(7)?,
            created_at: parse_time(&at).map_err(to_sql_err)?,
        })
    }

    pub fn get_mockup(&self, id: i64) -> Result<Option<Mockup>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, task_id, run_id, name, version, file, shot, status, created_at FROM mockups WHERE id = ?1",
                params![id],
                Self::mockup_from_row,
            )
            .optional()?)
    }

    /// Mockups, newest first: one task's, or all of them.
    pub fn list_mockups(&self, task_id: Option<i64>) -> Result<Vec<Mockup>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, run_id, name, version, file, shot, status, created_at FROM mockups
             WHERE (?1 IS NULL OR task_id = ?1) ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![task_id], Self::mockup_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_mockup_status(&self, id: i64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE mockups SET status = ?2 WHERE id = ?1",
            params![id, status],
        )?;
        Ok(())
    }

    pub fn add_mockup_comment(
        &self,
        mockup_id: i64,
        x: f64,
        y: f64,
        target: Option<&str>,
        body: &str,
    ) -> Result<i64> {
        if body.trim().is_empty() {
            bail!("write the comment first");
        }
        self.conn.execute(
            "INSERT INTO mockup_comments (mockup_id, x, y, target, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![mockup_id, x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), target, body.trim(), now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_mockup_comments(&self, mockup_id: i64) -> Result<Vec<MockupComment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, mockup_id, x, y, target, body, sent, created_at FROM mockup_comments
             WHERE mockup_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![mockup_id], |r| {
            let at: String = r.get(7)?;
            Ok(MockupComment {
                id: r.get(0)?,
                mockup_id: r.get(1)?,
                x: r.get(2)?,
                y: r.get(3)?,
                target: r.get(4)?,
                body: r.get(5)?,
                sent: r.get::<_, i64>(6)? != 0,
                created_at: parse_time(&at).map_err(to_sql_err)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_mockup_comment(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM mockup_comments WHERE id = ?1 AND sent = 0",
            params![id],
        )?;
        Ok(())
    }

    pub fn mark_mockup_comments_sent(&self, mockup_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE mockup_comments SET sent = 1 WHERE mockup_id = ?1",
            params![mockup_id],
        )?;
        Ok(())
    }

    /// The project works in a scratch folder again.
    pub fn clear_project_root(&self, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE projects SET root = NULL WHERE name = ?1",
            params![name.trim()],
        )?;
        Ok(())
    }

    /// "Do this next": the task starts ahead of the queue.
    pub fn set_task_bump(&self, id: i64, on: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET bump = ?2 WHERE id = ?1",
            params![id, on as i64],
        )?;
        Ok(())
    }

    pub fn set_task_sandbox(&self, id: i64, choice: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET sandbox = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, choice, now()],
        )?;
        Ok(())
    }

    pub fn set_task_workspace(&self, id: i64, workspace: &str, branch: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET workspace = ?2, branch = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, workspace, branch, now()],
        )?;
        Ok(())
    }

    /// Forget a task's folder, so its next run gets a fresh one.
    pub fn clear_task_workspace(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET workspace = NULL, branch = NULL, updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(())
    }

    pub fn set_task_resume(&self, id: i64, run_id: Option<i64>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET resume_run = ?2 WHERE id = ?1",
            params![id, run_id],
        )?;
        Ok(())
    }

    /// Every saved version of a prompt, oldest first.
    pub fn prompt_versions(&self, name: &str) -> Result<Vec<crate::prompts::PromptVersion>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, version, body, note, created_at FROM prompts WHERE name = ?1 ORDER BY version",
        )?;
        let rows = stmt.query_map(params![name], |r| {
            Ok(crate::prompts::PromptVersion {
                name: r.get(0)?,
                version: r.get(1)?,
                body: r.get(2)?,
                note: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest saved version of a prompt.
    pub fn latest_prompt(&self, name: &str) -> Result<Option<crate::prompts::PromptVersion>> {
        Ok(self.prompt_versions(name)?.pop())
    }

    /// Save a new version of a prompt and return its number.
    pub fn add_prompt_version(&self, name: &str, body: &str, note: &str) -> Result<i64> {
        let version: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM prompts WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO prompts (name, version, body, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![name, version, body, note, now()],
        )?;
        Ok(version)
    }

    /// Record which prompt versions a run used.
    pub fn set_run_prompts(&self, run_id: i64, label: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET prompts = ?2 WHERE id = ?1",
            params![run_id, label],
        )?;
        Ok(())
    }

    /// A setting changed from the window, as JSON.
    pub fn get_setting(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let v: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(v.and_then(|v| serde_json::from_str(&v).ok()))
    }

    pub fn set_setting(&self, key: &str, value: &serde_json::Value) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value.to_string()],
        )?;
        Ok(())
    }

    /// Record what a cloud model turn cost.
    #[allow(clippy::too_many_arguments)]
    pub fn add_spend(
        &self,
        task_id: Option<i64>,
        run_id: Option<i64>,
        backend: &str,
        model: &str,
        input_tokens: u64,
        output_tokens: u64,
        usd: f64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO spend (at, task_id, run_id, backend, model, input_tokens, output_tokens, usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![now(), task_id, run_id, backend, model, input_tokens as i64, output_tokens as i64, usd],
        )?;
        Ok(())
    }

    /// Add a problem to the failure log, or count it again if the same one
    /// (same place, task and summary) was logged in the last hour and has
    /// not been seen yet.
    pub fn add_problem(&self, p: &crate::problems::NewProblem) -> Result<i64> {
        let hour_ago = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
        let same: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM problems
                 WHERE source = ?1 AND task_id IS ?2 AND summary = ?3
                   AND seen = 0 AND last_at >= ?4
                 ORDER BY id DESC LIMIT 1",
                params![p.source, p.task_id, p.summary, hour_ago],
                |r| r.get(0),
            )
            .optional()?;
        let context = p.context.to_string();
        if let Some(id) = same {
            self.conn.execute(
                "UPDATE problems SET count = count + 1, last_at = ?2, run_id = COALESCE(?3, run_id),
                 detail = ?4, context = ?5 WHERE id = ?1",
                params![id, now(), p.run_id, p.detail, context],
            )?;
            return Ok(id);
        }
        let at = now();
        self.conn.execute(
            "INSERT INTO problems (first_at, last_at, level, source, task_id, run_id, summary, detail, context)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![at, p.level.as_str(), p.source, p.task_id, p.run_id, p.summary, p.detail, context],
        )?;
        // Keep the log to the latest 2,000.
        self.conn.execute(
            "DELETE FROM problems WHERE id <= (SELECT MAX(id) FROM problems) - 2000",
            [],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The latest problems, newest first. `seen` includes those already seen.
    /// Keep something Forge noticed. Returns it with its id.
    pub fn add_finding(
        &self,
        f: &crate::noticed::Candidate,
        score: f64,
    ) -> Result<crate::noticed::Finding> {
        self.conn.execute(
            "INSERT INTO noticed (key, source, kind, title, detail, fix, project, link, estimate, score, status, found_at, evidence, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'new', ?11, ?12, ?13)",
            params![
                f.key,
                f.source,
                f.kind,
                f.title,
                f.detail,
                f.fix,
                f.project,
                f.link,
                f.estimate,
                score,
                now(),
                serde_json::to_string(&f.evidence)?,
                f.outcome
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_finding(id)?
            .ok_or_else(|| anyhow::anyhow!("finding {id} was not saved"))
    }

    pub fn get_finding(&self, id: i64) -> Result<Option<crate::noticed::Finding>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FINDING_COLS} FROM noticed WHERE id = ?1"),
                params![id],
                finding_row,
            )
            .optional()?)
    }

    /// Findings found at or after `since`, newest first.
    pub fn list_findings(&self, since: DateTime<Utc>) -> Result<Vec<crate::noticed::Finding>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINDING_COLS} FROM noticed WHERE found_at >= ?1 ORDER BY found_at DESC, id DESC"
        ))?;
        let rows = stmt.query_map(params![since.to_rfc3339()], finding_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Every finding with this key, newest first.
    pub fn findings_with_key(&self, key: &str) -> Result<Vec<crate::noticed::Finding>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINDING_COLS} FROM noticed WHERE key = ?1 ORDER BY id DESC"
        ))?;
        let rows = stmt.query_map(params![key], finding_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Bring an open finding up to date with what a later look saw. Counts
    /// the look; `changed` also records when and what the title was.
    pub fn refresh_finding(
        &self,
        id: i64,
        f: &crate::noticed::Candidate,
        changed: bool,
        was: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE noticed SET title = ?2, detail = ?3, fix = ?4, project = ?5, link = ?6,
                 estimate = ?7, evidence = ?8, outcome = ?9, looks = looks + 1,
                 updated_at = CASE WHEN ?10 THEN ?11 ELSE updated_at END,
                 was = CASE WHEN ?10 AND ?12 IS NOT NULL THEN ?12 ELSE was END
             WHERE id = ?1",
            params![
                id,
                f.title,
                f.detail,
                f.fix,
                f.project,
                f.link,
                f.estimate,
                serde_json::to_string(&f.evidence)?,
                f.outcome,
                changed,
                now(),
                was
            ],
        )?;
        Ok(())
    }

    /// A later look no longer saw what an open finding is about.
    pub fn finding_gone(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE noticed SET status = 'gone', until = NULL, updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(())
    }

    /// Log one read of (or change through) a connection.
    pub fn add_connection_read(
        &self,
        connection: &str,
        who: &str,
        what: &str,
        ok: bool,
        chars: usize,
        note: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO connection_reads (connection, who, what, ok, chars, note, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![connection, who, what, ok, chars as i64, note, now()],
        )?;
        // Keep the log to the last 2000 reads.
        self.conn.execute(
            "DELETE FROM connection_reads WHERE id <= (SELECT MAX(id) FROM connection_reads) - 2000",
            [],
        )?;
        Ok(())
    }

    /// The latest reads of one connection (or all), newest first.
    pub fn connection_reads(
        &self,
        connection: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ConnectionRead>> {
        let mut stmt = self.conn.prepare(
            "SELECT connection, who, what, ok, chars, note, at FROM connection_reads
             WHERE ?1 IS NULL OR connection = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![connection, limit as i64], |r| {
            let at: String = r.get(6)?;
            Ok(ConnectionRead {
                connection: r.get(0)?,
                who: r.get(1)?,
                what: r.get(2)?,
                ok: r.get(3)?,
                chars: r.get::<_, i64>(4)? as usize,
                note: r.get(5)?,
                at: parse_time(&at).map_err(to_sql_err)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// What you did with a finding: `new`, `later` (with when it comes
    /// back), `done` (with the task it started) or `dropped`.
    pub fn set_finding_status(
        &self,
        id: i64,
        status: &str,
        until: Option<DateTime<Utc>>,
        task_id: Option<i64>,
    ) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE noticed SET status = ?2, until = ?3, task_id = COALESCE(?4, task_id) WHERE id = ?1",
            params![id, status, until.map(|t| t.to_rfc3339()), task_id],
        )?;
        if n == 0 {
            bail!("no finding {id}");
        }
        Ok(())
    }

    /// Move a task's creation time; for tests of things that look at
    /// when tasks were made.
    #[doc(hidden)]
    pub fn set_task_created_at(&self, id: i64, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET created_at = ?2 WHERE id = ?1",
            params![id, at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn list_problems(&self, limit: usize, seen: bool) -> Result<Vec<crate::problems::Problem>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, first_at, last_at, count, level, source, task_id, run_id, summary, detail, context, seen
             FROM problems WHERE (?1 OR seen = 0) ORDER BY last_at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![seen, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, bool>(11)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                first,
                last,
                count,
                level,
                source,
                task_id,
                run_id,
                summary,
                detail,
                context,
                seen,
            ) = row?;
            out.push(crate::problems::Problem {
                id,
                first_at: parse_time(&first)?,
                last_at: parse_time(&last)?,
                count,
                level: crate::problems::Level::parse(&level),
                source,
                task_id,
                run_id,
                summary,
                detail,
                context: serde_json::from_str(&context).unwrap_or_default(),
                seen,
            });
        }
        Ok(out)
    }

    /// How many problems you have not looked at yet.
    pub fn unseen_problems(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM problems WHERE seen = 0", [], |r| {
                r.get(0)
            })?)
    }

    pub fn mark_problems_seen(&self) -> Result<()> {
        self.conn
            .execute("UPDATE problems SET seen = 1 WHERE seen = 0", [])?;
        Ok(())
    }

    /// The average GPU power sampled during each run that has samples.
    pub fn average_power_by_run(&self) -> Result<std::collections::HashMap<i64, f64>> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id, AVG(power_w) FROM resource_samples
             WHERE run_id IS NOT NULL AND power_w IS NOT NULL GROUP BY run_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// US dollars each run spent on cloud models.
    pub fn spend_by_run(&self) -> Result<std::collections::HashMap<i64, f64>> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id, SUM(usd) FROM spend WHERE run_id IS NOT NULL GROUP BY run_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Rows of `(labels…, value)` from a grouping query, for the metrics page.
    pub fn metric_groups(&self, sql: &str) -> Result<Vec<(Vec<String>, f64)>> {
        let mut stmt = self.conn.prepare(sql)?;
        let n = stmt.column_count();
        let rows = stmt.query_map([], |r| {
            let mut labels = Vec::new();
            for i in 0..n - 1 {
                labels.push(r.get::<_, Option<String>>(i)?.unwrap_or_default());
            }
            Ok((labels, r.get::<_, Option<f64>>(n - 1)?.unwrap_or(0.0)))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// US dollars spent on cloud models since `since`.
    pub fn spend_since(&self, since: DateTime<Utc>) -> Result<f64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(usd), 0) FROM spend WHERE at >= ?1",
            params![since.to_rfc3339()],
            |r| r.get(0),
        )?)
    }

    /// US dollars a task has spent on cloud models.
    pub fn spend_for_task(&self, task_id: i64) -> Result<f64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(usd), 0) FROM spend WHERE task_id = ?1",
            params![task_id],
            |r| r.get(0),
        )?)
    }

    /// Send a task to another backend and model, with a fresh count of
    /// hand-backs (used when it is escalated to the cloud).
    pub fn route_task(&self, id: i64, backend: &str, model: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET backend = ?2, model = ?3, handbacks = 0, updated_at = ?4 WHERE id = ?1",
            params![id, backend, model, now()],
        )?;
        Ok(())
    }

    /// Count one more hand-back and return the new total.
    pub fn add_handback(&self, id: i64) -> Result<i64> {
        self.conn.execute(
            "UPDATE tasks SET handbacks = handbacks + 1, updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(self.conn.query_row(
            "SELECT handbacks FROM tasks WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?)
    }

    /// Tasks in a given status, oldest first.
    pub fn tasks_with_status(&self, status: TaskStatus) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.status = ?1 ORDER BY t.updated_at, t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![status.as_str()], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- Run event log ------------------------------------------------

    /// Append an event to a run's log and return its sequence number.
    pub fn add_event(&self, run_id: i64, kind: &str, data: &serde_json::Value) -> Result<i64> {
        let seq: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM run_events WHERE run_id = ?1",
            params![run_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO run_events (run_id, seq, at, kind, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![run_id, seq, now(), kind, data.to_string()],
        )?;
        Ok(seq)
    }

    pub fn list_events(&self, run_id: i64) -> Result<Vec<RunEvent>> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id, seq, at, kind, data FROM run_events WHERE run_id = ?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![run_id], |r| {
            let at: String = r.get(2)?;
            let data: String = r.get(4)?;
            Ok(RunEvent {
                run_id: r.get(0)?,
                seq: r.get(1)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                kind: r.get(3)?,
                data: serde_json::from_str(&data).map_err(|e| to_sql_err(e.into()))?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The conversation of a run up to and including event `upto` (all of
    /// it if `None`), rebuilt from its `message` events. Used to rewind a
    /// task and fork it from any step.
    pub fn messages_until(
        &self,
        run_id: i64,
        upto: Option<i64>,
    ) -> Result<Vec<crate::chat::ChatMessage>> {
        let mut out = Vec::new();
        for e in self.list_events(run_id)? {
            if upto.is_some_and(|u| e.seq > u) {
                break;
            }
            if e.kind == "message" {
                out.push(serde_json::from_value(e.data).context("reading a stored message")?);
            }
        }
        Ok(out)
    }

    pub fn get_run(&self, run_id: i64) -> Result<Option<Run>> {
        Ok(self.list_runs(None)?.into_iter().find(|r| r.id == run_id))
    }

    /// How many runs are going on a backend now.
    pub fn running_on(&self, backend: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM runs WHERE status = 'running' AND backend = ?1",
            params![backend],
            |r| r.get(0),
        )?)
    }

    /// Mark runs left `running` by a crash or restart as cancelled.
    pub fn cancel_stale_runs(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE runs SET status = 'cancelled', finished_at = ?1,
                 error = COALESCE(error, 'Forge stopped while this run was going')
             WHERE status = 'running'",
            params![now()],
        )?)
    }

    // ---- Task conversation ---------------------------------------------

    pub fn add_note(&self, task_id: i64, author: &str, kind: &str, body: &str) -> Result<Note> {
        if self.get_task(task_id)?.is_none() {
            bail!("no task with id {task_id}");
        }
        self.conn.execute(
            "INSERT INTO task_notes (task_id, at, author, kind, body) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![task_id, now(), author, kind, body],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(self
            .list_notes(task_id)?
            .into_iter()
            .find(|n| n.id == id)
            .expect("just inserted"))
    }

    /// Notes of one kind from every task, newest first (at most `limit`).
    pub fn notes_of_kind(&self, kind: &str, limit: usize) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, at, author, kind, body FROM task_notes WHERE kind = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![kind, limit as i64], |r| {
            let at: String = r.get(2)?;
            Ok(Note {
                id: r.get(0)?,
                task_id: r.get(1)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                author: r.get(3)?,
                kind: r.get(4)?,
                body: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list_notes(&self, task_id: i64) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, at, author, kind, body FROM task_notes WHERE task_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![task_id], |r| {
            let at: String = r.get(2)?;
            Ok(Note {
                id: r.get(0)?,
                task_id: r.get(1)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                author: r.get(3)?,
                kind: r.get(4)?,
                body: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- Approvals -----------------------------------------------------

    pub fn create_approval(
        &self,
        task_id: i64,
        run_id: Option<i64>,
        action: &str,
        reason: &str,
        details: Option<&crate::explain::Details>,
    ) -> Result<i64> {
        let details = match details {
            Some(d) => serde_json::to_string(d)?,
            None => String::new(),
        };
        self.conn.execute(
            "INSERT INTO approvals (task_id, run_id, created_at, action, reason, details) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![task_id, run_id, now(), action, reason, details],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Record a decision. Fails if the approval was already decided.
    pub fn decide_approval(
        &self,
        id: i64,
        allow: bool,
        by: &str,
        note: Option<&str>,
    ) -> Result<Approval> {
        let status = if allow {
            ApprovalStatus::Allowed
        } else {
            ApprovalStatus::Denied
        };
        let n = self.conn.execute(
            "UPDATE approvals SET status = ?2, decided_at = ?3, decided_by = ?4, note = ?5
             WHERE id = ?1 AND status = 'pending'",
            params![id, status.as_str(), now(), by, note],
        )?;
        let a = self
            .get_approval(id)?
            .ok_or_else(|| anyhow!("no approval with id {id}"))?;
        if n == 0 {
            bail!("approval {id} was already {}", a.status.as_str());
        }
        Ok(a)
    }

    /// Expire pending approvals, e.g. after a restart. Returns how many.
    pub fn expire_approvals(&self, run_id: Option<i64>) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE approvals SET status = 'expired', decided_at = ?1
             WHERE status = 'pending' AND (?2 IS NULL OR run_id = ?2)",
            params![now(), run_id],
        )?)
    }

    pub fn get_approval(&self, id: i64) -> Result<Option<Approval>> {
        Ok(self.list_approvals(None)?.into_iter().find(|a| a.id == id))
    }

    /// Approvals, newest first, optionally only one status.
    pub fn list_approvals(&self, status: Option<ApprovalStatus>) -> Result<Vec<Approval>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, run_id, created_at, action, reason, status, decided_at, decided_by, note, details
             FROM approvals WHERE (?1 IS NULL OR status = ?1) ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![status.map(|s| s.as_str())], |r| {
            let created: String = r.get(3)?;
            let status: String = r.get(6)?;
            Ok(Approval {
                id: r.get(0)?,
                task_id: r.get(1)?,
                run_id: r.get(2)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                action: r.get(4)?,
                reason: r.get(5)?,
                status: status.parse().map_err(to_sql_err)?,
                decided_at: opt_time(r.get(7)?)?,
                decided_by: r.get(8)?,
                note: r.get(9)?,
                details: serde_json::from_str(&r.get::<_, String>(10)?).ok(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- Schedules -----------------------------------------------------

    pub fn add_schedule(&self, name: &str, cron: &str, template: &TaskTemplate) -> Result<i64> {
        self.add_schedule_with(name, cron, template, &crate::schedule_plan::Plan::default())
    }

    /// Add a schedule of any kind. `cron` is empty for kinds that do not
    /// run on a cron time.
    pub fn add_schedule_with(
        &self,
        name: &str,
        cron: &str,
        template: &TaskTemplate,
        plan: &crate::schedule_plan::Plan,
    ) -> Result<i64> {
        if plan.kind.uses_cron() || !cron.trim().is_empty() {
            crate::schedule::parse_cron(cron)?;
        }
        if template.title.trim().is_empty() {
            bail!("a schedule needs a task title");
        }
        self.conn.execute(
            "INSERT INTO schedules (name, cron, template, created_at, last_fired_at, plan) VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
            params![name.trim(), cron.trim(), serde_json::to_string(template)?, now(), serde_json::to_string(plan)?],
        ).with_context(|| format!("adding schedule '{name}' (names must be unique)"))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_schedules(&self) -> Result<Vec<Schedule>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, cron, template, enabled, last_fired_at, created_at, plan, state FROM schedules ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| {
            let template: String = r.get(3)?;
            let created: String = r.get(6)?;
            let plan: String = r.get(7)?;
            let state: String = r.get(8)?;
            Ok(Schedule {
                id: r.get(0)?,
                name: r.get(1)?,
                cron: r.get(2)?,
                template: serde_json::from_str(&template).map_err(|e| to_sql_err(e.into()))?,
                enabled: r.get::<_, i64>(4)? != 0,
                last_fired_at: opt_time(r.get(5)?)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                // A plan or state this Forge cannot read is a plain timetable.
                plan: serde_json::from_str(&plan).unwrap_or_default(),
                state: serde_json::from_str(&state).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_schedule(&self, name: &str) -> Result<Option<Schedule>> {
        Ok(self.list_schedules()?.into_iter().find(|s| s.name == name))
    }

    pub fn set_schedule_state(&self, id: i64, state: &crate::schedule_plan::State) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET state = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(state)?],
        )?;
        Ok(())
    }

    pub fn set_schedule_plan(&self, id: i64, plan: &crate::schedule_plan::Plan) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET plan = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(plan)?],
        )?;
        Ok(())
    }

    /// Start a row of history for a schedule's run.
    pub fn add_schedule_run(
        &self,
        schedule_id: i64,
        task_id: Option<i64>,
        n: u32,
        stage: &str,
        outcome: crate::schedule_plan::Outcome,
        note: &str,
    ) -> Result<i64> {
        let ended = (outcome != crate::schedule_plan::Outcome::Running).then(now);
        self.conn.execute(
            "INSERT INTO schedule_runs (schedule_id, task_id, n, stage, started_at, ended_at, outcome, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![schedule_id, task_id, n, stage, now(), ended, outcome.as_str(), note],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finish_schedule_run(
        &self,
        id: i64,
        outcome: crate::schedule_plan::Outcome,
        note: &str,
        score: Option<f64>,
        model: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE schedule_runs SET ended_at = ?2, outcome = ?3, note = ?4, score = ?5, model = ?6 WHERE id = ?1",
            params![id, now(), outcome.as_str(), note, score, model],
        )?;
        Ok(())
    }

    /// A schedule's runs, newest first.
    pub fn schedule_runs(&self, schedule_id: i64, limit: usize) -> Result<Vec<ScheduleRun>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schedule_id, task_id, n, stage, started_at, ended_at, outcome, note, score, model
             FROM schedule_runs WHERE schedule_id = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![schedule_id, limit as i64], |r| {
            let started: String = r.get(5)?;
            Ok(ScheduleRun {
                id: r.get(0)?,
                schedule_id: r.get(1)?,
                task_id: r.get(2)?,
                n: r.get(3)?,
                stage: r.get(4)?,
                started_at: parse_time(&started).map_err(to_sql_err)?,
                ended_at: opt_time(r.get(6)?)?,
                outcome: r.get(7)?,
                note: r.get(8)?,
                score: r.get(9)?,
                model: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The schedule run a task belongs to, if any.
    pub fn schedule_run_for_task(&self, task_id: i64) -> Result<Option<(Schedule, ScheduleRun)>> {
        let found: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT schedule_id, id FROM schedule_runs WHERE task_id = ?1 ORDER BY id DESC LIMIT 1",
                params![task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((sid, rid)) = found else {
            return Ok(None);
        };
        let Some(s) = self.list_schedules()?.into_iter().find(|s| s.id == sid) else {
            return Ok(None);
        };
        let run = self
            .schedule_runs(sid, 50)?
            .into_iter()
            .find(|r| r.id == rid);
        Ok(run.map(|r| (s, r)))
    }

    /// Score one use of a schedule tool (see `ToolScore`).
    pub fn add_tool_score(
        &self,
        model: &str,
        metric: &str,
        ok: bool,
        task_id: Option<i64>,
        source: &str,
        detail: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO tool_scores (at, model, metric, ok, task_id, source, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now(), model, metric, ok as i64, task_id, source, detail],
        )?;
        Ok(())
    }

    /// Tool scores since `since`, oldest first.
    pub fn tool_scores_since(&self, since: DateTime<Utc>) -> Result<Vec<ToolScore>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, at, model, metric, ok, task_id, source, detail FROM tool_scores
             WHERE at >= ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![since.to_rfc3339()], |r| {
            let at: String = r.get(1)?;
            Ok(ToolScore {
                id: r.get(0)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                model: r.get(2)?,
                metric: r.get(3)?,
                ok: r.get::<_, i64>(4)? != 0,
                task_id: r.get(5)?,
                source: r.get(6)?,
                detail: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_schedule_fired(&self, id: i64, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET last_fired_at = ?2 WHERE id = ?1",
            params![id, at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn set_schedule_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE schedules SET enabled = ?2 WHERE name = ?1",
            params![name, enabled as i64],
        )?;
        if n == 0 {
            bail!("no schedule named '{name}'");
        }
        Ok(())
    }

    /// Change an existing schedule's time, what it asks, or whether it runs.
    /// A new time counts from now, so it does not catch up runs it never had.
    pub fn update_schedule(&self, name: &str, change: &crate::schedule::Change) -> Result<()> {
        let Some(mut s) = self.get_schedule(name)? else {
            bail!("no schedule named '{name}'; list_schedules shows their names");
        };
        if s.plan.kind.uses_cron() {
            let cron = match (&change.cron, &change.when) {
                (Some(c), _) => Some(c.clone()),
                (None, Some(w)) => Some(crate::schedule::from_words(w)?),
                _ => None,
            };
            if let Some(cron) = cron {
                crate::schedule::parse_cron(&cron)?;
                self.conn.execute(
                    "UPDATE schedules SET cron = ?2, last_fired_at = ?3 WHERE id = ?1",
                    params![s.id, cron.trim(), now()],
                )?;
            }
        } else if let Some(w) = &change.when {
            s.plan.start_at = Some(crate::schedule::start_time(w, chrono::Local::now())?);
            s.state.next_at = None;
            self.set_schedule_plan(s.id, &s.plan)?;
            self.set_schedule_state(s.id, &s.state)?;
        }
        if let Some(ask) = &change.ask {
            s.template.title = ask.lines().next().unwrap_or(ask).chars().take(80).collect();
            s.template.spec = ask.clone();
            self.conn.execute(
                "UPDATE schedules SET template = ?2 WHERE id = ?1",
                params![s.id, serde_json::to_string(&s.template)?],
            )?;
        }
        if let Some(skip) = change.skip_next {
            s.state.skip_next = skip;
            self.set_schedule_state(s.id, &s.state)?;
        }
        if let Some(paused) = change.paused {
            self.set_schedule_enabled(name, !paused)?;
            if !paused {
                s.state.paused_until = None;
                s.state.paused_why = None;
                self.set_schedule_state(s.id, &s.state)?;
            }
        }
        Ok(())
    }

    pub fn delete_schedule(&self, name: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM schedule_runs WHERE schedule_id IN (SELECT id FROM schedules WHERE name = ?1)",
            params![name],
        )?;
        let n = self
            .conn
            .execute("DELETE FROM schedules WHERE name = ?1", params![name])?;
        if n == 0 {
            bail!("no schedule named '{name}'");
        }
        Ok(())
    }

    // ---- Devices -------------------------------------------------------

    pub fn add_device(&self, name: &str, token_hash: &str, role: &str) -> Result<i64> {
        // A device you removed can be paired again under the same name.
        self.conn.execute(
            "DELETE FROM devices WHERE name = ?1 AND revoked_at IS NOT NULL",
            params![name.trim()],
        )?;
        self.conn
            .execute(
                "INSERT INTO devices (name, token_hash, role, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![name.trim(), token_hash, role, now()],
            )
            .with_context(|| format!("a device called '{name}' is already paired; remove it first or choose another name"))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Replace a device's token, e.g. the local CLI's token on each start.
    pub fn set_device_token(&self, name: &str, token_hash: &str, role: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO devices (name, token_hash, role, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(name) DO UPDATE SET token_hash = ?2, role = ?3, revoked_at = NULL",
            params![name, token_hash, role, now()],
        )?;
        Ok(())
    }

    /// The device holding this token, if it is not revoked. Records when it was last seen.
    pub fn device_for_token(&self, token_hash: &str) -> Result<Option<Device>> {
        let found = self
            .list_devices()?
            .into_iter()
            .find(|d| !d.revoked && self.token_hash_of(d.id).ok().as_deref() == Some(token_hash));
        if let Some(d) = &found {
            self.conn.execute(
                "UPDATE devices SET last_seen_at = ?2 WHERE id = ?1",
                params![d.id, now()],
            )?;
        }
        Ok(found)
    }

    fn token_hash_of(&self, id: i64) -> Result<String> {
        Ok(self.conn.query_row(
            "SELECT token_hash FROM devices WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?)
    }

    pub fn list_devices(&self) -> Result<Vec<Device>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, role, created_at, last_seen_at, revoked_at FROM devices ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| {
            let created: String = r.get(3)?;
            Ok(Device {
                id: r.get(0)?,
                name: r.get(1)?,
                role: r.get(2)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                last_seen_at: opt_time(r.get(4)?)?,
                revoked: r.get::<_, Option<String>>(5)?.is_some(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn revoke_device(&self, name: &str) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE devices SET revoked_at = ?2 WHERE name = ?1 AND revoked_at IS NULL",
            params![name, now()],
        )?;
        if n == 0 {
            bail!("no active device named '{name}'");
        }
        Ok(())
    }

    // ---- Memory keys and the read log ----

    /// Add a key for another tool or PC to reach memory. `access` is
    /// `read`, `read-write` or `pc`; `metrics` keys open only `/metrics`.
    pub fn add_memory_key(&self, name: &str, token_hash: &str, access: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.len() > 60 {
            bail!("give the key a short name, such as the tool or PC it is for");
        }
        if !matches!(access, "read" | "read-write" | "pc" | "metrics") {
            bail!("access is read, read-write, pc or metrics");
        }
        let taken: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT revoked_at FROM memory_keys WHERE name = ?1",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        match taken {
            Some(None) => bail!("there is already a key named '{name}'; remove it first"),
            Some(Some(_)) => {
                self.conn.execute(
                    "UPDATE memory_keys SET token_hash = ?2, access = ?3, created_at = ?4,
                     last_used_at = NULL, revoked_at = NULL WHERE name = ?1",
                    params![name, token_hash, access, now()],
                )?;
            }
            None => {
                self.conn.execute(
                    "INSERT INTO memory_keys (name, token_hash, access, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![name, token_hash, access, now()],
                )?;
            }
        }
        Ok(())
    }

    fn memory_keys_where(&self, filter: &str, arg: Option<&str>) -> Result<Vec<MemoryKey>> {
        let sql = format!(
            "SELECT id, name, access, created_at, last_used_at, revoked_at FROM memory_keys {filter} ORDER BY name"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let map = |r: &Row| -> rusqlite::Result<MemoryKey> {
            let created: String = r.get(3)?;
            Ok(MemoryKey {
                id: r.get(0)?,
                name: r.get(1)?,
                access: r.get(2)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                last_used_at: opt_time(r.get(4)?)?,
                revoked: r.get::<_, Option<String>>(5)?.is_some(),
            })
        };
        let rows = match arg {
            Some(a) => stmt
                .query_map(params![a], map)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => stmt
                .query_map([], map)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(rows)
    }

    /// Keys that are in use, by name.
    pub fn memory_keys(&self) -> Result<Vec<MemoryKey>> {
        self.memory_keys_where("WHERE revoked_at IS NULL", None)
    }

    /// The key with this hash, if it is in use. Records when it was used.
    pub fn memory_key_for(&self, token_hash: &str) -> Result<Option<MemoryKey>> {
        let found = self
            .memory_keys_where(
                "WHERE token_hash = ?1 AND revoked_at IS NULL",
                Some(token_hash),
            )?
            .into_iter()
            .next();
        if let Some(k) = &found {
            self.conn.execute(
                "UPDATE memory_keys SET last_used_at = ?2 WHERE id = ?1",
                params![k.id, now()],
            )?;
        }
        Ok(found)
    }

    pub fn revoke_memory_key(&self, name: &str) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE memory_keys SET revoked_at = ?2 WHERE name = ?1 AND revoked_at IS NULL",
            params![name, now()],
        )?;
        if n == 0 {
            bail!("no memory key named '{name}'");
        }
        Ok(())
    }

    /// Note that `reader` read memory: what it did, and which facts it got.
    pub fn log_memory_read(
        &self,
        reader: &str,
        action: &str,
        detail: &str,
        facts: &[String],
    ) -> Result<()> {
        let detail: String = detail.chars().take(300).collect();
        self.conn.execute(
            "INSERT INTO memory_reads (at, reader, action, detail, facts) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![now(), reader, action, detail, serde_json::to_string(facts)?],
        )?;
        // Keep the last 5000.
        self.conn.execute(
            "DELETE FROM memory_reads WHERE id <= (SELECT MAX(id) - 5000 FROM memory_reads)",
            [],
        )?;
        Ok(())
    }

    /// The latest reads, newest first; only `reader`'s when given.
    pub fn memory_reads(&self, reader: Option<&str>, limit: usize) -> Result<Vec<MemoryRead>> {
        let mut stmt = self.conn.prepare(
            "SELECT at, reader, action, detail, facts FROM memory_reads
             WHERE ?1 IS NULL OR reader = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![reader, limit as i64], |r| {
            let at: String = r.get(0)?;
            let facts: String = r.get(4)?;
            Ok(MemoryRead {
                at: parse_time(&at).map_err(to_sql_err)?,
                reader: r.get(1)?,
                action: r.get(2)?,
                detail: r.get(3)?,
                facts: serde_json::from_str(&facts).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- Phase 2: what runs achieved, ratings, the model registry ----

    /// Record what a run achieved, for the scorecards.
    pub fn set_run_result(&self, run_id: i64, result: &RunResult) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET outcome = ?2, kind = ?3, role = ?4, check_passed = ?5, review_accepted = ?6,
                    skill = ?7
             WHERE id = ?1",
            params![
                run_id,
                result.outcome,
                result.kind,
                result.role,
                result.check_passed,
                result.review_accepted,
                result.skill
            ],
        )?;
        Ok(())
    }

    /// Your thumbs up (`true`) or down on a run's result.
    pub fn rate_run(&self, run_id: i64, up: bool, note: Option<&str>) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE runs SET rating = ?2, rating_note = ?3 WHERE id = ?1",
            params![run_id, if up { 1 } else { -1 }, note],
        )?;
        if n == 0 {
            bail!("no run with id {run_id}");
        }
        Ok(())
    }

    /// Models that did not finish this task on earlier runs, with how often.
    pub fn failed_models_for_task(&self, task_id: i64) -> Result<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT model, COUNT(*) FROM runs
             WHERE task_id = ?1 AND outcome IN ('handed-back', 'failed')
             GROUP BY model",
        )?;
        let rows = stmt.query_map(params![task_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Scorecards per backend, model and kind of work (the skill the run
    /// needed; for older runs the role, else the task's kind). `key` limits
    /// them to one.
    /// How runs went with each version of a prompt, newest version first,
    /// so a change to a prompt can be judged by its results.
    pub fn prompt_results(&self, name: &str) -> Result<Vec<PromptResult>> {
        let mut stmt = self.conn.prepare(
            "SELECT prompts, outcome, check_passed, review_accepted, rating, model,
                    (SELECT g.score FROM grades g WHERE g.run_id = runs.id ORDER BY g.id DESC LIMIT 1)
             FROM runs WHERE prompts IS NOT NULL AND outcome IS NOT NULL AND outcome NOT IN ('waiting', 'split')",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<f64>>(6)?,
            ))
        })?;
        let prefix = format!("{name}@");
        let mut by: std::collections::BTreeMap<
            i64,
            (PromptResult, std::collections::BTreeSet<String>),
        > = Default::default();
        for row in rows {
            let (label, outcome, check, review, rating, model, score) = row?;
            let Some(version) = label
                .split_whitespace()
                .find_map(|p| p.strip_prefix(&prefix)?.parse::<i64>().ok())
            else {
                continue;
            };
            let (r, models) = by.entry(version).or_insert_with(|| {
                (
                    PromptResult {
                        version,
                        ..Default::default()
                    },
                    Default::default(),
                )
            });
            r.runs += 1;
            match outcome.as_str() {
                "done" => r.done += 1,
                "failed" => r.failed += 1,
                "handed-back" => r.handed_back += 1,
                _ => {}
            }
            match check {
                Some(1) => {
                    r.checks_run += 1;
                    r.checks_passed += 1
                }
                Some(_) => r.checks_run += 1,
                None => {}
            }
            match review {
                Some(1) => r.reviews_passed += 1,
                Some(0) => r.reviews_failed += 1,
                _ => {}
            }
            match rating {
                Some(1) => r.thumbs_up += 1,
                Some(-1) => r.thumbs_down += 1,
                _ => {}
            }
            if let Some(score) = score {
                let total = r.avg_score.unwrap_or(0.0) * r.scored as f64 + score;
                r.scored += 1;
                r.avg_score = Some(total / r.scored as f64);
            }
            models.insert(model);
        }
        Ok(by
            .into_values()
            .rev()
            .map(|(mut r, models)| {
                r.models = models.into_iter().collect();
                r
            })
            .collect())
    }

    pub fn scorecards(&self, key: Option<&str>) -> Result<Vec<Score>> {
        let mut stmt = self.conn.prepare(
            "SELECT COALESCE(backend, ''), model, COALESCE(skill, role, kind) AS k,
                    COUNT(*),
                    SUM(outcome = 'done'),
                    SUM(outcome = 'handed-back'),
                    SUM(outcome = 'failed'),
                    SUM(rating = 1), SUM(rating = -1),
                    AVG(tokens_per_second),
                    AVG(total_ms) / 60000.0,
                    SUM(check_passed = 1), SUM(check_passed IS NOT NULL),
                    SUM(review_accepted = 1), SUM(review_accepted = 0),
                    COUNT(g.score), SUM(g.score)
             FROM runs
             LEFT JOIN (SELECT run_id, score FROM grades
                        WHERE id IN (SELECT MAX(id) FROM grades WHERE score IS NOT NULL GROUP BY run_id)) g
                    ON g.run_id = runs.id
             WHERE outcome IS NOT NULL AND outcome NOT IN ('waiting', 'split') AND (?1 IS NULL OR COALESCE(skill, role, kind) = ?1)
             GROUP BY 1, 2, 3
             ORDER BY 3, 2",
        )?;
        let rows = stmt.query_map(params![key], |r| {
            let n = |i: usize| -> rusqlite::Result<i64> {
                Ok(r.get::<_, Option<i64>>(i)?.unwrap_or(0))
            };
            Ok(Score {
                backend: r.get(0)?,
                model: r.get(1)?,
                key: r
                    .get::<_, Option<String>>(2)?
                    .unwrap_or_else(|| "general".into()),
                runs: n(3)?,
                done: n(4)?,
                handed_back: n(5)?,
                failed: n(6)?,
                thumbs_up: n(7)?,
                thumbs_down: n(8)?,
                tokens_per_second: r.get(9)?,
                minutes: r.get(10)?,
                checks_passed: n(11)?,
                checks_run: n(12)?,
                reviews_passed: n(13)?,
                reviews_failed: n(14)?,
                graded: n(15)?,
                grade_total: r.get::<_, Option<f64>>(16)?.unwrap_or(0.0),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Add or refresh a model in the registry.
    pub fn upsert_model(
        &self,
        backend: &str,
        name: &str,
        size_mb: Option<u64>,
        facts: Option<&crate::ollama::ModelFacts>,
    ) -> Result<()> {
        let ts = now();
        self.conn.execute(
            "INSERT INTO models (backend, name, size_mb, first_seen, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT (backend, name) DO UPDATE SET size_mb = COALESCE(?3, size_mb), last_seen = ?4",
            params![backend, name, size_mb.map(|v| v as i64), ts],
        )?;
        if let Some(f) = facts {
            self.conn.execute(
                "UPDATE models SET family = ?3, parameter_size = ?4, quantization = ?5,
                     context_length = ?6, capabilities = ?7, kv_per_token = ?8
                 WHERE backend = ?1 AND name = ?2",
                params![
                    backend,
                    name,
                    f.family,
                    f.parameter_size,
                    f.quantization,
                    f.context_length.map(|v| v as i64),
                    f.capabilities.join(","),
                    f.kv_bytes_per_token.map(|v| v as i64),
                ],
            )?;
        }
        Ok(())
    }

    /// Forget a model that was removed from a backend.
    pub fn forget_model(&self, backend: &str, name: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM models WHERE backend = ?1 AND name = ?2",
            params![backend, name],
        )?;
        Ok(())
    }

    /// Models known on a backend (or all backends).
    pub fn list_models(&self, backend: Option<&str>) -> Result<Vec<ModelRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT backend, name, size_mb, family, parameter_size, quantization, context_length,
                    capabilities, first_seen, last_seen, kv_per_token
             FROM models WHERE (?1 IS NULL OR backend = ?1) ORDER BY backend, name",
        )?;
        let rows = stmt.query_map(params![backend], |r| {
            let caps: String = r.get(7)?;
            let first: String = r.get(8)?;
            let last: String = r.get(9)?;
            Ok(ModelRecord {
                backend: r.get(0)?,
                name: r.get(1)?,
                size_mb: r.get::<_, Option<i64>>(2)?.map(|v| v as u64),
                family: r.get(3)?,
                parameter_size: r.get(4)?,
                quantization: r.get(5)?,
                context_length: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
                capabilities: caps
                    .split(',')
                    .filter(|c| !c.is_empty())
                    .map(str::to_string)
                    .collect(),
                first_seen: parse_time(&first).map_err(to_sql_err)?,
                last_seen: parse_time(&last).map_err(to_sql_err)?,
                kv_per_token: r.get::<_, Option<i64>>(10)?.map(|v| v as u64),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Set or clear the model a task runs on (none: the router picks).
    pub fn set_task_model(&self, id: i64, model: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET model = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, model, now()],
        )?;
        Ok(())
    }

    /// Set or clear the place a task runs (none: Forge picks).
    pub fn set_task_backend(&self, id: i64, backend: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET backend = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, backend, now()],
        )?;
        Ok(())
    }

    /// Set or clear the role a task is handed to.
    pub fn set_task_role(&self, id: i64, role: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET role = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, role, now()],
        )?;
        Ok(())
    }

    /// Create an epic with no requirements yet (the planner adds them).
    /// With `review`, its plan waits for you to approve it.
    /// An epic in a project with no folder gets a folder of its own, so
    /// its steps share their files.
    pub fn add_epic(&self, project: &str, goal: &str, spec: &str, review: bool) -> Result<i64> {
        let project_id = self.ensure_project(project)?;
        let has_folder = self
            .get_project(project)?
            .is_some_and(|p| p.root.is_some_and(|r| !r.trim().is_empty()));
        let space = if has_folder { "" } else { crate::space::OWN };
        self.conn.execute(
            "INSERT INTO epics (project_id, goal, spec, requirements, created_at, review, space) VALUES (?1, ?2, ?3, '[]', ?4, ?5, ?6)",
            params![project_id, goal, spec, now(), review as i64, space],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The models an epic is locked to (empty: any model).
    pub fn set_epic_models(&self, id: i64, lock: &crate::variety::ModelLock) -> Result<()> {
        let text = if lock.is_empty() {
            String::new()
        } else {
            serde_json::to_string(lock)?
        };
        self.conn.execute(
            "UPDATE epics SET models = ?2 WHERE id = ?1",
            params![id, text],
        )?;
        Ok(())
    }

    /// Turn Two minds on or off for a task (see `minds.rs`).
    pub fn set_task_minds(&self, id: i64, minds: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET minds = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, minds, now()],
        )?;
        Ok(())
    }

    /// Keep one model's answer to a probe or a task, for the variety map.
    /// A newer answer from the same model to the same item replaces it.
    pub fn put_variety_answer(&self, a: &crate::variety::Answer) -> Result<()> {
        self.conn.execute(
            "INSERT INTO variety_answers (item, skill, model, run_id, text, correct, embedding, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(item, model) DO UPDATE SET skill = ?2, run_id = ?4, text = ?5,
             correct = ?6, embedding = ?7, at = ?8",
            params![
                a.item,
                a.skill,
                a.model,
                a.run_id,
                a.text,
                a.correct.map(|c| c as i64),
                a.embedding
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                a.at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Every kept answer, oldest first.
    pub fn variety_answers(&self) -> Result<Vec<crate::variety::Answer>> {
        let mut st = self.conn.prepare(
            "SELECT item, skill, model, run_id, text, correct, embedding, at FROM variety_answers ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            let at: String = r.get(7)?;
            Ok(crate::variety::Answer {
                item: r.get(0)?,
                skill: r.get(1)?,
                model: r.get(2)?,
                run_id: r.get(3)?,
                text: r.get(4)?,
                correct: r.get::<_, Option<i64>>(5)?.map(|c| c != 0),
                embedding: r
                    .get::<_, Option<String>>(6)?
                    .and_then(|e| serde_json::from_str(&e).ok()),
                at: parse_time(&at).map_err(to_sql_err)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Drop the kept vectors (the embedding model changed).
    pub fn clear_variety_embeddings(&self) -> Result<()> {
        self.conn
            .execute("UPDATE variety_answers SET embedding = NULL", [])?;
        Ok(())
    }

    /// Keep the vector of a kept answer.
    pub fn set_variety_embedding(&self, item: &str, model: &str, v: &[f32]) -> Result<()> {
        self.conn.execute(
            "UPDATE variety_answers SET embedding = ?3 WHERE item = ?1 AND model = ?2",
            params![item, model, serde_json::to_string(v)?],
        )?;
        Ok(())
    }

    /// Forget a model's kept answers (it was removed).
    pub fn forget_variety_model(&self, model: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM variety_answers WHERE model = ?1",
            params![model],
        )?)
    }

    /// Archive an epic (hide it from the list), or bring it back.
    pub fn set_epic_archived(&self, id: i64, archived: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET archived = ?2 WHERE id = ?1",
            params![id, archived as i64],
        )?;
        Ok(())
    }

    /// Delete an epic with its tasks, their runs, notes, approvals and
    /// mockups, and its log. Spend and problem records stay, so totals and
    /// the failure log don't change. Returns the tasks deleted.
    pub fn delete_epic(&self, id: i64) -> Result<Vec<i64>> {
        let tx = self.conn.unchecked_transaction()?;
        let tasks: Vec<i64> = {
            let mut st = tx.prepare("SELECT id FROM tasks WHERE epic_id = ?1")?;
            let rows = st.query_map(params![id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        const IN_TASKS: &str = "(SELECT id FROM tasks WHERE epic_id = ?1)";
        const IN_RUNS: &str =
            "(SELECT r.id FROM runs r JOIN tasks t ON t.id = r.task_id WHERE t.epic_id = ?1)";
        for sql in [
            format!("UPDATE tasks SET after_task = NULL WHERE after_task IN {IN_TASKS}"),
            format!("UPDATE tasks SET parent_id = NULL WHERE parent_id IN {IN_TASKS}"),
            format!("UPDATE resource_samples SET run_id = NULL WHERE run_id IN {IN_RUNS}"),
            format!("DELETE FROM run_events WHERE run_id IN {IN_RUNS}"),
            format!("DELETE FROM grades WHERE run_id IN {IN_RUNS}"),
            format!("DELETE FROM approvals WHERE task_id IN {IN_TASKS}"),
            format!("DELETE FROM mockup_comments WHERE mockup_id IN (SELECT id FROM mockups WHERE task_id IN {IN_TASKS})"),
            format!("DELETE FROM mockups WHERE task_id IN {IN_TASKS}"),
            format!("DELETE FROM task_notes WHERE task_id IN {IN_TASKS}"),
            format!("DELETE FROM runs WHERE task_id IN {IN_TASKS}"),
            "DELETE FROM tasks WHERE epic_id = ?1".to_string(),
            "DELETE FROM epic_log WHERE epic_id = ?1".to_string(),
            "DELETE FROM epics WHERE id = ?1".to_string(),
        ] {
            tx.execute(&sql, params![id])?;
        }
        tx.commit()?;
        Ok(tasks)
    }

    /// Change an epic's goal and notes.
    pub fn set_epic_goal(&self, id: i64, goal: &str, spec: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET goal = ?2, spec = ?3 WHERE id = ?1",
            params![id, goal.trim(), spec.trim()],
        )?;
        Ok(())
    }

    /// Where an epic works: empty for its project's folder, `own` for a
    /// folder of its own, or a folder on this PC.
    pub fn set_epic_space(&self, id: i64, space: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET space = ?2 WHERE id = ?1",
            params![id, space.trim()],
        )?;
        Ok(())
    }

    /// The container profile an epic's steps share: empty for the
    /// default, `off` for no Python.
    pub fn set_epic_python(&self, id: i64, python: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET python = ?2 WHERE id = ?1",
            params![id, python.trim()],
        )?;
        Ok(())
    }

    /// A task's permission profile (how free it is); `None` for its role's.
    pub fn set_task_profile(&self, id: i64, profile: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET profile = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, profile, now()],
        )?;
        Ok(())
    }

    /// Where an epic has got: `planning`, `review`, `running`, `checking`,
    /// `stuck` or `done`.
    pub fn set_epic_stage(&self, id: i64, stage: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET stage = ?2 WHERE id = ?1",
            params![id, stage],
        )?;
        Ok(())
    }

    /// The plan or re-plan waiting for approval, or none.
    pub fn set_epic_proposal(
        &self,
        id: i64,
        proposal: Option<&crate::planner::Proposal>,
    ) -> Result<()> {
        let text = match proposal {
            Some(p) => Some(serde_json::to_string(p)?),
            None => None,
        };
        self.conn.execute(
            "UPDATE epics SET proposal = ?2 WHERE id = ?1",
            params![id, text],
        )?;
        Ok(())
    }

    pub fn set_epic_plan_info(
        &self,
        id: i64,
        milestones: &[String],
        assumptions: &[crate::planner::Question],
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET milestones = ?2, assumptions = ?3 WHERE id = ?1",
            params![
                id,
                serde_json::to_string(milestones)?,
                serde_json::to_string(assumptions)?
            ],
        )?;
        Ok(())
    }

    /// Count one more re-plan.
    pub fn add_epic_round(&self, id: i64) -> Result<i64> {
        self.conn.execute(
            "UPDATE epics SET rounds = rounds + 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(self
            .conn
            .query_row("SELECT rounds FROM epics WHERE id = ?1", params![id], |r| {
                r.get(0)
            })?)
    }

    /// Note what an epic's supervisor did, for the epic's page.
    pub fn add_epic_log(&self, epic_id: i64, kind: &str, text: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO epic_log (epic_id, at, kind, text) VALUES (?1, ?2, ?3, ?4)",
            params![epic_id, now(), kind, text],
        )?;
        Ok(())
    }

    /// An epic's log, oldest first.
    pub fn epic_log(&self, epic_id: i64) -> Result<Vec<EpicLogEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT at, kind, text FROM epic_log WHERE epic_id = ?1 ORDER BY id")?;
        let rows = stmt.query_map(params![epic_id], |r| {
            let at: String = r.get(0)?;
            Ok(EpicLogEntry {
                at: parse_time(&at).map_err(to_sql_err)?,
                kind: r.get(1)?,
                text: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Take an epic step out of the plan, for a re-plan. A step that is
    /// done or still running is left as it is.
    pub fn replace_task(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET kind = 'replaced', status = 'cancelled', updated_at = ?2
             WHERE id = ?1 AND status NOT IN ('done', 'running', 'checking')",
            params![id, now()],
        )?;
        Ok(())
    }

    /// Epic log lines after `id`, with their ids and epics, for notices.
    pub fn epic_log_after(&self, id: i64) -> Result<Vec<(i64, i64, String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, epic_id, kind, text FROM epic_log WHERE id > ?1 ORDER BY id")?;
        let rows = stmt.query_map(params![id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Write a consistent copy of the whole database to `path` (which must
    /// not exist), while Forge keeps using it.
    pub fn vacuum_into(&self, path: &Path) -> Result<()> {
        self.conn
            .execute("VACUUM INTO ?1", params![path.to_string_lossy()])?;
        Ok(())
    }

    /// Count one more try of an epic step.
    pub fn add_task_retry(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET retries = retries + 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn set_epic_requirements(
        &self,
        id: i64,
        requirements: &[crate::planner::Requirement],
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET requirements = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(requirements)?],
        )?;
        Ok(())
    }

    const EPIC_SELECT: &'static str =
        "SELECT e.id, p.name, e.goal, e.spec, e.requirements, e.created_at,
         (SELECT MIN(t.id) FROM tasks t WHERE t.epic_id = e.id AND t.kind = 'plan'),
         e.stage, e.review, e.proposal, e.rounds, e.milestones, e.assumptions,
         e.space, e.python, e.archived, e.models
         FROM epics e JOIN projects p ON p.id = e.project_id";

    fn epic_from_row(r: &Row<'_>) -> rusqlite::Result<crate::planner::Epic> {
        let reqs: String = r.get(4)?;
        Ok(crate::planner::Epic {
            id: r.get(0)?,
            project: r.get(1)?,
            goal: r.get(2)?,
            spec: r.get(3)?,
            requirements: serde_json::from_str(&reqs).unwrap_or_default(),
            created_at: r.get(5)?,
            planner_task: r.get(6)?,
            stage: r.get(7)?,
            review: r.get::<_, i64>(8)? != 0,
            proposal: r
                .get::<_, Option<String>>(9)?
                .and_then(|p| serde_json::from_str(&p).ok()),
            rounds: r.get(10)?,
            milestones: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
            assumptions: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
            space: r.get(13)?,
            python: r.get(14)?,
            archived: r.get::<_, i64>(15)? != 0,
            models: crate::variety::ModelLock::parse(&r.get::<_, String>(16)?),
        })
    }

    pub fn get_epic(&self, id: i64) -> Result<Option<crate::planner::Epic>> {
        Ok(self
            .conn
            .query_row(
                &format!("{} WHERE e.id = ?1", Self::EPIC_SELECT),
                params![id],
                Self::epic_from_row,
            )
            .optional()?)
    }

    /// Epics, newest first.
    pub fn list_epics(&self) -> Result<Vec<crate::planner::Epic>> {
        let mut stmt = self
            .conn
            .prepare(&format!("{} ORDER BY e.id DESC", Self::EPIC_SELECT))?;
        let rows = stmt.query_map([], Self::epic_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn tasks_for_epic(&self, epic_id: i64) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.epic_id = ?1 ORDER BY t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![epic_id], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn tasks_in_batch(&self, batch: &str) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.batch = ?1 ORDER BY t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![batch], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

/// What a run achieved, stored for the scorecards.
#[derive(Debug, Clone, Default)]
pub struct RunResult {
    /// `done`, `handed-back`, `failed` or `waiting`.
    pub outcome: String,
    pub kind: String,
    pub role: Option<String>,
    pub check_passed: Option<bool>,
    pub review_accepted: Option<bool>,
    /// The skill the task needed (see `reputation::skill_for`).
    pub skill: Option<String>,
}

/// How a model has done on one kind of work on one backend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Score {
    pub backend: String,
    pub model: String,
    /// The role, or the task kind when there was no role.
    pub key: String,
    pub runs: i64,
    pub done: i64,
    pub handed_back: i64,
    pub failed: i64,
    pub thumbs_up: i64,
    pub thumbs_down: i64,
    pub tokens_per_second: Option<f64>,
    pub minutes: Option<f64>,
    pub checks_passed: i64,
    pub checks_run: i64,
    pub reviews_passed: i64,
    pub reviews_failed: i64,
    /// Runs the review model scored, and the sum of their scores out of 10.
    #[serde(default)]
    pub graded: i64,
    #[serde(default)]
    pub grade_total: f64,
}

/// How many runs a starting estimate counts for: after a few real runs
/// the model's own results outweigh its reputation.
pub const PRIOR_RUNS: f64 = 3.0;

impl Score {
    /// Estimated chance the model does this kind of task well, with no
    /// starting estimate (even odds).
    pub fn value(&self) -> f64 {
        self.estimate(0.5)
    }

    /// The review model's average score out of 10, once it scored any.
    pub fn average_grade(&self) -> Option<f64> {
        (self.graded > 0).then(|| self.grade_total / self.graded as f64)
    }

    /// Estimated chance the model does this kind of task well: its good
    /// runs blended with a starting estimate `prior` worth `PRIOR_RUNS`
    /// runs, so a single lucky run does not win, nudged by your ratings.
    /// A run counts as good when it finished; a failed check or review
    /// takes half of that back.
    pub fn estimate(&self, prior: f64) -> f64 {
        let checks_failed = (self.checks_run - self.checks_passed).max(0);
        let good = (self.done as f64 - 0.5 * (checks_failed + self.reviews_failed) as f64).max(0.0);
        let base = (good + prior * PRIOR_RUNS) / (self.runs as f64 + PRIOR_RUNS);
        // Answer scores from the review model count too: the more answers
        // were scored, the more their average weighs.
        let base = match self.average_grade() {
            Some(avg) => {
                let w = self.graded as f64 / (self.graded as f64 + PRIOR_RUNS);
                base * (1.0 - w) + (avg / 10.0) * w
            }
            None => base,
        };
        (base + 0.05 * (self.thumbs_up - self.thumbs_down) as f64).clamp(0.0, 1.0)
    }
}

/// A model in the registry.
#[derive(Debug, Clone, Serialize)]
pub struct ModelRecord {
    pub backend: String,
    pub name: String,
    pub size_mb: Option<u64>,
    pub family: Option<String>,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
    pub context_length: Option<u64>,
    pub capabilities: Vec<String>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    /// Bytes of GPU memory per token of context; `None` until looked up,
    /// 0 when the backend does not say.
    #[serde(default)]
    pub kv_per_token: Option<u64>,
}

impl ModelRecord {
    /// True unless the backend said the model cannot call tools.
    pub fn can_use_tools(&self) -> bool {
        self.capabilities.is_empty() || self.capabilities.iter().any(|c| c == "tools")
    }
    pub fn has_vision(&self) -> bool {
        self.capabilities.iter().any(|c| c == "vision")
    }
}

/// A review model's score for one run's answer, or why it could not score it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Grade {
    pub id: i64,
    pub run_id: i64,
    pub task_id: i64,
    pub at: DateTime<Utc>,
    /// Where the review model ran; `None` for a score you gave.
    pub judge_backend: Option<String>,
    /// The review model, or `you`.
    pub judge: String,
    /// Out of 10, one decimal place. `None` when scoring failed.
    pub score: Option<f64>,
    pub parts: Vec<crate::grading::Part>,
    pub reason: String,
    pub error: Option<String>,
    /// What a cloud review model charged, in US dollars.
    pub usd: Option<f64>,
}

/// A score to record.
#[derive(Debug, Clone, Default)]
pub struct NewGrade {
    pub run_id: i64,
    pub task_id: i64,
    pub judge_backend: Option<String>,
    pub judge: String,
    pub score: Option<f64>,
    pub parts: Vec<crate::grading::Part>,
    pub reason: String,
    pub error: Option<String>,
    pub usd: Option<f64>,
}

const GRADE_COLUMNS: &str =
    "id, run_id, task_id, at, judge_backend, judge, score, parts, reason, error, usd";

fn grade_row(r: &Row) -> rusqlite::Result<Grade> {
    let at: String = r.get(3)?;
    let parts: String = r.get(7)?;
    Ok(Grade {
        id: r.get(0)?,
        run_id: r.get(1)?,
        task_id: r.get(2)?,
        at: parse_time(&at).map_err(to_sql_err)?,
        judge_backend: r.get(4)?,
        judge: r.get(5)?,
        score: r.get(6)?,
        parts: serde_json::from_str(&parts).unwrap_or_default(),
        reason: r.get(8)?,
        error: r.get(9)?,
        usd: r.get(10)?,
    })
}

impl Store {
    /// Record a score (or a failed attempt at one).
    pub fn add_grade(&self, g: &NewGrade) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO grades (run_id, task_id, at, judge_backend, judge, score, parts, reason, error, usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                g.run_id,
                g.task_id,
                now(),
                g.judge_backend,
                g.judge,
                g.score,
                serde_json::to_string(&g.parts)?,
                g.reason,
                g.error,
                g.usd
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// A task's scores, oldest first.
    pub fn grades_for_task(&self, task_id: i64) -> Result<Vec<Grade>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {GRADE_COLUMNS} FROM grades WHERE task_id = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![task_id], grade_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest score (or failed attempt) of every run that has one.
    pub fn latest_grades(&self) -> Result<std::collections::HashMap<i64, Grade>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {GRADE_COLUMNS} FROM grades
             WHERE id IN (SELECT MAX(id) FROM grades GROUP BY run_id)"
        ))?;
        let rows = stmt.query_map([], grade_row)?;
        let mut out = std::collections::HashMap::new();
        for g in rows {
            let g = g?;
            out.insert(g.run_id, g);
        }
        Ok(out)
    }

    /// Whether a run's check passed and the reviewer accepted it, where
    /// those ran.
    pub fn run_checks(&self, run_id: i64) -> Result<(Option<bool>, Option<bool>)> {
        Ok(self
            .conn
            .query_row(
                "SELECT check_passed, review_accepted FROM runs WHERE id = ?1",
                params![run_id],
                |r| {
                    Ok((
                        r.get::<_, Option<i64>>(0)?.map(|v| v == 1),
                        r.get::<_, Option<i64>>(1)?.map(|v| v == 1),
                    ))
                },
            )
            .optional()?
            .unwrap_or((None, None)))
    }

    /// The prompt versions each run used (`system@2 tools@0 …`), for runs
    /// that recorded them.
    pub fn run_prompt_labels(&self) -> Result<std::collections::HashMap<i64, String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, prompts FROM runs WHERE prompts IS NOT NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// What the weekly look back found: a pattern, the tasks it is seen on,
/// and the fix it suggests (see `lookback.rs`).
#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub id: i64,
    /// Stays the same while the pattern goes on, so a dismissed one is not
    /// raised again.
    pub key: String,
    pub found_at: DateTime<Utc>,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub tasks: Vec<i64>,
    /// How much of the work it touches, from 0 to 1, for the bar.
    pub share: Option<f64>,
    pub fix: Option<serde_json::Value>,
    /// `open`, `applied` or `dismissed`.
    pub status: String,
    pub decided_at: Option<DateTime<Utc>>,
    /// The replay batch that tested the fix, if one did.
    pub replay: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NewFinding {
    pub key: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub tasks: Vec<i64>,
    pub share: Option<f64>,
    pub fix: Option<serde_json::Value>,
}

/// A tool a model reached for and did not have (see `feedback.rs`).
#[derive(Debug, Clone, Serialize)]
pub struct ToolGap {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub task_id: Option<i64>,
    pub run_id: Option<i64>,
    pub model: String,
    /// `unknown` (called a tool that does not exist), `request` (asked for
    /// one with request_tool), `error` (a tool kept failing) or
    /// `workaround` (dug through Forge's own files instead).
    pub kind: String,
    pub name: String,
    pub detail: String,
}

const FINDING_COLUMNS: &str =
    "id, key, found_at, kind, title, detail, tasks, share, fix, status, decided_at, replay";

fn finding_from_row(r: &rusqlite::Row) -> rusqlite::Result<Finding> {
    let at: String = r.get(2)?;
    let tasks: String = r.get(6)?;
    let fix: Option<String> = r.get(8)?;
    let decided: Option<String> = r.get(10)?;
    Ok(Finding {
        id: r.get(0)?,
        key: r.get(1)?,
        found_at: parse_time(&at).map_err(to_sql_err)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        detail: r.get(5)?,
        tasks: serde_json::from_str(&tasks).unwrap_or_default(),
        share: r.get(7)?,
        fix: fix.and_then(|f| serde_json::from_str(&f).ok()),
        status: r.get(9)?,
        decided_at: match decided {
            Some(d) => Some(parse_time(&d).map_err(to_sql_err)?),
            None => None,
        },
        replay: r.get(11)?,
    })
}

impl Store {
    // ---- The feedback loop ---------------------------------------------

    /// Add a finding, or bring an open one with the same key up to date.
    /// One you dismissed or applied stays as it is. Returns its id, and
    /// whether it is new.
    pub fn upsert_lookback_finding(&self, f: &NewFinding) -> Result<(i64, bool)> {
        let existing: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT id, status FROM findings WHERE key = ?1",
                params![f.key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let tasks = serde_json::to_string(&f.tasks)?;
        let fix = f.fix.as_ref().map(|v| v.to_string());
        match existing {
            Some((id, status)) => {
                if status == "open" {
                    self.conn.execute(
                        "UPDATE findings SET kind = ?2, title = ?3, detail = ?4, tasks = ?5, share = ?6, fix = ?7 WHERE id = ?1",
                        params![id, f.kind, f.title, f.detail, tasks, f.share, fix],
                    )?;
                }
                Ok((id, false))
            }
            None => {
                self.conn.execute(
                    "INSERT INTO findings (key, found_at, kind, title, detail, tasks, share, fix)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![f.key, now(), f.kind, f.title, f.detail, tasks, f.share, fix],
                )?;
                Ok((self.conn.last_insert_rowid(), true))
            }
        }
    }

    /// Findings, open ones first, then newest first.
    pub fn list_lookback_findings(&self) -> Result<Vec<Finding>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINDING_COLUMNS} FROM findings ORDER BY status != 'open', id DESC"
        ))?;
        let rows = stmt.query_map([], finding_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_lookback_finding(&self, id: i64) -> Result<Option<Finding>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FINDING_COLUMNS} FROM findings WHERE id = ?1"),
                params![id],
                finding_from_row,
            )
            .optional()?)
    }

    /// Mark a finding `applied` or `dismissed`.
    pub fn decide_lookback_finding(&self, id: i64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE findings SET status = ?2, decided_at = ?3 WHERE id = ?1",
            params![id, status, now()],
        )?;
        Ok(())
    }

    pub fn set_lookback_finding_replay(&self, id: i64, batch: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE findings SET replay = ?2 WHERE id = ?1",
            params![id, batch],
        )?;
        Ok(())
    }

    /// Runs you gave a thumbs up.
    pub fn thumbs_up_runs(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare("SELECT id FROM runs WHERE rating = 1")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Record a tool a model reached for and did not have.
    pub fn add_tool_gap(
        &self,
        task_id: Option<i64>,
        run_id: Option<i64>,
        model: &str,
        kind: &str,
        name: &str,
        detail: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO tool_gaps (at, task_id, run_id, model, kind, name, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now(), task_id, run_id, model, kind, name, detail],
        )?;
        Ok(())
    }

    /// Tool gaps since `since`, newest first.
    pub fn tool_gaps_since(&self, since: DateTime<Utc>) -> Result<Vec<ToolGap>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, at, task_id, run_id, model, kind, name, detail FROM tool_gaps
             WHERE at >= ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![since.to_rfc3339()], |r| {
            let at: String = r.get(1)?;
            Ok(ToolGap {
                id: r.get(0)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                task_id: r.get(2)?,
                run_id: r.get(3)?,
                model: r.get(4)?,
                kind: r.get(5)?,
                name: r.get(6)?,
                detail: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::{GpuSnapshot, SystemSnapshot};

    fn sample(vram: u64, ram: u64) -> Sample {
        Sample {
            taken_at: Utc::now(),
            gpu: Some(GpuSnapshot {
                index: 0,
                name: "Test GPU".into(),
                vram_used_mb: vram,
                vram_total_mb: 32_000,
                util_percent: Some(50),
                temperature_c: Some(60),
                power_w: Some(300.0),
            }),
            system: SystemSnapshot {
                ram_used_mb: ram,
                ram_total_mb: 96_000,
                cpu_percent: 10.0,
            },
        }
    }

    #[test]
    fn tasks_round_trip() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "forge".into(),
                title: "Write a haiku".into(),
                spec: "About GPUs".into(),
                kind: Some("docs".into()),
                model: Some("qwen3:8b".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(t.status, TaskStatus::Ready);
        assert_eq!(t.project, "forge");

        store
            .add_task(&NewTask {
                project: "other".into(),
                title: "x".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.list_tasks(None).unwrap().len(), 2);
        assert_eq!(store.list_tasks(Some("forge")).unwrap().len(), 1);

        store
            .set_task_status(t.id, TaskStatus::NeedsReview)
            .unwrap();
        assert_eq!(
            store.get_task(t.id).unwrap().unwrap().status,
            TaskStatus::NeedsReview
        );
        assert!(store.set_task_status(999, TaskStatus::Done).is_err());
    }

    #[test]
    fn empty_titles_are_rejected() {
        let store = Store::open_in_memory().unwrap();
        assert!(store
            .add_task(&NewTask {
                project: "p".into(),
                title: "  ".into(),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn runs_count_attempts_and_store_stats() {
        let mut store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();

        let r1 = store.start_run(t.id, "local", "m", Some(8192)).unwrap();
        store
            .finish_run(r1, RunStatus::Failed, "", Some("boom"), None)
            .unwrap();
        let r2 = store.start_run(t.id, "office-pc", "m", None).unwrap();
        let stats = ChatStats {
            completion_tokens: 100,
            eval_ns: 2_000_000_000,
            load_ns: 1_500_000_000,
            ..Default::default()
        };
        store
            .finish_run(r2, RunStatus::Succeeded, "hello", None, Some(&stats))
            .unwrap();
        store
            .add_samples(Some(r2), &[sample(10_000, 30_000), sample(20_000, 31_000)])
            .unwrap();

        let runs = store.list_runs(Some(t.id)).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].attempt, 2);
        assert_eq!(runs[0].backend.as_deref(), Some("office-pc"));
        assert_eq!(runs[0].status, RunStatus::Succeeded);
        assert_eq!(runs[0].tokens_per_second, Some(50.0));
        assert_eq!(runs[0].load_ms, Some(1500));
        assert_eq!(runs[1].error.as_deref(), Some("boom"));

        let summary = store.resource_summary(r2).unwrap();
        assert_eq!(summary.samples, 2);
        assert_eq!(summary.peak_vram_mb, Some(20_000));
        assert_eq!(summary.peak_ram_mb, 31_000);
    }

    #[test]
    fn upgrades_a_version_1_database() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_1).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute(
            "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-28T00:00:00+00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (project_id, title, created_at, updated_at)
             VALUES (1, 'old task', '2026-11-28T00:00:00+00:00', '2026-11-28T00:00:00+00:00')",
            [],
        )
        .unwrap();
        let store = Store::init(conn).unwrap();
        let t = &store.list_tasks(None).unwrap()[0];
        assert_eq!(t.title, "old task");
        assert_eq!(t.backend, None);
    }

    #[test]
    fn events_rebuild_the_conversation() {
        use crate::chat::ChatMessage;
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();
        let run = store.start_run(t.id, "local", "m", None).unwrap();
        let m1 = ChatMessage::system("sys");
        let m2 = ChatMessage::user("do it");
        let s1 = store
            .add_event(run, "message", &serde_json::to_value(&m1).unwrap())
            .unwrap();
        let s2 = store
            .add_event(run, "message", &serde_json::to_value(&m2).unwrap())
            .unwrap();
        store
            .add_event(run, "decision", &serde_json::json!({"allow": true}))
            .unwrap();
        store
            .add_event(
                run,
                "message",
                &serde_json::to_value(ChatMessage::assistant("done", vec![])).unwrap(),
            )
            .unwrap();
        assert_eq!((s1, s2), (1, 2));
        assert_eq!(store.messages_until(run, Some(2)).unwrap(), vec![m1, m2]);
        assert_eq!(store.messages_until(run, None).unwrap().len(), 3);
        assert_eq!(store.list_events(run).unwrap().len(), 4);
    }

    #[test]
    fn schedules_can_be_changed_in_place() {
        let s = Store::open_in_memory().unwrap();
        s.add_schedule(
            "daily",
            "0 8 * * *",
            &TaskTemplate {
                project: "inbox".into(),
                title: "placeholder".into(),
                spec: "placeholder".into(),
                ..Default::default()
            },
        )
        .unwrap();
        s.update_schedule(
            "daily",
            &crate::schedule::Change {
                cron: Some("30 9 * * *".into()),
                ask: Some("Ask a new question\nthen log it".into()),
                paused: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let all = s.list_schedules().unwrap();
        assert_eq!(all.len(), 1, "changed, not added");
        assert_eq!(all[0].cron, "30 9 * * *");
        assert_eq!(all[0].template.title, "Ask a new question");
        assert_eq!(all[0].template.spec, "Ask a new question\nthen log it");
        assert_eq!(all[0].template.project, "inbox");
        assert!(!all[0].enabled);
        assert!(s
            .update_schedule("nope", &crate::schedule::Change::default())
            .is_err());
    }

    #[test]
    fn approvals_keep_their_details() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();
        let mut d = crate::explain::details(
            &[crate::permissions::Action::Run("dir /b *.py".into())],
            std::path::Path::new("/w"),
            crate::explain::Undo::None,
        );
        d.why = "To find the scripts.".into();
        let a = store
            .create_approval(
                t.id,
                None,
                "run `dir /b *.py`",
                "commands ask first",
                Some(&d),
            )
            .unwrap();
        assert_eq!(store.get_approval(a).unwrap().unwrap().details, Some(d));
    }

    #[test]
    fn notes_approvals_schedules_and_devices() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                queued: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(t.status, TaskStatus::Queued);
        assert_eq!(
            store.tasks_with_status(TaskStatus::Queued).unwrap().len(),
            1
        );

        store
            .add_note(t.id, "you", "correction", "use British spelling")
            .unwrap();
        assert_eq!(store.list_notes(t.id).unwrap()[0].kind, "correction");
        assert!(store.add_note(999, "you", "message", "x").is_err());
        assert_eq!(store.add_handback(t.id).unwrap(), 1);

        let a = store
            .create_approval(t.id, None, "run `rm -rf x`", "destructive", None)
            .unwrap();
        assert!(store.get_approval(a).unwrap().unwrap().details.is_none());
        assert_eq!(
            store
                .list_approvals(Some(ApprovalStatus::Pending))
                .unwrap()
                .len(),
            1
        );
        let decided = store
            .decide_approval(a, false, "phone", Some("no"))
            .unwrap();
        assert_eq!(decided.status, ApprovalStatus::Denied);
        assert!(
            store.decide_approval(a, true, "phone", None).is_err(),
            "decided only once"
        );

        let tpl = TaskTemplate {
            project: "p".into(),
            title: "nightly".into(),
            ..Default::default()
        };
        store.add_schedule("nightly", "0 2 * * *", &tpl).unwrap();
        assert!(store.add_schedule("bad", "not cron", &tpl).is_err());
        assert_eq!(store.list_schedules().unwrap()[0].template.title, "nightly");
        store.set_schedule_enabled("nightly", false).unwrap();
        assert!(!store.list_schedules().unwrap()[0].enabled);

        store.add_device("phone", "hash1", "remote").unwrap();
        assert_eq!(
            store.device_for_token("hash1").unwrap().unwrap().name,
            "phone"
        );
        store.revoke_device("phone").unwrap();
        assert!(store.device_for_token("hash1").unwrap().is_none());
        store
            .set_project("p", Some("/tmp/p"), Some("cargo test"))
            .unwrap();
        assert_eq!(
            store
                .get_project("p")
                .unwrap()
                .unwrap()
                .check_cmd
                .as_deref(),
            Some("cargo test")
        );
    }

    #[test]
    fn reopening_keeps_data() {
        let dir = std::env::temp_dir().join(format!("forge-store-test-{}", std::process::id()));
        let path = dir.join("forge.db");
        {
            let store = Store::open(&path).unwrap();
            store
                .add_task(&NewTask {
                    project: "p".into(),
                    title: "keep me".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.list_tasks(None).unwrap()[0].title, "keep me");
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn schedule_runs_and_tool_scores_are_kept() {
        use crate::schedule_plan::{Kind, Outcome, Plan};
        let store = Store::open_in_memory().unwrap();
        let plan = Plan {
            kind: Kind::Rounds,
            ..Default::default()
        };
        let tpl = TaskTemplate {
            project: "inbox".into(),
            title: "Fix it".into(),
            spec: "Fix it".into(),
            ..Default::default()
        };
        // A loop needs no timetable.
        let id = store.add_schedule_with("fix-it", "", &tpl, &plan).unwrap();
        assert!(store
            .add_schedule_with("bad", "", &tpl, &Plan::default())
            .is_err());
        let task = store
            .add_task(&NewTask {
                project: "inbox".into(),
                title: "Fix it".into(),
                ..Default::default()
            })
            .unwrap();
        let run = store
            .add_schedule_run(id, Some(task.id), 1, "round", Outcome::Running, "")
            .unwrap();
        let (s, r) = store.schedule_run_for_task(task.id).unwrap().unwrap();
        assert_eq!(
            (s.name.as_str(), s.plan.kind, r.id),
            ("fix-it", Kind::Rounds, run)
        );
        assert!(r.ended_at.is_none());
        store
            .finish_schedule_run(run, Outcome::NotYet, "2 tests fail", Some(6.5), "m")
            .unwrap();
        let runs = store.schedule_runs(id, 10).unwrap();
        assert_eq!(runs[0].outcome, "not_yet");
        assert_eq!(runs[0].score, Some(6.5));
        assert!(runs[0].ended_at.is_some());

        store
            .add_tool_score("m", "kind", true, Some(task.id), "task", "rounds")
            .unwrap();
        store
            .add_tool_score("m", "practice", false, None, "practice", "watch-release")
            .unwrap();
        let scores = store
            .tool_scores_since(Utc::now() - chrono::Duration::days(1))
            .unwrap();
        assert_eq!(scores.len(), 2);
        assert!(scores.iter().any(|s| s.metric == "practice" && !s.ok));

        store.delete_schedule("fix-it").unwrap();
        assert!(store.schedule_runs(id, 10).unwrap().is_empty());
    }
}
