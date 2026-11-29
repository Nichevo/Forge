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
