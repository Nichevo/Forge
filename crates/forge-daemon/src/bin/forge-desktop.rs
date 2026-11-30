//! `forge-desktop`: the Forge window, for the Start menu and desktop icon.
//! It starts the background service if needed and opens the window.
//!
//!   forge-desktop               open the window
//!   forge-desktop --background  only start the service and the tray icon
//!                               (used at sign-in)
//!   forge-desktop --tray        the tray icon (Windows)
//!   forge-desktop --stop        stop the service (used by the installer)

// No console window on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::Result;
use forge_core::ForgeConfig;
use forge_daemon::{desktop, Paths};

#[tokio::main]
async fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let result: Result<()> = async {
        let paths = Paths::from_env()?;
        std::fs::create_dir_all(&paths.data_dir)?;
        let cfg = ForgeConfig::load(&paths.config)?;
        match arg.as_str() {
            "--background" => {
                desktop::ensure_service(&paths, &cfg).await?;
                desktop::start_tray();
                Ok(())
            }
            "--stop" => {
                #[cfg(windows)]
                forge_daemon::tray::close_running();
                desktop::stop_service(&paths, &cfg).await
            }
            "--tray" => tray(paths, cfg).await,
            _ => {
                desktop::open_window(&paths, &cfg).await?;
                desktop::start_tray();
                Ok(())
            }
        }
    }
    .await;
    if let Err(e) = result {
        show_error(&format!("{e:#}"));
        std::process::exit(1);
    }
}

#[cfg(windows)]
async fn tray(paths: Paths, cfg: ForgeConfig) -> Result<()> {
    desktop::ensure_service(&paths, &cfg).await?;
    // The icon's message loop blocks, so it gets a thread of its own.
    tokio::task::spawn_blocking(move || forge_daemon::tray::run(paths, cfg)).await?
}

#[cfg(not(windows))]
async fn tray(_paths: Paths, _cfg: ForgeConfig) -> Result<()> {
    anyhow::bail!("the tray icon is for Windows; on this PC the window shows notifications")
}

#[cfg(windows)]
fn show_error(msg: &str) {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let text = wide(&format!("Forge could not start:\n\n{msg}"));
    let caption = wide("Forge");
    const MB_ICONERROR: u32 = 0x10;
    // SAFETY: both strings are NUL-terminated UTF-16 and live for the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_error(msg: &str) {
    eprintln!("Forge could not start: {msg}");
}
