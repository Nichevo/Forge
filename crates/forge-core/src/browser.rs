//! A headless Chromium that Forge drives itself.
//!
//! Forge uses its own browser profile folder, signed in to nothing, so a
//! page the model opens can never reach your accounts. Chrome, Edge or
//! Chromium all work.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};

/// Find a Chromium-based browser: the configured path, else the usual
/// install locations, else `PATH`.
pub fn find_browser(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured.filter(|p| !p.trim().is_empty()) {
        let p = PathBuf::from(p);
        return p.exists().then_some(p);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Ok(base) = std::env::var(var) {
                let base = PathBuf::from(base);
                candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
                candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
                candidates.push(base.join(r"Chromium\Application\chrome.exe"));
            }
        }
    } else {
        candidates.push(PathBuf::from("/opt/pw-browsers/chromium"));
        candidates.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
    }
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }
    let names = [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "chrome",
        "msedge",
    ];
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for n in names {
            for ext in ["", ".exe"] {
                let p = dir.join(format!("{n}{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn base_args(profile_dir: &Path) -> Vec<String> {
    vec![
        "--headless=new".into(),
        "--disable-gpu".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-extensions".into(),
        "--disable-sync".into(),
        "--no-sandbox".into(),
        format!("--user-data-dir={}", profile_dir.display()),
    ]
}

async fn run(browser: &Path, args: Vec<String>, timeout: Duration) -> Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new(browser);
    cmd.args(args).kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .context("the browser took too long")?
        .with_context(|| format!("starting {}", browser.display()))?;
    if !out.status.success() && out.stdout.is_empty() {
        bail!(
            "the browser failed: {}",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .last()
                .unwrap_or("")
        );
    }
    Ok(out.stdout)
}

/// Load a page, run its JavaScript, and return the resulting HTML.
pub async fn render_html(browser: &Path, profile_dir: &Path, url: &str) -> Result<String> {
    std::fs::create_dir_all(profile_dir)?;
    let mut args = base_args(profile_dir);
    args.push("--virtual-time-budget=5000".into());
    args.push("--dump-dom".into());
    args.push(url.into());
    let out = run(browser, args, Duration::from_secs(45)).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Save a PNG screenshot of a page or local HTML file.
pub async fn screenshot(
    browser: &Path,
    profile_dir: &Path,
    url: &str,
    out_file: &Path,
    width: u32,
    height: u32,
) -> Result<()> {
    std::fs::create_dir_all(profile_dir)?;
    if let Some(dir) = out_file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut args = base_args(profile_dir);
    args.push("--hide-scrollbars".into());
    args.push(format!("--window-size={width},{height}"));
    args.push(format!("--screenshot={}", out_file.display()));
    args.push(url.into());
    run(browser, args, Duration::from_secs(45)).await?;
    if !out_file.exists() {
        bail!("the browser did not write a screenshot");
    }
    Ok(())
}
