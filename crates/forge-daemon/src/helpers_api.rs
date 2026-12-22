//! Settings › General › Helpers: which model look_into helpers run on,
//! per kind of work (see `forge_core::helpers`).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use axum::{Extension, Json};
use forge_core::helpers;
use forge_core::store::Device;
use serde_json::json;

use crate::api::{require_local, ApiResult};
use crate::Shared;

/// The choices: each kind of work with the model set for it, and the
/// models on this PC's and your other PCs' local backends.
pub async fn get(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let cfg = &shared.env.config;
    let choices: Vec<_> = store
        .list_models(None)?
        .into_iter()
        .filter(|m| cfg.find(&m.backend).is_some_and(|b| !b.cloud))
        .filter(|m| !m.capabilities.iter().any(|c| c == "embedding"))
        .map(|m| {
            json!({"value": format!("{}/{}", m.backend, m.name),
                   "label": format!("{} on {}", m.name, m.backend),
                   "size_mb": m.size_mb})
        })
        .collect();
    let kinds: Vec<_> = std::iter::once(helpers::DEFAULT_KEY)
        .chain(forge_core::reputation::SKILLS)
        .map(|k| {
            json!({"key": k, "label": if k == helpers::DEFAULT_KEY { "Every kind of work" } else { forge_core::reputation::skill_label(k) }})
        })
        .collect();
    Ok(Json(
        json!({"set": helpers::load(&store), "kinds": kinds, "choices": choices}),
    ))
}

pub async fn set(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(map): Json<BTreeMap<String, String>>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    helpers::save(&store, &map)?;
    Ok(Json(json!({"ok": true, "set": helpers::load(&store)})))
}
