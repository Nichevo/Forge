//! `forge update`: install the latest release, stopping and restarting the
//! background service around it.

use std::time::Duration;

use anyhow::{bail, Context, Result};
use forge_core::backend::ForgeConfig;
use forge_core::config;
use forge_core::update::{self, is_newer, Updater, CURRENT_VERSION};
use serde_json::json;

use crate::commands::api;

pub async fn run(cfg: &ForgeConfig, check_only: bool, now: bool) -> Result<()> {
    let Some(repo) = cfg.update.source() else {
        bail!(
            "this copy of Forge does not know where its releases are. Add\n\n  [update]\n  repo = \"owner/name\"\n\nto forge.toml (see `forge where`), naming the GitHub repository to update from"
        );
    };
    let updater = Updater::new(&repo)?;
    println!("This is Forge {CURRENT_VERSION}. Looking for a newer release...");
    let release = updater.latest().await?;
    if !is_newer(&release.version, CURRENT_VERSION) {
        println!("Forge {CURRENT_VERSION} is up to date.");
        return Ok(());
    }
    println!("Forge {} is available: {}", release.version, release.page);
    let notes = release.notes.trim();
    if !notes.is_empty() {
        for line in notes.lines().take(20) {
            println!("  {line}");
        }
    }
    if check_only {
        println!("\nRun `forge update` to install it.");
        return Ok(());
    }

    let dir = update::install_dir()?;
    let downloads = config::data_dir()?.join("updates").join(&release.version);
    println!("Downloading {}...", update::asset_name());
    let zip = updater.download(&release, &downloads).await?;
    println!("Checksum matches.");

    // Stop the background service first, if it is running here.
    let service_was_running = api(cfg, reqwest::Method::GET, "/api/health", None)
        .await
        .is_ok();
    if service_was_running {
        println!("Stopping the background service...");
        api(
            cfg,
            reqwest::Method::POST,
            "/api/shutdown",
            Some(json!({ "force": now })),
        )
        .await
        .map_err(|e| {
            if now {
                e
            } else {
                e.context("not updating yet. Run `forge update --now` to stop running tasks; they run again after the update")
            }
        })?;
        wait_until_stopped(cfg).await;
    }

    let replaced = update::install(&zip, &dir)?;
    for f in &replaced {
        println!("Replaced {}", f.display());
    }
    let _ = std::fs::remove_dir_all(&downloads);
    println!("Forge is now {}.", release.version);

    if service_was_running {
        start_service(&dir)?;
        println!("The background service was restarted in the background (log: forged.log in the data folder).");
    }
    Ok(())
}

async fn wait_until_stopped(cfg: &ForgeConfig) {
    for _ in 0..60 {
        if api(cfg, reqwest::Method::GET, "/api/health", None)
            .await
            .is_err()
        {
            // Give the process a moment to exit and let go of its files.
            tokio::time::sleep(Duration::from_secs(1)).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    eprintln!("The background service is taking a while to stop; carrying on.");
}

/// Start the new `forged` without a console window, logging to the data folder.
fn start_service(dir: &std::path::Path) -> Result<()> {
    let [_, forged] = update::program_names();
    let log_path = config::data_dir()?.join("forged.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("opening {}", log_path.display()))?;
    let mut cmd = std::process::Command::new(dir.join(forged));
    cmd.stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .context("starting the updated background service; start it yourself with `forge serve`")?;
    Ok(())
}
