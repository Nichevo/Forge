//! The health report (see `forge_core::health`) for This PC › Health, the
//! "Copy for Claude" text and the `forge_health` MCP tool, plus counting
//! which pages of the window get opened.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::api::ApiResult;
use crate::Shared;

/// Whether a tool that needs setting up has been, on this PC.
pub(crate) fn set_up(shared: &Shared) -> impl Fn(&str) -> bool {
    let cfg = &shared.env.config;
    let docs = forge_core::docs::Library::new(&shared.paths.data_dir)
        .list()
        .is_ok_and(|l| !l.is_empty());
    let delegates = !cfg.delegates.is_empty();
    let browser = forge_core::browser::find_browser(cfg.browser.path.as_deref()).is_some();
    let connections = shared
        .store()
        .ok()
        .and_then(|s| forge_core::connections::load(&s).ok())
        .is_some_and(|c| !c.is_empty());
    let images = !cfg.images.url.trim().is_empty();
    let specialists = shared
        .store()
        .ok()
        .and_then(|s| forge_core::modelcards::specialists(&s).ok())
        .is_some_and(|l| !l.is_empty());
    move |tool: &str| match tool {
        "search_docs" | "read_doc" => docs,
        "delegate" => delegates,
        "use_browser" | "screenshot_page" => browser,
        "read_connection" | "change_connection" => connections,
        "generate_image" => images,
        "use_specialist" => specialists,
        _ => true,
    }
}

/// The report, as JSON with its Markdown.
pub(crate) fn report_json(shared: &Shared) -> anyhow::Result<serde_json::Value> {
    let store = shared.store()?;
    let r = forge_core::health::report(&store, chrono::Utc::now(), set_up(shared))?;
    let md = forge_core::health::markdown(&r);
    Ok(json!({"report": r, "markdown": md}))
}

pub async fn page(State(shared): State<Arc<Shared>>) -> ApiResult {
    let sh = shared.clone();
    let v = tokio::task::spawn_blocking(move || report_json(&sh))
        .await
        .map_err(anyhow::Error::from)??;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct UseBody {
    pub page: String,
}

/// The window opened a page: count it, for feature use.
pub async fn count_page(State(shared): State<Arc<Shared>>, Json(b): Json<UseBody>) -> ApiResult {
    let page: String = b
        .page
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_/".contains(*c))
        .take(40)
        .collect();
    if !page.is_empty() {
        shared.store()?.count_page(&page)?;
    }
    Ok(Json(json!({"ok": true})))
}

/// This PC › Health › Web searches: counts by day, the questions that searched most,
/// and the limits.
pub async fn web_searches(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let s = forge_core::web_searches::summary(&store)?;
    Ok(Json(json!({
        "summary": s,
        "provider": forge_core::web_searches::provider(&store, &shared.env.config.search.provider),
        "defaults": forge_core::web_searches::Limits::default(),
    })))
}

#[derive(serde::Deserialize)]
pub struct ProviderPick {
    /// brave, browser or duckduckgo; none goes back to forge.toml's.
    pub provider: Option<String>,
}

/// Pick where tasks' web searches go (Settings › Tools inside tasks).
pub async fn set_web_search_provider(
    State(shared): State<Arc<Shared>>,
    Json(p): Json<ProviderPick>,
) -> ApiResult {
    let store = shared.store()?;
    forge_core::web_searches::set_provider(&store, p.provider.as_deref())
        .map_err(|e| crate::api::ApiError(axum::http::StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({
        "provider": forge_core::web_searches::provider(&store, &shared.env.config.search.provider),
    })))
}

/// Change the web search limits (0: no limit).
pub async fn set_web_search_limits(
    State(shared): State<Arc<Shared>>,
    Json(l): Json<forge_core::web_searches::Limits>,
) -> ApiResult {
    let store = shared.store()?;
    forge_core::web_searches::set_limits(&store, &l)?;
    Ok(Json(
        json!({"limits": forge_core::web_searches::limits(&store)}),
    ))
}
