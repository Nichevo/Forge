//! Keeping memory in step between your PCs. Sync is off until you set
//! `[memory] sync_from` on one PC to the address of Forge on another, with
//! a memory key that PC made with `pc` access.
//!
//! Each side sends the facts the other lacks or has an older copy of; the
//! newer copy wins. Facts marked `local` (this PC only) never leave their
//! PC, and shared and private facts are the only ones sent. Deleting a
//! fact's file is not synced: archive it instead.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::json;

use crate::memory::{Memory, MemoryConfig, Reach, SyncFact, SyncResult};
use crate::secrets::Secrets;

#[derive(Deserialize)]
struct Listing {
    facts: Vec<SyncFact>,
}

#[derive(Deserialize)]
struct Taken {
    #[serde(default)]
    taken: Vec<String>,
    #[serde(default)]
    skipped: Vec<String>,
}

/// Whether sync is set up.
pub fn configured(cfg: &MemoryConfig) -> bool {
    cfg.sync_from
        .as_deref()
        .is_some_and(|u| !u.trim().is_empty())
}

/// Sync once with the PC in `[memory] sync_from`.
pub async fn sync(mem: &Memory, cfg: &MemoryConfig, secrets: &Secrets) -> Result<SyncResult> {
    let url = cfg
        .sync_from
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow!("sync is off: set sync_from under [memory]"))?;
    let key = cfg
        .sync_key
        .as_deref()
        .ok_or_else(|| anyhow!("set sync_key under [memory] to the memory key that PC made, such as \"secret:memory-sync\""))?;
    let key = secrets.resolve_reference(key)?;
    sync_with(mem, url, &key, secrets).await
}

/// Sync once with Forge at `url`, using `key`.
pub async fn sync_with(
    mem: &Memory,
    url: &str,
    key: &str,
    secrets: &Secrets,
) -> Result<SyncResult> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("sync_from should be an address such as https://main-pc.your-tailnet.ts.net");
    }
    let endpoint = format!("{}/memory/sync", url.trim_end_matches('/'));
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;
    let mem = mem.clone().reached_by(Reach::OwnPcs);
    let r = http
        .get(&endpoint)
        .bearer_auth(key)
        .send()
        .await
        .with_context(|| format!("reaching {url}"))?;
    if !r.status().is_success() {
        let code = r.status();
        let body = r.text().await.unwrap_or_default();
        bail!("{url} said {code}: {}", body.trim());
    }
    let theirs: Listing = r.json().await.context("reading the other PC's facts")?;
    let host = url
        .split_once("://")
        .map_or(url, |(_, r)| r)
        .trim_end_matches('/')
        .to_string();
    let (received, mut skipped) = mem.take_synced(&theirs.facts, &host, secrets)?;
    let send = mem.to_send(&theirs.facts)?;
    let mut sent = Vec::new();
    if !send.is_empty() {
        let r = http
            .post(&endpoint)
            .bearer_auth(key)
            .json(&json!({ "facts": send }))
            .send()
            .await
            .with_context(|| format!("sending facts to {url}"))?;
        if !r.status().is_success() {
            let code = r.status();
            let body = r.text().await.unwrap_or_default();
            bail!("{url} said {code}: {}", body.trim());
        }
        let t: Taken = r.json().await?;
        sent = t.taken;
        skipped.extend(t.skipped.into_iter().map(|s| format!("there: {s}")));
    }
    Ok(SyncResult {
        received,
        sent,
        skipped,
    })
}
