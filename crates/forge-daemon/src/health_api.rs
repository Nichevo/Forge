//! The health report (see `forge_core::health`) for Settings › Forge health, the
//! "Copy for Claude" text and the `forge_health` MCP tool, plus counting
//! which pages of the window get opened.

use std::sync::Arc;

use axum::extract::{Query, State};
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
    /// A page the window opened.
    #[serde(default)]
    pub page: String,
    /// Cards seen, buttons pressed, time on pages and Ctrl+K picks, sent
    /// in batches by the window and the tray.
    #[serde(default)]
    pub uses: Vec<forge_core::store::UiUse>,
}

/// The window opened a page, or sends what was used since its last
/// batch: count them, for feature use and Settings › Forge health › What
/// you use.
pub async fn count_page(State(shared): State<Arc<Shared>>, Json(b): Json<UseBody>) -> ApiResult {
    let page: String = b
        .page
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_/".contains(*c))
        .take(40)
        .collect();
    let store = shared.store()?;
    if !page.is_empty() {
        store.count_page(&page)?;
    }
    let kept = if b.uses.is_empty() {
        0
    } else {
        store.count_ui_use(&b.uses)?
    };
    Ok(Json(json!({"ok": true, "kept": kept})))
}

#[derive(Deserialize)]
pub struct UseRange {
    #[serde(default)]
    pub days: Option<i64>,
}

/// Settings › Forge health › What you use: page opens, cards seen, buttons
/// pressed, time on each page and Ctrl+K searches over the last days.
pub async fn use_summary(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<UseRange>,
) -> ApiResult {
    let days = q
        .days
        .unwrap_or(30)
        .clamp(1, forge_core::store::UI_USE_KEEP_DAYS);
    let store = shared.store()?;
    let since = chrono::Utc::now() - chrono::Duration::days(days - 1);
    let pages: Vec<_> = store
        .page_use_days_since(since)?
        .into_iter()
        .map(|(page, count, days)| json!({"page": page, "count": count, "days": days}))
        .collect();
    Ok(Json(json!({
        "days": days,
        "first_day": store.ui_use_first_day()?,
        "pages": pages,
        "uses": store.ui_use_since(since)?,
    })))
}

/// Settings › Forge health › Web searches: counts by day, the questions that searched most,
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

#[derive(Deserialize, Default)]
pub struct ToolUseQuery {
    #[serde(default)]
    pub range: forge_core::health::ToolRange,
}

/// Settings › Forge health › Tool use: the table for a span, wishes, your Offer
/// settings and pins, and the places a tool can be pinned to.
pub async fn tool_use(
    State(shared): State<Arc<Shared>>,
    axum::extract::Query(q): axum::extract::Query<ToolUseQuery>,
) -> ApiResult {
    let sh = shared.clone();
    let v = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let store = sh.store()?;
        let u = forge_core::health::tool_use(&store, chrono::Utc::now(), q.range, set_up(&sh))?;
        let mut places: Vec<serde_json::Value> = store
            .list_projects()?
            .into_iter()
            .map(|p| json!({"key": format!("project:{}", p.name), "label": format!("Project {}", p.name)}))
            .collect();
        places.extend(store.list_schedules()?.into_iter().map(|s| {
            json!({"key": format!("schedule:{}", s.id), "label": format!("Schedule {}", s.name)})
        }));
        Ok(json!({"use": u, "places": places, "always_there": forge_core::lean::ALWAYS_THERE}))
    })
    .await
    .map_err(anyhow::Error::from)??;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct OfferBody {
    pub name: String,
    pub offer: forge_core::lean::Offer,
}

/// Auto, Always offer or Never offer one tool.
pub async fn set_tool_offer(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<OfferBody>,
) -> ApiResult {
    let name = b.name.trim().to_string();
    if name.is_empty() || name.len() > 80 {
        return Err(anyhow::anyhow!("say which tool").into());
    }
    if b.offer == forge_core::lean::Offer::Never
        && forge_core::lean::ALWAYS_THERE.contains(&name.as_str())
    {
        return Err(
            anyhow::anyhow!("{name} is one every task needs, so it can't be set to Never").into(),
        );
    }
    let store = shared.store()?;
    let mut s = forge_core::lean::load(&store)?;
    if b.offer == forge_core::lean::Offer::Auto {
        s.offer.remove(&name);
    } else {
        s.offer.insert(name, b.offer);
    }
    forge_core::lean::save(&store, &s)?;
    Ok(Json(json!({"offer": s.offer})))
}

#[derive(Deserialize)]
pub struct PinsBody {
    /// `project:<name>` or `schedule:<id>`.
    pub place: String,
    pub tools: Vec<String>,
}

/// The tools always offered in one project or schedule (an empty list
/// clears them).
pub async fn set_tool_pins(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<PinsBody>,
) -> ApiResult {
    let place = b.place.trim().to_string();
    if !(place.starts_with("project:") || place.starts_with("schedule:")) {
        return Err(anyhow::anyhow!("pick a project or a schedule to pin tools to").into());
    }
    let mut tools: Vec<String> = b
        .tools
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && t.len() <= 80)
        .collect();
    tools.sort();
    tools.dedup();
    let store = shared.store()?;
    let mut s = forge_core::lean::load(&store)?;
    if tools.is_empty() {
        s.pins.remove(&place);
    } else {
        s.pins.insert(place, tools);
    }
    forge_core::lean::save(&store, &s)?;
    Ok(Json(json!({"pins": s.pins})))
}
