//! Starting Forge's programs in the background, without a console window.

use std::path::Path;

use anyhow::{Context, Result};

/// Start `exe` with `args`, detached and with no window, sending its output
/// to `log` (appended).
pub fn spawn_hidden(exe: &Path, args: &[&str], log: &Path) -> Result<()> {
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("opening {}", log.display()))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .with_context(|| format!("starting {}", exe.display()))?;
    Ok(())
}

/// Start the background service (`forged`, next to this program) with its
/// log in the data folder.
pub fn start_service(install_dir: &Path, data_dir: &Path) -> Result<()> {
    let [_, forged, _] = crate::update::program_names();
    spawn_hidden(&install_dir.join(forged), &[], &data_dir.join("forged.log"))
        .context("starting the background service; start it yourself with `forge serve`")
}
