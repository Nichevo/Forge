//! The Models page's model management: each PC's installed models,
//! downloading and removing them, and trying a model on past tasks.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::backend::Backend;
use forge_core::models;
use forge_core::store::Device;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

/// A download in progress (or just finished), for the window.
#[derive(Debug, Clone, Serialize)]
pub struct Pull {
    pub backend: String,
    pub model: String,
    pub status: String,
    pub completed: Option<u64>,
    pub total: Option<u64>,
    pub done: bool,
    pub error: Option<String>,
}

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

/// Every PC's models, and the downloads going on.
pub async fn installed(State(shared): State<Arc<Shared>>) -> ApiResult {
    let list = models::overview(&shared.paths.db, &shared.env.config).await?;
    let pulls: Vec<Pull> = shared.pulls.lock().unwrap().values().cloned().collect();
    Ok(Json(json!({
        "backends": list,
        "pulls": pulls,
        "settings": shared.env.config.models,
    })))
}

#[derive(Deserialize)]
pub struct ModelRef {
    backend: String,
    model: String,
}

fn backend(shared: &Shared, name: &str) -> Result<Backend, ApiError> {
    let cfg = shared
        .env
        .config
        .find(name)
        .ok_or_else(|| bad(format!("no backend called '{name}'")))?;
    let b = Backend::connect(cfg).map_err(|e| bad(format!("{e:#}")))?;
    if !b.manages_models() {
        return Err(bad(format!(
            "Forge can only download and remove models on Ollama; '{name}' is not Ollama"
        )));
    }
    Ok(b)
}

/// A model name as Ollama writes them: `name`, `name:tag` or
/// `namespace/name:tag`.
fn valid_name(m: &str) -> bool {
    !m.is_empty()
        && m.len() <= 200
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '-' | '_' | '/'))
        && !m.starts_with(['/', '-', '.'])
}

/// Download a model in the background. Only this PC starts downloads.
pub async fn pull(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ModelRef>,
) -> ApiResult {
    require_local(&device)?;
    let model = b.model.trim().to_string();
    if !valid_name(&model) {
        return Err(bad(
            "write the model's name as Ollama lists it, such as qwen3:30b",
        ));
    }
    let be = backend(&shared, &b.backend)?;
    let key = format!("{}/{model}", b.backend);
    {
        let mut pulls = shared.pulls.lock().unwrap();
        if pulls.get(&key).is_some_and(|p| !p.done) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("{model} is already downloading"),
            ));
        }
        pulls.insert(
            key.clone(),
            Pull {
                backend: b.backend.clone(),
                model: model.clone(),
                status: "starting".into(),
                completed: None,
                total: None,
                done: false,
                error: None,
            },
        );
    }
    let s = shared.clone();
    let backend_name = b.backend.clone();
    tokio::spawn(async move {
        let progress = |status: &str, completed: Option<u64>, total: Option<u64>| {
            if let Some(p) = s.pulls.lock().unwrap().get_mut(&key) {
                p.status = status.to_string();
                if total.is_some() {
                    p.completed = completed;
                    p.total = total;
                }
            }
        };
        let result = be.pull_model(&model, progress).await;
        if result.is_ok() {
            if let Ok(store) = s.store() {
                let facts = be.model_facts(&model).await.ok().flatten();
                let size = be
                    .list_models()
                    .await
                    .ok()
                    .and_then(|l| l.into_iter().find(|m| m.name == model))
                    .and_then(|m| m.size_bytes)
                    .map(|b| b / 1_048_576);
                let _ = store.upsert_model(&backend_name, &model, size, facts.as_ref());
            }
            s.add_notice(
                &format!("Downloaded {model}"),
                &format!(
                    "It is ready on {backend_name}. Forge will try it on a few past tasks overnight."
                ),
                "white_check_mark",
            );
        }
        if let Some(p) = s.pulls.lock().unwrap().get_mut(&key) {
            p.done = true;
            match result {
                Ok(()) => p.status = "done".into(),
                Err(e) => {
                    p.status = "failed".into();
                    p.error = Some(format!("{e:#}"));
                }
            }
        }
    });
    Ok(Json(json!({"downloading": b.model, "backend": b.backend})))
}

/// Remove a model. Only from this PC, and not while a task is using it.
pub async fn remove(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ModelRef>,
) -> ApiResult {
    require_local(&device)?;
    let busy = shared
        .running
        .lock()
        .unwrap()
        .values()
        .any(|(r, _)| r.model == b.model && r.backend == b.backend);
    if busy {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "a task is using {} right now; try again when it finishes",
                b.model
            ),
        ));
    }
    let be = backend(&shared, &b.backend)?;
    be.delete_model(&b.model)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    shared.store()?.forget_model(&b.backend, &b.model)?;
    Ok(Json(json!({"removed": b.model, "backend": b.backend})))
}

/// Try a model now on a few past tasks.
pub async fn trial(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ModelRef>,
) -> ApiResult {
    require_local(&device)?;
    shared
        .env
        .config
        .find(&b.backend)
        .ok_or_else(|| bad(format!("no backend called '{}'", b.backend)))?;
    let store = shared.store()?;
    let n = models::queue_trial(&store, &shared.env.config, &b.backend, &b.model)?;
    if n == 0 {
        return Err(bad(
            "there are no finished tasks that are safe to repeat yet; finish a few first",
        ));
    }
    shared.wake.notify_one();
    Ok(Json(
        json!({"queued": n, "batch": models::trial_batch(&b.backend, &b.model)}),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn model_names_are_checked() {
        assert!(super::valid_name("qwen3:30b"));
        assert!(super::valid_name("hf.co/org/model:Q4_K_M"));
        assert!(!super::valid_name("rm -rf"));
        assert!(!super::valid_name("-x"));
        assert!(!super::valid_name(""));
    }
}
