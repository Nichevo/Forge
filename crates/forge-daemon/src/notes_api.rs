//! Each project's living summary and its group, the project an ask most
//! likely belongs to, and the loop that keeps summaries up to date (see
//! `forge_core::project_notes`).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::Utc;
use forge_core::project_notes as notes;
use forge_core::store::{Device, ProjectNote, TaskStatus};
use forge_core::Locked;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

/// The docs packs a project uses, with when each was last built.
fn packs_of(shared: &Shared, project: &str) -> Vec<(String, Option<chrono::DateTime<Utc>>)> {
    let Ok(store) = shared.store() else {
        return Vec::new();
    };
    let links = forge_core::docs::Links::load(&store).unwrap_or_default();
    let library = forge_core::docs::Library::new(&shared.paths.data_dir);
    links
        .projects
        .get(project)
        .into_iter()
        .flatten()
        .map(|slug| {
            let built = library.get(slug).ok().and_then(|p| p.built_at);
            (slug.clone(), built)
        })
        .collect()
}

/// Why a project's summary is due now, if it is.
fn due_now(shared: &Shared, name: &str) -> anyhow::Result<Option<&'static str>> {
    let (project, note, newest) = {
        let store = shared.store()?;
        let Some(p) = store.get_project(name)? else {
            return Ok(None);
        };
        let note = store.project_note(name)?;
        let newest = notes::newest_finished(&store, name)?;
        (p, note, newest)
    };
    let mark = notes::source_mark(
        project.root.as_deref().map(std::path::Path::new),
        &packs_of(shared, name),
    );
    Ok(notes::due(
        &project,
        note.as_ref(),
        newest,
        &mark,
        Utc::now(),
    ))
}

/// Rewrite one project's summary now, with `wanted` or Forge's pick of
/// model. The project gets a group too if it has none.
pub(crate) async fn refresh(
    shared: &Shared,
    name: &str,
    wanted: Option<&str>,
) -> anyhow::Result<ProjectNote> {
    use forge_core::backend::Backend;
    use forge_core::chat::{ChatMessage, ChatOptions};
    let (project, note, work, groups) = {
        let store = shared.store()?;
        let project = store
            .get_project(name)?
            .ok_or_else(|| anyhow::anyhow!("there is no project {name}"))?;
        let note = store.project_note(name)?;
        let work = notes::finished_since(&store, name, note.as_ref().and_then(|n| n.last_task))?;
        let groups = notes::groups_in_use(&store.list_projects()?);
        store.tried_project_note(name)?;
        (project, note, work, groups)
    };
    let root = project.root.as_deref().map(std::path::Path::new);
    let mark = notes::source_mark(root, &packs_of(shared, name));
    let folder = root.filter(|r| r.is_dir()).map(notes::folder_peek);
    let (system, user) =
        notes::messages(&project, note.as_ref(), &work, &groups, folder.as_deref());
    let cfg = shared.env.config.pick(None)?;
    let backend = Backend::connect_with(cfg, Some(&shared.env.secrets))?;
    let model = crate::quick_api::choose(shared, &backend, wanted)
        .await
        .ok_or_else(|| {
            anyhow::anyhow!("no model to write the summary: install one on the Models page")
        })?;
    let messages = vec![ChatMessage::system(&system), ChatMessage::user(&user)];
    let options = ChatOptions {
        num_ctx: Some(16_384),
        ..Default::default()
    };
    let reply = tokio::time::timeout(
        Duration::from_secs(300),
        backend.chat(&model, &messages, &[], &options, |_| {}),
    )
    .await
    .map_err(|_| anyhow::anyhow!("{model} took more than 5 minutes"))?
    .map_err(|e| anyhow::anyhow!("{model}: {e:#}"))?;
    let rewrite = notes::parse(&reply.content)?;
    let last = work.last().map(|w| w.id);
    let store = shared.store()?;
    if project.group.trim().is_empty() {
        if let Some(g) = &rewrite.group {
            store.set_project_group(name, &notes::tidy_group(g, &groups))?;
        }
    }
    store.refresh_project_note(name, &rewrite.body, &model, last, &mark)
}

/// Keep summaries up to date in the background: one project at a time,
/// only while no task runs and Forge is not stepping aside, so it never
/// competes with real work for the GPU.
pub(crate) async fn run_notes(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        if let Err(e) = refresh_one(&shared).await {
            // A summary that can't be written now is tried again later;
            // only a fault in Forge itself is worth a problem.
            if !format!("{e:#}").contains("no model") {
                shared.error("project summaries", &e);
            }
        }
        tokio::time::sleep(Duration::from_secs(90)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

async fn refresh_one(shared: &Shared) -> anyhow::Result<()> {
    let quiet = !*shared.on_hold.locked()
        && shared.running.locked().is_empty()
        && shared.stepping_aside.locked().is_none();
    if !quiet {
        return Ok(());
    }
    let names: Vec<String> = shared
        .store()?
        .list_projects()?
        .into_iter()
        .map(|p| p.name)
        .filter(|n| n != notes::UNSORTED)
        .collect();
    for name in names {
        if due_now(shared, &name)?.is_some() {
            if let Err(e) = refresh(shared, &name, None).await {
                // Parsing failures are the model's: try again next time.
                forge_core::log_out!("Project summary for {name} not refreshed: {e:#}");
            }
            return Ok(());
        }
    }
    Ok(())
}

/// A project's summary, its group and the groups in use.
pub async fn summary(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    let why = due_now(&shared, &name).map_err(bad)?;
    let store = shared.store()?;
    let p = store
        .get_project(&name)?
        .ok_or_else(|| bad(anyhow::anyhow!("there is no project {name}")))?;
    let note = store.project_note(&name)?;
    let finished = store
        .list_tasks(Some(&name))?
        .iter()
        .filter(|t| t.status == TaskStatus::Done)
        .count();
    Ok(Json(json!({
        "project": name,
        "group": p.group,
        "groups": notes::groups_in_use(&store.list_projects()?),
        "note": note.filter(|n| !n.body.trim().is_empty()),
        "due": why,
        "off": p.defaults.summary_off,
        "done": finished,
        "refreshing": shared.refreshing_note.locked().contains(&name),
    })))
}

#[derive(Deserialize)]
pub struct EditBody {
    body: String,
}

/// Save your own edit of a project's summary.
pub async fn edit(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<EditBody>,
) -> ApiResult {
    require_local(&device)?;
    let body = b.body.replace("\r\n", "\n");
    if body.chars().count() > notes::MAX_CHARS * 2 {
        return Err(bad(anyhow::anyhow!(
            "keep the summary under {} characters: tasks read all of it",
            notes::MAX_CHARS * 2
        )));
    }
    let store = shared.store()?;
    if store.get_project(&name)?.is_none() {
        return Err(bad(anyhow::anyhow!("there is no project {name}")));
    }
    Ok(Json(json!(store.edit_project_note(&name, body.trim())?)))
}

#[derive(Deserialize, Default)]
pub struct RefreshBody {
    #[serde(default)]
    model: Option<String>,
}

/// Rewrite the summary now, whatever the loop would do.
pub async fn refresh_now(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    body: Option<Json<RefreshBody>>,
) -> ApiResult {
    if !shared.refreshing_note.locked().insert(name.clone()) {
        return Err(crate::api::conflict("it is being written already"));
    }
    let wanted = body.and_then(|b| b.0.model);
    let r = refresh(&shared, &name, wanted.as_deref()).await;
    shared.refreshing_note.locked().remove(&name);
    Ok(Json(json!(r.map_err(bad)?)))
}

#[derive(Deserialize)]
pub struct GroupBody {
    group: String,
}

/// Put a project in a group, or take it out of every group.
pub async fn set_group(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    Json(b): Json<GroupBody>,
) -> ApiResult {
    let store = shared.store()?;
    if store.get_project(&name)?.is_none() {
        return Err(bad(anyhow::anyhow!("there is no project {name}")));
    }
    let groups = notes::groups_in_use(&store.list_projects()?);
    let g = notes::tidy_group(&b.group, &groups);
    store.set_project_group(&name, &g)?;
    Ok(Json(json!({"project": name, "group": g})))
}

#[derive(Deserialize)]
pub struct GuessQuery {
    #[serde(default)]
    text: String,
}

/// The projects an ask most likely belongs to, best first.
pub async fn guess(State(shared): State<Arc<Shared>>, Query(q): Query<GuessQuery>) -> ApiResult {
    let text: String = q.text.chars().take(2_000).collect();
    let store = shared.store()?;
    Ok(Json(json!({"guesses": notes::guess(&store, &text, 3)?})))
}

/// For each task nobody sorted yet (in the inbox, not running), the
/// project it most likely belongs to.
pub async fn unsorted(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let tasks = store.list_tasks(Some(notes::UNSORTED))?;
    let mut out: Vec<Value> = Vec::new();
    for t in tasks.iter().rev().take(200) {
        if matches!(t.status, TaskStatus::Running | TaskStatus::Checking) {
            continue;
        }
        let text = format!(
            "{} {}",
            t.title,
            t.spec.chars().take(500).collect::<String>()
        );
        if let Some(g) = notes::guess(&store, &text, 1)?.into_iter().next() {
            out.push(json!({"task": t.id, "project": g.project, "score": g.score, "sure": g.sure}));
        }
    }
    Ok(Json(json!({"unsorted": tasks.len(), "suggestions": out})))
}
