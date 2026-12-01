//! The Docs library in the window: add packs from folders, files, links or
//! the ready-made list, build them in the background, choose what work each
//! one is used for, and try a search.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::Json;
use forge_core::docs::{self, Library, Links, PackState, Source, SourceKind};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::ApiResult;
use crate::Shared;

fn library(shared: &Shared) -> Library {
    let lib = Library::new(&shared.env.data_dir);
    // Word, PowerPoint and scanned PDFs need the reader.
    let reader = shared.store().and_then(|store| {
        forge_core::reading::Reader::for_task(
            &store,
            &shared.env.config,
            &shared.env.secrets,
            &shared.env.data_dir,
            None,
        )
    });
    match reader {
        Ok(r) => lib.with_reader(r),
        Err(_) => lib,
    }
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .user_agent(concat!(
            "Forge/",
            env!("CARGO_PKG_VERSION"),
            " (docs library)"
        ))
        .build()
        .unwrap_or_default()
}

/// Build a pack in the background; the window polls the list for progress.
pub(crate) fn start_build(shared: &Arc<Shared>, slug: &str) -> anyhow::Result<()> {
    let lib = library(shared);
    lib.start_build(slug)?;
    let slug = slug.to_string();
    tokio::spawn(async move {
        // A failed build is recorded on the pack, for the window.
        let _ = lib.build(&slug, &http()).await;
    });
    Ok(())
}

/// Every pack, what it is used for, and the ready-made list.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let links = Links::load(&store)?;
    let packs = library(&shared).list()?;
    let out: Vec<Value> = packs
        .iter()
        .map(|p| {
            let mut v = json!(p);
            v["private"] = json!(p.private());
            v["used_for"] = links.used_for(&p.slug);
            v
        })
        .collect();
    let catalog: Vec<Value> = docs::CATALOG
        .iter()
        .map(|c| {
            let mut v = json!(c);
            v["added"] = json!(packs.iter().any(|p| p.slug == c.slug));
            v
        })
        .collect();
    let projects: Vec<String> = store.list_projects()?.into_iter().map(|p| p.name).collect();
    let roles: Vec<String> = forge_core::roles::all_roles(&shared.env.config.roles)
        .into_iter()
        .map(|r| r.name)
        .collect();
    Ok(Json(json!({
        "packs": out,
        "catalog": catalog,
        "projects": projects,
        "roles": roles,
    })))
}

#[derive(Deserialize)]
pub struct NewPack {
    name: String,
    #[serde(default)]
    description: String,
    /// Folders, files or links, one each.
    sources: Vec<String>,
    /// "site" to fetch the pages under a link, not just the one page.
    #[serde(default)]
    whole_site: bool,
    max_pages: Option<usize>,
}

pub async fn add(State(shared): State<Arc<Shared>>, Json(b): Json<NewPack>) -> ApiResult {
    let sources: Vec<Source> = b
        .sources
        .iter()
        .map(|s| s.trim().trim_matches('"'))
        .filter(|s| !s.is_empty())
        .map(|s| {
            let mut src = Source::guess(s);
            if src.kind == SourceKind::Site || src.kind == SourceKind::Url {
                src.kind = if b.whole_site {
                    SourceKind::Site
                } else {
                    SourceKind::Url
                };
            }
            src
        })
        .collect();
    let lib = library(&shared);
    let mut pack = lib.create(&b.name, &b.description, sources)?;
    if let Some(n) = b.max_pages {
        pack.max_pages = n.clamp(1, 2000);
        lib.save(&pack)?;
    }
    start_build(&shared, &pack.slug)?;
    Ok(Json(json!(lib.get(&pack.slug)?)))
}

/// Add a ready-made pack, link it to the roles it suits, and build it.
pub async fn add_catalog(State(shared): State<Arc<Shared>>, Path(slug): Path<String>) -> ApiResult {
    let lib = library(&shared);
    let pack = lib.add_from_catalog(&slug)?;
    let entry = docs::catalog_entry(&slug);
    let store = shared.store()?;
    let mut links = Links::load(&store)?;
    if let Some(c) = entry {
        let used = links.used_for(&pack.slug);
        let unused = used["all"] == json!(false)
            && used["projects"] == json!([])
            && used["roles"] == json!([]);
        if unused && !c.roles.is_empty() {
            let roles: Vec<String> = c.roles.iter().map(|r| r.to_string()).collect();
            links.set_for_pack(&pack.slug, false, &[], &roles);
            links.save(&store)?;
        }
    }
    if pack.state != PackState::Ready && pack.state != PackState::Building {
        start_build(&shared, &pack.slug)?;
    }
    Ok(Json(json!(lib.get(&pack.slug)?)))
}

pub async fn rebuild(State(shared): State<Arc<Shared>>, Path(slug): Path<String>) -> ApiResult {
    start_build(&shared, &slug)?;
    Ok(Json(json!(library(&shared).get(&slug)?)))
}

pub async fn remove(State(shared): State<Arc<Shared>>, Path(slug): Path<String>) -> ApiResult {
    let lib = library(&shared);
    let p = lib.get(&slug)?;
    if p.state == PackState::Building {
        return Err(
            anyhow::anyhow!("{} is being built; remove it once that is done", p.name).into(),
        );
    }
    lib.remove(&slug)?;
    let store = shared.store()?;
    let mut links = Links::load(&store)?;
    links.forget(&slug);
    links.save(&store)?;
    Ok(Json(json!({"removed": slug})))
}

#[derive(Deserialize)]
pub struct UsedFor {
    #[serde(default)]
    all: bool,
    #[serde(default)]
    projects: Vec<String>,
    #[serde(default)]
    roles: Vec<String>,
}

/// Choose what work a pack is used for.
pub async fn set_links(
    State(shared): State<Arc<Shared>>,
    Path(slug): Path<String>,
    Json(b): Json<UsedFor>,
) -> ApiResult {
    library(&shared).get(&slug)?;
    let store = shared.store()?;
    let mut links = Links::load(&store)?;
    links.set_for_pack(&slug, b.all, &b.projects, &b.roles);
    links.save(&store)?;
    Ok(Json(links.used_for(&slug)))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
    /// Comma-separated packs; all built packs when left out.
    packs: Option<String>,
}

/// Try a search, as a task would see it.
pub async fn search(State(shared): State<Arc<Shared>>, Query(q): Query<SearchQuery>) -> ApiResult {
    let lib = library(&shared);
    let slugs: Vec<String> = match q.packs.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(p) => p.split(',').map(|s| s.trim().to_string()).collect(),
        None => lib.list()?.into_iter().map(|p| p.slug).collect(),
    };
    let hits = tokio::task::spawn_blocking(move || lib.search(&slugs, &q.q, 8))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))??;
    let out: Vec<Value> = hits
        .iter()
        .map(|h| {
            json!({
                "ref": h.reference(),
                "place": h.place(),
                "location": h.location,
                "text": h.text,
            })
        })
        .collect();
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
pub struct TaskDocs {
    packs: Vec<String>,
}

/// Pick the packs for one task (on top of its project's and role's).
pub async fn set_task_docs(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<TaskDocs>,
) -> ApiResult {
    let store = shared.store()?;
    store
        .get_task(id)?
        .ok_or_else(|| anyhow::anyhow!("there is no task {id}"))?;
    let lib = library(&shared);
    for p in &b.packs {
        lib.get(p)?;
    }
    let mut links = Links::load(&store)?;
    links.set_for_task(id, b.packs);
    links.save(&store)?;
    Ok(Json(json!(links
        .tasks
        .get(&id)
        .cloned()
        .unwrap_or_default())))
}

/// The packs a task can search, and which of them it picked itself.
pub(crate) fn for_task(shared: &Shared, task: &forge_core::store::Task) -> Value {
    let Ok(store) = shared.store() else {
        return json!(null);
    };
    let links = Links::load(&store).unwrap_or_default();
    let lib = library(shared);
    let all = links.for_task(task.id, &task.project, task.role.as_deref());
    let packs: Vec<Value> = all
        .iter()
        .filter_map(|s| lib.get(s).ok())
        .map(|p| json!({"slug": p.slug, "name": p.name, "state": p.state, "private": p.private()}))
        .collect();
    json!({
        "packs": packs,
        "picked": links.tasks.get(&task.id).cloned().unwrap_or_default(),
    })
}
