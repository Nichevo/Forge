//! `forge agent`: a small service for a second PC (such as the one with the
//! RTX 2080) that reports its GPU and memory to the main PC, so the main PC
//! knows what fits there. Files and tools stay on the main PC; only model
//! calls go to the other PC's Ollama.
//!
//! It answers only with a token made by `forge agent token`, stored here as
//! a hash, and listens only on this PC or a Tailscale address.
//!
//! Started with `--allow-commands`, it also runs commands the main PC sends
//! it (tools, saved commands and runbook steps set to run on this PC) and
//! hands their output back. Without it, it only reports.

use forge_core::Locked;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::{Path as AxPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use forge_core::agent::{AgentReport, RemoteChunk, RemoteStart};
use forge_core::quiet::NoWindow;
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
    allow_commands: bool,
    runs: Mutex<HashMap<String, Arc<Mutex<AgentRun>>>>,
    next: AtomicU64,
}

/// A command the agent runs for the main PC.
#[derive(Default)]
struct AgentRun {
    /// Its output from `start` on (older output is dropped past 2 MB).
    out: String,
    start: usize,
    done: bool,
    exit_code: Option<i32>,
    timed_out: bool,
    pid: Option<u32>,
    ended: Option<std::time::Instant>,
}

/// Output kept for each command.
const KEEP_BYTES: usize = 2 * 1024 * 1024;

type Refused = (StatusCode, Json<Value>);

fn check(s: &AgentState, headers: &HeaderMap) -> Result<(), Refused> {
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
    Ok(())
}

fn commands_allowed(s: &AgentState) -> Result<(), Refused> {
    if s.allow_commands {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error": "this PC's agent only reports its GPU: start it with `forge agent --allow-commands` to let the main PC run commands here"}),
            ),
        ))
    }
}

/// The agent's HTTP routes (reporting only).
pub fn agent_router(data_dir: &Path) -> Result<Router> {
    agent_router_with(data_dir, false)
}

/// The agent's HTTP routes; `allow_commands` lets the main PC run commands.
pub fn agent_router_with(data_dir: &Path, allow_commands: bool) -> Result<Router> {
    let hash = std::fs::read_to_string(hash_path(data_dir))
        .context("this PC has no agent token yet; run `forge agent token` first")?
        .trim()
        .to_string();
    let state = Arc::new(AgentState {
        hash,
        monitor: Mutex::new(Monitor::new()),
        allow_commands,
        runs: Mutex::default(),
        next: AtomicU64::new(1),
    });
    Ok(Router::new()
        .route("/health", get(|| async { Json(json!({"ok": true})) }))
        .route("/gpu", get(gpu))
        .route("/run", post(run_start))
        .route("/run/:id", get(run_read))
        .route("/run/:id/stop", post(run_stop))
        .with_state(state))
}

async fn gpu(
    State(s): State<Arc<AgentState>>,
    headers: HeaderMap,
) -> Result<Json<AgentReport>, Refused> {
    check(&s, &headers)?;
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

/// Start a command the main PC sent.
async fn run_start(
    State(s): State<Arc<AgentState>>,
    headers: HeaderMap,
    Json(b): Json<RemoteStart>,
) -> Result<Json<Value>, Refused> {
    check(&s, &headers)?;
    commands_allowed(&s)?;
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({"error": e})));
    if b.command.trim().is_empty() {
        return Err(bad("no command to run".into()));
    }
    let folder = if b.folder.trim().is_empty() {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    } else {
        PathBuf::from(b.folder.trim())
    };
    if !folder.is_dir() {
        return Err(bad(format!(
            "there is no folder {} on this PC",
            folder.display()
        )));
    }
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(&b.command);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(&b.command);
        c
    };
    cmd.no_window()
        .current_dir(&folder)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| bad(format!("could not start it: {e}")))?;
    let id = s.next.fetch_add(1, Ordering::Relaxed).to_string();
    let run = Arc::new(Mutex::new(AgentRun {
        pid: child.id(),
        ..Default::default()
    }));
    {
        let mut runs = s.runs.locked();
        // Forget ones that ended over an hour ago.
        runs.retain(|_, r| {
            r.locked()
                .ended
                .is_none_or(|t| t.elapsed() < std::time::Duration::from_secs(3600))
        });
        runs.insert(id.clone(), run.clone());
    }
    let pump = |r: Option<Box<dyn tokio::io::AsyncRead + Send + Unpin>>| {
        let run = run.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let Some(mut r) = r else { return };
            let mut buf = [0u8; 8192];
            while let Ok(n) = r.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut g = run.locked();
                g.out.push_str(&String::from_utf8_lossy(&buf[..n]));
                if g.out.len() > KEEP_BYTES {
                    let mut cut = g.out.len() - KEEP_BYTES;
                    while !g.out.is_char_boundary(cut) {
                        cut += 1;
                    }
                    g.out.drain(..cut);
                    g.start += cut;
                }
            }
        })
    };
    let out = pump(child.stdout.take().map(|x| Box::new(x) as _));
    let err = pump(child.stderr.take().map(|x| Box::new(x) as _));
    let limit =
        std::time::Duration::from_secs(b.minutes.clamp(1, forge_core::commands::MAX_MINUTES) * 60);
    tokio::spawn(async move {
        let waited = tokio::time::timeout(limit, child.wait()).await;
        let (code, timed_out) = match waited {
            Err(_) => {
                if let Some(pid) = child.id() {
                    forge_core::tools::kill_tree(pid);
                }
                let _ = child.kill().await;
                (None, true)
            }
            Ok(status) => (status.ok().and_then(|s| s.code()), false),
        };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let _ = out.await;
            let _ = err.await;
        })
        .await;
        let mut g = run.locked();
        g.done = true;
        g.exit_code = code;
        g.timed_out = timed_out;
        g.ended = Some(std::time::Instant::now());
    });
    Ok(Json(json!({ "id": id })))
}

#[derive(serde::Deserialize)]
struct From {
    #[serde(default)]
    from: usize,
}

/// What a command printed since `from`, and whether it ended.
async fn run_read(
    State(s): State<Arc<AgentState>>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
    Query(q): Query<From>,
) -> Result<Json<RemoteChunk>, Refused> {
    check(&s, &headers)?;
    commands_allowed(&s)?;
    let run = s.runs.locked().get(&id).cloned().ok_or((
        StatusCode::NOT_FOUND,
        Json(json!({"error": "no such command on this PC"})),
    ))?;
    let g = run.locked();
    let from = q.from.max(g.start);
    let mut at = (from - g.start).min(g.out.len());
    while !g.out.is_char_boundary(at) {
        at -= 1;
    }
    Ok(Json(RemoteChunk {
        text: g.out[at..].to_string(),
        next: g.start + g.out.len(),
        done: g.done,
        exit_code: g.exit_code,
        timed_out: g.timed_out,
    }))
}

/// Stop a command.
async fn run_stop(
    State(s): State<Arc<AgentState>>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
) -> Result<Json<Value>, Refused> {
    check(&s, &headers)?;
    commands_allowed(&s)?;
    let run = s.runs.locked().get(&id).cloned();
    let stopped = match run.and_then(|r| r.locked().pid) {
        Some(pid) => {
            forge_core::tools::kill_tree(pid);
            true
        }
        None => false,
    };
    Ok(Json(json!({ "stopped": stopped })))
}

/// Run the agent until Ctrl+C.
pub async fn serve_agent(data_dir: &Path, listen: &str, allow_commands: bool) -> Result<()> {
    let addr = crate::check_listen_address(listen)?;
    let app = agent_router_with(data_dir, allow_commands)?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("listening on {addr}"))?;
    println!("Forge agent is reporting this PC's GPU on http://{addr}");
    if allow_commands {
        println!("It also runs commands the main PC sends (tools, saved commands, runbook steps).");
    }
    println!("Share it with the main PC over Tailscale: `tailscale serve --bg --tcp 7172 tcp://localhost:7172`, or listen on this PC's 100.x address.");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
