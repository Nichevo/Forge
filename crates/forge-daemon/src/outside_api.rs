//! Outside tools and Forge: tools reporting when they are working, waiting
//! for you or done (`forge_core::outside`), the house rules handed to them
//! (`forge_core::house_rules`), and one-press Connect, which adds Forge to
//! them (`forge_core::connect`). Reporting in and reading work from any
//! paired device; Connect changes files on this PC, so only from this PC.

use std::sync::{Arc, LazyLock, Mutex};

use axum::extract::{Query, State};
use axum::{Extension, Json};
use chrono::Utc;
use forge_core::outside::{Board, ReportIn};
use forge_core::store::Device;
use forge_core::{connect, house_rules, Locked};
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

static BOARD: LazyLock<Mutex<Board>> = LazyLock::new(Mutex::default);

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError(axum::http::StatusCode::BAD_REQUEST, e.to_string())
}

/// Outside tools waiting for you now, for the tray's dot and Home.
pub(crate) fn waiting() -> usize {
    BOARD.locked().waiting(Utc::now())
}

/// Everything on the board, for the status the window reads.
pub(crate) fn list() -> serde_json::Value {
    json!(BOARD.locked().list(Utc::now()))
}

/// A tool says how it is.
pub async fn report(State(shared): State<Arc<Shared>>, Json(b): Json<ReportIn>) -> ApiResult {
    let (rep, turned_waiting) = BOARD.locked().report(&b, Utc::now()).map_err(bad)?;
    if turned_waiting {
        let body = if rep.note.is_empty() {
            format!("{} wants you{}", rep.tool, where_words(&rep.folder))
        } else {
            rep.note.clone()
        };
        shared
            .notify(
                &format!("Waiting for you: {}", rep.tool),
                &body,
                "hourglass",
            )
            .await;
    }
    Ok(Json(json!({"ok": true, "report": rep})))
}

fn where_words(folder: &str) -> String {
    let last = folder
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    if last.is_empty() {
        String::new()
    } else {
        format!(" in {last}")
    }
}

pub async fn board() -> ApiResult {
    Ok(Json(json!({"tools": list()})))
}

#[derive(Deserialize)]
pub struct Dismiss {
    key: String,
}

/// Take one off the board: you dealt with it.
pub async fn dismiss(Json(b): Json<Dismiss>) -> ApiResult {
    let gone = BOARD.locked().dismiss(&b.key);
    Ok(Json(json!({"ok": gone})))
}

#[derive(Deserialize, Default)]
pub struct ForProject {
    #[serde(default)]
    project: String,
}

/// The house rules a tool gets, for a project (or none), with the switches.
pub async fn house(State(shared): State<Arc<Shared>>, Query(q): Query<ForProject>) -> ApiResult {
    let store = shared.store()?;
    let facts = shared
        .env
        .memory(&store)
        .and_then(|m| m.all())
        .unwrap_or_default();
    let h = house_rules::HouseRules::gather(&store, &facts, q.project.trim());
    Ok(Json(json!({
        "switches": house_rules::Switches::load(&store),
        "rules": h.rules,
        "about": h.about,
        "text": h.text(),
    })))
}

pub async fn set_house(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<house_rules::Switches>,
) -> ApiResult {
    require_local(&device)?;
    b.save(&shared.store()?)?;
    Ok(Json(json!({"ok": true, "switches": b})))
}

fn targets() -> Result<Vec<connect::Target>, ApiError> {
    let (home, appdata) =
        connect::home_dirs().ok_or_else(|| bad("Forge can't find your home folder on this PC"))?;
    Ok(connect::targets(&home, appdata.as_deref()))
}

/// The AI tools on this PC and whether each has Forge.
pub async fn tools(Extension(device): Extension<Device>) -> ApiResult {
    require_local(&device)?;
    let list: Vec<_> = targets()?.iter().map(connect::standing).collect();
    Ok(Json(
        json!({"tools": list, "command": connect::forge_command()}),
    ))
}

#[derive(Deserialize)]
pub struct ConnectBody {
    id: String,
    #[serde(default = "yes")]
    hooks: bool,
}

fn yes() -> bool {
    true
}

fn target(id: &str) -> Result<connect::Target, ApiError> {
    targets()?
        .into_iter()
        .find(|t| t.id == id)
        .ok_or_else(|| bad(format!("Forge doesn't know a tool called {id}")))
}

pub async fn add(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ConnectBody>,
) -> ApiResult {
    require_local(&device)?;
    let t = target(&b.id)?;
    let backups = shared.paths.data_dir.join("connect-backups");
    let done = connect::connect(&t, &connect::forge_command(), &backups, b.hooks)
        .map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(
        json!({"ok": true, "done": done, "restart": format!("Restart {} so it picks Forge up.", t.name)}),
    ))
}

pub async fn remove(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ConnectBody>,
) -> ApiResult {
    require_local(&device)?;
    let t = target(&b.id)?;
    let backups = shared.paths.data_dir.join("connect-backups");
    let done = connect::disconnect(&t, &backups).map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(json!({"ok": true, "done": done})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_words_use_the_last_part() {
        assert_eq!(where_words("C:\\code\\forge\\"), " in forge");
        assert_eq!(where_words(""), "");
    }
}
