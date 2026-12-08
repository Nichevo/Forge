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
use forge_core::Locked;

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
    let shared = shared.clone();
    tokio::spawn(async move {
        // A failed build is recorded on the pack, for the window.
        let _ = lib.build(&slug, &http()).await;
        embed_in_background(&shared).await;
    });
    Ok(())
}

/// Give packs their vectors a few minutes after start-up, then every half
/// hour (a pack built while the embedding model was missing, or a pass
/// paused while Forge stepped aside, catches up).
pub(crate) async fn embed_loop(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(180)).await;
    loop {
        embed_in_background(&shared).await;
        tokio::time::sleep(Duration::from_secs(30 * 60)).await;
    }
}

/// The models a docs search uses, connected, from the settings.
async fn meaning(shared: &Shared) -> Option<forge_core::docs_meaning::Meaning> {
    let settings = shared
        .store()
        .ok()
        .and_then(|s| forge_core::docs_meaning::load(&s).ok())
        .unwrap_or_default();
    forge_core::docs_meaning::Meaning::connect(
        &settings,
        &shared.env.config,
        Some(&shared.env.secrets),
    )
    .await
}

/// Make the vectors packs are missing, so they can be searched by meaning.
/// Runs after a build, at start-up and when the settings change; one pass
/// at a time.
pub(crate) async fn embed_in_background(shared: &Arc<Shared>) {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    if let Some(m) = meaning(shared).await {
        // Not while Forge steps aside for something important, or is held,
        // and not while a task runs with the GPU nearly full: loading the
        // embedding model then could push the task's model out of VRAM,
        // and reloading that costs far more than the vectors save.
        let pause = || {
            shared.stepping_aside.locked().is_some()
                || *shared.on_hold.locked()
                || (!shared.running.locked().is_empty() && gpu_nearly_full(shared))
        };
        if let Err(e) = forge_core::docs_meaning::embed_all(&library(shared), &m, &pause).await {
            shared.error("making vectors for the docs library", &e);
        }
    }
    RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// Less than this much VRAM free counts as nearly full, for the vectors.
const EMBED_NEEDS_MB: u64 = 3_000;

/// Whether the biggest GPU has too little VRAM free to load an embedding
/// model beside what is loaded; unknown counts as full.
fn gpu_nearly_full(shared: &Shared) -> bool {
    shared
        .reading()
        .and_then(|r| r.gpus.iter().max_by_key(|g| g.vram_total_mb).cloned())
        .is_none_or(|g| g.vram_total_mb.saturating_sub(g.vram_used_mb) < EMBED_NEEDS_MB)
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
    let lib = library(&shared);
    let settings = forge_core::docs_meaning::load(&store)?;
    drop(store);
    // Which packs can be searched by meaning yet.
    let m = meaning(&shared).await;
    let embed_model = m
        .as_ref()
        .map(|m| m.embed_model.clone())
        .unwrap_or_default();
    let out: Vec<Value> = out
        .into_iter()
        .map(|mut v| {
            let slug = v["slug"].as_str().unwrap_or("").to_string();
            v["by_meaning"] = json!(forge_core::docs_meaning::ready(&lib, &slug, &embed_model));
            v
        })
        .collect();
    let store = shared.store()?;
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
        "search": {
            "settings": settings,
            "embed_model": embed_model,
            "rerank_model": m.as_ref().and_then(|m| m.rerank_model.clone()),
        },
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
    let m = meaning(&shared).await;
    let (hits, how) = forge_core::docs_meaning::search(&lib, &slugs, &q.q, 8, m.as_ref()).await?;
    let out: Vec<Value> = hits
        .iter()
        .map(|h| {
            json!({
                "ref": h.reference(),
                "place": h.place(),
                "location": h.location,
                "where": h.where_from(),
                "page": h.page(),
                "text": h.text,
            })
        })
        .collect();
    Ok(Json(json!({"hits": out, "how": how})))
}

/// How the docs library searches: by meaning (and with which embedding
/// model), and the re-rank model.
pub async fn save_search_settings(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<forge_core::docs_meaning::Settings>,
) -> ApiResult {
    forge_core::docs_meaning::save(&shared.store()?, &b)?;
    let s2 = shared.clone();
    tokio::spawn(async move { embed_in_background(&s2).await });
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct SectionQuery {
    #[serde(rename = "ref")]
    reference: String,
}

/// One section a task cited (`python#120`): its text, where it is from and
/// its page, for the passage view behind a citation.
pub async fn section(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<SectionQuery>,
) -> ApiResult {
    let lib = library(&shared);
    let r = q.reference.clone();
    let hits = tokio::task::spawn_blocking(move || lib.read_section(&r, 0))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))??;
    let h = hits.into_iter().next().ok_or_else(|| {
        anyhow::anyhow!(
            "{} was not found; the pack may have been rebuilt",
            q.reference
        )
    })?;
    let (file, page) = match docs::page_of(&h.location) {
        Some((f, p)) => (f.to_string(), Some(p)),
        None => (h.location.clone(), None),
    };
    let local_file = !file.starts_with("http://") && !file.starts_with("https://");
    Ok(Json(json!({
        "ref": h.reference(),
        "pack": h.pack,
        "place": h.place(),
        "where": h.where_from(),
        "location": file,
        "page": page,
        "web": !local_file,
        "can_open": local_file && std::path::Path::new(&file).is_file(),
        "text": h.text,
    })))
}

/// Open the file a cited section came from (a PDF opens at its page),
/// only for a file inside a built pack.
pub async fn open_source(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<SectionQuery>,
) -> Result<axum::response::Response, crate::api::ApiError> {
    use axum::response::IntoResponse;
    let lib = library(&shared);
    let r = q.reference.clone();
    let h = tokio::task::spawn_blocking(move || lib.read_section(&r, 0))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))??
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("{} was not found", q.reference))?;
    let file = docs::page_of(&h.location)
        .map(|(f, _)| f.to_string())
        .unwrap_or(h.location);
    let path = std::path::PathBuf::from(&file);
    if !path.is_file() {
        return Err(anyhow::anyhow!("{file} is not on this PC any more").into());
    }
    let bytes = std::fs::read(&path).map_err(anyhow::Error::from)?;
    let kind = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("pdf") => "application/pdf",
        Some("md" | "txt" | "rst" | "markdown") => "text/plain; charset=utf-8",
        Some("html" | "htm") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    Ok(([(axum::http::header::CONTENT_TYPE, kind)], bytes).into_response())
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
