//! Python in Docker containers, so models can work things out in code
//! without touching the PC.
//!
//! Every container has no network, a cap on CPU, memory and processes, no
//! Linux capabilities, a read-only system, and one folder from this PC
//! mounted at `/work`. Code is passed in on stdin and stopped after
//! `timeout_seconds`.
//!
//! Ordinary tasks share one container per profile, started when a task
//! first runs Python and stopped once it has been idle for `idle_minutes`;
//! each task works in its own folder there. Epic tasks, and tasks you give
//! their own container, get a container of their own with the task's folder
//! mounted, removed when the run ends, so nothing carries over.
//!
//! Forge builds the images itself from a profile's base image and packages.
//! Building is the only time a container has the network.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// `[sandbox]` in forge.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SandboxConfig {
    /// Let tasks run Python in containers at all.
    pub enabled: bool,
    /// The Docker command.
    pub docker: String,
    /// The profile a task uses when it names none.
    pub default_profile: String,
    /// Stop the shared container after this long unused.
    pub idle_minutes: u64,
    /// CPUs a container may use.
    pub cpus: f64,
    /// Memory a container may use.
    pub memory_mb: u64,
    /// Most one piece of code may run.
    pub timeout_seconds: u64,
    /// Your own profiles; one with a built-in's name replaces it.
    pub profiles: Vec<SandboxProfile>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            docker: "docker".into(),
            default_profile: "python".into(),
            idle_minutes: 10,
            cpus: 2.0,
            memory_mb: 4096,
            timeout_seconds: 120,
            profiles: Vec::new(),
        }
    }
}

/// What a container has in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxProfile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The image to start from.
    #[serde(default = "default_base")]
    pub base: String,
    /// Python packages to install with pip.
    #[serde(default)]
    pub packages: Vec<String>,
    /// Debian packages to install with apt first, such as tesseract-ocr.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub system_packages: Vec<String>,
    /// Use this image as it is instead of building one.
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub cpus: Option<f64>,
    #[serde(default)]
    pub memory_mb: Option<u64>,
}

fn default_base() -> String {
    "python:3.12-slim".into()
}

/// The profiles every install has.
pub fn builtin_profiles() -> Vec<SandboxProfile> {
    vec![
        SandboxProfile {
            name: "python".into(),
            description: "Plain Python with its standard library.".into(),
            base: default_base(),
            packages: Vec::new(),
            system_packages: Vec::new(),
            image: None,
            cpus: None,
            memory_mb: None,
        },
        SandboxProfile {
            name: "data".into(),
            description: "Data science: numbers, tables, charts and spreadsheets.".into(),
            base: default_base(),
            packages: ["numpy", "pandas", "scipy", "matplotlib", "openpyxl"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            system_packages: Vec::new(),
            image: None,
            cpus: None,
            memory_mb: Some(6144),
        },
        SandboxProfile {
            name: "files".into(),
            description: "Files of every kind: PDFs, scans (OCR), Word, PowerPoint, Excel, email, audio and video.".into(),
            base: default_base(),
            packages: [
                "pdfplumber",
                "pypdf",
                "pymupdf",
                "python-docx",
                "python-pptx",
                "openpyxl",
                "xlrd",
                "pandas",
                "pytesseract",
                "pdf2image",
                "extract-msg",
                "Pillow",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            system_packages: ["tesseract-ocr", "poppler-utils", "ffmpeg"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            image: None,
            cpus: None,
            memory_mb: Some(6144),
        },
    ]
}

/// Built-in profiles, then the file's and the window's, each replacing one
/// of the same name.
pub fn profiles(cfg: &SandboxConfig, extra: &[SandboxProfile]) -> Vec<SandboxProfile> {
    let mut out = builtin_profiles();
    for p in cfg.profiles.iter().chain(extra) {
        match out.iter_mut().find(|o| o.name == p.name) {
            Some(o) => *o = p.clone(),
            None => out.push(p.clone()),
        }
    }
    out
}

/// The settings in use: the file's, with the window's on/off switch and
/// profiles on top. Returns the settings and the window's profiles.
pub fn effective(
    store: &crate::store::Store,
    cfg: &SandboxConfig,
) -> Result<(SandboxConfig, Vec<SandboxProfile>)> {
    let mut out = cfg.clone();
    if let Some(v) = store.get_setting("sandbox_enabled")? {
        if let Some(b) = v.as_bool() {
            out.enabled = b;
        }
    }
    if let Some(v) = store.get_setting("sandbox_idle_minutes")? {
        if let Some(m) = v.as_u64() {
            out.idle_minutes = m.clamp(1, 24 * 60);
        }
    }
    let extra: Vec<SandboxProfile> = store
        .get_setting("sandbox_profiles")?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    Ok((out, extra))
}

/// A profile name, package or image must be plain text: these end up on a
/// Docker command line and in a Dockerfile.
pub fn check_profile(p: &SandboxProfile) -> Result<()> {
    let name_ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 40
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    if !name_ok(&p.name) {
        bail!("a container profile name uses only a-z, 0-9 and -, up to 40 characters");
    }
    let image_ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 200
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./:@".contains(c))
    };
    if !image_ok(&p.base) {
        bail!("'{}' is not an image name", p.base);
    }
    if let Some(i) = &p.image {
        if !image_ok(i) {
            bail!("'{i}' is not an image name");
        }
    }
    for pkg in &p.packages {
        let ok = !pkg.is_empty()
            && pkg.len() <= 100
            && pkg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.=<>~![],".contains(c))
            && !pkg.starts_with('-');
        if !ok {
            bail!("'{pkg}' is not a package name pip would take");
        }
    }
    for pkg in &p.system_packages {
        let ok = !pkg.is_empty()
            && pkg.len() <= 80
            && pkg
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-.+".contains(c))
            && !pkg.starts_with('-');
        if !ok {
            bail!("'{pkg}' is not a package name apt would take");
        }
    }
    if p.packages.len() > 100 || p.system_packages.len() > 50 {
        bail!("a profile may list at most 100 packages");
    }
    Ok(())
}

/// The image a profile runs: its own, or the one Forge builds for it. The
/// tag changes when the base or packages do, so a change builds afresh.
pub fn image_name(p: &SandboxProfile) -> String {
    if let Some(i) = &p.image {
        return i.clone();
    }
    let mut h = Sha256::new();
    h.update(p.base.as_bytes());
    for pkg in &p.packages {
        h.update(b"\n");
        h.update(pkg.as_bytes());
    }
    for pkg in &p.system_packages {
        h.update(b"\napt:");
        h.update(pkg.as_bytes());
    }
    let digest = h
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    format!("forge-sandbox-{}:{}", p.name, &digest[..12])
}

pub fn dockerfile(p: &SandboxProfile) -> String {
    let mut out = format!("FROM {}\n", p.base);
    if !p.system_packages.is_empty() {
        out.push_str(&format!(
            "RUN apt-get update && apt-get install -y --no-install-recommends {} && rm -rf /var/lib/apt/lists/*\n",
            p.system_packages.join(" ")
        ));
    }
    if !p.packages.is_empty() {
        out.push_str(&format!(
            "RUN pip install --no-cache-dir --disable-pip-version-check {}\n",
            p.packages
                .iter()
                .map(|s| format!("'{s}'"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    out.push_str(
        "ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 MPLCONFIGDIR=/tmp HOME=/tmp MPLBACKEND=Agg\n\
         WORKDIR /work\n\
         LABEL forge.sandbox=image\n",
    );
    out
}

/// How a task uses containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The shared container for its profile.
    Shared,
    /// A container of its own.
    Own,
    /// One container for every step of an epic, on the folder they share.
    Epic,
    /// No Python.
    Off,
}

/// A task's epic, for its container: steps that share the epic's folder
/// share one container too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InEpic {
    pub id: i64,
    /// The step works in a folder every step shares (not its own copy of
    /// a git repository, and not a scratch folder).
    pub shared_folder: bool,
}

/// A task's choice, as stored: `shared`, `own:data`, `epic:data`, `off`.
/// Empty means the default: the epic's container for an epic's task (or
/// its own, where the steps cannot share one), else shared.
pub fn parse_choice(choice: Option<&str>, in_epic: bool) -> (Mode, Option<String>) {
    let choice = choice.unwrap_or("").trim();
    let (mode, profile) = match choice.split_once(':') {
        Some((m, p)) => (m, Some(p.trim().to_string()).filter(|p| !p.is_empty())),
        None => (choice, None),
    };
    let mode = match mode {
        "own" => Mode::Own,
        "off" => Mode::Off,
        "shared" => Mode::Shared,
        "epic" => Mode::Epic,
        _ if in_epic => Mode::Epic,
        _ => Mode::Shared,
    };
    (mode, profile)
}

/// Where and how a task's code runs.
#[derive(Debug, Clone)]
pub struct Plan {
    pub docker: String,
    pub container: String,
    pub image: String,
    pub profile: SandboxProfile,
    pub mode: Mode,
    /// The folder on this PC mounted at /work.
    pub mount: PathBuf,
    /// Mount it read-only (the task may not change files).
    pub read_only: bool,
    /// Where the task's code runs, inside the container.
    pub workdir: String,
    /// The folder on this PC that holds the task's files.
    pub host_dir: PathBuf,
    pub cpus: f64,
    pub memory_mb: u64,
    pub timeout: Duration,
    pub task_id: i64,
    /// The epic whose steps share the container (`Mode::Epic`).
    pub epic_id: Option<i64>,
    /// Where Forge notes each container's last use.
    pub data_dir: PathBuf,
    /// Folders on this PC mounted read-only, and where the code sees them.
    pub reads: Vec<(PathBuf, String)>,
}

/// Where a folder on this PC shows inside the container, read-only:
/// `C:\` at `/read/C`, `D:\Media\TV` at `/read/D/Media/TV`.
pub fn read_target(host: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (i, piece) in host
        .split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        let piece = if i == 0 {
            piece.trim_end_matches(':')
        } else {
            piece
        };
        let clean: String = piece
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "._- ".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        parts.push(clean);
    }
    if parts.is_empty() {
        "/read/root".into()
    } else {
        format!("/read/{}", parts.join("/"))
    }
}

/// The read-only folders, as one label on the container, so a change to
/// them makes Forge start the container afresh.
fn reads_label(p: &Plan) -> String {
    p.reads
        .iter()
        .map(|(h, t)| format!("{}={t}", h.display()))
        .collect::<Vec<_>>()
        .join(";")
}

pub fn shared_name(profile: &str) -> String {
    format!("forge-shared-{profile}")
}

pub fn own_name(task_id: i64) -> String {
    format!("forge-task-{task_id}")
}

pub fn epic_name(epic_id: i64) -> String {
    format!("forge-epic-{epic_id}")
}

/// Work out a task's container. `workspace` is the task's folder, if it
/// has one; tasks without get a folder under `sandbox/`.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    cfg: &SandboxConfig,
    extra: &[SandboxProfile],
    data_dir: &Path,
    task_id: i64,
    choice: Option<&str>,
    epic: Option<InEpic>,
    workspace: Option<&Path>,
    may_write: bool,
) -> Result<Option<Plan>> {
    if !cfg.enabled {
        return Ok(None);
    }
    let (mut mode, profile) = parse_choice(choice, epic.is_some());
    if mode == Mode::Off {
        return Ok(None);
    }
    // One container for the epic only where its steps share a folder and
    // may change it: a step that may only read gets its folder read-only
    // in a container of its own.
    if mode == Mode::Epic
        && !(epic.is_some_and(|e| e.shared_folder || workspace.is_none()) && may_write)
    {
        mode = Mode::Own;
    }
    // A task with files of its own needs them mounted, so it gets its own.
    if workspace.is_some() && mode == Mode::Shared {
        mode = Mode::Own;
    }
    let name = profile.unwrap_or_else(|| cfg.default_profile.clone());
    let all = profiles(cfg, extra);
    let profile = all
        .iter()
        .find(|p| p.name == name)
        .cloned()
        .ok_or_else(|| anyhow!("there is no container profile '{name}'"))?;
    let root = data_dir.join("sandbox");
    let (container, mount, workdir, host_dir, read_only) = match mode {
        Mode::Shared => {
            let mount = root.join(format!("shared-{}", profile.name));
            let sub = format!("task-{task_id}");
            (
                shared_name(&profile.name),
                mount.clone(),
                format!("/work/{sub}"),
                mount.join(sub),
                false,
            )
        }
        Mode::Epic => {
            let id = epic.map(|e| e.id).unwrap_or_default();
            let host = match workspace {
                Some(w) => w.to_path_buf(),
                None => crate::space::epic_folder(data_dir, id),
            };
            (
                epic_name(id),
                host.clone(),
                "/work".to_string(),
                host,
                false,
            )
        }
        _ => {
            let host = match workspace {
                Some(w) => w.to_path_buf(),
                None => root.join(format!("task-{task_id}")),
            };
            (
                own_name(task_id),
                host.clone(),
                "/work".to_string(),
                host,
                workspace.is_some() && !may_write,
            )
        }
    };
    Ok(Some(Plan {
        docker: cfg.docker.clone(),
        container,
        image: image_name(&profile),
        cpus: profile.cpus.unwrap_or(cfg.cpus).clamp(0.25, 64.0),
        memory_mb: profile
            .memory_mb
            .unwrap_or(cfg.memory_mb)
            .clamp(256, 262_144),
        profile,
        mode,
        mount,
        read_only,
        workdir,
        host_dir,
        timeout: Duration::from_secs(cfg.timeout_seconds.clamp(5, 3600)),
        task_id,
        epic_id: epic.map(|e| e.id),
        data_dir: data_dir.to_path_buf(),
        reads: Vec::new(),
    }))
}

// ---------------------------------------------------------------------------
// Docker

/// Is Docker there and running?
#[derive(Debug, Clone, Serialize)]
pub struct DockerStatus {
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    /// What is wrong and what to do, when it is not running.
    pub problem: Option<String>,
}

/// A container Forge made.
#[derive(Debug, Clone, Serialize)]
pub struct ContainerInfo {
    pub name: String,
    pub image: String,
    pub running: bool,
    pub status: String,
    /// "shared", "own" or "epic".
    pub kind: String,
    pub profile: String,
    pub task_id: Option<i64>,
    /// The epic whose steps share it.
    pub epic_id: Option<i64>,
    pub cpu_percent: Option<f64>,
    pub memory: Option<String>,
    /// Minutes since a task last ran code in it.
    pub idle_minutes: Option<u64>,
}

pub(crate) fn docker_cmd(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.kill_on_drop(true).stdin(Stdio::null());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Run a docker command and return its output, failing with its message.
async fn docker(bin: &str, args: &[&str], within: Duration) -> Result<String> {
    let out = tokio::time::timeout(within, docker_cmd(bin).args(args).output())
        .await
        .map_err(|_| anyhow!("docker {} took too long", args.first().unwrap_or(&"")))?
        .with_context(|| format!("running {bin}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(
            "docker {} failed: {}",
            args.first().unwrap_or(&""),
            crate::tools::truncate_middle(&err, 1000)
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// [`docker`], for the container check.
pub(crate) async fn docker_out(bin: &str, args: &[&str], within: Duration) -> Result<String> {
    docker(bin, args, within).await
}

pub async fn status(bin: &str) -> DockerStatus {
    match docker(
        bin,
        &["version", "--format", "{{.Server.Version}}"],
        Duration::from_secs(15),
    )
    .await
    {
        Ok(v) => DockerStatus {
            installed: true,
            running: true,
            version: Some(v),
            problem: None,
        },
        Err(e) => {
            let text = format!("{e:#}");
            let installed = !text.contains(&format!("running {bin}"));
            DockerStatus {
                installed,
                running: false,
                version: None,
                problem: Some(if installed {
                    "Docker is installed but not running. Start Docker Desktop; Forge also starts it when a task needs Python.".into()
                } else {
                    "Docker is not installed. Install Docker Desktop from docker.com, then Python works with nothing else to set up.".into()
                }),
            }
        }
    }
}

/// How long Forge waits for Docker Desktop to answer after starting it.
/// Just after Windows starts, Docker Desktop and its WSL engine can take
/// several minutes.
pub const DOCKER_START_WAIT: Duration = Duration::from_secs(6 * 60);

/// One start of Docker Desktop at a time: tasks that need it together
/// wait for the same start instead of each launching it.
static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Make sure Docker is running, starting Docker Desktop on Windows if it
/// is installed but not running.
pub async fn ensure_docker(bin: &str) -> Result<()> {
    let s = status(bin).await;
    if s.running {
        return Ok(());
    }
    let _one = STARTING.lock().await;
    // Another task may have started it while this one waited.
    let s = status(bin).await;
    if s.running {
        return Ok(());
    }
    #[cfg(windows)]
    if s.installed {
        if let Some(desktop) = docker_desktop_exe() {
            crate::log_out!("Docker isn't running: starting Docker Desktop");
            let _ = std::process::Command::new(&desktop).spawn();
            let tries = DOCKER_START_WAIT.as_secs() / 4;
            for _ in 0..tries {
                tokio::time::sleep(Duration::from_secs(4)).await;
                if status(bin).await.running {
                    crate::log_out!("Docker is running");
                    return Ok(());
                }
            }
            crate::log_err!(
                "Docker Desktop was started but Docker still isn't answering after {} minutes",
                DOCKER_START_WAIT.as_secs() / 60
            );
        }
    }
    bail!("{}", s.problem.unwrap_or_default())
}

/// Where Docker Desktop is installed, if it is.
#[cfg(windows)]
fn docker_desktop_exe() -> Option<PathBuf> {
    ["ProgramW6432", "ProgramFiles"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .chain(std::iter::once(r"C:\Program Files".to_string()))
        .map(|d| PathBuf::from(d).join(r"Docker\Docker\Docker Desktop.exe"))
        .find(|p| p.exists())
}

/// When Forge starts (after a restart of Windows, say): start Docker
/// Desktop if it is installed but not running, so scheduled tasks that
/// use containers find it ready. Returns what happened, for the log.
pub async fn start_at_launch(bin: &str) -> Option<String> {
    let s = status(bin).await;
    if s.running || !s.installed {
        return None;
    }
    Some(match ensure_docker(bin).await {
        Ok(()) => "Docker wasn't running when Forge started, so Forge started it".into(),
        Err(e) => format!("Docker wasn't running when Forge started and didn't start: {e:#}"),
    })
}

pub async fn image_exists(bin: &str, image: &str) -> bool {
    docker(
        bin,
        &["image", "inspect", "--format", "{{.Id}}", image],
        Duration::from_secs(20),
    )
    .await
    .is_ok()
}

/// Build a profile's image (with network, to fetch packages). Returns the
/// end of the build log.
pub async fn build(bin: &str, p: &SandboxProfile) -> Result<String> {
    check_profile(p)?;
    if p.image.is_some() {
        let image = image_name(p);
        if !image_exists(bin, &image).await {
            docker(bin, &["pull", &image], Duration::from_secs(1800)).await?;
        }
        return Ok(format!("Using {image}."));
    }
    let image = image_name(p);
    let mut child = docker_cmd(bin)
        .args(["build", "--quiet", "-t", &image, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("running {bin}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(dockerfile(p).as_bytes()).await?;
    }
    let out = tokio::time::timeout(Duration::from_secs(1800), child.wait_with_output())
        .await
        .map_err(|_| anyhow!("building the {} image took over 30 minutes", p.name))??;
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() {
        bail!(
            "building the {} image failed: {}",
            p.name,
            crate::tools::truncate_middle(log.trim(), 2000)
        );
    }
    Ok(format!("Built {image}."))
}

fn skipped_marker(data_dir: &Path, container: &str) -> PathBuf {
    data_dir
        .join("sandbox")
        .join(format!(".{container}.skipped"))
}

/// Read-only folders left out the last time a container was made, because
/// Docker could not see them (a drive Docker Desktop does not share, a
/// cloud or network drive, a folder that is gone).
pub fn skipped_reads(data_dir: &Path, container: &str) -> Vec<String> {
    std::fs::read_to_string(skipped_marker(data_dir, container))
        .map(|t| {
            t.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

fn note_skipped(data_dir: &Path, container: &str, skipped: &[String]) {
    let path = skipped_marker(data_dir, container);
    if skipped.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, skipped.join("\n"));
}

/// The read-only folder a failed `docker run` complains about, if any:
/// Docker says `bind source path does not exist: /run/desktop/mnt/host/g`
/// (Docker Desktop's name for `G:\`) or names the folder itself.
pub fn unseen_read(error: &str, reads: &[(PathBuf, String)]) -> Option<usize> {
    let lower = error.to_lowercase();
    let at = lower
        .find("bind source path does not exist")
        .or_else(|| lower.find("invalid mount config"))?;
    let named = lower[at..]
        .split_once(':')
        .map(|(_, rest)| rest.trim())
        .unwrap_or("");
    let named = named
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches(['.', ',', '"', '\'']);
    let as_docker = |host: &Path| -> String {
        let h = host.to_string_lossy().replace('\\', "/").to_lowercase();
        let h = h.trim_end_matches('/');
        match h.split_once(':') {
            Some((drive, rest)) if drive.len() == 1 => {
                format!("/run/desktop/mnt/host/{drive}{rest}")
            }
            _ => h.to_string(),
        }
    };
    let same = |host: &Path| {
        let d = as_docker(host);
        let h = host.to_string_lossy().to_lowercase();
        let h = h.trim_end_matches(['\\', '/']);
        !named.is_empty()
            && (named.trim_end_matches('/') == d || named.trim_end_matches(['\\', '/']) == h)
    };
    reads.iter().position(|(host, _)| same(host))
}

fn used_marker(data_dir: &Path, container: &str) -> PathBuf {
    data_dir.join("sandbox").join(format!(".{container}.used"))
}

/// Note that a task just used a container, for stopping it when idle.
pub fn touch(data_dir: &Path, container: &str) {
    let path = used_marker(data_dir, container);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, chrono::Utc::now().to_rfc3339());
}

/// Minutes since a container was last used.
pub fn idle_minutes(data_dir: &Path, container: &str) -> Option<u64> {
    let text = std::fs::read_to_string(used_marker(data_dir, container)).ok()?;
    let at = chrono::DateTime::parse_from_rfc3339(text.trim()).ok()?;
    Some(
        (chrono::Utc::now() - at.with_timezone(&chrono::Utc))
            .num_minutes()
            .max(0) as u64,
    )
}

/// The `docker run` arguments for a plan's container. Everything is locked
/// down: no network, no capabilities, a read-only system, capped CPU,
/// memory and processes, and only the one folder.
pub fn run_args(p: &Plan) -> Vec<String> {
    run_args_with(p, &p.reads)
}

/// `run_args` with only some of the plan's read-only folders (the ones
/// Docker can see); the label still names all of them.
fn run_args_with(p: &Plan, reads: &[(PathBuf, String)]) -> Vec<String> {
    let mut mount = format!(
        "type=bind,source={},target=/work",
        p.mount.to_string_lossy()
    );
    if p.read_only {
        mount.push_str(",readonly");
    }
    let mut args: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        p.container.clone(),
        "--label".into(),
        "forge.sandbox=container".into(),
        "--label".into(),
        format!(
            "forge.kind={}",
            match p.mode {
                Mode::Shared => "shared",
                Mode::Epic => "epic",
                _ => "own",
            }
        ),
        "--label".into(),
        format!("forge.profile={}", p.profile.name),
        "--network".into(),
        "none".into(),
        "--cap-drop".into(),
        "ALL".into(),
        "--security-opt".into(),
        "no-new-privileges".into(),
        "--read-only".into(),
        "--tmpfs".into(),
        "/tmp:rw,size=512m".into(),
        "--cpus".into(),
        format!("{}", p.cpus),
        "--memory".into(),
        format!("{}m", p.memory_mb),
        "--pids-limit".into(),
        "256".into(),
        "--mount".into(),
        mount,
    ];
    for (host, target) in reads {
        args.push("--mount".into());
        args.push(format!(
            "type=bind,source={},target={target},readonly",
            host.to_string_lossy()
        ));
    }
    args.push("--label".into());
    args.push(format!("forge.reads={}", reads_label(p)));
    if p.mode == Mode::Own {
        args.push("--label".into());
        args.push(format!("forge.task={}", p.task_id));
    }
    if let (Mode::Epic, Some(e)) = (p.mode, p.epic_id) {
        args.push("--label".into());
        args.push(format!("forge.epic={e}"));
    }
    // Files made in /work belong to you, not root, on Linux and macOS.
    #[cfg(unix)]
    if let Ok(m) = std::fs::metadata(&p.mount) {
        use std::os::unix::fs::MetadataExt;
        args.push("--user".into());
        args.push(format!("{}:{}", m.uid(), m.gid()));
    }
    args.push(p.image.clone());
    // Keep the container up between pieces of code.
    args.extend(["sleep".into(), "infinity".into()]);
    args
}

/// A container that would not start: the task cannot go on until you
/// fix it (start Docker, change the epic's Setup), so the run stops and
/// says so rather than letting the model try again and again.
#[derive(Debug)]
pub struct ContainerDown(pub String);

impl std::fmt::Display for ContainerDown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the container would not start: {}", self.0)
    }
}

impl std::error::Error for ContainerDown {}

/// Make sure the plan's container is running, building its image and
/// starting Docker if needed. Returns a note for each read-only folder
/// left out because Docker could not see it.
pub async fn ensure_container(p: &Plan) -> Result<Vec<String>> {
    let (notes, made) = start_container(p).await?;
    // A full check when none passed this week on this Forge, a quick
    // one when the container was just made. A failure is kept, and
    // commands in it ask again until a check passes.
    let _ = crate::containercheck::after_start(p, made).await;
    Ok(notes)
}

/// Start the container; true when it was made just now.
async fn start_container(p: &Plan) -> Result<(Vec<String>, bool)> {
    ensure_docker(&p.docker).await?;
    std::fs::create_dir_all(&p.host_dir)
        .with_context(|| format!("making {}", p.host_dir.display()))?;
    let state = docker(
        &p.docker,
        &[
            "inspect",
            "--format",
            "{{.State.Running}}|{{index .Config.Labels \"forge.reads\"}}",
            &p.container,
        ],
        Duration::from_secs(20),
    )
    .await;
    // A container made with other read-only folders is made afresh.
    let state = match state {
        Ok(s) => {
            let (running, reads) = s.trim().split_once('|').unwrap_or((s.trim(), ""));
            // Containers from before this label have no read-only folders.
            let reads = if reads == "<no value>" { "" } else { reads };
            if reads != reads_label(p) {
                let _ = docker(
                    &p.docker,
                    &["rm", "-f", &p.container],
                    Duration::from_secs(60),
                )
                .await;
                Err(anyhow!("made afresh"))
            } else {
                Ok(running.to_string())
            }
        }
        Err(e) => Err(e),
    };
    match state.as_deref() {
        Ok("true") => return Ok((Vec::new(), false)),
        Ok(_) => {
            // Stopped: start it again, or make it afresh if that fails.
            if docker(&p.docker, &["start", &p.container], Duration::from_secs(60))
                .await
                .is_ok()
            {
                return Ok((Vec::new(), false));
            }
            let _ = docker(
                &p.docker,
                &["rm", "-f", &p.container],
                Duration::from_secs(60),
            )
            .await;
        }
        Err(_) => {}
    }
    if !image_exists(&p.docker, &p.image).await {
        build(&p.docker, &p.profile).await?;
    }
    // Folders that are not there are left out before Docker is asked;
    // ones Docker itself can't see are left out when it says so.
    let mut reads: Vec<(PathBuf, String)> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for r in &p.reads {
        if r.0.exists() {
            reads.push(r.clone());
        } else {
            skipped.push(r.0.display().to_string());
        }
    }
    loop {
        let args = run_args_with(p, &reads);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match docker(&p.docker, &args, Duration::from_secs(120)).await {
            Ok(_) => break,
            Err(e) => {
                let text = format!("{e:#}");
                let Some(i) = unseen_read(&text, &reads) else {
                    return Err(e);
                };
                let (host, _) = reads.remove(i);
                skipped.push(host.display().to_string());
                // The half-made container is in the way of the next try.
                let _ = docker(
                    &p.docker,
                    &["rm", "-f", &p.container],
                    Duration::from_secs(60),
                )
                .await;
            }
        }
    }
    note_skipped(&p.data_dir, &p.container, &skipped);
    let notes = skipped
        .iter()
        .map(|h| {
            format!(
                "{h} could not be shared with the container (Docker can't see it), so {} is not there.",
                read_target(h)
            )
        })
        .collect();
    Ok((notes, true))
}

/// What a piece of code did.
#[derive(Debug, Clone)]
pub struct Ran {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

/// Run Python code in the plan's container, with the code on stdin.
pub async fn run_python(p: &Plan, code: &str) -> Result<Ran> {
    exec(p, &["python", "-"], Some(code), &[], p.timeout).await
}

/// Run a shell command in the plan's container, in the task's folder.
/// Every command of a task that has a container runs here, never on the
/// PC: the container has no network and sees only the task's folder.
/// `env` is passed in by name, so a key never shows in the command line.
/// The shell line for background command `id` in a container: the
/// command (in `FORGE_BG_CMD`) runs as its own process group, whose number
/// is kept in `/tmp` so [`kill_background`] can end it and what it started.
pub fn background_wrapper(id: u64) -> String {
    format!(
        "setsid sh -c \"$FORGE_BG_CMD\" & echo $! > /tmp/forge-bg-{id}; wait $!; s=$?; rm -f /tmp/forge-bg-{id}; exit $s"
    )
}

/// End background command `id` in the plan's container, with everything
/// it started. Runs on its own thread; nothing waits for it.
pub fn kill_background(p: &Plan, id: u64) {
    use crate::quiet::NoWindow;
    let (docker, container) = (p.docker.clone(), p.container.clone());
    std::thread::spawn(move || {
        let _ = std::process::Command::new(docker)
            .no_window()
            .args([
                "exec",
                &container,
                "sh",
                "-c",
                &format!("kill -KILL -- -$(cat /tmp/forge-bg-{id}) 2>/dev/null; rm -f /tmp/forge-bg-{id}"),
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

pub async fn run_shell(
    p: &Plan,
    command: &str,
    env: &[(String, String)],
    timeout: Duration,
) -> Result<Ran> {
    exec(p, &["sh", "-c", command], None, env, timeout).await
}

async fn exec(
    p: &Plan,
    argv: &[&str],
    stdin: Option<&str>,
    env: &[(String, String)],
    timeout: Duration,
) -> Result<Ran> {
    let left_out = ensure_container(p)
        .await
        .map_err(|e| anyhow::Error::new(ContainerDown(format!("{e:#}"))))?;
    touch(&p.data_dir, &p.container);
    // The task's folder in a shared container.
    if p.mode == Mode::Shared {
        std::fs::create_dir_all(&p.host_dir)?;
    }
    let secs = timeout.as_secs().to_string();
    let mut cmd = docker_cmd(&p.docker);
    cmd.arg("exec");
    if stdin.is_some() {
        cmd.arg("-i");
    }
    for (k, v) in env {
        cmd.arg("-e").arg(k).env(k, v);
    }
    cmd.args([
        "-w",
        &p.workdir,
        &p.container,
        "timeout",
        "-s",
        "KILL",
        &secs,
    ])
    .args(argv)
    .stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("running {}", p.docker))?;
    if let (Some(text), Some(mut input)) = (stdin, child.stdin.take()) {
        input.write_all(text.as_bytes()).await?;
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read = async {
        let (o, e) = tokio::join!(
            crate::tools::read_capped(stdout),
            crate::tools::read_capped(stderr)
        );
        let status = child.wait().await;
        (o, e, status)
    };
    // A little longer than the limit inside, in case docker itself hangs.
    let (o, e, status) = tokio::time::timeout(timeout + Duration::from_secs(15), read)
        .await
        .map_err(|_| anyhow!("it ran over {} seconds and was stopped", secs))?;
    let exit_code = status.ok().and_then(|s| s.code());
    touch(&p.data_dir, &p.container);
    let mut stderr = String::from_utf8_lossy(&e).into_owned();
    // Said once, when the container is made without a folder.
    if !left_out.is_empty() {
        stderr = format!("[Forge] {}\n{stderr}", left_out.join("\n[Forge] "));
    }
    Ok(Ran {
        // `timeout -s KILL` ends with 137.
        timed_out: exit_code == Some(137),
        exit_code,
        stdout: String::from_utf8_lossy(&o).into_owned(),
        stderr,
    })
}

/// Stop and remove a container.
pub async fn remove(bin: &str, name: &str) -> Result<()> {
    docker(bin, &["rm", "-f", name], Duration::from_secs(60)).await?;
    Ok(())
}

/// Stop a container, keeping it to start again quickly.
pub async fn stop(bin: &str, name: &str) -> Result<()> {
    docker(bin, &["stop", "-t", "5", name], Duration::from_secs(60)).await?;
    Ok(())
}

/// The containers Forge made, with what they use.
pub async fn containers(bin: &str, data_dir: &Path) -> Result<Vec<ContainerInfo>> {
    let out = docker(
        bin,
        &[
            "ps",
            "-a",
            "--filter",
            "label=forge.sandbox=container",
            "--format",
            "{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t{{.Label \"forge.kind\"}}\t{{.Label \"forge.profile\"}}\t{{.Label \"forge.task\"}}\t{{.Label \"forge.epic\"}}",
        ],
        Duration::from_secs(20),
    )
    .await?;
    let mut list: Vec<ContainerInfo> = out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let get = |i: usize| f.get(i).copied().unwrap_or("").to_string();
            ContainerInfo {
                name: get(0),
                image: get(1),
                running: get(2) == "running",
                status: get(3),
                kind: get(4),
                profile: get(5),
                task_id: get(6).parse().ok(),
                epic_id: get(7).parse().ok(),
                cpu_percent: None,
                memory: None,
                idle_minutes: idle_minutes(data_dir, &get(0)),
            }
        })
        .collect();
    if list.iter().any(|c| c.running) {
        if let Ok(stats) = docker(
            bin,
            &[
                "stats",
                "--no-stream",
                "--format",
                "{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}",
            ],
            Duration::from_secs(20),
        )
        .await
        {
            for line in stats.lines() {
                let f: Vec<&str> = line.split('\t').collect();
                if let Some(c) = list
                    .iter_mut()
                    .find(|c| Some(c.name.as_str()) == f.first().copied())
                {
                    c.cpu_percent = f.get(1).and_then(|v| v.trim_end_matches('%').parse().ok());
                    c.memory = f.get(2).map(|m| m.to_string());
                }
            }
        }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(list)
}

/// Tidy up: stop shared and epic containers idle longer than
/// `idle_minutes`, remove task containers whose task is no longer running,
/// and epic containers whose epic is over. Returns what it did, for the log.
pub async fn tidy(
    cfg: &SandboxConfig,
    data_dir: &Path,
    running_tasks: &[i64],
    live_epics: &[i64],
) -> Result<Vec<String>> {
    if !status(&cfg.docker).await.running {
        return Ok(Vec::new());
    }
    let mut done = Vec::new();
    for c in containers(&cfg.docker, data_dir).await? {
        match (c.kind.as_str(), c.task_id) {
            ("own", Some(t)) if !running_tasks.contains(&t) => {
                remove(&cfg.docker, &c.name).await?;
                done.push(format!("removed {} (task {t} finished)", c.name));
            }
            ("epic", _) if c.epic_id.is_some_and(|e| !live_epics.contains(&e)) => {
                remove(&cfg.docker, &c.name).await?;
                done.push(format!("removed {} (its epic is over)", c.name));
            }
            ("shared" | "epic", _)
                if c.running && c.idle_minutes.is_none_or(|m| m >= cfg.idle_minutes) =>
            {
                stop(&cfg.docker, &c.name).await?;
                done.push(format!("stopped {} (idle)", c.name));
            }
            _ => {}
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_share_a_container_unless_they_are_epics_or_have_files() {
        let cfg = SandboxConfig::default();
        let dir = Path::new("/data");
        let p = plan(&cfg, &[], dir, 7, None, None, None, false)
            .unwrap()
            .unwrap();
        assert_eq!(p.container, "forge-shared-python");
        assert_eq!(p.workdir, "/work/task-7");
        assert_eq!(p.mount, dir.join("sandbox").join("shared-python"));

        // An epic's step with no folder of its own: the epic's container.
        let e = InEpic {
            id: 3,
            shared_folder: false,
        };
        let p = plan(&cfg, &[], dir, 7, None, Some(e), None, true)
            .unwrap()
            .unwrap();
        assert_eq!(p.container, "forge-epic-3");
        assert_eq!(p.mode, Mode::Epic);
        assert_eq!(p.mount, crate::space::epic_folder(dir, 3));
        // Steps that share the epic's folder share its container.
        let shared = Path::new("/data/epics/epic-3");
        let e = InEpic {
            id: 3,
            shared_folder: true,
        };
        let p = plan(&cfg, &[], dir, 8, None, Some(e), Some(shared), true)
            .unwrap()
            .unwrap();
        assert_eq!(p.container, "forge-epic-3");
        assert_eq!(p.mount, shared);
        assert!(run_args(&p).contains(&"forge.epic=3".to_string()));
        // Each in its own copy of a repository: a container each.
        let copy = Path::new("/data/worktrees/p-task-9");
        let e = InEpic {
            id: 3,
            shared_folder: false,
        };
        let p = plan(&cfg, &[], dir, 9, None, Some(e), Some(copy), true)
            .unwrap()
            .unwrap();
        assert_eq!(p.container, "forge-task-9");
        assert_eq!(p.mode, Mode::Own);
        // One that may only read gets its own, read-only.
        let e = InEpic {
            id: 3,
            shared_folder: true,
        };
        let p = plan(&cfg, &[], dir, 10, None, Some(e), Some(shared), false)
            .unwrap()
            .unwrap();
        assert_eq!(p.container, "forge-task-10");
        assert!(p.read_only);

        let ws = Path::new("/data/workspaces/p/7");
        let p = plan(
            &cfg,
            &[],
            dir,
            7,
            Some("shared:data"),
            None,
            Some(ws),
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(p.mode, Mode::Own, "a task with files gets its own");
        assert_eq!(p.mount, ws);
        assert!(
            p.read_only,
            "a task that may not write gets its folder read-only"
        );
        assert_eq!(p.profile.name, "data");
        assert_eq!(p.memory_mb, 6144);

        assert!(plan(&cfg, &[], dir, 7, Some("off"), None, None, false)
            .unwrap()
            .is_none());
        let off = SandboxConfig {
            enabled: false,
            ..Default::default()
        };
        assert!(plan(&off, &[], dir, 7, None, None, None, false)
            .unwrap()
            .is_none());
        assert!(plan(&cfg, &[], dir, 7, Some("own:nope"), None, None, false).is_err());
    }

    #[test]
    fn containers_are_locked_down() {
        let p = plan(
            &SandboxConfig::default(),
            &[],
            Path::new("/data"),
            3,
            Some("own"),
            None,
            None,
            false,
        )
        .unwrap()
        .unwrap();
        let args = run_args(&p).join(" ");
        for want in [
            "--network none",
            "--cap-drop ALL",
            "--read-only",
            "--pids-limit 256",
            "--memory 4096m",
            "--cpus 2",
            "no-new-privileges",
            "forge.task=3",
        ] {
            assert!(args.contains(want), "{want} missing from {args}");
        }
        assert!(args.contains("target=/work"));
        assert!(args.ends_with("sleep infinity"));
        // Folders an epic may read are mounted read-only under /read.
        let mut p = p;
        p.reads = vec![(PathBuf::from("C:\\"), read_target("C:\\"))];
        let args = run_args(&p).join(" ");
        assert!(
            args.contains("source=C:\\,target=/read/C,readonly"),
            "{args}"
        );
        assert!(args.contains("forge.reads=C:\\=/read/C"), "{args}");
    }

    #[test]
    fn a_drive_docker_cannot_see_is_found_in_its_error() {
        let reads = vec![
            (PathBuf::from("C:\\"), read_target("C:\\")),
            (PathBuf::from("G:\\"), read_target("G:\\")),
        ];
        let err = "docker: Error response from daemon: invalid mount config for type \"bind\": \
                   bind source path does not exist: /run/desktop/mnt/host/g.";
        assert_eq!(unseen_read(err, &reads), Some(1));
        let err = "bind source path does not exist: /run/desktop/mnt/host/c";
        assert_eq!(unseen_read(err, &reads), Some(0));
        assert_eq!(unseen_read("no space left on device", &reads), None);
        let reads = vec![(PathBuf::from("/srv/media"), read_target("/srv/media"))];
        let err = "bind source path does not exist: /srv/media";
        assert_eq!(unseen_read(err, &reads), Some(0));
    }

    #[test]
    fn left_out_folders_are_remembered_per_container() {
        let dir = std::env::temp_dir().join(format!("forge-skip-{}", std::process::id()));
        note_skipped(&dir, "forge-epic-3", &["G:\\".to_string()]);
        assert_eq!(skipped_reads(&dir, "forge-epic-3"), vec!["G:\\"]);
        assert!(skipped_reads(&dir, "forge-epic-4").is_empty());
        note_skipped(&dir, "forge-epic-3", &[]);
        assert!(skipped_reads(&dir, "forge-epic-3").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn read_folders_get_plain_paths_inside() {
        assert_eq!(read_target("C:\\"), "/read/C");
        assert_eq!(read_target("D:\\Media\\TV Shows"), "/read/D/Media/TV Shows");
        assert_eq!(read_target("/home/me/data"), "/read/home/me/data");
        assert_eq!(read_target("E:\\odd$name"), "/read/E/odd_name");
    }

    #[test]
    fn images_follow_their_packages_and_names_are_checked() {
        let mut p = builtin_profiles().remove(1);
        let a = image_name(&p);
        assert!(a.starts_with("forge-sandbox-data:"));
        p.packages.push("sympy".into());
        assert_ne!(image_name(&p), a);
        assert!(dockerfile(&p).contains("'sympy'"));
        assert!(check_profile(&p).is_ok());
        p.packages.push("x; rm -rf /".into());
        assert!(check_profile(&p).is_err());
        p.packages.pop();
        p.packages.push("--index-url=http://evil".into());
        assert!(check_profile(&p).is_err());
        p.packages.pop();
        p.name = "Bad Name".into();
        assert!(check_profile(&p).is_err());
        let mine = SandboxProfile {
            name: "python".into(),
            description: "mine".into(),
            base: "python:3.13-slim".into(),
            packages: vec![],
            system_packages: vec![],
            image: None,
            cpus: None,
            memory_mb: None,
        };
        let all = profiles(&SandboxConfig::default(), &[mine]);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].base, "python:3.13-slim");
    }
}
