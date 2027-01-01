//! The database schema, one step per version.

pub(super) const MIGRATION_1: &str = r#"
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
pub(super) const MIGRATION_2: &str = r#"
ALTER TABLE tasks ADD COLUMN backend TEXT;
ALTER TABLE runs ADD COLUMN backend TEXT;
"#;

/// Version 3: Phase 1. Permission profiles, the task conversation, the run
/// event log, approvals, schedules and paired devices.
pub(super) const MIGRATION_3: &str = r#"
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
pub(super) const MIGRATION_4: &str = r#"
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
pub(super) const MIGRATION_5: &str = r#"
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
pub(super) const MIGRATION_6: &str = r#"
ALTER TABLE tasks ADD COLUMN sandbox TEXT;
"#;

/// Version 7: run a task later.
pub(super) const MIGRATION_7: &str = r#"
ALTER TABLE tasks ADD COLUMN not_before TEXT;
"#;

/// Version 8: projects get a colour, a priority and defaults for new
/// tasks; a task can be bumped to start next.
pub(super) const MIGRATION_8: &str = r#"
ALTER TABLE projects ADD COLUMN color TEXT;
ALTER TABLE projects ADD COLUMN priority INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN defaults TEXT;
ALTER TABLE tasks ADD COLUMN bump INTEGER NOT NULL DEFAULT 0;
"#;

/// Version 9: the mockup studio. Each saved copy of a mockup a task
/// wrote, and the comments you pinned on it.
pub(super) const MIGRATION_9: &str = r#"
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
pub(super) const MIGRATION_18: &str = r#"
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
pub(super) const MIGRATION_17: &str = r#"
ALTER TABLE approvals ADD COLUMN details TEXT NOT NULL DEFAULT '';
"#;

/// Schema 19: the feedback loop (see `feedback.rs` and `lookback.rs`):
/// what the weekly look back found, and the tools models reached for and
/// did not have.
pub(super) const MIGRATION_19: &str = r#"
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
pub(super) const MIGRATION_20: &str = r#"
ALTER TABLE epics ADD COLUMN space TEXT NOT NULL DEFAULT '';
ALTER TABLE epics ADD COLUMN python TEXT NOT NULL DEFAULT '';
"#;

/// Schema 21: epics you archived, hidden from the list.
pub(super) const MIGRATION_21: &str = r#"
ALTER TABLE epics ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
"#;

/// Schema 24: smarter schedules. Each schedule has a kind and stop rules
/// (`plan`) and where it is up to (`state`), both JSON (see
/// `schedule_plan.rs`); every run is kept with its outcome; and how well
/// models use the schedule tools is scored over time.
/// Schema 25: what each connection was read for, by whom (see
/// `connections.rs`).
pub(super) const MIGRATION_25: &str = r#"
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
pub(super) const MIGRATION_26: &str = r#"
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

pub(super) const MIGRATION_24: &str = r#"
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
pub(super) const MIGRATION_22: &str = r#"
ALTER TABLE noticed ADD COLUMN evidence TEXT NOT NULL DEFAULT '[]';
ALTER TABLE noticed ADD COLUMN outcome TEXT NOT NULL DEFAULT '';
ALTER TABLE noticed ADD COLUMN updated_at TEXT;
ALTER TABLE noticed ADD COLUMN looks INTEGER NOT NULL DEFAULT 1;
ALTER TABLE noticed ADD COLUMN was TEXT;
"#;

/// Schema 23: how alike your models answer (see `variety.rs`), Two minds
/// on a task (1: two models answer, then a merge; 2: one of the two), and
/// the models an epic is locked to.
pub(super) const MIGRATION_23: &str = r#"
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
pub(super) const MIGRATION_16: &str = r#"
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

pub(super) const MIGRATION_15: &str = r#"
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
pub(super) const MIGRATION_14: &str = r#"
ALTER TABLE tasks ADD COLUMN parent_id INTEGER REFERENCES tasks(id);
"#;

/// Schema 13: tasks that start only when you are away from the PC.
pub(super) const MIGRATION_13: &str = r#"
ALTER TABLE tasks ADD COLUMN away INTEGER NOT NULL DEFAULT 0;
"#;

/// Schema 12: how much GPU memory each token of context takes, per model.
pub(super) const MIGRATION_12: &str = r#"
ALTER TABLE models ADD COLUMN kv_per_token INTEGER;
"#;

/// Schema 11: the kind of skill each run needed (coding, writing…), so
/// scores from different roles and kinds of task add up.
pub(super) const MIGRATION_11: &str = r#"
ALTER TABLE runs ADD COLUMN skill TEXT;
"#;

pub(super) const MIGRATION_10: &str = r#"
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

/// The window asks for tasks by status every few seconds.
pub(super) const MIGRATION_27: &str = r#"
CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
CREATE INDEX IF NOT EXISTS idx_tasks_updated ON tasks(updated_at);
"#;

/// Read every model's context memory again: sliding-window layers are now
/// left out, and Gemma models were counted several times too big.
pub(super) const MIGRATION_28: &str = r#"
UPDATE models SET kv_per_token = NULL;
"#;

/// Schema 29 (0.50): the Forge version each run ran on, for the health
/// report release to release; notifications kept with what you said about
/// them; and how often each page of the window is opened.
pub(super) const MIGRATION_29: &str = r#"
ALTER TABLE runs ADD COLUMN forge_version TEXT;
CREATE TABLE notices (
    id            INTEGER PRIMARY KEY,
    at            TEXT NOT NULL,
    title         TEXT NOT NULL,
    body          TEXT NOT NULL,
    kind          TEXT NOT NULL,
    topic         TEXT NOT NULL,
    link          TEXT NOT NULL,
    popped        INTEGER NOT NULL DEFAULT 1,
    feedback      TEXT,
    feedback_note TEXT,
    feedback_at   TEXT
);
CREATE INDEX idx_notices_topic ON notices(topic);
CREATE TABLE page_use (
    page   TEXT NOT NULL,
    day    TEXT NOT NULL,
    count  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (page, day)
);
"#;

/// Schema 30 (0.56.3): each run's average GPU power, kept on the run when
/// its samples are saved, so costs no longer average every sample ever
/// taken (a row a second of every run). Runs by start time, for the health
/// report's weeks.
pub(super) const MIGRATION_30: &str = r#"
ALTER TABLE runs ADD COLUMN avg_power_w REAL;
CREATE INDEX IF NOT EXISTS idx_runs_started ON runs(started_at);
UPDATE runs SET avg_power_w = (
    SELECT AVG(power_w) FROM resource_samples
    WHERE resource_samples.run_id = runs.id AND power_w IS NOT NULL
);
"#;

/// Schema 31 (0.60.0): every AI model run on this PC, by any app, the
/// problems that come with them, and the apps Forge has seen.
pub(super) const MIGRATION_31: &str = r#"
CREATE TABLE ai_runs (
    id          INTEGER PRIMARY KEY,
    app         TEXT NOT NULL,
    model       TEXT NOT NULL DEFAULT '',
    source      TEXT NOT NULL DEFAULT '',
    started_at  TEXT NOT NULL,
    ended_at    TEXT NOT NULL,
    requests    INTEGER NOT NULL DEFAULT 0,
    what        TEXT NOT NULL DEFAULT '',
    energy_wh   REAL NOT NULL DEFAULT 0,
    outcome     TEXT NOT NULL DEFAULT 'done',
    ext_key     TEXT UNIQUE
);
CREATE INDEX idx_ai_runs_started ON ai_runs(started_at);
CREATE TABLE ai_events (
    id       INTEGER PRIMARY KEY,
    at       TEXT NOT NULL,
    kind     TEXT NOT NULL,
    source   TEXT NOT NULL,
    summary  TEXT NOT NULL,
    detail   TEXT NOT NULL DEFAULT '',
    context  TEXT NOT NULL DEFAULT '{}',
    ext_key  TEXT NOT NULL UNIQUE
);
CREATE INDEX idx_ai_events_at ON ai_events(at);
CREATE TABLE ai_callers (
    key         TEXT PRIMARY KEY,
    name        TEXT,
    first_seen  TEXT NOT NULL,
    last_seen   TEXT NOT NULL,
    hint        TEXT NOT NULL DEFAULT ''
);
"#;

/// Schema 32 (0.64.0): more about each call an app's own AI activity
/// log records (kind of job, tokens, error, source), as JSON.
pub(super) const MIGRATION_32: &str = r#"
ALTER TABLE ai_runs ADD COLUMN detail TEXT NOT NULL DEFAULT '';
"#;

/// Every web search, for the cache, the budgets and the counts
/// (`web_searches.rs`).
pub(super) const MIGRATION_33: &str = r#"
CREATE TABLE web_searches (
    id          INTEGER PRIMARY KEY,
    at          TEXT NOT NULL,
    task_id     INTEGER,
    question_id INTEGER,
    query       TEXT NOT NULL,
    norm        TEXT NOT NULL,
    provider    TEXT NOT NULL,
    outcome     TEXT NOT NULL,
    result      TEXT NOT NULL DEFAULT ''
);
CREATE INDEX web_searches_at ON web_searches(at);
CREATE INDEX web_searches_norm ON web_searches(norm);
CREATE INDEX web_searches_task ON web_searches(task_id);
CREATE INDEX web_searches_question ON web_searches(question_id);
"#;

/// The command history: every command a task ran, every tool and saved
/// command you ran, and what your shells ran first (see `store/history.rs`).
pub(super) const MIGRATION_34: &str = r#"
CREATE TABLE command_history (
    id INTEGER PRIMARY KEY,
    live_key TEXT NOT NULL UNIQUE,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    kind TEXT NOT NULL,
    task_id INTEGER,
    epic_id INTEGER,
    command TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT '',
    place TEXT NOT NULL DEFAULT '',
    contained INTEGER NOT NULL DEFAULT 0,
    exit_code INTEGER,
    last_line TEXT NOT NULL DEFAULT '',
    tail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX command_history_started ON command_history(started_at);
"#;

/// Project groups (Coding, Research…) and each project's living summary,
/// kept up to date from finished work (see `project_notes.rs`).
pub(super) const MIGRATION_35: &str = r#"
ALTER TABLE projects ADD COLUMN grp TEXT NOT NULL DEFAULT '';
CREATE TABLE project_notes (
    project_id INTEGER PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    body TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    by_model TEXT NOT NULL DEFAULT '',
    edited_at TEXT,
    last_task INTEGER,
    mark TEXT NOT NULL DEFAULT '',
    tried_at TEXT
);
"#;

/// Notes you leave on lines of code, and the Ctrl+K asks about each file,
/// on the Code page (see `code_notes.rs`).
pub(super) const MIGRATION_36: &str = r#"
CREATE TABLE code_notes (
    id INTEGER PRIMARY KEY,
    folder TEXT NOT NULL,
    path TEXT NOT NULL,
    line INTEGER NOT NULL,
    anchor TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL,
    task_id INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX code_notes_at ON code_notes(folder, path);
CREATE TABLE code_asks (
    id INTEGER PRIMARY KEY,
    folder TEXT NOT NULL,
    path TEXT NOT NULL,
    kind TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    first_line INTEGER NOT NULL,
    last_line INTEGER NOT NULL,
    selection TEXT NOT NULL DEFAULT '',
    answer TEXT NOT NULL DEFAULT '',
    code TEXT,
    outcome TEXT NOT NULL DEFAULT '',
    task_id INTEGER,
    created_at TEXT NOT NULL
);
CREATE INDEX code_asks_at ON code_asks(folder, path, id);
"#;

/// The bin: a task put there is hidden from every list and deleted for
/// good after 30 days, unless you take it back out (see `store/bin.rs`).
pub(super) const MIGRATION_37: &str = r#"
ALTER TABLE tasks ADD COLUMN binned_at TEXT;
"#;

/// Old chats brought in from Open WebUI, ChatGPT and Claude (see
/// `oldchats.rs`).
pub(super) const MIGRATION_38: &str = r#"
CREATE TABLE old_chats (
    id INTEGER PRIMARY KEY,
    source TEXT NOT NULL,
    ext_id TEXT NOT NULL,
    title TEXT NOT NULL,
    created_at TEXT,
    project TEXT NOT NULL DEFAULT 'inbox',
    body TEXT NOT NULL,
    messages INTEGER NOT NULL DEFAULT 0,
    facts_at TEXT,
    imported_at TEXT NOT NULL,
    UNIQUE (source, ext_id)
);
CREATE INDEX old_chats_project ON old_chats(project);
"#;

/// This PC › Windows events: events kept from the Windows event logs.
pub(super) const MIGRATION_39: &str = r#"
CREATE TABLE win_events (
    id       INTEGER PRIMARY KEY,
    log      TEXT NOT NULL,
    record   INTEGER NOT NULL,
    at       TEXT NOT NULL,
    provider TEXT NOT NULL,
    event_id INTEGER NOT NULL,
    level    INTEGER NOT NULL,
    kind     TEXT NOT NULL,
    subject  TEXT NOT NULL DEFAULT '',
    message  TEXT NOT NULL DEFAULT '',
    repeats  INTEGER NOT NULL DEFAULT 0,
    UNIQUE (log, record, at)
);
CREATE INDEX idx_win_events_at ON win_events(at);
CREATE INDEX idx_win_events_kind ON win_events(kind, subject, at);
"#;

pub(super) const MIGRATION_40: &str = r#"
CREATE TABLE slowdowns (
    id    INTEGER PRIMARY KEY,
    at    TEXT NOT NULL,
    kind  TEXT NOT NULL,
    app   TEXT NOT NULL DEFAULT '',
    body  TEXT NOT NULL
);
CREATE INDEX idx_slowdowns_at ON slowdowns(at);
"#;

pub(super) const MIGRATION_41: &str = r#"
CREATE TABLE game_sessions (
    id       INTEGER PRIMARY KEY,
    game     TEXT NOT NULL,
    started  TEXT NOT NULL,
    body     TEXT NOT NULL
);
CREATE INDEX idx_game_sessions_started ON game_sessions(started);
CREATE TABLE pc_changes (
    id    INTEGER PRIMARY KEY,
    at    TEXT NOT NULL,
    key   TEXT NOT NULL UNIQUE,
    body  TEXT NOT NULL
);
CREATE INDEX idx_pc_changes_at ON pc_changes(at);
CREATE TABLE speed_tests (
    id    INTEGER PRIMARY KEY,
    at    TEXT NOT NULL,
    body  TEXT NOT NULL
);
"#;

/// Notes you asked to be shown at a moment to come (see `moments.rs`).
/// Where each local run ran: `gpu`, `cpu` (Ollama came up without the
/// graphics card), or NULL when Forge can't tell.
const MIGRATION_43: &str = r#"
ALTER TABLE runs ADD COLUMN placement TEXT;
"#;

const MIGRATION_42: &str = r#"
CREATE TABLE waiting_notes (
    id           INTEGER PRIMARY KEY,
    text         TEXT NOT NULL,
    project      TEXT NOT NULL,
    waits_for    TEXT NOT NULL,
    made_by_task INTEGER,
    state        TEXT NOT NULL DEFAULT 'waiting',
    up_at        TEXT,
    up_why       TEXT,
    up_task      INTEGER,
    looked_at    TEXT,
    created_at   TEXT NOT NULL
);
CREATE INDEX idx_waiting_notes_state ON waiting_notes(state);
"#;

/// Schema 44 (1.7.0): what you use in the window, beyond page opens: cards
/// that came into view, buttons pressed, Ctrl+K searches and time on a
/// page, each counted per day and per place it came from (the window, the
/// quick panel, the mini view, Ctrl+K or the tray).
const MIGRATION_44: &str = r#"
CREATE TABLE ui_use (
    day     TEXT NOT NULL,
    kind    TEXT NOT NULL,
    name    TEXT NOT NULL,
    source  TEXT NOT NULL,
    count   INTEGER NOT NULL DEFAULT 0,
    secs    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, kind, name, source)
);
"#;

const MIGRATION_45: &str = r#"
CREATE TABLE pc_fixes (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    at       TEXT NOT NULL,
    source   TEXT NOT NULL,
    key      TEXT NOT NULL,
    label    TEXT NOT NULL,
    command  TEXT NOT NULL,
    admin    INTEGER NOT NULL DEFAULT 0,
    outcome  TEXT NOT NULL,
    note     TEXT NOT NULL DEFAULT '',
    before   TEXT NOT NULL DEFAULT '',
    after    TEXT NOT NULL DEFAULT '',
    done_at  TEXT,
    cleared  INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX pc_fixes_key ON pc_fixes (key);
"#;

/// Each program's use by the hour, the busiest few of each minute, and when
/// each was first seen (`programs/usual.rs`).
const MIGRATION_46: &str = r#"
CREATE TABLE program_hours (
    app      TEXT NOT NULL,
    hour     TEXT NOT NULL,
    n        INTEGER NOT NULL,
    cpu      REAL NOT NULL,
    cpu_max  REAL NOT NULL,
    ram      REAL NOT NULL,
    ram_max  REAL NOT NULL,
    disk     REAL NOT NULL,
    disk_max REAL NOT NULL,
    gpu      REAL NOT NULL,
    gpu_max  REAL NOT NULL,
    PRIMARY KEY (app, hour)
) WITHOUT ROWID;
CREATE INDEX program_hours_hour ON program_hours (hour);
CREATE TABLE program_minutes (
    at  TEXT PRIMARY KEY,
    top TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE program_seen (
    app        TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    path       TEXT NOT NULL DEFAULT '',
    first_seen TEXT NOT NULL,
    last_seen  TEXT NOT NULL
) WITHOUT ROWID;
"#;

/// Every migration in order; the schema version is how many have run.
/// Add a new one at the end.
pub(super) const MIGRATIONS: [&str; 46] = [
    MIGRATION_1,
    MIGRATION_2,
    MIGRATION_3,
    MIGRATION_4,
    MIGRATION_5,
    MIGRATION_6,
    MIGRATION_7,
    MIGRATION_8,
    MIGRATION_9,
    MIGRATION_10,
    MIGRATION_11,
    MIGRATION_12,
    MIGRATION_13,
    MIGRATION_14,
    MIGRATION_15,
    MIGRATION_16,
    MIGRATION_17,
    MIGRATION_18,
    MIGRATION_19,
    MIGRATION_20,
    MIGRATION_21,
    MIGRATION_22,
    MIGRATION_23,
    MIGRATION_24,
    MIGRATION_25,
    MIGRATION_26,
    MIGRATION_27,
    MIGRATION_28,
    MIGRATION_29,
    MIGRATION_30,
    MIGRATION_31,
    MIGRATION_32,
    MIGRATION_33,
    MIGRATION_34,
    MIGRATION_35,
    MIGRATION_36,
    MIGRATION_37,
    MIGRATION_38,
    MIGRATION_39,
    MIGRATION_40,
    MIGRATION_41,
    MIGRATION_42,
    MIGRATION_43,
    MIGRATION_44,
    MIGRATION_45,
    MIGRATION_46,
];
