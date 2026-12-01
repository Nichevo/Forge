//! Updating Forge from its GitHub releases.
//!
//! Each release carries one zip per platform (`forge-windows-x86_64.zip`,
//! `forge-linux-x86_64.zip`) with `forge` and `forged` inside, and a
//! `SHA256SUMS` file. `forge update` finds the latest release, downloads the
//! zip for this PC, checks it against `SHA256SUMS`, and swaps the programs in
//! place. A running program cannot be overwritten on Windows, but it can be
//! renamed, so the old files are moved aside as `*.old` and removed the next
//! time Forge starts.
//!
//! Which repository to look in comes from `[update] repo` in `forge.toml`,
//! or else from the `FORGE_UPDATE_REPO` value baked in when the release was
//! built, so the source code does not name an account.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The repository releases were built from, if the build set it.
pub const BUILT_REPO: Option<&str> = option_env!("FORGE_UPDATE_REPO");

/// This build's version.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const GITHUB_API: &str = "https://api.github.com";

/// Update settings (`[update]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UpdateConfig {
    /// Let the background service check once a day and tell you when a new
    /// version is out. It never installs anything by itself.
    pub check: bool,
    /// GitHub repository to take releases from, as `owner/name`. Defaults to
    /// the one this copy of Forge was built from.
    pub repo: Option<String>,
    /// The GitHub API address. Leave it unset; tests point it at a fake.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            check: true,
            repo: None,
            api: None,
        }
    }
}

impl UpdateConfig {
    /// The repository to look in, if known.
    pub fn source(&self) -> Option<String> {
        self.repo
            .clone()
            .or_else(|| BUILT_REPO.map(str::to_string))
            .filter(|r| valid_repo(r))
    }

    /// Something to look for releases with, or why there is none.
    pub fn updater(&self) -> Result<Updater> {
        let Some(repo) = self.source() else {
            bail!(
                "this copy of Forge does not know where its releases are. Add\n\n  [update]\n  repo = \"owner/name\"\n\nto forge.toml (see `forge where`), naming the GitHub repository to update from"
            );
        };
        Updater::with_api(&repo, self.api.as_deref().unwrap_or(GITHUB_API))
    }
}

/// What a look at the latest release found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Found {
    /// This is the newest version.
    UpToDate,
    /// A newer version is ready to install.
    Available,
    /// A newer version was just published; its downloads are still building.
    StillBuilding,
}

impl Release {
    /// Whether this release is newer than the running Forge and can be
    /// installed yet.
    pub fn found(&self) -> Found {
        if !is_newer(&self.version, CURRENT_VERSION) {
            Found::UpToDate
        } else if self.assets.iter().any(|a| a.name == asset_name()) {
            Found::Available
        } else {
            Found::StillBuilding
        }
    }
}

/// How an update is going, written by `forge update` to
/// `update-status.json` in the data folder so the window can follow it
/// while the service restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub stage: Stage,
    /// The version being replaced.
    pub from: String,
    /// The version being installed, once known.
    #[serde(default)]
    pub to: Option<String>,
    /// What is happening, or what went wrong and what to do next.
    pub message: String,
    pub at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Starting,
    Checking,
    Downloading,
    Stopping,
    Installing,
    Restarting,
    Done,
    UpToDate,
    Failed,
}

impl Stage {
    /// Whether the update has finished, one way or another.
    pub fn finished(self) -> bool {
        matches!(self, Stage::Done | Stage::UpToDate | Stage::Failed)
    }
}

/// Where `forge update` records how it is going.
pub fn progress_path(data_dir: &Path) -> PathBuf {
    data_dir.join("update-status.json")
}

/// Record how the update is going. Best effort: an update never fails
/// because its progress could not be written.
pub fn write_progress(data_dir: &Path, stage: Stage, to: Option<&str>, message: &str) {
    let p = Progress {
        stage,
        from: CURRENT_VERSION.to_string(),
        to: to.map(str::to_string),
        message: message.to_string(),
        at: chrono::Utc::now(),
    };
    if let Ok(text) = serde_json::to_string_pretty(&p) {
        let path = progress_path(data_dir);
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// The last recorded progress, if any.
pub fn read_progress(data_dir: &Path) -> Option<Progress> {
    let text = std::fs::read_to_string(progress_path(data_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

fn valid_repo(r: &str) -> bool {
    let mut parts = r.split('/');
    let ok = |p: Option<&str>| {
        p.is_some_and(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        })
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

/// A published release.
#[derive(Debug, Clone, Serialize)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub page: String,
    pub published_at: Option<String>,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Talks to GitHub releases. `api` is the API address, which tests replace.
#[derive(Debug, Clone)]
pub struct Updater {
    http: reqwest::Client,
    api: String,
    repo: String,
}

impl Updater {
    pub fn new(repo: &str) -> Result<Self> {
        Self::with_api(repo, GITHUB_API)
    }

    pub fn with_api(repo: &str, api: &str) -> Result<Self> {
        if !valid_repo(repo) {
            bail!("'{repo}' is not a GitHub repository like owner/name");
        }
        let http = reqwest::Client::builder()
            .user_agent(concat!("forge-updater/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(300))
            .build()?;
        Ok(Self {
            http,
            api: api.trim_end_matches('/').to_string(),
            repo: repo.to_string(),
        })
    }

    /// The newest published (not draft, not pre-release) release.
    pub async fn latest(&self) -> Result<Release> {
        let url = format!("{}/repos/{}/releases/latest", self.api, self.repo);
        let resp = self
            .http
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .context("could not reach GitHub to look for updates")?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            bail!("{} has no releases yet", self.repo);
        }
        if !resp.status().is_success() {
            bail!("GitHub answered {} when asked for releases", resp.status());
        }
        let r: GhRelease = resp.json().await.context("reading the release list")?;
        if r.draft || r.prerelease {
            bail!("the latest release of {} is not published yet", self.repo);
        }
        let version = r.tag_name.trim_start_matches('v').to_string();
        parse_version(&version)
            .with_context(|| format!("release tag '{}' is not a version", r.tag_name))?;
        Ok(Release {
            version,
            tag: r.tag_name,
            notes: r.body.unwrap_or_default(),
            page: r.html_url,
            published_at: r.published_at,
            assets: r
                .assets
                .into_iter()
                .map(|a| Asset {
                    name: a.name,
                    url: a.browser_download_url,
                    size: a.size,
                })
                .collect(),
        })
    }

    /// Download this platform's zip into `dir` and check it against the
    /// release's `SHA256SUMS`. Returns the zip's path.
    pub async fn download(&self, release: &Release, dir: &Path) -> Result<PathBuf> {
        let want = asset_name();
        let zip = release
            .assets
            .iter()
            .find(|a| a.name == want)
            .ok_or_else(|| anyhow!("{}", missing_build(release, want, chrono::Utc::now())))?;
        let sums = release
            .assets
            .iter()
            .find(|a| a.name == "SHA256SUMS")
            .ok_or_else(|| anyhow!("release {} has no SHA256SUMS file", release.version))?;
        let sums_text = self.get(&sums.url).await?;
        let sums_text = String::from_utf8(sums_text).context("SHA256SUMS is not text")?;
        let expected = checksum_for(&sums_text, want)
            .ok_or_else(|| anyhow!("SHA256SUMS does not list {want}"))?;
        let bytes = self.get(&zip.url).await?;
        let actual = hex(&Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(&expected) {
            bail!("the download of {want} is damaged or was changed (checksum does not match); nothing was installed");
        }
        std::fs::create_dir_all(dir)?;
        let path = dir.join(want);
        std::fs::write(&path, &bytes).with_context(|| format!("saving {}", path.display()))?;
        Ok(path)
    }

    async fn get(&self, url: &str) -> Result<Vec<u8>> {
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .with_context(|| format!("downloading {url}"))?;
        if !resp.status().is_success() {
            bail!("downloading {url}: {}", resp.status());
        }
        Ok(resp.bytes().await?.to_vec())
    }
}

/// The zip name for this platform, e.g. `forge-windows-x86_64.zip`.
pub fn asset_name() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "forge-windows-x86_64.zip",
        ("windows", "aarch64") => "forge-windows-aarch64.zip",
        ("linux", "x86_64") => "forge-linux-x86_64.zip",
        ("linux", "aarch64") => "forge-linux-aarch64.zip",
        ("macos", "aarch64") => "forge-macos-aarch64.zip",
        ("macos", _) => "forge-macos-x86_64.zip",
        _ => "forge-unknown.zip",
    }
}

fn parse_version(v: &str) -> Result<(u64, u64, u64)> {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let mut it = core.split('.').map(str::parse::<u64>);
    let mut next = || -> Result<u64> { Ok(it.next().unwrap_or(Ok(0))?) };
    let out = (next()?, next()?, next()?);
    if core.is_empty() {
        bail!("empty version");
    }
    Ok(out)
}

/// True if `candidate` is a newer version than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

/// The checksum a `SHA256SUMS` file gives for `name` (`<hex>  <name>` lines).
pub fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut parts = l.split_whitespace();
        let hash = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The programs a release replaces, with this platform's file names: the
/// CLI, the background service and the desktop window.
pub fn program_names() -> [String; 3] {
    let ext = std::env::consts::EXE_SUFFIX;
    [
        format!("forge{ext}"),
        format!("forged{ext}"),
        format!("forge-desktop{ext}"),
    ]
}

/// Programs a release may leave out (older releases had no window).
fn optional(name: &str) -> bool {
    name.starts_with("forge-desktop")
}

/// The folder the running program lives in, where updates are installed.
pub fn install_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("finding where Forge is installed")?;
    let exe = exe.canonicalize().unwrap_or(exe);
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("could not tell which folder Forge is in"))
}

/// Forge's window and tray programs running from `dir` (including a copy
/// left from an earlier update as `forge-desktop.exe.old…`). Their files
/// cannot always be moved while they run, so `forge update` stops them
/// first and starts the tray again after. Returns whether the tray icon was
/// among them.
pub fn stop_desktop(dir: &Path) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let dir = canon(dir);
    let mut sys = System::new();
    let kind = ProcessRefreshKind::new()
        .with_exe(UpdateKind::Always)
        .with_cmd(UpdateKind::Always);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    let me = sysinfo::get_current_pid().ok();
    let mut tray = false;
    let mut stopped = Vec::new();
    for (pid, p) in sys.processes() {
        if Some(*pid) == me {
            continue;
        }
        let name = p.name().to_string_lossy().to_ascii_lowercase();
        if !name.starts_with("forge-desktop") {
            continue;
        }
        let here = p
            .exe()
            .and_then(Path::parent)
            .map(|d| canon(d) == dir)
            .unwrap_or(false);
        if !here {
            continue;
        }
        tray |= p.cmd().iter().any(|a| a.to_string_lossy() == "--tray");
        if p.kill() {
            stopped.push(*pid);
        }
    }
    // Wait for them to exit and let go of their files.
    for _ in 0..50 {
        if stopped.is_empty() {
            break;
        }
        sys.refresh_processes(ProcessesToUpdate::Some(&stopped), true);
        stopped.retain(|pid| sys.process(*pid).is_some());
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    tray
}

/// Rename with a few retries: on Windows a virus scanner or a program that
/// just exited can hold a file for a moment.
fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for i in 0..10 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(std::time::Duration::from_millis(100 * (i + 1)));
    }
    Err(last.expect("tried at least once"))
}

/// Where the old copy of `target` goes: `<name>.old`, or, when an earlier
/// `.old` is still in use and cannot be removed, `<name>.old-<n>`. Leftover
/// copies are removed when they can be.
fn free_old_path(target: &Path) -> PathBuf {
    let base = old_path(target);
    if let (Some(dir), Some(name)) = (target.parent(), base.file_name()) {
        let prefix = name.to_string_lossy().to_string();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n == prefix || n.starts_with(&format!("{prefix}-")) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    if !base.exists() {
        return base;
    }
    let mut n = 1;
    loop {
        let p = PathBuf::from(format!("{}-{n}", base.display()));
        if !p.exists() {
            return p;
        }
        n += 1;
    }
}

/// Install the programs from `zip` into `dir`. Each old file is renamed to
/// `<name>.old` first, so this works while they are running; if anything
/// fails, the old files are put back. Returns the files replaced.
pub fn install(zip: &Path, dir: &Path) -> Result<Vec<PathBuf>> {
    let file = std::fs::File::open(zip).with_context(|| format!("opening {}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("the update is not a valid zip file")?;
    let names = program_names();

    // Unpack everything first, next to the targets, so the swap is quick.
    let mut staged = Vec::new();
    if let Err(e) = stage(&mut archive, &names, dir, &mut staged) {
        for (new, _) in &staged {
            let _ = std::fs::remove_file(new);
        }
        return Err(e.context("the update was not installed; the old version is still in place"));
    }

    // Swap: old -> .old, .new -> name. Undo on failure.
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let mut result = Ok(());
    for (new, target) in &staged {
        let old = free_old_path(target);
        let moved = if target.exists() {
            match rename_retry(target, &old) {
                Ok(()) => Some(old),
                Err(e) => {
                    result = Err(anyhow!(
                        "could not move {} aside: {e}. Another program is holding it: close the Forge window and \
                         the tray icon (or restart Windows), then run `forge update` again",
                        target.display()
                    ));
                    break;
                }
            }
        } else {
            None
        };
        if let Err(e) = rename_retry(new, target) {
            if let Some(old) = &moved {
                let _ = std::fs::rename(old, target);
            }
            result = Err(anyhow!("could not put {} in place: {e}", target.display()));
            break;
        }
        done.push((target.clone(), moved));
    }
    if let Err(e) = result {
        for (target, old) in done.into_iter().rev() {
            if let Some(old) = old {
                let _ = std::fs::remove_file(&target);
                let _ = std::fs::rename(&old, &target);
            }
        }
        for (new, _) in &staged {
            let _ = std::fs::remove_file(new);
        }
        return Err(e.context("the update was not installed; the old version is still in place"));
    }
    Ok(staged.into_iter().map(|(_, t)| t).collect())
}

/// Unpack each program as `<name>.new` in `dir`, recording what was written.
fn stage(
    archive: &mut zip::ZipArchive<std::fs::File>,
    names: &[String],
    dir: &Path,
    staged: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<()> {
    for name in names {
        let index = (0..archive.len()).find(|&i| {
            archive
                .by_index(i)
                .ok()
                .and_then(|e| {
                    e.enclosed_name()
                        .and_then(|p| p.file_name().map(|f| f == name.as_str()))
                })
                .unwrap_or(false)
        });
        let Some(index) = index else {
            if optional(name) {
                continue;
            }
            bail!("the update does not contain {name}");
        };
        let mut bytes = Vec::new();
        archive.by_index(index)?.read_to_end(&mut bytes)?;
        let new = dir.join(format!("{name}.new"));
        std::fs::write(&new, &bytes).with_context(|| {
            format!(
                "writing {} (is the folder read-only? try running as the user who installed Forge)",
                new.display()
            )
        })?;
        staged.push((new.clone(), dir.join(name)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

fn old_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// Remove `*.old` files left by an earlier update. Files still in use are
/// left for next time.
pub fn remove_leftovers(dir: &Path) {
    let prefixes: Vec<String> = program_names()
        .iter()
        .map(|n| old_path(Path::new(n)).to_string_lossy().to_string())
        .collect();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if prefixes
            .iter()
            .any(|p| name == *p || name.starts_with(&format!("{p}-")))
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Why a release has no download for this PC. Downloads are built after a
/// release is published, which takes about a quarter of an hour.
fn missing_build(release: &Release, want: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let age = release
        .published_at
        .as_deref()
        .and_then(|p| chrono::DateTime::parse_from_rfc3339(p).ok())
        .map(|p| now.signed_duration_since(p).num_minutes());
    match age {
        Some(m) if (0..60).contains(&m) => format!(
            "Forge {} was published {} ago and its downloads are still being built. Try again in about {} minutes.",
            release.version,
            if m == 1 { "1 minute".to_string() } else { format!("{m} minutes") },
            (20 - m).max(5)
        ),
        _ => format!(
            "release {} has no build for this PC ({want}); download it from {}",
            release.version, release.page
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("garbage", "0.1.0"));
        assert!(is_newer("0.2.0-rc1", "0.1.5"));
    }

    #[test]
    fn checksums_are_found_by_file_name() {
        let h = "a".repeat(64);
        let sums = format!(
            "{h}  forge-windows-x86_64.zip\n{}  *other.zip\n",
            "b".repeat(64)
        );
        assert_eq!(checksum_for(&sums, "forge-windows-x86_64.zip"), Some(h));
        assert_eq!(checksum_for(&sums, "other.zip"), Some("b".repeat(64)));
        assert_eq!(checksum_for(&sums, "missing.zip"), None);
        assert_eq!(checksum_for("xyz  short.zip", "short.zip"), None);
    }

    #[test]
    fn repo_names_are_checked() {
        assert!(valid_repo("someone/Forge"));
        assert!(!valid_repo("someone"));
        assert!(!valid_repo("a/b/c"));
        assert!(!valid_repo("a/../b"));
        let cfg = UpdateConfig {
            check: true,
            repo: Some("a/b".into()),
            api: None,
        };
        assert_eq!(cfg.source().as_deref(), Some("a/b"));
    }

    pub(crate) fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
        let f = std::fs::File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        for (name, data) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn install_swaps_files_and_keeps_old_ones_aside() {
        let d = temp("install");
        let [forge, forged, _] = program_names();
        std::fs::write(d.join(&forge), b"old forge").unwrap();
        std::fs::write(d.join(&forged), b"old forged").unwrap();
        let zip = d.join("u.zip");
        make_zip(
            &zip,
            &[
                (&format!("forge/{forge}"), b"new forge"),
                (&format!("forge/{forged}"), b"new forged"),
            ],
        );
        let replaced = install(&zip, &d).unwrap();
        assert_eq!(replaced.len(), 2);
        assert_eq!(std::fs::read(d.join(&forge)).unwrap(), b"new forge");
        assert_eq!(std::fs::read(d.join(&forged)).unwrap(), b"new forged");
        assert_eq!(
            std::fs::read(d.join(format!("{forge}.old"))).unwrap(),
            b"old forge"
        );
        remove_leftovers(&d);
        assert!(!d.join(format!("{forge}.old")).exists());
    }

    #[test]
    fn an_old_copy_still_in_use_does_not_block_the_update() {
        let d = temp("inuse");
        let [forge, forged, _] = program_names();
        std::fs::write(d.join(&forge), b"old forge").unwrap();
        std::fs::write(d.join(&forged), b"old forged").unwrap();
        // The .old from a previous update cannot be removed (a directory
        // stands in for a file a running program holds).
        std::fs::create_dir_all(d.join(format!("{forge}.old")).join("busy")).unwrap();
        let zip = d.join("u.zip");
        make_zip(&zip, &[(&forge, b"new forge"), (&forged, b"new forged")]);
        install(&zip, &d).unwrap();
        assert_eq!(std::fs::read(d.join(&forge)).unwrap(), b"new forge");
        assert_eq!(
            std::fs::read(d.join(format!("{forge}.old-1"))).unwrap(),
            b"old forge"
        );
        remove_leftovers(&d);
        assert!(!d.join(format!("{forge}.old-1")).exists());
        // Nothing of ours is running from a test folder.
        assert!(!stop_desktop(&d));
    }

    #[test]
    fn incomplete_update_changes_nothing() {
        let d = temp("incomplete");
        let [forge, _, _] = program_names();
        std::fs::write(d.join(&forge), b"old forge").unwrap();
        let zip = d.join("u.zip");
        make_zip(&zip, &[(&forge, b"new forge")]);
        let err = install(&zip, &d).unwrap_err();
        assert!(format!("{err:#}").contains("does not contain"), "{err:#}");
        assert_eq!(std::fs::read(d.join(&forge)).unwrap(), b"old forge");
        assert!(!d.join(format!("{forge}.new")).exists());
    }

    #[test]
    fn progress_is_kept_between_programs() {
        let d = temp("progress");
        assert!(read_progress(&d).is_none());
        write_progress(&d, Stage::Downloading, Some("9.9.9"), "Downloading");
        let p = read_progress(&d).unwrap();
        assert_eq!(p.stage, Stage::Downloading);
        assert_eq!(p.from, CURRENT_VERSION);
        assert_eq!(p.to.as_deref(), Some("9.9.9"));
        assert!(!p.stage.finished());
        write_progress(&d, Stage::Failed, Some("9.9.9"), "no room on the disk");
        assert!(read_progress(&d).unwrap().stage.finished());
    }

    #[test]
    fn releases_say_whether_they_can_be_installed() {
        let mut r = Release {
            version: "999.0.0".into(),
            tag: "v999.0.0".into(),
            notes: String::new(),
            page: String::new(),
            published_at: None,
            assets: vec![],
        };
        assert_eq!(r.found(), Found::StillBuilding);
        r.assets.push(Asset {
            name: asset_name().into(),
            url: String::new(),
            size: 1,
        });
        assert_eq!(r.found(), Found::Available);
        r.version = CURRENT_VERSION.into();
        assert_eq!(r.found(), Found::UpToDate);
    }

    #[test]
    fn a_fresh_release_says_its_downloads_are_still_building() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-30T03:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let mut r = Release {
            version: "0.5.0".into(),
            tag: "v0.5.0".into(),
            notes: String::new(),
            page: "https://example.invalid/r".into(),
            published_at: Some("2026-11-30T02:58:00Z".into()),
            assets: Vec::new(),
        };
        let fresh = missing_build(&r, "forge.zip", now);
        assert!(
            fresh.contains("2 minutes ago") && fresh.contains("still being built"),
            "{fresh}"
        );
        r.published_at = Some("2026-11-29T03:00:00Z".into());
        assert!(missing_build(&r, "forge.zip", now).contains("has no build for this PC"));
    }
}
