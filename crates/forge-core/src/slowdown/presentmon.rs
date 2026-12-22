//! PresentMon: Intel's free, open-source (MIT) frame timer, which Forge
//! uses to see stutters.
//!
//! Forge downloads the console program from its GitHub releases once, into
//! its data folder, and runs it only while you are at the PC. Windows lets
//! it read frame times without administrator rights when your account is in
//! the built-in **Performance Log Users** group, which Forge adds you to
//! once (Windows asks you to allow it); the change counts after you next
//! sign in.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context as _, Result};
use serde::{Deserialize, Serialize};

/// The releases Forge downloads from.
pub const RELEASES: &str = "https://api.github.com/repos/GameTechDev/PresentMon/releases/latest";
/// The project's page, for the window.
pub const HOME_PAGE: &str = "https://github.com/GameTechDev/PresentMon";
/// The Performance Log Users group's well-known id (its name changes with
/// Windows' language).
pub const GROUP_SID: &str = "S-1-5-32-559";
/// Windows' "high" integrity level: the program runs as administrator.
const ADMIN_SID: &str = "S-1-16-12288";
/// Forge's own trace session, so it never stops another program's.
pub const SESSION: &str = "ForgeFrames";

/// Where Forge keeps PresentMon.
pub fn exe(data_dir: &Path) -> PathBuf {
    data_dir
        .join("tools")
        .join("PresentMon")
        .join("PresentMon.exe")
}

/// The arguments Forge runs it with: every program's frames as CSV on
/// standard output, no console table, Forge's own session.
pub fn args() -> Vec<String> {
    [
        "--output_stdout",
        "--no_console_stats",
        "--session_name",
        SESSION,
        "--stop_existing_session",
        "--no_track_input",
        "--exclude",
        "dwm.exe",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Where watching frames stands, for the page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// `off`, `not_windows`, `missing`, `downloading`, `needs_permission`,
    /// `sign_in_again`, `away`, `watching`, `failed`.
    pub state: String,
    /// In plain words, with what to do.
    pub note: String,
    /// The version downloaded, where known.
    #[serde(default)]
    pub version: Option<String>,
}

impl Status {
    pub fn new(state: &str, note: impl Into<String>) -> Self {
        Self {
            state: state.into(),
            note: note.into(),
            version: None,
        }
    }
}

/// What PresentMon's error output means. `None` when it isn't one Forge
/// knows.
pub fn read_error(text: &str) -> Option<Status> {
    let t = text.to_ascii_lowercase();
    if t.contains("access denied") || t.contains("access is denied") {
        return Some(Status::new(
            "needs_permission",
            "Windows didn't let PresentMon read frame times: your account needs to be in the Performance Log Users group. Press Allow once, then sign out of Windows and back in.",
        ));
    }
    if t.contains("too many sessions") || t.contains("no system resources") {
        return Some(Status::new(
            "failed",
            "Windows has too many trace sessions open. Close other monitoring tools (or restart the PC) and Forge tries again.",
        ));
    }
    None
}

/// Whether this Windows sign-in may read frame times now: it is in the
/// group, or Forge runs as administrator. From `whoami /groups /fo csv`.
pub fn may_trace(whoami_groups: &str) -> bool {
    whoami_groups.contains(GROUP_SID) || whoami_groups.contains(ADMIN_SID)
}

/// The PowerShell that adds `user` (as `DOMAIN\name`) to the group, run as
/// administrator. Encoded for `-EncodedCommand` so no quoting can break.
pub fn add_to_group_command(user: &str) -> String {
    let user = user.replace('\'', "''");
    let script = format!(
        "Add-LocalGroupMember -SID '{GROUP_SID}' -Member '{user}' -ErrorAction SilentlyContinue; exit 0"
    );
    encode_ps(&script)
}

/// Base64 of the UTF-16LE text, as PowerShell's `-EncodedCommand` wants.
pub fn encode_ps(script: &str) -> String {
    use base64::Engine as _;
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The console program's download in a GitHub release: its name and
/// address, and the version.
pub fn pick_asset(release: &serde_json::Value) -> Option<(String, String, String)> {
    let version = release["tag_name"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches('v')
        .to_string();
    release["assets"].as_array()?.iter().find_map(|a| {
        let name = a["name"].as_str()?;
        let lower = name.to_ascii_lowercase();
        let console = lower.starts_with("presentmon-")
            && lower.ends_with("-x64.exe")
            && !lower.contains("arm");
        console.then(|| {
            (
                name.to_string(),
                a["browser_download_url"].as_str().unwrap_or("").to_string(),
                version.clone(),
            )
        })
    })
}

/// Download the newest console program into the data folder. Returns the
/// version.
pub async fn download(data_dir: &Path) -> Result<String> {
    let http = reqwest::Client::builder()
        .user_agent("Forge")
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let release: serde_json::Value = http
        .get(RELEASES)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("couldn't reach GitHub for PresentMon's releases")?
        .error_for_status()
        .context("GitHub turned down the request for PresentMon's releases")?
        .json()
        .await?;
    let Some((name, url, version)) = pick_asset(&release) else {
        bail!("PresentMon's newest release has no console program for 64-bit Windows; download it from {HOME_PAGE} and put it at {}", exe(data_dir).display());
    };
    if !url.starts_with("https://github.com/") {
        bail!("PresentMon's download {name} isn't on github.com");
    }
    let bytes = http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("couldn't download {name}"))?
        .error_for_status()?
        .bytes()
        .await?;
    if bytes.len() < 100_000 || !bytes.starts_with(b"MZ") {
        bail!("{name} didn't download as a Windows program; try again");
    }
    let path = exe(data_dir);
    std::fs::create_dir_all(path.parent().expect("has a folder"))?;
    let part = path.with_extension("part");
    std::fs::write(&part, &bytes)?;
    std::fs::rename(&part, &path)?;
    std::fs::write(path.with_file_name("version.txt"), &version)?;
    Ok(version)
}

/// The version Forge downloaded, where it noted one.
pub fn version(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(exe(data_dir).with_file_name("version.txt"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_console_program_from_a_release() {
        let r = serde_json::json!({
            "tag_name": "v2.3.1",
            "assets": [
                {"name": "PresentMon-2.3.1-arm64.exe", "browser_download_url": "https://github.com/a"},
                {"name": "PresentMon-2.3.1-x64.msi", "browser_download_url": "https://github.com/b"},
                {"name": "PresentMon-2.3.1-x64.exe", "browser_download_url": "https://github.com/c"}
            ]
        });
        assert_eq!(
            pick_asset(&r),
            Some((
                "PresentMon-2.3.1-x64.exe".into(),
                "https://github.com/c".into(),
                "2.3.1".into()
            ))
        );
        assert_eq!(pick_asset(&serde_json::json!({"assets": []})), None);
    }

    #[test]
    fn knows_when_windows_says_no() {
        assert_eq!(
            read_error("error: failed to start trace session (access denied).")
                .unwrap()
                .state,
            "needs_permission"
        );
        assert!(read_error("all good").is_none());
        assert!(may_trace(
            "\"BUILTIN\\Performance Log Users\",\"Alias\",\"S-1-5-32-559\""
        ));
        assert!(!may_trace("\"BUILTIN\\Users\",\"Alias\",\"S-1-5-32-545\""));
    }

    #[test]
    fn the_group_command_is_encoded_for_powershell() {
        let c = add_to_group_command("PC\\o'neil");
        use base64::Engine as _;
        let raw = base64::engine::general_purpose::STANDARD.decode(c).unwrap();
        let u16s: Vec<u16> = raw
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let text = String::from_utf16(&u16s).unwrap();
        assert!(
            text.contains("-SID 'S-1-5-32-559' -Member 'PC\\o''neil'"),
            "{text}"
        );
    }
}
