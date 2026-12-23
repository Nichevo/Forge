//! The Memory page: facts, their history, privacy, settling clashes and export.

use super::*;

#[derive(Deserialize)]
pub struct MemoryQuery {
    q: Option<String>,
}

pub(super) fn fact_json(f: &forge_core::memory::Fact) -> Value {
    let mut v = json!(f);
    v["body"] = json!(f.body);
    v
}

pub async fn memory_list(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<MemoryQuery>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let facts = match q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(query) => memory.search(query, 50)?,
        None => memory
            .all()?
            .into_iter()
            .filter(|f| f.status != Status::Archived)
            .collect(),
    };
    let out: Vec<Value> = facts
        .iter()
        .map(|f| {
            let mut v = fact_json(f);
            // A merge the gardener proposed, or a correction Forge
            // noticed: the facts it would replace.
            let old = f.replaced();
            if !old.is_empty() {
                v["replaces"] = json!(old
                    .iter()
                    .filter_map(|id| memory.get(id).ok())
                    .map(|o| json!({"id": o.id, "body": o.body}))
                    .collect::<Vec<_>>());
            }
            v
        })
        .collect();
    let models: Vec<String> = store
        .list_models(None)?
        .into_iter()
        .map(|m| m.name)
        .collect();
    let stale: Vec<Value> = memory
        .stale(&models)?
        .into_iter()
        .map(|(f, why)| json!({"fact": fact_json(&f), "why": why}))
        .collect();
    let conflicts: Vec<Value> = memory
        .conflicts()
        .into_iter()
        .map(|(c, facts)| {
            json!({
                "id": c.id,
                "question": c.question,
                "found": c.found,
                "facts": facts.iter().map(fact_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({
        "folder": memory.dir,
        "history": memory.has_history(),
        "changes": memory.changes(12),
        "facts": out,
        "stale": stale,
        "stale_days": forge_core::memory::STALE_DAYS,
        "conflicts": conflicts,
        "suggested_rules": forge_core::rules::suggestions(&store)?,
        "added_since_tidy": memory.added_since_tidy(),
        "tidy_after_new": shared.env.config.memory.tidy_after_new,
        "projects": store.list_projects()?.into_iter().map(|p| json!({
            "name": p.name, "only_own": p.defaults.memory_only_own,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct AddFact {
    body: String,
    #[serde(default = "fact")]
    kind: String,
    #[serde(default)]
    tags: Vec<String>,
    /// `private` or `shared`; the default for its kind if unset.
    privacy: Option<forge_core::memory::Privacy>,
    /// Keep it to one project's tasks; empty for every task.
    #[serde(default)]
    project: String,
}

pub(super) fn fact() -> String {
    "fact".into()
}

pub async fn memory_add(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<AddFact>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let f = memory.add(
        &NewFact {
            body: b.body,
            kind: b.kind,
            source: "you".into(),
            confidence: "high".into(),
            tags: b.tags,
            pending: false,
            privacy: b.privacy,
            project: b.project,
            ..Default::default()
        },
        &shared.env.secrets,
    )?;
    Ok(Json(fact_json(&f)))
}

#[derive(Deserialize)]
pub struct Reword {
    body: String,
}

/// Put a fact in your own words.
pub async fn memory_reword(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
    Json(b): Json<Reword>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared
        .env
        .memory(&store)?
        .reword(&id, &b.body, &shared.env.secrets)?;
    Ok(Json(fact_json(&f)))
}

pub async fn memory_approve(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let replaced = shared.env.memory(&store)?.approve(&id)?;
    Ok(Json(json!({"approved": id, "archived": replaced})))
}

pub async fn memory_archive(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared
        .env
        .memory(&store)?
        .set_status(&id, Status::Archived)?;
    Ok(Json(fact_json(&f)))
}

#[derive(Deserialize)]
pub struct SetPrivacy {
    privacy: forge_core::memory::Privacy,
}

pub async fn memory_privacy(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
    Json(b): Json<SetPrivacy>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared.env.memory(&store)?.set_privacy(&id, b.privacy)?;
    Ok(Json(fact_json(&f)))
}

#[derive(Deserialize)]
pub struct SetProject {
    /// The project's name; empty for every task.
    #[serde(default)]
    project: String,
}

/// Keep a fact to one project's tasks, or give it to every task.
pub async fn memory_project(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
    Json(b): Json<SetProject>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let project = b.project.trim();
    if !project.is_empty() && store.get_project(project)?.is_none() {
        return Err(anyhow::anyhow!("there is no project called '{project}'").into());
    }
    let f = shared.env.memory(&store)?.set_project(&id, project)?;
    Ok(Json(fact_json(&f)))
}

/// A fact's saved versions, each with its text.
pub async fn memory_history(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let versions: Vec<Value> = memory
        .history(&id)?
        .into_iter()
        .map(|c| {
            let v = memory.version(&id, &c.commit).ok();
            json!({
                "commit": c.commit,
                "date": c.date,
                "message": c.message,
                "body": v.as_ref().map(|f| f.body.clone()),
                "status": v.as_ref().map(|f| f.status),
            })
        })
        .collect();
    Ok(Json(
        json!({"id": id, "history": memory.has_history(), "versions": versions}),
    ))
}

#[derive(Deserialize)]
pub struct Restore {
    commit: String,
}

pub async fn memory_restore(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
    Json(b): Json<Restore>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared.env.memory(&store)?.restore(&id, &b.commit)?;
    Ok(Json(fact_json(&f)))
}

/// Keep a fact the gardener suggested archiving.
pub async fn memory_keep(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let mut f = memory.get(&id)?;
    f.tags.retain(|t| t != "suggest-archive");
    memory.save(&f)?;
    Ok(Json(fact_json(&f)))
}

/// Say a fact is still true.
pub async fn memory_confirm(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared.env.memory(&store)?.confirm(&id)?;
    Ok(Json(fact_json(&f)))
}

#[derive(Deserialize)]
pub struct Settle {
    conflict: String,
    /// The fact that is right; none when they all are.
    keep: Option<String>,
}

/// Answer a clash between facts.
pub async fn memory_settle(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Settle>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let archived = shared
        .env
        .memory(&store)?
        .settle(&b.conflict, b.keep.as_deref())?;
    Ok(Json(json!({"settled": b.conflict, "archived": archived})))
}

/// The export as it would be written, to look at before saving it.
pub async fn memory_export(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let text = memory.export()?;
    let facts = text.lines().filter(|l| l.starts_with("- ")).count();
    let private = memory
        .all()?
        .iter()
        .filter(|f| f.status == Status::Active && f.privacy != forge_core::memory::Privacy::Shared)
        .count();
    Ok(Json(
        json!({"text": text, "facts": facts, "private_left_out": private}),
    ))
}

#[derive(Deserialize)]
pub struct DismissRule {
    text: String,
}

/// Stop suggesting a rule.
pub async fn dismiss_rule_suggestion(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<DismissRule>,
) -> ApiResult {
    require_local(&device)?;
    forge_core::rules::dismiss_suggestion(&shared.store()?, &b.text)?;
    Ok(Json(json!({"dismissed": b.text})))
}
