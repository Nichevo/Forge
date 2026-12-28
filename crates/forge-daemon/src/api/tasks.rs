//! Tasks: list, add, read, and set their model, place and minds.

use super::*;

#[derive(Deserialize)]
pub(super) struct TaskQuery {
    status: Option<String>,
    project: Option<String>,
    /// Also give the newest tasks' conversations (the Expanded view).
    #[serde(default)]
    expand: bool,
    /// Also list a research pair's turns, which otherwise show only on
    /// their pair's task page.
    #[serde(default)]
    turns: bool,
}

/// How many tasks get their conversation in the Expanded list.
pub(super) const EXPANDED_TASKS: usize = 40;

/// A task as a conversation, oldest first: what you asked, your messages
/// and answers, and each run's answer, question or error with its stats.
pub(crate) fn conversation(
    shared: &Shared,
    store: &Store,
    task: &Task,
) -> anyhow::Result<Vec<Value>> {
    let mut out: Vec<(chrono::DateTime<chrono::Utc>, Value)> = Vec::new();
    let ask = if task.spec.trim().is_empty() {
        task.title.trim()
    } else {
        task.spec.trim()
    };
    out.push((
        task.created_at,
        json!({"who": "you", "kind": "ask", "body": ask}),
    ));
    for n in store.list_notes(task.id)? {
        // Shown in their own places on the task page.
        if matches!(
            n.kind.as_str(),
            "checklist"
                | forge_core::steps::PROPOSAL_NOTE
                | forge_core::steps::WHOLE_NOTE
                | forge_core::feedback::ASK_CLAUDE_NOTE
                | forge_core::feedback::ASK_CLAUDE_DONE_NOTE
        ) {
            continue;
        }
        let who = match (n.author.as_str(), n.kind.as_str()) {
            ("you", "attachment") => "you",
            (_, forge_core::runner::SUGGESTED_NOTE) => "forge",
            ("you", _) => "you",
            (_, "question") => "ask",
            ("forge", _) => "forge",
            _ => "model",
        };
        // Forge's notes on how a step goes (see forge_core::stepnotes).
        if n.kind == forge_core::stepnotes::NOTE {
            if let Ok(mut v) = serde_json::from_str::<Value>(&n.body) {
                v["who"] = json!("step");
                v["note"] = v["kind"].clone();
                v["kind"] = json!(forge_core::stepnotes::NOTE);
                out.push((n.at, v));
            }
            continue;
        }
        // Files attached together (within two minutes, nothing between
        // them) make one message listing them all, not a bubble each.
        if n.kind == "attachment" {
            if let Some((at, last)) = out.last_mut() {
                if last["kind"] == "attachment"
                    && last["who"] == who
                    && (n.at - *at).num_seconds().abs() <= 120
                {
                    let mut files: Vec<Value> =
                        last["files"].as_array().cloned().unwrap_or_default();
                    files.push(json!(n.body.trim()));
                    last["body"] = json!(attached_body(&files));
                    last["files"] = json!(files);
                    *at = n.at;
                    continue;
                }
            }
            let files = vec![json!(n.body.trim())];
            out.push((
                n.at,
                json!({"who": who, "kind": n.kind, "body": attached_body(&files), "files": files, "author": n.author}),
            ));
            continue;
        }
        let body = n.body.trim().to_string();
        out.push((
            n.at,
            json!({"who": who, "kind": n.kind, "body": body, "author": n.author}),
        ));
    }
    let costs = forge_core::costs::runs(
        store,
        &shared.env.config,
        chrono::DateTime::<chrono::Utc>::MIN_UTC,
        Some(task.id),
    )?;
    // Questions with answers to pick from, by their text.
    let mut asked: std::collections::HashMap<String, Value> = Default::default();
    // Tool calls, to fold under the note or answer they led to.
    let mut tool_calls: Vec<(chrono::DateTime<chrono::Utc>, Value)> = Vec::new();
    for r in store.list_runs(Some(task.id))? {
        let events = store.list_events(r.id)?;
        // Each helper's work goes with its look_into call, in order.
        let mut helpers = events.iter().filter(|e| e.kind == "helper");
        for e in events.iter().filter(|e| e.kind == "tool-result") {
            let name = e.data["name"].as_str().unwrap_or("");
            if name == "update_checklist" {
                continue;
            }
            let mut call =
                json!({"name": name, "args": e.data["args"], "result": e.data["result"]});
            if name == "look_into" {
                if let Some(h) = helpers.next() {
                    call["helper"] = h.data.clone();
                }
            }
            tool_calls.push((e.at, call));
        }
        for e in events.iter().filter(|e| e.kind == "question") {
            if let (Some(q), Some(a)) = (e.data["question"].as_str(), e.data.get("asked")) {
                asked.insert(q.trim().to_string(), a.clone());
            }
        }
        let why = events
            .iter()
            .find(|e| e.kind == "route")
            .map(|e| e.data["why"].clone());
        // How each file was read (see forge_core::reading).
        let read: Vec<&Value> = events
            .iter()
            .filter(|e| e.kind == "read")
            .map(|e| &e.data)
            .collect();
        // What the model was given and read (brief, files, pages), and how
        // much of the task it saw on its last turn.
        let sources: Vec<Value> = events
            .iter()
            .filter(|e| e.kind == "source")
            .map(|e| {
                let mut s = e.data["source"].clone();
                s["from"] = e.data["from"].clone();
                s
            })
            .collect();
        let seen = events
            .iter()
            .rev()
            .find(|e| e.kind == "seen")
            .map(|e| e.data.clone());
        let stats = json!({
            "run_id": r.id, "model": r.model, "backend": r.backend, "outcome": r.outcome,
            "total_ms": r.total_ms, "prompt_tokens": r.prompt_tokens,
            "completion_tokens": r.completion_tokens, "tokens_per_second": r.tokens_per_second,
            "cost": costs.iter().find(|c| c.run_id == r.id), "why": why, "read": read,
            "sources": sources, "seen": seen,
        });
        let Some(at) = r.finished_at else {
            out.push((
                r.started_at,
                json!({"who": "working", "kind": "running", "body": "", "run": stats}),
            ));
            continue;
        };
        // A question is already in the notes.
        if r.outcome.as_deref() == Some("waiting") {
            continue;
        }
        let text = r.output.trim();
        if !text.is_empty() {
            out.push((
                at,
                json!({"who": "model", "kind": "answer", "body": text, "run": stats}),
            ));
        } else if let Some(e) = r.error.as_deref().filter(|e| !e.trim().is_empty()) {
            out.push((
                at,
                json!({"who": "error", "kind": "error", "body": e.trim(), "run": stats}),
            ));
        }
    }
    // A research pair: every turn, in order, as part of this conversation.
    if forge_core::pair::is_on(task) {
        out.extend(pair_turns(shared, store, task)?);
    }
    for (_, v) in out.iter_mut() {
        if let Some(files) = v["files"].as_array() {
            v["pictures"] = json!(crate::snips_api::shown(shared, files));
        }
        if v["who"] == "ask" {
            if let Some(a) = v["body"].as_str().and_then(|b| asked.get(b.trim())) {
                v["asked"] = a.clone();
            }
        }
    }
    out.sort_by_key(|(at, _)| *at);
    fold_tools(&mut out, tool_calls);
    Ok(out
        .into_iter()
        .map(|(at, mut v)| {
            v["at"] = json!(at);
            v
        })
        .collect())
}

/// A research pair's turns as messages of its conversation: who wrote
/// each (drafter or reviewer, its model, the % it gave), the whole text,
/// the tools it used and its run's stats. A turn going now is a
/// "Writing now" message; the page shows its words as they come.
fn pair_turns(
    shared: &Shared,
    store: &Store,
    task: &Task,
) -> anyhow::Result<Vec<(chrono::DateTime<chrono::Utc>, Value)>> {
    use forge_core::pair;
    let mut out = Vec::new();
    // Which turns came to nothing and were tried again, and why.
    let subs = forge_core::pair_sub::subs_of(store, task.id)?;
    let mut all = pair::turns(store, task)?;
    for x in subs.iter().filter(|x| x.n > 0) {
        all.extend(forge_core::pair_sub::sub_turns(store, task, x.n)?);
    }
    let marks: std::collections::HashMap<i64, (bool, Option<String>)> = all
        .into_iter()
        .map(|t| (t.task_id, (t.redone, t.broken)))
        .collect();
    // When each turn ended, to place a turned-down sub-question after the
    // turn that raised it.
    let mut ended_at = std::collections::HashMap::new();
    for c in store.children_of(task.id)? {
        let (who, round, sub) = if let Some((w, r)) = pair::turn_of(&c) {
            (w, r, None)
        } else if let Some((n, w, r)) = forge_core::pair_sub::sub_of(&c) {
            (w, r, subs.iter().find(|x| x.n == n))
        } else {
            continue;
        };
        let role = if who == pair::Who::A {
            "drafter"
        } else {
            "reviewer"
        };
        let costs = forge_core::costs::runs(
            store,
            &shared.env.config,
            chrono::DateTime::<chrono::Utc>::MIN_UTC,
            Some(c.id),
        )?;
        let runs = store.list_runs(Some(c.id))?;
        let mut tools = Vec::new();
        for r in &runs {
            for e in store.list_events(r.id)? {
                if e.kind == "tool-result" && e.data["name"] != "update_checklist" {
                    tools.push(json!({"name": e.data["name"], "args": e.data["args"], "result": e.data["result"]}));
                }
            }
        }
        let base = json!({
            "who": "pair", "kind": "turn", "pair_who": who, "role": role, "round": round,
            "label": pair::label(who, round), "task_id": c.id, "status": c.status,
            "model": c.model,
        });
        let mut base = base;
        if let Some(x) = sub {
            base["label"] = json!(forge_core::pair_sub::label(x.n, who, round));
            base["sub"] = json!(x);
        }
        if let Some((redone, broken)) = marks.get(&c.id) {
            base["redone"] = json!(redone);
            base["broken"] = json!(broken);
        }
        // The run that answered, else the latest one.
        let Some(r) = runs
            .iter()
            .find(|r| !r.output.trim().is_empty())
            .or_else(|| runs.iter().max_by_key(|r| r.id))
        else {
            // Not started yet: waiting for its turn.
            if !matches!(c.status, TaskStatus::Cancelled) {
                let mut v = base;
                v["body"] = json!("");
                v["pending"] = json!(true);
                out.push((c.created_at, v));
            }
            continue;
        };
        let stats = json!({
            "run_id": r.id, "model": r.model, "backend": r.backend, "outcome": r.outcome,
            "total_ms": r.total_ms, "prompt_tokens": r.prompt_tokens,
            "completion_tokens": r.completion_tokens, "tokens_per_second": r.tokens_per_second,
            "cost": costs.iter().find(|x| x.run_id == r.id),
        });
        let mut v = base;
        v["run"] = stats;
        if !tools.is_empty() {
            v["tools"] = json!(tools);
        }
        match r.finished_at {
            None => {
                v["body"] = json!("");
                v["working"] = json!(true);
                v["live"] = json!(shared
                    .running
                    .locked()
                    .get(&c.id)
                    .map(|(t, _)| t.live.clone()));
                out.push((r.started_at, v));
            }
            Some(at) => {
                ended_at.insert(c.id, at);
                let text = forge_core::variety::strip_thinking(&r.output);
                if text.trim().is_empty() {
                    v["body"] = json!(r.error.as_deref().unwrap_or("").trim());
                    v["failed"] = json!(true);
                } else {
                    v["body"] = json!(text.trim());
                    v["percent"] = json!(pair::percent(text));
                }
                out.push((at, v));
            }
        }
    }
    // Sub-questions Forge turned down: a line after the turn that raised
    // each, with the reason.
    for x in subs.iter().filter(|x| x.skipped.is_some()) {
        if let Some(at) = ended_at.get(&x.raised_turn) {
            out.push((
                *at + chrono::Duration::milliseconds(1),
                json!({"who": "pair", "kind": "sub-skipped", "sub": x, "task_id": x.raised_turn}),
            ));
        }
    }
    Ok(out)
}

/// Put each tool call under the first step note or answer at or after
/// it, so the conversation shows notes with their calls folded away.
fn fold_tools(
    out: &mut [(chrono::DateTime<chrono::Utc>, Value)],
    mut calls: Vec<(chrono::DateTime<chrono::Utc>, Value)>,
) {
    calls.sort_by_key(|(at, _)| *at);
    let mut calls = calls.into_iter().peekable();
    for (at, v) in out.iter_mut() {
        if !matches!(v["who"].as_str(), Some("step" | "model" | "error" | "ask")) {
            continue;
        }
        let mut mine = Vec::new();
        while let Some((_, c)) = calls.next_if(|(c_at, _)| c_at <= at) {
            mine.push(c);
        }
        if !mine.is_empty() {
            v["tools"] = json!(mine);
        }
    }
}

pub(super) async fn list_tasks(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<TaskQuery>,
) -> ApiResult {
    let store = shared.store()?;
    let mut tasks: Vec<Task> = match &q.status {
        Some(s) => {
            let status: TaskStatus = s.parse()?;
            let mut list = store.tasks_with_status(status)?;
            // A research pair is running while one of its turns is.
            if status == TaskStatus::Running && !q.turns {
                for t in list.clone() {
                    if let (true, Some(p)) = (forge_core::pair::is_turn(&t), t.parent_id) {
                        if !list.iter().any(|x| x.id == p) {
                            list.extend(store.get_task(p)?);
                        }
                    }
                }
            }
            list.into_iter()
                .filter(|t| q.project.as_deref().is_none_or(|p| t.project == p))
                .collect()
        }
        None => store.list_tasks(q.project.as_deref())?,
    };
    // A research pair's turns show on their pair's page, not in the list.
    if !q.turns {
        tasks.retain(|t| !forge_core::pair::is_turn(t));
    }
    if q.expand {
        tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
    }
    let out: Vec<Value> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut v = json!(t);
            if forge_core::pair::is_on(t) {
                v["pair_now"] = pair_now(&store, t).unwrap_or(Value::Null);
            }
            if q.expand && i < EXPANDED_TASKS {
                v["conversation"] = json!(conversation(&shared, &store, t).unwrap_or_default());
            }
            v
        })
        .collect();
    Ok(Json(json!(out)))
}

/// Where a research pair is, for its row in the list: the turn going now
/// (or the last one), and how many reviews so far. Null once it is over.
fn pair_now(store: &Store, task: &Task) -> anyhow::Result<Value> {
    use forge_core::pair;
    if pair::pair_of(store, task.id)?.is_some_and(|p| p.finished.is_some()) {
        return Ok(Value::Null);
    }
    let turns = pair::turns(store, task)?;
    if let Some((label, t)) = forge_core::pair_sub::current(store, task)? {
        return Ok(json!({
            "turn": label, "status": t.status, "model": t.model,
            "reviews": pair::reviews(&turns), "percent": t.percent,
        }));
    }
    let Some(last) = turns.last() else {
        return Ok(Value::Null);
    };
    Ok(json!({
        "turn": pair::label(last.who, last.round),
        "status": last.status,
        "model": last.model,
        "reviews": pair::reviews(&turns),
        "percent": last.percent,
    }))
}

#[derive(Deserialize)]
pub(super) struct AddTask {
    project: String,
    title: String,
    #[serde(default)]
    spec: String,
    kind: Option<String>,
    model: Option<String>,
    backend: Option<String>,
    profile: Option<String>,
    reviewer: Option<String>,
    role: Option<String>,
    #[serde(default = "yes")]
    queue: bool,
    /// How it runs Python: "shared", "own" or "off".
    #[serde(default)]
    python: String,
    python_profile: Option<String>,
    /// Start later: "tonight", "in 2 hours", "tomorrow at 6am".
    #[serde(default)]
    at: Option<String>,
    /// Doc packs to search, on top of the project's and role's.
    #[serde(default)]
    docs: Vec<String>,
    /// Two minds: two models answer, then a merge (see `minds.rs`).
    #[serde(default)]
    minds: bool,
    /// Research pair: a drafter and a reviewer go back and forth (`pair.rs`).
    #[serde(default)]
    pair: bool,
    /// With `pair`: this task's own Agree at % and Most rounds.
    #[serde(default)]
    pair_threshold: Option<u32>,
    #[serde(default)]
    pair_rounds: Option<u32>,
    /// With `pair`: how bold the drafter is and how tough the reviewer
    /// is, 1 to 5 (null: as Settings).
    #[serde(default)]
    pair_creativity: Option<u32>,
    #[serde(default)]
    pair_toughness: Option<u32>,
    /// With `pair`: the drafter and reviewer models (null: Forge picks).
    #[serde(default)]
    pair_drafter: Option<String>,
    #[serde(default)]
    pair_reviewer: Option<String>,
    /// May this pair split off sub-questions; unset: as Settings.
    #[serde(default)]
    pair_subquestions: Option<bool>,
    /// Its result is important: kept at the top of To read until read,
    /// and it pings your phone when it finishes.
    #[serde(default)]
    important: bool,
    /// How hard a thinking model thinks: off, low, medium or high
    /// (unset: Forge decides; see `think.rs`).
    #[serde(default)]
    think: Option<String>,
}

pub(super) fn yes() -> bool {
    true
}

pub(super) async fn add_task(
    State(shared): State<Arc<Shared>>,
    Json(mut b): Json<AddTask>,
) -> ApiResult {
    // "@tester check the importer" hands the task to that role.
    if b.role.is_none() {
        if let Some((role, rest)) = forge_core::roles::mention(&shared.env.config.roles, &b.title) {
            if !rest.is_empty() {
                b.title = rest;
            }
            b.role = Some(role);
        }
    }
    // The project's defaults fill in what the task leaves out.
    if let Some(p) = shared.store()?.get_project(b.project.trim())? {
        let d = p.defaults;
        if b.role.is_none() {
            b.role = d.role;
        }
        if b.profile.is_none() {
            b.profile = d.profile;
        }
        if b.backend.is_none() {
            b.backend = d.backend;
        }
        if b.python.is_empty() {
            if let Some(py) = d.python {
                let (mode, prof) = match py.split_once(':') {
                    Some((m, p)) => (m.to_string(), Some(p.to_string())),
                    None => (py, None),
                };
                b.python = mode;
                if b.python_profile.is_none() {
                    b.python_profile = prof;
                }
            }
        }
    }
    // An ask with a link, a repository or "look up" that says nothing about
    // what it may do would get the chat profile, which has no web: give it
    // the research one (read the web, write notes in its own folder).
    let mut web_why = None;
    if b.profile.is_none() {
        if let Some((p, why)) = forge_core::permissions::web_profile_for(
            &b.title,
            &b.spec,
            b.role.as_deref(),
            b.kind.as_deref(),
            shared.env.config.default_profile.as_deref(),
        ) {
            b.profile = Some(p.into());
            web_why = Some(why);
        }
    }
    if let Some(p) = &b.profile {
        forge_core::permissions::find_profile(&shared.env.config.profiles, p)?;
    }
    if let Some(be) = &b.backend {
        shared.env.config.pick(Some(be))?;
    }
    if let Some(r) = &b.role {
        forge_core::roles::find_role(&shared.env.config.roles, r)?;
    }
    let sandbox = sandbox_api::choice(&shared, &b.python, b.python_profile.as_deref())?;
    let lib = forge_core::docs::Library::new(&shared.env.data_dir);
    for d in &b.docs {
        lib.get(d)?;
    }
    // "away": start when you have left the PC for a while.
    let away = b.at.as_deref().is_some_and(|a| {
        matches!(
            a.trim().to_lowercase().as_str(),
            "away" | "when i'm away" | "when away"
        )
    });
    let not_before = if away {
        None
    } else {
        crate::schedule_api::parse_at(b.at.as_deref())?
    };
    let store = shared.store()?;
    let mut task = store.add_task(&NewTask {
        project: b.project,
        title: b.title,
        spec: b.spec,
        kind: b.kind,
        model: b.model,
        backend: b.backend,
        profile: b.profile,
        reviewer: b.reviewer,
        role: b.role,
        queued: b.queue,
        sandbox,
        ..Default::default()
    })?;
    if not_before.is_some() {
        store.set_not_before(task.id, not_before)?;
        task.not_before = not_before;
    }
    if away {
        store.set_away(task.id, true)?;
        task.away = true;
    }
    if b.pair && forge_core::pair::allowed(&task) {
        store.set_task_minds(task.id, forge_core::pair::ON)?;
        task.minds = forge_core::pair::ON;
        let style = forge_core::pair::Style {
            creativity: b.pair_creativity,
            toughness: b.pair_toughness,
            threshold: b.pair_threshold,
            max_rounds: b.pair_rounds,
            subquestions: b.pair_subquestions,
        };
        if b.pair_drafter.is_some() || b.pair_reviewer.is_some() {
            forge_core::pair::set_picks(
                &store,
                &task,
                &forge_core::pair::Picks {
                    drafter: b.pair_drafter.clone(),
                    reviewer: b.pair_reviewer.clone(),
                },
            )?;
        }
        if style != forge_core::pair::Style::default() {
            forge_core::pair::set_style(&store, task.id, &style)?;
        }
    } else if b.minds && forge_core::minds::allowed(&task) {
        store.set_task_minds(task.id, 1)?;
        task.minds = 1;
    }
    if let Some(level) = b.think.as_deref().and_then(forge_core::think::Level::parse) {
        forge_core::think::set_for_task(&store, task.id, Some(level))?;
    }
    if b.important {
        let mut imp = crate::gui_api::Important::read(&store)?;
        imp.set(task.id, true);
        imp.save(&store)?;
    }
    if !b.docs.is_empty() {
        let mut links = forge_core::docs::Links::load(&store)?;
        links.set_for_task(task.id, b.docs);
        links.save(&store)?;
    }
    if let Some(why) = web_why {
        store.add_note(
            task.id,
            "forge",
            "message",
            &format!("This task may read the web (the research permissions) because {why}. Change it on this page before it starts if it should not."),
        )?;
    }
    shared.wake.notify_one();
    let mut out = json!(task);
    out["web_why"] = json!(web_why);
    Ok(Json(out))
}

/// "Allow web for this task and run again": a task that handed back for
/// want of the web gets the research permissions (or keeps its own, if
/// they already reach the web) and runs again.
pub(super) async fn allow_web(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status == TaskStatus::Running {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is already running".into(),
        ));
    }
    let now = shared.env.profile_for(&task)?;
    let profile = if forge_core::permissions::reaches_web(&now) {
        now.name.clone()
    } else {
        store.set_task_profile(id, Some("research"))?;
        // A schedule's run: its later runs get the web too.
        if let Some(name) = task
            .batch
            .as_deref()
            .and_then(|b| b.strip_prefix("schedule:"))
        {
            if store.get_schedule(name)?.is_some() {
                store.set_schedule_profile(name, Some("research"))?;
            }
        }
        "research".to_string()
    };
    store.add_note(
        id,
        "you",
        "message",
        "You may use the web for this task now (web_search, web_fetch and get_repo for public repositories). Carry on from where you stopped.",
    )?;
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"queued": id, "profile": profile})))
}

/// Whether the task page offers "Allow web and run again": the task can't
/// reach the web, isn't running, and it or you asked for the web.
pub(super) fn web_offer(shared: &Shared, task: &Task, notes: &[forge_core::store::Note]) -> bool {
    if task.status == TaskStatus::Running || task.status == TaskStatus::Queued {
        return false;
    }
    let Ok(p) = shared.env.profile_for(task) else {
        return false;
    };
    if forge_core::permissions::reaches_web(&p) {
        return false;
    }
    let last_you = notes.iter().rev().find(|n| n.author == "you");
    let handed = notes
        .iter()
        .rev()
        .find(|n| n.kind == "hand-back")
        .is_some_and(|n| {
            let b = n.body.to_lowercase();
            [
                "web",
                "internet",
                "network",
                "url",
                "online",
                "browse",
                "fetch",
                "repository",
                "clone",
            ]
            .iter()
            .any(|w| b.contains(w))
        });
    handed
        || last_you.is_some_and(|n| forge_core::permissions::asks_for_web(&n.body))
        || forge_core::permissions::web_reason(&format!("{}\n{}", task.title, task.spec)).is_some()
}

pub(super) async fn get_task(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let (live, now) = shared
        .running
        .locked()
        .get(&id)
        .map(|(t, _)| {
            (
                Some(t.live.clone()),
                json!({"step": t.step, "steps": t.steps, "context": t.context, "started_at": t.started_at, "eta": t.eta()}),
            )
        })
        .unwrap_or((None, Value::Null));
    let runs = store.list_runs(Some(id))?;
    let notes = store.list_notes(id)?;
    // Why each run got its model, as the router said.
    let mut why_model = serde_json::Map::new();
    let mut context_fit = Value::Null;
    let last_run = runs.iter().map(|r| r.id).max();
    for r in &runs {
        let events = store.list_events(r.id)?;
        if let Some(e) = events.iter().find(|e| e.kind == "route") {
            why_model.insert(r.id.to_string(), e.data["why"].clone());
        }
        if Some(r.id) == last_run {
            context_fit = context_fit_of(&events, &r.model);
        }
    }
    let skill = forge_core::reputation::skill_for(
        task.role.as_deref(),
        &task.kind,
        &task.title,
        &task.spec,
    );
    Ok(Json(json!({
        "task": task,
        "skill": skill,
        "why_model": why_model,
        "web_offer": web_offer(&shared, &task, &notes),
        "closed": is_closed(&notes),
        "binned_at": store.binned_at(id)?,
        // A plan this task wrote that waits on the epic's page for you.
        "epic_review": match task.epic_id {
            Some(e) if matches!(task.kind.as_str(), "plan" | "replan") => store
                .get_epic(e)?
                .filter(|e| e.stage == "review" && !e.archived)
                .and_then(|e| e.proposal.map(|p| json!({"epic": e.id, "questions": p.plan.questions.len(), "steps": p.plan.tasks.len()}))),
            _ => None,
        },
        "notes": notes,
        "runs": runs,
        "costs": forge_core::costs::runs(
            &store,
            &shared.env.config,
            chrono::DateTime::<chrono::Utc>::MIN_UTC,
            Some(id),
        )?,
        "live": live,
        // What it is doing now, for the Working now panel.
        "now": now,
        // How full the context got at each step of the latest run.
        "context_fit": context_fit,
        "waiting": forge_core::waiting::for_task(&store, &task)?,
        // Where it runs: container or this PC, its folder, what it may read.
        "containment": forge_core::containment::for_task(&store, &shared.env, &task)?,
        // Steps split from this one, and the step this one was split from.
        "children": store
            .children_of(id)?
            .iter()
            .map(|c| json!({"id": c.id, "title": c.title, "status": c.status, "wait_for": c.wait_for, "role": c.role, "model": c.model}))
            .collect::<Vec<_>>(),
        "parent": match task.parent_id {
            Some(p) => store.get_task(p)?.map(|p| json!({"id": p.id, "title": p.title})),
            None => None,
        },
        "may_split": forge_core::steps::may_split(&store, &task),
        // Starred: kept at the top of To read, and it pings your phone.
        "important": crate::gui_api::Important::read(&store)?.is(&task),
        // Two minds: the two answers this task merges.
        "minds": minds_of(&store, &task)?,
        // Research pair: its rounds.
        "pair": pair_of(&store, &task)?,
        "proposal": forge_core::steps::open_proposal(&store, &task)?,
        "checklist": checklist(&store, &task)?,
        // What "done" meant and what was shown, and the Ask Claude card.
        "feedback": crate::feedback_api::for_task(&shared, &store, &task, device.role == "local")?,
        "docs": crate::docs_api::for_task(&shared, &task),
        // Web searches: this task's, and its question's with all its steps
        // and turns when it has any.
        "searches": json!({
            "task": forge_core::web_searches::task_count(&store, id)?,
            "question": if task.parent_id.is_none() && store.children_of(id)?.is_empty() {
                None
            } else {
                Some(forge_core::web_searches::question_count(
                    &store,
                    forge_core::web_searches::question_of(&store, id),
                )?)
            },
        }),
        // Follow-ups it suggested that wait to be started or dropped.
        "suggestions": suggestions_of(&store, &notes)?,
        "conversation": conversation(&shared, &store, &task)?,
        // The thinking level picked for it, and whether its model can think.
        "think": forge_core::think::for_task(&store, id)?,
        "can_think": can_think(&store, &task, runs.iter().max_by_key(|r| r.id).map(|r| r.model.as_str())),
    })))
}

/// The follow-up tasks a task suggested that are still waiting for you to
/// start or drop, from its "Suggested a follow-up task #N" notes.
fn suggestions_of(store: &Store, notes: &[forge_core::store::Note]) -> anyhow::Result<Vec<Value>> {
    let mut out = Vec::new();
    for n in notes {
        let Some(rest) = n
            .body
            .strip_prefix("Suggested a follow-up task #")
            .filter(|_| n.kind == "message" && n.author == "forge")
        else {
            continue;
        };
        let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let Ok(id) = id.parse::<i64>() else { continue };
        if let Some(t) = store
            .get_task(id)?
            .filter(|t| t.status == TaskStatus::Ready)
        {
            let why = store
                .list_notes(id)?
                .into_iter()
                .find(|n| n.kind == forge_core::runner::SUGGESTED_NOTE)
                .map(|n| n.body)
                .unwrap_or_default();
            out.push(json!({"id": t.id, "title": t.title, "spec": t.spec, "why": why, "project": t.project}));
        }
    }
    Ok(out)
}

/// Whether a thinking level means anything for this task: its model (or
/// its last run's) can think, or Forge picks the model and some
/// installed model can.
fn can_think(store: &Store, task: &Task, last_model: Option<&str>) -> bool {
    let models = store.list_models(None).unwrap_or_default();
    let thinks = |name: &str| {
        models
            .iter()
            .any(|m| m.name == name && m.capabilities.iter().any(|c| c == "thinking"))
            || forge_core::think::takes_levels(name)
    };
    match task.model.as_deref().or(last_model) {
        Some(m) => thinks(m),
        None => models
            .iter()
            .any(|m| m.capabilities.iter().any(|c| c == "thinking")),
    }
}

#[derive(Deserialize)]
pub(super) struct SetThink {
    /// off, low, medium or high; null or "auto": Forge decides.
    #[serde(default)]
    level: Option<String>,
}

/// Pick how hard a thinking model thinks on this task, from its next run.
pub(super) async fn set_task_think(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<SetThink>,
) -> ApiResult {
    let store = shared.store()?;
    store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let level = match b.level.as_deref().map(str::trim) {
        None | Some("" | "auto") => None,
        Some(l) => Some(forge_core::think::Level::parse(l).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!("thinking level {l:?}: use off, low, medium, high or auto"),
            )
        })?),
    };
    forge_core::think::set_for_task(&store, id, level)?;
    Ok(Json(json!({"think": level})))
}

/// How full the model's context window was at each step of a run, and
/// the steps where Forge folded older ones into a summary. Null when the
/// run kept no readings (runs before 0.55, or cloud models).
pub(crate) fn context_fit_of(events: &[forge_core::store::RunEvent], model: &str) -> Value {
    let mut used = Vec::new();
    let mut folds = Vec::new();
    let mut window = 0;
    for e in events {
        match e.kind.as_str() {
            "context" => {
                used.push(e.data["used"].as_u64().unwrap_or(0));
                window = e.data["window"].as_u64().unwrap_or(window);
            }
            "compacted" => folds.push(used.len()),
            _ => {}
        }
    }
    if used.is_empty() || window == 0 {
        return Value::Null;
    }
    let peak = used.iter().copied().max().unwrap_or(0);
    json!({"model": model, "window": window, "used": used, "folds": folds, "peak": peak})
}

/// The two answers a Two minds task merges, with what each said.
pub(super) fn minds_of(
    store: &forge_core::store::Store,
    task: &Task,
) -> anyhow::Result<Vec<Value>> {
    if task.minds != 1 {
        return Ok(Vec::new());
    }
    let grades = store.latest_grades()?;
    let mut out = Vec::new();
    for c in store.children_of(task.id)?.iter().filter(|c| c.minds == 2) {
        let run = store
            .list_runs(Some(c.id))?
            .into_iter()
            .filter(|r| !r.output.trim().is_empty())
            .max_by_key(|r| r.id);
        out.push(json!({
            "id": c.id,
            "title": c.title,
            "status": c.status,
            "model": run.as_ref().map(|r| r.model.clone()).or(c.model.clone()),
            "answer": run.as_ref().map(|r| forge_core::tools::truncate_middle(
                forge_core::variety::strip_thinking(&r.output), 2500)),
            "score": run.as_ref().and_then(|r| grades.get(&r.id)).and_then(|g| g.score),
        }));
    }
    Ok(out)
}

#[derive(Deserialize)]
pub(super) struct SetMinds {
    on: bool,
    /// With `on`: a research pair rather than Two minds.
    #[serde(default)]
    pair: bool,
}

/// Turn Two minds on or off for a task that has not made its two answers.
pub(super) async fn set_task_minds(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<SetMinds>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if !forge_core::minds::allowed(&task) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Two minds is for ordinary tasks and steps, not an epic's planning or final check."
                .into(),
        ));
    }
    if !store.children_of(id)?.is_empty() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this task already has its two answers (or parts); run it again as it is".into(),
        ));
    }
    let minds = match (b.on, b.pair) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => forge_core::pair::ON,
    };
    store.set_task_minds(id, minds)?;
    Ok(Json(json!({"task": id, "minds": minds})))
}

/// A research pair's rounds, for the task page.
pub(super) fn pair_of(store: &forge_core::store::Store, task: &Task) -> anyhow::Result<Value> {
    use forge_core::pair;
    if !pair::is_on(task) {
        return Ok(Value::Null);
    }
    let all = pair::turns(store, task)?;
    let effective = pair::effective(store, task.id)?;
    let agreement = forge_core::pair_stats::of_turns(&all, effective.threshold);
    let turns: Vec<Value> = all
        .into_iter()
        .map(|t| {
            json!({"who": t.who, "round": t.round, "task_id": t.task_id, "status": t.status,
                   "model": t.model, "percent": t.percent, "minutes": (t.minutes * 10.0).round() / 10.0,
                   "used": t.used, "redone": t.redone, "broken": t.broken,
                   "text": forge_core::tools::truncate_middle(
                       forge_core::variety::strip_thinking(&t.output), 3000)})
        })
        .collect();
    let (creativity, toughness) = (effective.creativity, effective.toughness);
    Ok(json!({
        "pair": pair::pair_of(store, task.id)?,
        "settings": pair::load(store)?,
        // What this task goes by: its own Agree at, Most rounds, Drafter
        // and Reviewer, else Settings'.
        "effective": effective,
        "agreement": agreement,
        "most_rounds": pair::MOST_ROUNDS,
        "turns": turns,
        // Sub-questions split off and settled first (or turned down), with
        // their side debates' % turn by turn.
        "subs": sub_debates(store, task)?,
        "split_by_round": forge_core::pair_sub::SPLIT_BY_ROUND,
        "most_subs": forge_core::pair_sub::MOST_SUBS,
        // This task's own creativity and toughness (null: as Settings),
        // and the ones its next turns use.
        "style": pair::style_of(store, task.id)?,
        // The drafter and reviewer models you picked (null: Forge picks).
        "picks": pair::picks_of(store, task.id)?,
        "creativity": creativity,
        "toughness": toughness,
        "creativity_words": pair::CREATIVITY,
        "toughness_words": pair::TOUGHNESS,
    }))
}

/// A research pair's sub-questions, each with its side debate's turns.
fn sub_debates(store: &forge_core::store::Store, task: &Task) -> anyhow::Result<Value> {
    let mut out = Vec::new();
    for x in forge_core::pair_sub::subs_of(store, task.id)? {
        let turns: Vec<Value> = if x.n > 0 {
            forge_core::pair_sub::sub_turns(store, task, x.n)?
                .into_iter()
                .filter(|t| !t.redone)
                .map(|t| {
                    json!({"who": t.who, "round": t.round, "task_id": t.task_id,
                    "status": t.status, "percent": t.percent, "model": t.model,
                    "minutes": (t.minutes * 10.0).round() / 10.0})
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut v = json!(x);
        v["turns"] = json!(turns);
        out.push(v);
    }
    Ok(json!(out))
}

/// A research pair's own creativity and toughness, for its next turns.
pub(super) async fn save_pair_style(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(s): Json<forge_core::pair::Style>,
) -> ApiResult {
    let store = shared.store()?;
    store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    Ok(Json(
        json!({"style": forge_core::pair::set_style(&store, id, &s)?}),
    ))
}

/// A research pair's drafter and reviewer models: before it starts, the
/// ones it starts with; after, the ones its next turns use.
pub(super) async fn save_pair_models(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(p): Json<forge_core::pair::Picks>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if !forge_core::pair::is_on(&task) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this task is not a research pair".into(),
        ));
    }
    let picks = forge_core::pair::set_picks(&store, &task, &p)?;
    Ok(Json(
        json!({"picks": picks, "pair": forge_core::pair::pair_of(&store, id)?}),
    ))
}

#[derive(Deserialize)]
pub(super) struct MoreRounds {
    /// How many more reviews, 1 to 10.
    #[serde(default = "two")]
    extra: u32,
}

fn two() -> u32 {
    2
}

/// Go more rounds: carry a finished research pair on, then write the
/// final answer again.
pub(super) async fn pair_more(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<MoreRounds>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let most = forge_core::pair::more_rounds(&store, &task, b.extra)
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"queued": id, "max_rounds": most})))
}

#[derive(Deserialize)]
pub(super) struct AgreementQuery {
    kind: Option<String>,
    days: Option<i64>,
    threshold: Option<u32>,
    creativity: Option<u32>,
    toughness: Option<u32>,
}

/// Models › Research pairs: how fast each model pair and each setting
/// agree.
pub(super) async fn pair_agreement(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<AgreementQuery>,
) -> ApiResult {
    let filter = forge_core::pair_stats::Filter {
        kind: q.kind.filter(|k| !k.is_empty() && k != "all"),
        days: q.days.filter(|d| *d > 0),
        threshold: q.threshold,
        creativity: q.creativity,
        toughness: q.toughness,
    };
    let store = shared.store()?;
    Ok(Json(json!({
        "summary": forge_core::pair_stats::summary(&store, &filter)?,
        "settings": forge_core::pair::load(&store)?,
        "creativity_words": forge_core::pair::CREATIVITY,
        "toughness_words": forge_core::pair::TOUGHNESS,
        "twin_below": forge_core::variety::load(&store)?.twin_below,
    })))
}

/// Settings › Research pair.
pub(super) async fn pair_settings(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(
        json!({"settings": forge_core::pair::load(&shared.store()?)?}),
    ))
}

pub(super) async fn save_pair_settings(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<forge_core::pair::Settings>,
) -> ApiResult {
    Ok(Json(
        json!({"settings": forge_core::pair::save(&shared.store()?, &s)?}),
    ))
}

/// Settings › Two minds: the model that merges.
pub(super) async fn minds_settings(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(
        json!({"settings": forge_core::minds::load(&shared.store()?)?}),
    ))
}

pub(super) async fn save_minds_settings(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<forge_core::minds::Settings>,
) -> ApiResult {
    Ok(Json(
        json!({"settings": forge_core::minds::save(&shared.store()?, &s)?}),
    ))
}

#[derive(Deserialize)]
pub(super) struct SetModel {
    /// None or empty: let Forge pick the best model for the task.
    model: Option<String>,
}

/// Choose the model a task runs on next, or hand the choice back to Forge.
pub(super) async fn set_task_model(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<SetModel>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status == TaskStatus::Running {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is running; change its model once it stops".into(),
        ));
    }
    let model = b.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
    store.set_task_model(id, model)?;
    Ok(Json(json!({"task": id, "model": model})))
}

#[derive(Deserialize)]
pub(super) struct SetPlace {
    /// A place from forge.toml; none lets Forge pick when there is room.
    backend: Option<String>,
}

/// Move a task that has not started to another place to run: another PC,
/// the cloud, or wherever has room. Used by the Board. Its model is left
/// for Forge to pick there, since the one it had may not be on that PC.
pub(super) async fn set_task_place(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<SetPlace>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is running; move it once it stops".into(),
        ));
    }
    let backend = b
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty());
    if let Some(name) = backend {
        let known = shared.env.config.find(name).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "there is no place called '{name}'; the places are: {}",
                    shared
                        .env
                        .config
                        .backends
                        .iter()
                        .map(|b| b.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })?;
        if known.kind == forge_core::backend::BackendKind::Human {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "a model can't hand a task to you this way; answer or reply to it instead".into(),
            ));
        }
    }
    if task.backend.as_deref() != backend {
        store.set_task_backend(id, backend)?;
        if task.model.is_some() {
            store.set_task_model(id, None)?;
        }
        shared.wake.notify_one();
    }
    Ok(Json(json!({"task": id, "backend": backend})))
}

pub(super) async fn queue_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status == TaskStatus::Running {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is already running".into(),
        ));
    }
    // Running a task from the bin takes it back out.
    store.unbin_task(id)?;
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"queued": id})))
}

/// "Attached: a" for one file; "Attached 3 files:" and a line each for more.
fn attached_body(files: &[Value]) -> String {
    let names: Vec<&str> = files.iter().filter_map(Value::as_str).collect();
    match names.as_slice() {
        [one] => format!("Attached: {one}"),
        many => format!(
            "Attached {} files:\n{}",
            many.len(),
            many.iter()
                .map(|f| format!("• {f}"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
}

#[cfg(test)]
mod fold_tests {
    use super::*;

    #[test]
    fn context_fit_counts_steps_and_folds() {
        let ev = |kind: &str, data: Value| forge_core::store::RunEvent {
            run_id: 1,
            seq: 0,
            at: chrono::Utc::now(),
            kind: kind.into(),
            data,
        };
        let events = vec![
            ev("context", json!({"used": 3000, "window": 8192})),
            ev("context", json!({"used": 6500, "window": 8192})),
            ev("compacted", json!({"messages": 4})),
            ev("context", json!({"used": 2500, "window": 8192})),
        ];
        let f = context_fit_of(&events, "qwen3:8b");
        assert_eq!(f["used"], json!([3000, 6500, 2500]));
        assert_eq!(f["folds"], json!([2]));
        assert_eq!(f["peak"], 6500);
        assert!(context_fit_of(&[], "m").is_null());
    }

    #[test]
    fn tool_calls_go_under_the_next_note_or_answer() {
        let t = |s: i64| chrono::DateTime::<chrono::Utc>::from_timestamp(s, 0).unwrap();
        let mut out = vec![
            (t(0), json!({"who": "you"})),
            (t(10), json!({"who": "step"})),
            (t(20), json!({"who": "forge"})),
            (t(30), json!({"who": "model"})),
        ];
        let calls = vec![
            (t(5), json!({"name": "read_file"})),
            (t(9), json!({"name": "run_command"})),
            (t(25), json!({"name": "write_file"})),
        ];
        fold_tools(&mut out, calls);
        assert!(out[0].1.get("tools").is_none());
        assert_eq!(out[1].1["tools"].as_array().unwrap().len(), 2);
        assert!(out[2].1.get("tools").is_none());
        assert_eq!(out[3].1["tools"][0]["name"], "write_file");
    }

    #[test]
    fn files_attached_together_are_one_message() {
        assert_eq!(super::attached_body(&[json!("a.txt")]), "Attached: a.txt");
        assert_eq!(
            super::attached_body(&[json!("a.txt"), json!("b.png")]),
            "Attached 2 files:\n• a.txt\n• b.png"
        );
    }
}
