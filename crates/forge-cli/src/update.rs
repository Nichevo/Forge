//! `forge update`: install the latest release, stopping and restarting the
//! background service around it. It records how it is going in
//! `update-status.json`, so the window that started it can follow along
//! while the service is down.

use std::time::Duration;

use anyhow::Result;
use forge_core::backend::ForgeConfig;
use forge_core::config;
use forge_core::update::{self, is_newer, Stage, CURRENT_VERSION};
use serde_json::json;

use crate::commands::api;

pub async fn run(cfg: &ForgeConfig, check_only: bool, now: bool) -> Result<()> {
    if check_only {
        return install(cfg, true, now, &mut |_, _, _| {}).await;
    }
    let data = config::data_dir()?;
    let mut to: Option<String> = None;
    let mut report = |stage: Stage, version: Option<&str>, message: &str| {
        if let Some(v) = version {
            to = Some(v.to_string());
        }
        update::write_progress(&data, stage, to.as_deref(), message);
    };
    report(Stage::Checking, None, "Looking for a newer release");
    let result = install(cfg, false, now, &mut report).await;
    if let Err(e) = &result {
        report(Stage::Failed, None, &format!("{e:#}"));
    }
    result
}

type Report<'a> = dyn FnMut(Stage, Option<&str>, &str) + 'a;

async fn install(
    cfg: &ForgeConfig,
    check_only: bool,
    now: bool,
    report: &mut Report<'_>,
) -> Result<()> {
    let updater = cfg.update.updater()?;
    println!("This is Forge {CURRENT_VERSION}. Looking for a newer release...");
    let release = updater.latest().await?;
    if !is_newer(&release.version, CURRENT_VERSION) {
        println!("Forge {CURRENT_VERSION} is up to date.");
        report(
            Stage::UpToDate,
            Some(CURRENT_VERSION),
            &format!("Forge {CURRENT_VERSION} is the newest version"),
        );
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
    report(
        Stage::Downloading,
        Some(&release.version),
        &format!("Downloading Forge {}", release.version),
    );
    let zip = updater.download(&release, &downloads).await?;
    println!("Checksum matches.");

    // Stop the background service first, if it is running here.
    let service_was_running = api(cfg, reqwest::Method::GET, "/api/health", None)
        .await
        .is_ok();
    if service_was_running {
        println!("Stopping the background service...");
        report(Stage::Stopping, None, "Stopping the background service");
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

    // The window and tray run from the same folder; stop them so their
    // files can be swapped, and bring the tray back afterwards.
    report(Stage::Installing, None, "Swapping in the new programs");
    let tray_was_running = update::stop_desktop(&dir);
    let installed = update::install(&zip, &dir);
    // The tray starts the service when it finds none, so the service starts
    // first: two copies starting together left a false "did not shut down
    // cleanly" warning.
    let bring_back_tray = || {
        if tray_was_running {
            let [_, _, desktop] = update::program_names();
            let _ = std::process::Command::new(dir.join(desktop))
                .arg("--tray")
                .spawn();
        }
    };
    let replaced = match installed {
        Ok(r) => r,
        Err(e) => {
            // Leave things running as they were, on the old version.
            if service_was_running {
                let _ = forge_core::service::start_service(&dir, &config::data_dir()?);
                wait_until_started(cfg).await;
            }
            bring_back_tray();
            return Err(e);
        }
    };
    for f in &replaced {
        println!("Replaced {}", f.display());
    }
    let _ = std::fs::remove_dir_all(&downloads);
    println!("Forge is now {}.", release.version);

    if service_was_running {
        report(Stage::Restarting, None, "Starting Forge again");
        forge_core::service::start_service(&dir, &config::data_dir()?)?;
        wait_until_started(cfg).await;
        println!("The background service was restarted in the background (log: forged.log in the data folder).");
    }
    bring_back_tray();
    report(
        Stage::Done,
        None,
        &format!("Forge is now {}", release.version),
    );
    Ok(())
}

/// Wait (up to 20 s) for the new service to answer, so the tray icon
/// started after it finds it running and does not start a second copy.
async fn wait_until_started(cfg: &ForgeConfig) {
    for _ in 0..40 {
        if api(cfg, reqwest::Method::GET, "/api/health", None)
            .await
            .is_ok()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn wait_until_stopped(cfg: &ForgeConfig) {
    let data = config::data_dir().ok();
    let mut answering = true;
    for _ in 0..60 {
        if answering
            && api(cfg, reqwest::Method::GET, "/api/health", None)
                .await
                .is_err()
        {
            answering = false;
        }
        // It stops answering first, then finishes up and removes its
        // marker. Starting the new service before then made it report the
        // old one as not shut down cleanly.
        if !answering
            && data
                .as_deref()
                .map_or(true, forge_core::problems::service_stopped)
        {
            // Give the process a moment to exit and let go of its files.
            tokio::time::sleep(Duration::from_secs(1)).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    eprintln!("The background service is taking a while to stop; carrying on.");
}
