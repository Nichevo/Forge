//! Quick chat: a question answered straight away by a model, with no
//! tools, no queue and no task, for things that need no work done. The
//! conversation lives in the window; "Make it a task" carries it over.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use forge_core::backend::Backend;
use forge_core::chat::{ChatMessage, ChatOptions};
use serde::Deserialize;
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// What a quick answer is told.
pub const SYSTEM: &str = "You are answering in Forge's quick chat. Answer directly and briefly, in plain words. \
You have no tools here: you can't read files, run anything or look at the web. If the question needs any of \
that, say so in one line and suggest starting it as a task.";

/// The context window a quick answer gets.
const WINDOW: u32 = 16_384;

/// Most turns kept from the window's conversation.
const KEEP_TURNS: usize = 20;

#[derive(Deserialize)]
pub struct Turn {
    role: String,
    content: String,
}

#[derive(Deserialize)]
pub struct Ask {
    messages: Vec<Turn>,
    #[serde(default)]
    model: Option<String>,
    /// How hard a thinking model thinks: off, low, medium or high (unset:
    /// the model's own way).
    #[serde(default)]
    think: Option<String>,
}

fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

/// The model for a quick answer: the one you picked, one already loaded
/// (no wait to load), the router's pick for general work, or the
/// backend's default.
pub(crate) async fn choose(
    shared: &Shared,
    backend: &Backend,
    wanted: Option<&str>,
) -> Option<String> {
    if let Some(m) = wanted.map(str::trim).filter(|m| !m.is_empty()) {
        return Some(m.to_string());
    }
    let loaded: Vec<String> = backend
        .loaded_models()
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.name)
        .filter(|n| !n.contains("embed"))
        .collect();
    let installed: Vec<String> = backend
        .list_models()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.name)
        .collect();
    let picks = shared.store().ok().and_then(|store| {
        forge_core::router::by_skill(
            &store,
            &shared.env.config.router,
            &backend.config().name,
            &installed,
            &loaded,
            forge_core::router::vram_mb(backend),
            shared.env.config.models.context,
        )
        .ok()
    });
    let general = picks
        .iter()
        .flatten()
        .find(|p| p.skill == "general")
        .and_then(|p| p.model.clone());
    // A loaded model the router would use for something answers now.
    let usable = |m: &String| {
        picks
            .iter()
            .flatten()
            .any(|p| p.ranking.iter().any(|c| &c.model == m))
    };
    loaded
        .iter()
        .find(|m| general.as_ref() == Some(*m))
        .or_else(|| loaded.iter().find(|m| usable(m)))
        .cloned()
        .or(general)
        .or_else(|| shared.env.config.default_model.clone())
}

/// May a request to this model say how much it thinks? Ollama refuses
/// `think` for a model that can't.
pub(crate) fn takes_think(shared: &Shared, backend: &Backend, model: &str) -> bool {
    backend.config().kind != forge_core::backend::BackendKind::Ollama
        || forge_core::think::takes_levels(model)
        || shared.store().ok().is_some_and(|s| {
            s.list_models(Some(backend.name()))
                .unwrap_or_default()
                .iter()
                .any(|m| m.name == model && m.capabilities.iter().any(|c| c == "thinking"))
        })
}

/// Answer the last question in the conversation.
pub async fn ask(State(shared): State<Arc<Shared>>, Json(b): Json<Ask>) -> ApiResult {
    let turns: Vec<&Turn> = b
        .messages
        .iter()
        .filter(|t| !t.content.trim().is_empty())
        .collect();
    if turns.last().is_none_or(|t| t.role != "user") {
        return Err(bad("ask something first"));
    }
    let cfg = shared
        .env
        .config
        .pick(None)
        .map_err(|e| bad(&format!("{e:#}")))?;
    let backend = Backend::connect_with(cfg, Some(&shared.env.secrets))
        .map_err(|e| bad(&format!("{e:#}")))?;
    let model = choose(&shared, &backend, b.model.as_deref())
        .await
        .ok_or_else(|| bad("no model to answer with: install one on the Models page"))?;
    let mut messages = vec![ChatMessage::system(SYSTEM)];
    let skip = turns.len().saturating_sub(KEEP_TURNS);
    for t in turns.into_iter().skip(skip) {
        let text = forge_core::tools::truncate_middle(t.content.trim(), 20_000);
        messages.push(if t.role == "user" {
            ChatMessage::user(&text)
        } else {
            ChatMessage::assistant(text, Vec::new())
        });
    }
    let level = b.think.as_deref().and_then(forge_core::think::Level::parse);
    let thinks = takes_think(&shared, &backend, &model);
    if let (Some(line), Some(sys)) = (level.and_then(|l| l.instruction()), messages.first_mut()) {
        sys.content.push_str("\n\n");
        sys.content.push_str(line);
    }
    let options = ChatOptions {
        num_ctx: Some(WINDOW),
        think: level.filter(|_| thinks).map(|l| l.thinks()),
        think_level: level.filter(|l| l.thinks()).map(|l| l.as_str().to_string()),
        ..Default::default()
    };
    let started = Instant::now();
    let reply = tokio::time::timeout(
        Duration::from_secs(240),
        backend.chat(&model, &messages, &[], &options, |_| {}),
    )
    .await
    .map_err(|_| bad(&format!("{model} took more than 4 minutes")))?
    .map_err(|e| bad(&format!("{model}: {e:#}")))?;
    let answer = forge_core::variety::strip_thinking(&reply.content)
        .trim()
        .to_string();
    Ok(Json(json!({
        "answer": answer,
        "model": model,
        "ms": started.elapsed().as_millis() as u64,
        // How full the window got, for the ring by the quick chat.
        "used": reply.stats.prompt_tokens + reply.stats.completion_tokens,
        "window": WINDOW,
        "think": level,
    })))
}
