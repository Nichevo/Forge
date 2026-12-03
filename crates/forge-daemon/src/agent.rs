//! `forge agent`: a small service for a second PC (such as the one with the
//! RTX 2080) that reports its GPU and memory to the main PC, so the main PC
//! knows what fits there. Files and tools stay on the main PC; only model
//! calls go to the other PC's Ollama.
//!
//! It answers only with a token made by `forge agent token`, stored here as
//! a hash, and listens only on this PC or a Tailscale address.

use forge_core::Locked;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use forge_core::agent::AgentReport;
use forge_core::Monitor;
use serde_json::{json, Value};

use crate::auth::{hash_token, new_token};

const HASH_FILE: &str = "agent.token-hash";

fn hash_path(data_dir: &Path) -> PathBuf {
    data_dir.join(HASH_FILE)
}

/// Make a new token for this PC's agent; the old one stops working.
pub fn new_agent_token(data_dir: &Path) -> Result<String> {
    std::fs::create_dir_all(data_dir)?;
    let token = new_token()?;
    std::fs::write(hash_path(data_dir), hash_token(&token))
        .with_context(|| format!("writing {}", hash_path(data_dir).display()))?;
    Ok(token)
}

struct AgentState {
    hash: String,
    monitor: Mutex<Monitor>,
}

/// The agent's HTTP routes.
pub fn agent_router(data_dir: &Path) -> Result<Router> {
    let hash = std::fs::read_to_string(hash_path(data_dir))
        .context("this PC has no agent token yet; run `forge agent token` first")?
        .trim()
        .to_string();
    let state = Arc::new(AgentState {
        hash,
        monitor: Mutex::new(Monitor::new()),
    });
    Ok(Router::new()
        .route("/health", get(|| async { Json(json!({"ok": true})) }))
        .route("/gpu", get(gpu))
        .with_state(state))
}

async fn gpu(
    State(s): State<Arc<AgentState>>,
    headers: HeaderMap,
) -> Result<Json<AgentReport>, (StatusCode, Json<Value>)> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if token.is_empty() || hash_token(token) != s.hash {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "a valid agent token is needed"})),
        ));
    }
    let (gpus, sys) = {
        let mut m = s.monitor.locked();
        (m.gpus(), m.system())
    };
    Ok(Json(AgentReport {
        host: std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "agent".into()),
        version: env!("CARGO_PKG_VERSION").into(),
        gpus,
        ram_used_mb: sys.ram_used_mb,
        ram_total_mb: sys.ram_total_mb,
    }))
}

/// Run the agent until Ctrl+C.
pub async fn serve_agent(data_dir: &Path, listen: &str) -> Result<()> {
    let addr = crate::check_listen_address(listen)?;
    let app = agent_router(data_dir)?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("listening on {addr}"))?;
    println!("Forge agent is reporting this PC's GPU on http://{addr}");
    println!("Share it with the main PC over Tailscale: `tailscale serve --bg --tcp 7172 tcp://localhost:7172`, or listen on this PC's 100.x address.");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
