//! Talking to `forge agent` on another PC, which reports that PC's GPU so
//! the queue and `forge status` know its free VRAM.

use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::backend::BackendConfig;
use crate::monitor::GpuSnapshot;
use crate::secrets::Secrets;

/// What an agent reports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentReport {
    pub host: String,
    pub version: String,
    pub gpus: Vec<GpuSnapshot>,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
}

impl AgentReport {
    /// Free VRAM on the emptiest GPU.
    pub fn free_vram_mb(&self) -> Option<u64> {
        self.gpus
            .iter()
            .map(|g| g.vram_total_mb.saturating_sub(g.vram_used_mb))
            .max()
    }
}

/// Ask a backend's agent for its GPU readings. `None` if it has no agent.
pub async fn report(cfg: &BackendConfig, secrets: &Secrets) -> Result<Option<AgentReport>> {
    let Some(url) = cfg.agent_url.as_deref() else {
        return Ok(None);
    };
    let token = match cfg.agent_token.as_deref() {
        Some(r) => secrets
            .resolve_reference(r)
            .with_context(|| format!("looking up {r} for {}'s agent", cfg.name))?,
        None => bail!("backend '{}' has agent_url but no agent_token", cfg.name),
    };
    let resp = reqwest::Client::new()
        .get(format!("{}/gpu", url.trim_end_matches('/')))
        .bearer_auth(token)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .with_context(|| format!("could not reach the agent on {} at {url}", cfg.name))?;
    if !resp.status().is_success() {
        bail!("the agent on {} answered {}", cfg.name, resp.status());
    }
    Ok(Some(resp.json().await?))
}

// ---------- commands on the other PC ----------
//
// An agent started with `forge agent --allow-commands` also runs commands
// it is sent (a tool, a saved command, a runbook step), so they run on that
// PC with its GPU, and shows nothing there: their output comes back here,
// to the Terminal panel.

/// A command's output on the other PC from `from` on.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemoteChunk {
    pub text: String,
    /// Where to read from next time.
    pub next: usize,
    pub done: bool,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub timed_out: bool,
}

/// What the main PC sends to start one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteStart {
    pub command: String,
    /// A folder on that PC; empty for its home folder.
    #[serde(default)]
    pub folder: String,
    #[serde(default = "ten")]
    pub minutes: u64,
}

fn ten() -> u64 {
    10
}

/// The agent's address and token, for a backend that has one.
pub fn reach(cfg: &BackendConfig, secrets: &Secrets) -> Result<(String, String)> {
    let Some(url) = cfg.agent_url.as_deref() else {
        bail!("{} has no forge agent (agent_url in forge.toml)", cfg.name);
    };
    let token = match cfg.agent_token.as_deref() {
        Some(r) => secrets
            .resolve_reference(r)
            .with_context(|| format!("looking up {r} for {}'s agent", cfg.name))?,
        None => bail!("backend '{}' has agent_url but no agent_token", cfg.name),
    };
    Ok((url.trim_end_matches('/').to_string(), token))
}

async fn answer<T: serde::de::DeserializeOwned>(
    resp: reqwest::Result<reqwest::Response>,
    pc: &str,
) -> Result<T> {
    let resp =
        resp.with_context(|| format!("could not reach the agent on {pc}: is it running?"))?;
    let status = resp.status();
    if !status.is_success() {
        let v: serde_json::Value = resp.json().await.unwrap_or_default();
        bail!(
            "the agent on {pc}: {}",
            v["error"].as_str().unwrap_or(status.as_str())
        );
    }
    Ok(resp.json().await?)
}

/// Start a command on the other PC; its number there.
pub async fn start_remote(
    cfg: &BackendConfig,
    secrets: &Secrets,
    start: &RemoteStart,
) -> Result<String> {
    let (url, token) = reach(cfg, secrets)?;
    let r = reqwest::Client::new()
        .post(format!("{url}/run"))
        .bearer_auth(token)
        .json(start)
        .timeout(Duration::from_secs(15))
        .send()
        .await;
    let v: serde_json::Value = answer(r, &cfg.name).await?;
    v["id"]
        .as_str()
        .map(str::to_string)
        .context("the agent did not say which command it started")
}

/// Read what a command on the other PC printed since `from`.
pub async fn read_remote(
    cfg: &BackendConfig,
    secrets: &Secrets,
    id: &str,
    from: usize,
) -> Result<RemoteChunk> {
    let (url, token) = reach(cfg, secrets)?;
    let r = reqwest::Client::new()
        .get(format!("{url}/run/{id}?from={from}"))
        .bearer_auth(token)
        .timeout(Duration::from_secs(15))
        .send()
        .await;
    answer(r, &cfg.name).await
}

/// Stop a command on the other PC.
pub async fn stop_remote(cfg: &BackendConfig, secrets: &Secrets, id: &str) -> Result<()> {
    let (url, token) = reach(cfg, secrets)?;
    let r = reqwest::Client::new()
        .post(format!("{url}/run/{id}/stop"))
        .bearer_auth(token)
        .timeout(Duration::from_secs(15))
        .send()
        .await;
    let _: serde_json::Value = answer(r, &cfg.name).await?;
    Ok(())
}

/// Run a command on the other PC and show it in the Terminal panel here,
/// like `commands::run_shown`: its exit code, output and whether it ran
/// out of time.
pub async fn run_remote_shown(
    cfg: &BackendConfig,
    secrets: std::sync::Arc<Secrets>,
    start: RemoteStart,
    source: &str,
) -> Result<(Option<i32>, String, bool)> {
    let (_, handle) = start_remote_shown(cfg, secrets, start, source).await?;
    Ok(handle.await?)
}

/// What a command shown from another PC came to: exit code, output, and
/// whether it ran out of time.
pub type RemoteResult = (Option<i32>, String, bool);

/// Start a command on the other PC and show it in the Terminal panel here:
/// its session number at once, and its result when it ends.
pub async fn start_remote_shown(
    cfg: &BackendConfig,
    secrets: std::sync::Arc<Secrets>,
    start: RemoteStart,
    source: &str,
) -> Result<(u64, tokio::task::JoinHandle<RemoteResult>)> {
    let id = start_remote(cfg, &secrets, &start).await?;
    let place = if start.folder.is_empty() {
        cfg.name.clone()
    } else {
        format!("{}: {}", cfg.name, start.folder)
    };
    let session = crate::live::open(
        crate::live::New {
            kind: crate::live::Kind::Background,
            task_id: None,
            epic_id: None,
            background: None,
            title: start.command.clone(),
            place,
            contained: false,
        },
        None,
    );
    crate::live::set_source(session, source);
    {
        let cfg = cfg.clone();
        let secrets = secrets.clone();
        let id = id.clone();
        let handle = tokio::runtime::Handle::current();
        crate::live::set_stop(
            session,
            Box::new(move || {
                let (cfg, secrets, id) = (cfg.clone(), secrets.clone(), id.clone());
                handle.spawn(async move {
                    let _ = stop_remote(&cfg, &secrets, &id).await;
                });
            }),
        );
    }
    let cfg = cfg.clone();
    let handle =
        tokio::spawn(async move { follow(&cfg, &secrets, &id, session, start.minutes).await });
    Ok((session, handle))
}

/// Copy a command's output from the other PC into its session until it ends.
async fn follow(
    cfg: &BackendConfig,
    secrets: &Secrets,
    id: &str,
    session: u64,
    minutes: u64,
) -> RemoteResult {
    let mut text = String::new();
    let mut from = 0;
    let mut misses = 0;
    let ends = std::time::Instant::now()
        + Duration::from_secs(minutes.clamp(1, crate::commands::MAX_MINUTES) * 60 + 60);
    let last = loop {
        match read_remote(cfg, secrets, id, from).await {
            Ok(c) => {
                misses = 0;
                if !c.text.is_empty() {
                    crate::live::append(session, c.text.as_bytes());
                    if text.len() < 4 * 1024 * 1024 {
                        text.push_str(&c.text);
                    }
                }
                from = c.next;
                if c.done {
                    break c;
                }
            }
            Err(e) => {
                misses += 1;
                if misses >= 20 {
                    let note = format!("\nLost touch with {}: {e:#}\n", cfg.name);
                    crate::live::append(session, note.as_bytes());
                    text.push_str(&note);
                    break RemoteChunk::default();
                }
            }
        }
        if std::time::Instant::now() > ends {
            let _ = stop_remote(cfg, secrets, id).await;
            break RemoteChunk {
                timed_out: true,
                ..Default::default()
            };
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    crate::live::end(session, last.exit_code);
    if last.timed_out {
        text.push_str(&format!("\nStopped after {minutes} minutes."));
    }
    (
        last.exit_code,
        crate::tools::truncate_middle(&text, 20_000),
        last.timed_out,
    )
}
