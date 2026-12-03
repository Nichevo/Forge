//! The Connections page's API: your linked tools, who may use each, a
//! test read, the read log, and finding a place for the weather. See
//! `forge_core::connections`.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::Json;
use forge_core::connections::{self, Connection};
use serde::Deserialize;
use serde_json::json;

use crate::api::ApiResult;
use crate::Shared;

fn http() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("Forge/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .build()?)
}

pub async fn page(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let projects: Vec<String> = store.list_projects()?.into_iter().map(|p| p.name).collect();
    let servers: Vec<String> = shared
        .env
        .config
        .mcp_servers
        .iter()
        .filter(|m| !m.disabled)
        .map(|m| m.name.clone())
        .collect();
    Ok(Json(json!({
        "connections": connections::load(&store)?,
        "templates": connections::templates(),
        "projects": projects,
        "mcp_servers": servers,
        "reads": store.connection_reads(None, 40)?,
    })))
}

pub async fn save(State(shared): State<Arc<Shared>>, Json(c): Json<Connection>) -> ApiResult {
    let c = connections::save(&shared.store()?, c)?;
    Ok(Json(json!({ "connection": c })))
}

pub async fn remove(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    connections::remove(&shared.store()?, &name)?;
    Ok(Json(json!({ "removed": name })))
}

#[derive(Deserialize, Default)]
pub struct TestBody {
    #[serde(default)]
    pub query: String,
}

/// Read a connection now and show what came back, as a task would see it.
pub async fn test(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    body: Option<Json<TestBody>>,
) -> ApiResult {
    let query = body.map(|b| b.0.query).unwrap_or_default();
    let c = connections::load(&shared.store()?)?
        .into_iter()
        .find(|c| c.name == name)
        .ok_or_else(|| anyhow::anyhow!("there is no connection called '{name}'"))?;
    let client = http()?;
    let zone = forge_core::everyday::local_zone(shared.env.config.timezone.as_deref());
    let ctx = connections::Ctx::new(&client, &shared.env.secrets, zone);
    let r = connections::read(&c, &query, &ctx).await;
    connections::record(&shared.store()?, &name, "test", &query, &r)?;
    Ok(Json(match r {
        Ok(text) => json!({"ok": true, "text": forge_core::tools::truncate_middle(&text, 4000)}),
        Err(e) => json!({"ok": false, "error": format!("{e:#}")}),
    }))
}

#[derive(Deserialize)]
pub struct ReadsQuery {
    pub name: Option<String>,
}

pub async fn reads(State(shared): State<Arc<Shared>>, Query(q): Query<ReadsQuery>) -> ApiResult {
    let list = shared.store()?.connection_reads(q.name.as_deref(), 100)?;
    Ok(Json(json!({ "reads": list })))
}

#[derive(Deserialize)]
pub struct PlaceQuery {
    pub q: String,
}

pub async fn places(Query(q): Query<PlaceQuery>) -> ApiResult {
    let found = connections::find_place(&http()?, q.q.trim()).await?;
    let list: Vec<_> = found
        .into_iter()
        .map(|(name, lat, lon)| json!({"name": name, "latitude": lat, "longitude": lon}))
        .collect();
    Ok(Json(json!({ "places": list })))
}

#[derive(Deserialize)]
pub struct BriefQuery {
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub cloud: bool,
}

/// What a task in a project is told about its connections, word for word.
pub async fn brief(State(shared): State<Arc<Shared>>, Query(q): Query<BriefQuery>) -> ApiResult {
    let store = shared.store()?;
    let list = connections::load(&store)?;
    let project = if q.project.is_empty() {
        "inbox"
    } else {
        q.project.as_str()
    };
    let mine = connections::for_task(&list, project, q.cloud);
    let servers: Vec<String> = shared
        .env
        .config
        .mcp_servers
        .iter()
        .filter(|m| !m.disabled && connections::mcp_allowed(&list, &m.name, project, q.cloud))
        .map(|m| m.name.clone())
        .collect();
    Ok(Json(json!({
        "text": connections::brief(&mine),
        "mcp_servers": servers,
    })))
}
