//! Opening the Forge window: make sure the background service is running,
//! then show its page in an app window of Edge or Chrome (no tabs or
//! address bar), signed in with this PC's token.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use forge_core::ForgeConfig;

use crate::Paths;

/// The service's address, as the window reaches it.
pub fn base_url(cfg: &ForgeConfig) -> String {
    format!("http://{}", cfg.daemon.listen)
}

async fn healthy(base: &str) -> bool {
    let client = reqwest::Client::new();
    client
        .get(format!("{base}/api/health"))
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

/// How long a service that is running but not answering gets before Forge
/// takes it for stuck (it may be starting up, or busy for a moment).
const STUCK_AFTER: Duration = Duration::from_secs(20);

/// Start the background service if it is not running, and wait for it.
/// A service that is running but has stopped answering (stuck, as 0.64.0
/// could get while stepping aside) is ended first: it holds the port, so a
/// new one could not start, and Forge only said "did not start".
pub async fn ensure_service(paths: &Paths, cfg: &ForgeConfig) -> Result<()> {
    let base = base_url(cfg);
    if healthy(&base).await {
        return Ok(());
    }
    if let Some(pid) = forge_core::problems::marked_service_alive(&paths.data_dir) {
        let waited = std::time::Instant::now();
        while waited.elapsed() < STUCK_AFTER {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if healthy(&base).await {
                return Ok(());
            }
        }
        if forge_core::problems::marked_service_alive(&paths.data_dir) == Some(pid) {
            let ended = forge_core::problems::end_stuck_service(
                &paths.data_dir,
                pid,
                "was running but had not answered for 20 seconds",
            );
            if !ended {
                bail!(
                    "the background service is running but not answering, and Forge could not end it. \
                     End forged.exe in Task Manager (Details tab), then open Forge again. Its log is {}",
                    paths.data_dir.join("forged.log").display()
                );
            }
        }
    }
    let dir = forge_core::update::install_dir()?;
    forge_core::service::start_service(&dir, &paths.data_dir)?;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if healthy(&base).await {
            return Ok(());
        }
    }
    bail!(
        "the background service did not start. Its log is {}",
        paths.data_dir.join("forged.log").display()
    )
}

/// Ask the service to stop, stopping running tasks too (they run again next
/// time). Used before installing or removing Forge.
pub async fn stop_service(paths: &Paths, cfg: &ForgeConfig) -> Result<()> {
    let base = base_url(cfg);
    if !healthy(&base).await {
        return Ok(());
    }
    let token = crate::read_local_token(&paths.data_dir)
        .context("this PC's token is missing; stop the service from its window instead")?;
    reqwest::Client::new()
        .post(format!("{base}/api/shutdown"))
        .bearer_auth(token)
        .json(&serde_json::json!({"force": true}))
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        // Wait until it has finished too (its marker is gone), not only
        // stopped answering, so whatever comes next finds it fully stopped.
        if !healthy(&base).await && forge_core::problems::service_stopped(&paths.data_dir) {
            break;
        }
    }
    Ok(())
}

/// The browser profile folder the window opens with (`--user-data-dir`).
pub fn window_profile(paths: &Paths) -> PathBuf {
    paths.data_dir.join("window")
}

/// Edge first on Windows, as every Windows PC has it; then Chrome or Chromium.
fn app_browser(cfg: &ForgeConfig) -> Option<PathBuf> {
    if cfg!(windows) && cfg.browser.path.is_none() {
        for var in ["ProgramFiles(x86)", "ProgramFiles", "LocalAppData"] {
            if let Ok(base) = std::env::var(var) {
                let p = PathBuf::from(base).join(r"Microsoft\Edge\Application\msedge.exe");
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    forge_core::browser::find_browser(cfg.browser.path.as_deref())
}

/// Open the window, starting the service first if needed.
pub async fn open_window(paths: &Paths, cfg: &ForgeConfig) -> Result<()> {
    open_window_at(paths, cfg, "/").await
}

/// Open the window on one of its pages, e.g. `/tasks/12`.
pub async fn open_window_at(paths: &Paths, cfg: &ForgeConfig, page: &str) -> Result<()> {
    open_app_window(paths, cfg, page, (1280, 860)).await
}

/// Open the mini view: a small window of its own (the tray moves it to
/// its corner once it shows).
pub async fn open_mini(paths: &Paths, cfg: &ForgeConfig, size: (u32, u32)) -> Result<()> {
    open_app_window(paths, cfg, "/mini", size).await
}

async fn open_app_window(
    paths: &Paths,
    cfg: &ForgeConfig,
    page: &str,
    (width, height): (u32, u32),
) -> Result<()> {
    ensure_service(paths, cfg).await?;
    let token = crate::read_local_token(&paths.data_dir)
        .context("the service started but its token is missing; try again in a moment")?;
    let page: String = page
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_'))
        .collect();
    // The token goes after #, which browsers never send to a server.
    let url = if page.len() > 1 {
        format!("{}/#token={token}&go={page}", base_url(cfg))
    } else {
        format!("{}/#token={token}", base_url(cfg))
    };
    match app_browser(cfg) {
        Some(browser) => {
            // Forge's own browser profile, opened as a guest: Edge signs a
            // new normal profile into the Windows Microsoft account and starts
            // syncing, which the window has no use for. The token comes in
            // the address each time, so nothing needs to be kept.
            let profile = window_profile(paths);
            std::process::Command::new(browser)
                .arg(format!("--app={url}"))
                .arg(format!("--user-data-dir={}", profile.display()))
                .arg(format!("--window-size={width},{height}"))
                .args([
                    "--guest",
                    "--disable-sync",
                    "--no-first-run",
                    "--no-default-browser-check",
                ])
                .spawn()
                .context("opening the Forge window")?;
        }
        None => open_in_default_browser(&url)?,
    }
    Ok(())
}

/// Start the tray icon in the background (Windows only). A second copy
/// sees the first and quits, so this is safe to call every time.
pub fn start_tray() {
    if !cfg!(windows) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--tray").spawn();
    }
}

fn open_in_default_browser(url: &str) -> Result<()> {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.spawn().context(
        "no browser found to show the Forge window; install Edge or Chrome, or set [browser] path in forge.toml",
    )?;
    Ok(())
}
