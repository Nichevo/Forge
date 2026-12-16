//! The Code page: a calm editor for your own code, inside Forge.
//!
//! You open a folder (a project's, an epic's, any folder on this PC, or a
//! scratch folder Forge keeps) and edit its files. This module holds the
//! parts that don't need the service: listing a folder, reading and saving
//! a file (refusing to overwrite a change made on disk since you opened
//! it), the earlier versions of each file you saved, the command lines
//! that run a file, a cell, the tests or the check in the place you picked
//! (Python on this PC, a `.venv`, a conda environment, a container, cargo),
//! finding the helper programs (ruff, ty, rust-analyzer) and what you have
//! open, which tasks in the same project are told about.
//!
//! Language servers (ty, rust-analyzer) are run by [`lsp`].

pub mod git;
pub mod lsp;
pub mod usage;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Locked;

/// The biggest file the editor opens.
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Most entries one folder lists.
pub const MAX_ENTRIES: usize = 2000;
/// Earlier versions kept for each file.
pub const KEEP_VERSIONS: usize = 100;
/// Versions older than this are dropped.
pub const KEEP_VERSION_DAYS: i64 = 30;
/// What you have open stays known to tasks this long.
pub const FOCUS_FRESH: Duration = Duration::from_secs(2 * 60 * 60);

/// Folders the file list leaves out: tools rebuild them, nobody edits them.
pub const HIDDEN_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".ipynb_checkpoints",
    ".idea",
    ".vs",
];

/// Where Forge keeps scratch files you start on the Code page.
pub fn scratch_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("scratch")
}

/// A path inside `root` from the window's relative one (`/` or `\`),
/// refusing `..`, absolute paths and drive letters.
pub fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = rel.trim().replace('\\', "/");
    if rel.starts_with('/') || rel.contains(':') {
        bail!("'{rel}' is not a path inside the open folder");
    }
    let rel = rel.trim_end_matches('/');
    if rel.is_empty() {
        return Ok(root.to_path_buf());
    }
    let p = crate::history::safe_rel(rel)
        .map_err(|_| anyhow::anyhow!("'{rel}' is not a path inside the open folder"))?;
    Ok(root.join(p))
}

/// The folder a request names, which must exist on this PC.
pub fn folder(path: &str) -> Result<PathBuf> {
    let p = PathBuf::from(path.trim());
    if path.trim().is_empty() || !p.is_absolute() {
        bail!("pick a folder on this PC to open");
    }
    if !p.is_dir() {
        bail!("{} is not a folder on this PC", p.display());
    }
    Ok(p)
}

/// One entry in a folder.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Its path from the open folder, with `/`.
    pub path: String,
    pub dir: bool,
    pub size: u64,
}

/// What a folder holds: folders first, then files, by name. Folders tools
/// rebuild are left out.
pub fn list(root: &Path, rel: &str) -> Result<(Vec<Entry>, bool)> {
    let dir = inside(root, rel)?;
    let base = rel.trim().replace('\\', "/");
    let base = base.trim_matches('/');
    let mut out = Vec::new();
    let mut more = false;
    let read = std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))?;
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(kind) = e.file_type() else { continue };
        let is_dir = kind.is_dir() || (kind.is_symlink() && e.path().is_dir());
        if is_dir && HIDDEN_DIRS.contains(&name.as_str()) {
            continue;
        }
        if out.len() >= MAX_ENTRIES {
            more = true;
            break;
        }
        let size = if is_dir {
            0
        } else {
            e.metadata().map(|m| m.len()).unwrap_or(0)
        };
        let path = if base.is_empty() {
            name.clone()
        } else {
            format!("{base}/{name}")
        };
        out.push(Entry {
            name,
            path,
            dir: is_dir,
            size,
        });
    }
    out.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok((out, more))
}

/// Every file under `root` (folders tools rebuild left out), as paths
/// with `/`, for jumping to a file by name. At most `limit`; the bool says
/// there were more.
pub fn all_files(root: &Path, limit: usize) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, base)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = read.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            let path = if base.is_empty() {
                name.clone()
            } else {
                format!("{base}/{name}")
            };
            // Links to folders are not followed: they can loop.
            if kind.is_dir() {
                if !HIDDEN_DIRS.contains(&name.as_str()) {
                    stack.push((e.path(), path));
                }
            } else if kind.is_file() {
                if out.len() >= limit {
                    return (out, true);
                }
                out.push(path);
            }
        }
    }
    (out, false)
}

/// One line that matched a search.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub line: usize,
    pub text: String,
}

/// Lines in the folder's text files that hold `query` (any case). At most
/// `limit` hits; the bool says there were more. Files over 1 MB and files
/// that aren't text are skipped.
pub fn search(root: &Path, query: &str, limit: usize) -> Result<(Vec<Hit>, bool)> {
    let q = query.trim().to_lowercase();
    if q.chars().count() < 2 {
        bail!("type at least 2 letters to search");
    }
    let (files, _) = all_files(root, 20_000);
    let mut hits = Vec::new();
    for rel in files {
        let p = root.join(&rel);
        if p.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > 1_000_000 {
            continue;
        }
        let Ok(bytes) = std::fs::read(&p) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&q) {
                if hits.len() >= limit {
                    return Ok((hits, true));
                }
                let shown: String = line.trim().chars().take(200).collect();
                hits.push(Hit {
                    path: rel.clone(),
                    line: i + 1,
                    text: shown,
                });
            }
        }
    }
    Ok((hits, false))
}

/// A short fingerprint of a file's text, to notice a change on disk.
pub fn fingerprint(text: &str) -> String {
    let h = Sha256::digest(text.as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// A file as the editor gets it.
#[derive(Debug, Clone, Serialize)]
pub struct Opened {
    pub path: String,
    pub text: String,
    pub hash: String,
    /// Uses `\r\n` line ends (kept when saved).
    pub crlf: bool,
    pub language: String,
    pub read_only: bool,
}

/// The language a file is in, by its name: what the page and the
/// language servers call it.
pub fn language_of(path: &str) -> &'static str {
    let lower = path.to_lowercase();
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "py" | "pyw" | "pyi" => "python",
        "rs" => "rust",
        "js" | "mjs" | "cjs" => "javascript",
        "ts" | "tsx" => "typescript",
        "toml" => "toml",
        "md" | "markdown" => "markdown",
        "json" => "json",
        "sh" | "bash" => "shell",
        "ps1" => "powershell",
        "go" => "go",
        _ => "text",
    }
}

/// Read a text file to edit.
pub fn open(root: &Path, rel: &str) -> Result<Opened> {
    let p = inside(root, rel)?;
    let meta = std::fs::metadata(&p).with_context(|| format!("{rel} isn't there"))?;
    if meta.is_dir() {
        bail!("{rel} is a folder");
    }
    if meta.len() > MAX_FILE_BYTES {
        bail!(
            "{rel} is {} MB: the editor opens files up to {} MB",
            meta.len() / (1024 * 1024),
            MAX_FILE_BYTES / (1024 * 1024)
        );
    }
    let bytes = std::fs::read(&p).with_context(|| format!("reading {rel}"))?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        bail!("{rel} isn't a text file");
    }
    let raw = String::from_utf8(bytes)
        .map_err(|_| anyhow::anyhow!("{rel} isn't UTF-8 text, so the editor can't open it"))?;
    let crlf = raw.contains("\r\n");
    let text = if crlf { raw.replace("\r\n", "\n") } else { raw };
    Ok(Opened {
        path: rel.replace('\\', "/"),
        hash: fingerprint(&text),
        crlf,
        language: language_of(rel).to_string(),
        read_only: meta.permissions().readonly(),
        text,
    })
}

/// What saving found.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case", tag = "result")]
pub enum Saved {
    Saved {
        hash: String,
    },
    /// The file changed on disk since you opened it: its text now.
    Changed {
        text: String,
        hash: String,
    },
}

/// Save a file. `base` is the fingerprint it had when you opened it (or
/// last saved it); if the file on disk has changed since, nothing is
/// written and its new text comes back. The text before the save is kept
/// as an earlier version.
pub fn save(
    data_dir: &Path,
    root: &Path,
    rel: &str,
    text: &str,
    base: Option<&str>,
    crlf: bool,
) -> Result<Saved> {
    let p = inside(root, rel)?;
    if p == root {
        bail!("pick a file to save");
    }
    let before = match std::fs::read(&p) {
        Ok(b) => Some(String::from_utf8_lossy(&b).replace("\r\n", "\n")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {rel}")),
    };
    if let (Some(now), Some(base)) = (before.as_deref(), base) {
        let h = fingerprint(now);
        if h != base && now != text {
            return Ok(Saved::Changed {
                text: now.to_string(),
                hash: h,
            });
        }
    }
    if let Some(now) = before.as_deref() {
        if now == text {
            return Ok(Saved::Saved {
                hash: fingerprint(text),
            });
        }
        keep_version(data_dir, &p, now);
    }
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let out = if crlf {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    };
    let tmp = p.with_file_name(format!(
        ".{}.forge-save",
        p.file_name().and_then(|n| n.to_str()).unwrap_or("file")
    ));
    std::fs::write(&tmp, out.as_bytes()).with_context(|| format!("writing {rel}"))?;
    if let Err(e) = std::fs::rename(&tmp, &p) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("saving {rel} (is it open in another program?)"));
    }
    Ok(Saved::Saved {
        hash: fingerprint(text),
    })
}

/// Make a new, empty file or a folder. Refuses one that is there already.
pub fn create(root: &Path, rel: &str, dir: bool) -> Result<()> {
    let p = inside(root, rel)?;
    if p == root || p.exists() {
        bail!("{rel} is there already");
    }
    if dir {
        std::fs::create_dir_all(&p)?;
    } else {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, b"")?;
    }
    Ok(())
}

/// Rename or move a file or folder inside the open folder.
pub fn rename(root: &Path, from: &str, to: &str) -> Result<()> {
    let a = inside(root, from)?;
    let b = inside(root, to)?;
    if a == root || b == root {
        bail!("pick a file or folder to rename");
    }
    if !a.exists() {
        bail!("{from} isn't there");
    }
    if b.exists() {
        bail!("{to} is there already");
    }
    if let Some(parent) = b.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&a, &b).with_context(|| format!("renaming {from}"))?;
    Ok(())
}

// ---------- earlier versions ----------

fn versions_dir(data_dir: &Path, file: &Path) -> PathBuf {
    let canon = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let text = canon.to_string_lossy().replace('\\', "/").to_lowercase();
    let key = fingerprint(&text);
    data_dir.join("editor").join("versions").join(key)
}

fn keep_version(data_dir: &Path, file: &Path, text: &str) {
    let dir = versions_dir(data_dir, file);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    // Named by when it was replaced; two in the same millisecond take the next.
    let mut ms = Utc::now().timestamp_millis();
    while dir.join(format!("{ms}.txt")).exists() {
        ms += 1;
    }
    let _ = std::fs::write(dir.join(format!("{ms}.txt")), text.as_bytes());
    prune_versions(&dir);
}

fn version_files(dir: &Path) -> Vec<(i64, PathBuf)> {
    let mut out: Vec<(i64, PathBuf)> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let ms = p.file_stem()?.to_str()?.parse::<i64>().ok()?;
                    Some((ms, p))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|(ms, _)| std::cmp::Reverse(*ms));
    out
}

fn prune_versions(dir: &Path) {
    let cutoff = (Utc::now() - chrono::Duration::days(KEEP_VERSION_DAYS)).timestamp_millis();
    for (i, (ms, p)) in version_files(dir).into_iter().enumerate() {
        if i >= KEEP_VERSIONS || ms < cutoff {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// One earlier version of a file.
#[derive(Debug, Clone, Serialize)]
pub struct Version {
    /// Its id: when it was replaced, in milliseconds.
    pub id: i64,
    pub at: DateTime<Utc>,
    pub bytes: u64,
    pub lines: usize,
}

/// A file's earlier versions, newest first.
pub fn versions(data_dir: &Path, root: &Path, rel: &str) -> Result<Vec<Version>> {
    let p = inside(root, rel)?;
    let dir = versions_dir(data_dir, &p);
    Ok(version_files(&dir)
        .into_iter()
        .filter_map(|(ms, f)| {
            let text = std::fs::read_to_string(&f).ok()?;
            Some(Version {
                id: ms,
                at: DateTime::from_timestamp_millis(ms)?,
                bytes: text.len() as u64,
                lines: text.lines().count(),
            })
        })
        .collect())
}

/// The text of one earlier version.
pub fn version(data_dir: &Path, root: &Path, rel: &str, id: i64) -> Result<String> {
    let p = inside(root, rel)?;
    // Picked from the folder's own list, never a path built from the id.
    let f = version_files(&versions_dir(data_dir, &p))
        .into_iter()
        .find(|(ms, _)| *ms == id)
        .map(|(_, f)| f)
        .context("that version is gone: Forge keeps 30 days of them")?;
    std::fs::read_to_string(&f).context("reading that version")
}

// ---------- what you have open ----------

/// What you have open on the Code page, for tasks in the same project.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Focus {
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub file: String,
    /// Selected lines, 1-based (0 when nothing is selected).
    #[serde(default)]
    pub from_line: usize,
    #[serde(default)]
    pub to_line: usize,
    /// The selected text (or the lines around the cursor), cut short.
    #[serde(default)]
    pub excerpt: String,
}

static FOCUS: Mutex<Option<(std::time::Instant, Focus)>> = Mutex::new(None);
/// The longest excerpt a task is shown.
const EXCERPT_CHARS: usize = 3000;

/// Note what you have open (or nothing, with an empty file).
pub fn set_focus(mut f: Focus) {
    let mut g = FOCUS.locked();
    if f.file.trim().is_empty() {
        *g = None;
        return;
    }
    if f.excerpt.chars().count() > EXCERPT_CHARS {
        f.excerpt = f.excerpt.chars().take(EXCERPT_CHARS).collect::<String>() + "\n…";
    }
    *g = Some((std::time::Instant::now(), f));
}

/// What you have open, if it is recent.
pub fn focus() -> Option<Focus> {
    FOCUS
        .locked()
        .as_ref()
        .filter(|(t, _)| t.elapsed() < FOCUS_FRESH)
        .map(|(_, f)| f.clone())
}

/// A note for a task in `project` about the file you have open there.
pub fn focus_note(project: &str) -> Option<String> {
    let f = focus()?;
    if f.project.is_empty() || !f.project.eq_ignore_ascii_case(project.trim()) {
        return None;
    }
    Some(focus_words(&f))
}

/// The note's words.
pub fn focus_words(f: &Focus) -> String {
    let mut s = format!(
        "The person has {} open on Forge's Code page (folder {}).",
        f.file, f.folder
    );
    if f.from_line > 0 {
        let lines = if f.to_line > f.from_line {
            format!("lines {} to {}", f.from_line, f.to_line)
        } else {
            format!("line {}", f.from_line)
        };
        s.push_str(&format!(
            " They have {lines} selected. When they say \"this\" or \"here\" they likely mean it:"
        ));
        if !f.excerpt.trim().is_empty() {
            s.push_str("\n```\n");
            s.push_str(f.excerpt.trim_end());
            s.push_str("\n```");
        }
    } else {
        s.push_str(" When they say \"this file\" they likely mean it.");
    }
    s.push_str(" They may be editing it now: read it again before you change it.");
    s
}

// ---------- running ----------

/// Where a file runs, as the window names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Python on this PC's PATH.
    Pc,
    /// The folder's own `.venv` (uv or `python -m venv`).
    Venv,
    /// A conda environment, by its folder.
    Conda(PathBuf),
    /// An epic's container: the epic's folder is at `/work`.
    Epic(i64),
    /// A fresh container from Forge's Python image, the folder at `/work`.
    Container,
    /// cargo on this PC.
    Cargo,
}

impl Target {
    pub fn parse(word: &str) -> Result<Target> {
        let w = word.trim();
        Ok(match w {
            "" | "pc" => Target::Pc,
            "venv" => Target::Venv,
            "container" => Target::Container,
            "cargo" => Target::Cargo,
            _ => {
                if let Some(env) = w.strip_prefix("conda:") {
                    Target::Conda(PathBuf::from(env))
                } else if let Some(id) = w.strip_prefix("epic:") {
                    Target::Epic(id.parse().context("not an epic number")?)
                } else {
                    bail!("'{w}' isn't a place to run code")
                }
            }
        })
    }

    pub fn word(&self) -> String {
        match self {
            Target::Pc => "pc".into(),
            Target::Venv => "venv".into(),
            Target::Conda(p) => format!("conda:{}", p.display()),
            Target::Epic(id) => format!("epic:{id}"),
            Target::Container => "container".into(),
            Target::Cargo => "cargo".into(),
        }
    }

    /// Runs inside a container (paths are under `/work`).
    pub fn contained(&self) -> bool {
        matches!(self, Target::Epic(_) | Target::Container)
    }
}

/// What to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The file, then a Python prompt with its variables (Python).
    File,
    /// A Python prompt.
    Repl,
    /// The tests.
    Test,
    /// The check: the project's, else the usual one for the language.
    Check,
}

/// The Python program in a folder's `.venv`, if it has one.
pub fn venv_python(root: &Path) -> Option<PathBuf> {
    for dir in [".venv", "venv"] {
        let p = if cfg!(windows) {
            root.join(dir).join("Scripts").join("python.exe")
        } else {
            root.join(dir).join("bin").join("python")
        };
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// The nearest `Cargo.toml` at or above `rel`'s folder, inside `root`.
pub fn cargo_manifest(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut dir = inside(root, rel).ok()?;
    if !dir.is_dir() {
        dir = dir.parent()?.to_path_buf();
    }
    loop {
        let m = dir.join("Cargo.toml");
        if m.is_file() {
            return Some(m);
        }
        if dir == root {
            return None;
        }
        dir = dir.parent()?.to_path_buf();
        if !dir.starts_with(root) {
            return None;
        }
    }
}

/// A path for a command line, refusing quotes and line breaks so it can't
/// end the quoting around it.
fn quoted(p: &str) -> Result<String> {
    if p.contains(['"', '\n', '\r', '%', '`', '$']) {
        bail!("Forge can't run a file whose path has \" % ` $ or a line break in it");
    }
    Ok(format!("\"{p}\""))
}

/// What to run for a file that isn't Python or Rust.
fn other_runner(rel: &str) -> Option<&'static str> {
    match language_of(rel) {
        "javascript" => Some("node"),
        "shell" => Some("bash"),
        "powershell" => Some("powershell -NoProfile -ExecutionPolicy Bypass -File"),
        "go" => Some("go run"),
        _ => None,
    }
}

/// The Python program for a place that runs on this PC.
fn python_for(target: &Target, root: &Path) -> Result<String> {
    Ok(match target {
        Target::Venv => {
            let p = venv_python(root).ok_or_else(|| {
                anyhow::anyhow!("this folder has no .venv: make one with `uv venv`, or pick another place to run")
            })?;
            // From the folder it runs in, so the line needs no quotes
            // (cmd.exe drops a line's first quote).
            let rel = p.strip_prefix(root).unwrap_or(&p).display().to_string();
            if rel.contains(' ') {
                quoted(&rel)?
            } else {
                rel
            }
        }
        _ => "python".into(),
    })
}

/// The command line that runs `rel` (a file in `root`, `/` separators) in
/// `mode`. For a container it is the command inside it, from `/work`.
/// `check` is the project's own check command, if it has one.
pub fn command_line(
    target: &Target,
    root: &Path,
    rel: &str,
    mode: Mode,
    check: Option<&str>,
) -> Result<String> {
    let rel = rel.replace('\\', "/");
    if let (Mode::Check, Some(c)) = (mode, check.map(str::trim).filter(|c| !c.is_empty())) {
        return Ok(c.to_string());
    }
    if *target == Target::Cargo || (language_of(&rel) == "rust" && !target.contained()) {
        let manifest = cargo_manifest(root, &rel).ok_or_else(|| {
            anyhow::anyhow!(
                "there's no Cargo.toml for {rel}: Rust files run with cargo from their crate"
            )
        })?;
        let m = manifest
            .strip_prefix(root)
            .map(|p| p.display().to_string().replace('\\', "/"))
            .unwrap_or_else(|_| manifest.display().to_string());
        let at = format!("--manifest-path {}", quoted(&m)?);
        let crate_dir = Path::new(&m).parent().map(|p| p.to_path_buf());
        let in_crate = crate_dir
            .as_ref()
            .and_then(|d| Path::new(&rel).strip_prefix(d).ok())
            .map(|p| p.display().to_string().replace('\\', "/"))
            .unwrap_or_else(|| rel.clone());
        let stem = Path::new(&rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let which = if in_crate.starts_with("src/bin/") {
            format!(" --bin {stem}")
        } else if in_crate.starts_with("examples/") {
            format!(" --example {stem}")
        } else {
            String::new()
        };
        return Ok(match mode {
            Mode::File | Mode::Repl => format!("cargo run {at}{which}"),
            Mode::Test => format!("cargo test {at}"),
            Mode::Check => format!("cargo clippy {at} --all-targets"),
        });
    }
    let py = python_for(target, root)?;
    let file = quoted(&rel)?;
    Ok(match mode {
        Mode::Repl => py,
        Mode::Test => {
            if Path::new(&rel)
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("test_") || n.ends_with("_test.py"))
            {
                format!("{py} -m pytest -q {file}")
            } else {
                format!("{py} -m pytest -q")
            }
        }
        Mode::Check => format!("{py} -m ruff check ."),
        Mode::File => {
            if language_of(&rel) == "python" {
                format!("{py} -i {file}")
            } else if let Some(r) = other_runner(&rel) {
                format!("{r} {file}")
            } else {
                bail!("Forge doesn't know how to run {rel}: open a terminal to run it your way")
            }
        }
    })
}

/// A line that runs a cell's code in a Python prompt that is already
/// open, keeping its variables. The code goes as base64, so quotes and
/// line breaks in it can't upset the prompt.
pub fn cell_line(code: &str, name: &str) -> String {
    let b64 = |t: &str| base64::engine::general_purpose::STANDARD.encode(t.as_bytes());
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || " -_.".contains(*c))
        .take(60)
        .collect();
    let name = if name.is_empty() { "cell" } else { &name };
    // An error shows the cell's own lines, not this wrapper's.
    let wrapper = format!(
        "try:\n    exec(compile(__import__('base64').b64decode('{}').decode('utf-8'), '<{name}>', 'exec'), globals())\n\
         except Exception as _forge_e:\n    __import__('traceback').print_exception(type(_forge_e), _forge_e, _forge_e.__traceback__.tb_next)\n",
        b64(code)
    );
    format!(
        "exec(__import__('base64').b64decode('{}').decode('utf-8'))",
        b64(&wrapper)
    )
}

/// The longest cell sent on a command line (Windows allows about 8000
/// characters in all).
pub const MAX_CELL_LINE: usize = 6000;

/// The Python prompt that opens running a cell first.
pub fn cell_start(target: &Target, root: &Path, code: &str, name: &str) -> Result<String> {
    let line = cell_line(code, name);
    if line.len() > MAX_CELL_LINE {
        bail!("this cell is too long to send to a new Python prompt: run the file, or run a shorter cell first to open the prompt");
    }
    let py = python_for(target, root)?;
    Ok(format!("{py} -i -c \"{line}\""))
}

// ---------- Forge's Python prompt ----------

/// The helper a Python prompt on this PC starts with: it runs the file
/// or first cell in `__main__`, defines `_cell(n)`, and keeps the
/// Variables list fresh.
pub const PROMPT_HELPER: &str = include_str!("editor/forge_prompt.py");

/// A Python prompt's own folder: its cells and its variables.
#[derive(Debug, Clone)]
pub struct Prompt {
    pub dir: PathBuf,
    pub helper: PathBuf,
}

/// Make a folder for a new Python prompt, writing the helper next to it.
/// Folders over a week old are cleared (a prompt can outlive a restart).
pub fn new_prompt(data_dir: &Path) -> Result<Prompt> {
    let base = data_dir.join("editor").join("prompt");
    std::fs::create_dir_all(&base).context("making the Python prompt's folder")?;
    if let Ok(read) = std::fs::read_dir(&base) {
        for e in read.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > 7 * 24 * 3600);
            if old && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let helper = base.join("forge_prompt.py");
    if std::fs::read_to_string(&helper).ok().as_deref() != Some(PROMPT_HELPER) {
        std::fs::write(&helper, PROMPT_HELPER).context("writing the Python prompt helper")?;
    }
    let mut bytes = [0u8; 8];
    getrandom::getrandom(&mut bytes).map_err(|e| anyhow::anyhow!("random bytes: {e}"))?;
    let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let dir = base.join(key);
    std::fs::create_dir_all(&dir).context("making the Python prompt's folder")?;
    Ok(Prompt { dir, helper })
}

/// Write cell `n` for the prompt to run: `line` is where it starts in
/// `file`, so its errors point at the file's own lines.
pub fn write_cell(prompt: &Prompt, n: u32, code: &str, line: u32, file: &Path) -> Result<()> {
    let file = file.display().to_string().replace(['\n', '\r'], " ");
    let body = format!("# forge-cell {} {file}\n{code}", line.max(1));
    std::fs::write(prompt.dir.join(format!("cell-{n}.py")), body).context("writing the cell")
}

/// The highest cell number already written in a prompt's folder (0 for
/// none), so a prompt picked up after a restart goes on from there.
pub fn last_cell(dir: &Path) -> u32 {
    std::fs::read_dir(dir)
        .map(|read| {
            read.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    name.strip_prefix("cell-")?
                        .strip_suffix(".py")?
                        .parse()
                        .ok()
                })
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

/// The line typed into an open prompt to run cell `n`.
pub fn cell_call(n: u32, name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || " -_.".contains(*c))
        .take(60)
        .collect();
    if name.trim().is_empty() {
        format!("_cell({n})")
    } else {
        format!("_cell({n})  # {}", name.trim())
    }
}

/// The command that starts a Python prompt on this PC (this PC's Python,
/// the folder's .venv or a conda env) through the helper: running `rel`,
/// or cell `cell`, or nothing.
pub fn prompt_line(
    target: &Target,
    root: &Path,
    prompt: &Prompt,
    rel: Option<&str>,
    cell: Option<u32>,
) -> Result<String> {
    if target.contained() {
        bail!("the Python prompt helper runs on this PC only");
    }
    let py = python_for(target, root)?;
    let mut line = format!(
        "{py} -i {} --dir {}",
        quoted(&prompt.helper.display().to_string())?,
        quoted(&prompt.dir.display().to_string())?
    );
    if let Some(n) = cell {
        line.push_str(&format!(" --cell {n}"));
    }
    if let Some(rel) = rel {
        line.push(' ');
        line.push_str(&quoted(&rel.replace('\\', "/"))?);
    }
    Ok(line)
}

/// The command that debugs `rel` through the helper: it stops at the
/// breakpoints in the prompt's `breaks.json`.
pub fn debug_line(target: &Target, root: &Path, prompt: &Prompt, rel: &str) -> Result<String> {
    let line = prompt_line(target, root, prompt, None, None)?;
    Ok(format!(
        "{line} --debug {}",
        quoted(&rel.replace('\\', "/"))?
    ))
}

/// How long the file a prompt started with took, once it has finished
/// (the prompt itself stays open).
pub fn prompt_ran(prompt_dir: &Path) -> Option<f64> {
    let text = std::fs::read_to_string(prompt_dir.join("ran.json")).ok()?;
    serde_json::from_str::<serde_json::Value>(&text).ok()?["seconds"].as_f64()
}

/// The prompt's variables, as its helper last wrote them.
pub fn prompt_vars(prompt_dir: &Path) -> serde_json::Value {
    std::fs::read_to_string(prompt_dir.join("vars.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({"vars": [], "more": false}))
}

/// The charts a prompt saved (matplotlib), oldest first, at most the last 30.
pub fn prompt_plots(prompt_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(prompt_dir.join("plots"))
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| is_plot_name(n))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let skip = names.len().saturating_sub(30);
    names.split_off(skip)
}

/// A chart's file name as the helper writes it: `plot-0001.png`.
pub fn is_plot_name(name: &str) -> bool {
    name.strip_prefix("plot-")
        .and_then(|n| n.strip_suffix(".png"))
        .is_some_and(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit()))
}

// ---------- ghost completions ----------

/// The messages that ask a small model to continue code at the cursor.
pub fn complete_messages(language: &str, before: &str, after: &str) -> (String, String) {
    let lang = if language.is_empty() || language == "plaintext" {
        "code"
    } else {
        language
    };
    let before: String = {
        let chars: Vec<char> = before.chars().collect();
        chars[chars.len().saturating_sub(3000)..].iter().collect()
    };
    let after: String = after.chars().take(800).collect();
    let system = "You complete code. Reply with ONLY the text that goes at <CURSOR>: no fences, no \
explanation, no repeat of what is already there. At most 3 lines; stop at the end of the statement. \
If nothing sensible fits, reply with nothing.";
    let user = format!("Language: {lang}\n\n{before}<CURSOR>{after}");
    (system.to_string(), user)
}

/// A completion trimmed to what can be shown: fences and a repeat of the
/// line so far taken off, at most 3 lines.
pub fn clean_completion(reply: &str, before: &str) -> String {
    let mut text = reply.trim_end().to_string();
    if text.trim_start().starts_with("```") {
        text = split_answer(&text).0.unwrap_or_default();
    }
    let line_so_far = before.rsplit('\n').next().unwrap_or("");
    let trimmed = line_so_far.trim_start();
    if !trimmed.is_empty() {
        if let Some(rest) = text.trim_start().strip_prefix(trimmed) {
            text = rest.to_string();
        }
    }
    text.replace("<CURSOR>", "")
        .lines()
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------- debugging ----------

/// Write the breakpoints for a prompt's debugger: whole file path to
/// line numbers. The debugger reads them again each time it stops.
pub fn write_breaks(prompt_dir: &Path, file: &Path, lines: &[u32]) -> Result<()> {
    let path = prompt_dir.join("breaks.json");
    let mut all: serde_json::Map<String, serde_json::Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut lines: Vec<u32> = lines.iter().copied().filter(|l| *l > 0).collect();
    lines.sort_unstable();
    lines.dedup();
    all.insert(file.display().to_string(), serde_json::json!(lines));
    let tmp = prompt_dir.join("breaks.json.tmp");
    std::fs::write(&tmp, serde_json::Value::Object(all).to_string())
        .context("writing breakpoints")?;
    std::fs::rename(&tmp, &path).context("writing breakpoints")
}

/// Where the debugger stopped (file, line, why, stack, local variables),
/// or `{"running": true}` while it runs, or `{"done": true}` at the end.
pub fn debug_state(prompt_dir: &Path) -> serde_json::Value {
    std::fs::read_to_string(prompt_dir.join("stop.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({"running": true}))
}

/// Tell a stopped debugger what to do next.
/// Only the stop the debugger is waiting at takes a command: the file
/// name comes from its own `stop.json`, never from the request.
pub fn debug_command(prompt_dir: &Path, seq: u64, cmd: &str) -> Result<()> {
    let step: &'static str = match cmd {
        "continue" => "continue",
        "next" => "next",
        "step" => "step",
        "out" => "out",
        "stop" => "stop",
        _ => bail!("'{cmd}' isn't a debugger step"),
    };
    let state = debug_state(prompt_dir);
    let waiting = state["seq"]
        .as_u64()
        .filter(|_| state["file"].is_string() && state["running"] != true);
    let Some(at) = waiting.filter(|at| *at == seq) else {
        bail!("the debugger isn't stopped there any more");
    };
    std::fs::write(prompt_dir.join(format!("cmd-{at}.txt")), step).context("telling the debugger")
}

// ---------- run setups and packages ----------

/// Environment variables put before a run line, for cmd.exe (`set`) or a
/// POSIX shell. Names are letters, digits and `_`; values can't hold
/// quotes, `%`, `$`, backticks or line breaks.
pub fn env_prefix(pairs: &[(String, String)], cmd_exe: bool) -> Result<String> {
    let mut out = String::new();
    for (k, v) in pairs {
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        let ok_name = k
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok_name {
            bail!("'{k}' isn't a name for an environment variable: use letters, digits and _");
        }
        if v.contains(['"', '\'', '%', '$', '`', '\n', '\r']) {
            bail!("the value of {k} can't hold quotes, % $ ` or line breaks");
        }
        if cmd_exe {
            out.push_str(&format!("set \"{k}={v}\" && "));
        } else {
            out.push_str(&format!("{k}='{v}' "));
        }
    }
    Ok(out)
}

/// Arguments added to a run line, checked: one line, nothing else.
pub fn run_args(args: &str) -> Result<String> {
    if args.contains(['\n', '\r']) {
        bail!("arguments go on one line");
    }
    Ok(args.trim().to_string())
}

/// The Python program for a place on this PC, as a path when Forge knows
/// it (a .venv, a conda env) or `python` from PATH.
pub fn python_exe(target: &Target, root: &Path) -> Option<PathBuf> {
    match target {
        Target::Venv => venv_python(root),
        Target::Conda(env) => {
            let p = if cfg!(windows) {
                env.join("python.exe")
            } else {
                env.join("bin").join("python")
            };
            p.is_file().then_some(p)
        }
        Target::Pc => Some(PathBuf::from("python")),
        _ => None,
    }
}

/// A package name as pip takes it: name, extras and a version pin.
pub fn package_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty()
        || n.len() > 120
        || n.starts_with('-')
        || !n
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-[],=<>!~ ".contains(c))
    {
        bail!("'{n}' doesn't look like a package name (like requests, or pandas==2.2)");
    }
    Ok(n.to_string())
}

/// The command that adds or removes a package in the place picked: pip in
/// that Python, or uv when the folder's .venv has no pip.
pub fn pip_line(
    target: &Target,
    root: &Path,
    name: &str,
    remove: bool,
    uv: bool,
) -> Result<String> {
    let name = package_name(name)?;
    let py = python_for(target, root)?;
    let venv_no_pip = *target == Target::Venv
        && venv_python(root)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .is_some_and(|dir| {
                !dir.join(if cfg!(windows) { "pip.exe" } else { "pip" })
                    .exists()
            });
    Ok(if venv_no_pip && uv {
        if remove {
            format!("uv pip uninstall --python {py} \"{name}\"")
        } else {
            format!("uv pip install --python {py} \"{name}\"")
        }
    } else if remove {
        format!("{py} -m pip uninstall -y \"{name}\"")
    } else {
        format!("{py} -m pip install \"{name}\"")
    })
}

// ---------- asking a model about selected code ----------

/// What you can ask about selected code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskKind {
    Explain,
    Fix,
    Test,
    Tidy,
    /// Your own words: a change to the selection.
    Change,
}

impl AskKind {
    pub fn parse(word: &str) -> Result<AskKind> {
        Ok(match word {
            "explain" => AskKind::Explain,
            "fix" => AskKind::Fix,
            "test" => AskKind::Test,
            "tidy" => AskKind::Tidy,
            "change" => AskKind::Change,
            other => bail!("'{other}' isn't something to ask"),
        })
    }

    /// Whether the answer is new code for the selection.
    pub fn edits(self) -> bool {
        matches!(self, AskKind::Fix | AskKind::Tidy | AskKind::Change)
    }
}

/// The question about some code.
pub struct Ask<'a> {
    pub kind: AskKind,
    pub path: &'a str,
    pub language: &'a str,
    /// The whole file, for context.
    pub file: &'a str,
    pub first_line: usize,
    pub last_line: usize,
    pub selection: &'a str,
    pub note: &'a str,
    /// The person's notes on or near these lines (see `code_notes.rs`).
    pub notes: &'a str,
}

/// The system and user messages for an ask.
pub fn ask_messages(a: &Ask) -> (String, String) {
    let system = "You help someone with their own code in Forge's Code page. Be exact and brief. \
Keep their style, names and comments; change only what the request needs. \
If something is unclear, state the assumption you made in one line.";
    let lang = if a.language.is_empty() || a.language == "plaintext" {
        "code"
    } else {
        a.language
    };
    let what = match a.kind {
        AskKind::Explain => "Explain what the selected code does, in plain words: a short paragraph, then any \
bugs or surprises as a short list. No rewritten code unless a line is wrong."
            .to_string(),
        AskKind::Fix => "Fix the bugs in the selected code. Reply with ONE fenced code block holding the \
replacement for the selected lines only (same indentation), then at most two short sentences on what was wrong."
            .to_string(),
        AskKind::Tidy => "Tidy the selected code: clearer names only where they're local, simpler logic, \
no change in behaviour. Reply with ONE fenced code block holding the replacement for the selected lines only \
(same indentation), then at most two short sentences on what changed."
            .to_string(),
        AskKind::Change => format!(
            "Change the selected code as asked: {}\nReply with ONE fenced code block holding the replacement for \
the selected lines only (same indentation), then at most two short sentences on what changed.",
            a.note.trim()
        ),
        AskKind::Test => {
            let how = if lang == "rust" {
                "a `#[cfg(test)] mod tests` block that can go at the end of the file"
            } else if lang == "python" {
                "a pytest test file that imports what it tests from the file's module"
            } else {
                "tests in the usual style for this language"
            };
            format!("Write tests for the selected code: {how}. Cover the normal case and the edge cases. \
Reply with ONE fenced code block holding the tests, then one short sentence on what they check.")
        }
    };
    let note = if a.kind != AskKind::Change && !a.note.trim().is_empty() {
        format!("\n\nTheir note: {}", a.note.trim())
    } else {
        String::new()
    };
    let notes = if a.notes.trim().is_empty() {
        String::new()
    } else {
        format!("\n\n{}", a.notes.trim())
    };
    let file = crate::tools::truncate_middle(a.file, 24_000);
    let user = format!(
        "File: {} ({lang})\n\n```{lang}\n{file}\n```\n\nSelected: lines {}-{}\n\n```{lang}\n{}\n```\n\n{what}{note}{notes}",
        a.path, a.first_line, a.last_line, a.selection
    );
    (system.to_string(), user)
}

/// A model's answer split into its first fenced code block (if any) and
/// the words around it.
pub fn split_answer(reply: &str) -> (Option<String>, String) {
    let Some(start) = reply.find("```") else {
        return (None, reply.trim().to_string());
    };
    let after = &reply[start + 3..];
    let Some(nl) = after.find('\n') else {
        return (None, reply.trim().to_string());
    };
    let body = &after[nl + 1..];
    let Some(end) = body.find("```") else {
        return (None, reply.trim().to_string());
    };
    let code = body[..end]
        .strip_suffix('\n')
        .unwrap_or(&body[..end])
        .to_string();
    let words = format!("{} {}", reply[..start].trim(), body[end + 3..].trim());
    (Some(code), words.trim().to_string())
}

/// A selection's indentation put back on code a model sent without it.
pub fn keep_indent(selection: &str, code: &str) -> String {
    let lead = |l: &str| l.len() - l.trim_start().len();
    let want = selection
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l[..lead(l)].to_string())
        .unwrap_or_default();
    let has = code
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(lead)
        .unwrap_or(0);
    if want.is_empty() || has > 0 {
        return code.to_string();
    }
    code.lines()
        .map(|l| {
            if l.trim().is_empty() {
                l.to_string()
            } else {
                format!("{want}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------- helper programs ----------

/// The helper programs a language uses.
pub fn helpers(language: &str) -> &'static [&'static str] {
    match language {
        "python" => &["ty", "ruff"],
        "rust" => &["rust-analyzer", "cargo"],
        _ => &[],
    }
}

/// Where to look for a helper program: the environment's own folders,
/// then uv's and cargo's, then PATH.
pub fn search_dirs(env: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(env) = env {
        if cfg!(windows) {
            dirs.push(env.join("Scripts"));
            dirs.push(env.to_path_buf());
        } else {
            dirs.push(env.join("bin"));
        }
    }
    if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        let home = PathBuf::from(home);
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".cargo").join("bin"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs
}

/// A helper program's full path, if it is on this PC.
pub fn find_program(name: &str, env: Option<&Path>) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd")]
    } else {
        vec![name.to_string()]
    };
    search_dirs(env)
        .into_iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)).collect::<Vec<_>>())
        .find(|p| p.is_file())
}

/// The environment folder a place to run uses, for finding helpers in it
/// and telling the type checker where the packages are.
pub fn env_dir(target: &Target, root: &Path) -> Option<PathBuf> {
    match target {
        Target::Conda(p) => Some(p.clone()),
        Target::Venv => {
            venv_python(root).and_then(|p| p.parent().and_then(Path::parent).map(Path::to_path_buf))
        }
        _ => None,
    }
}

/// How to install a missing helper, as a command for a terminal.
pub fn install_line(program: &str, uv: bool) -> Option<String> {
    match program {
        "ty" | "ruff" => Some(if uv {
            format!("uv tool install {program}")
        } else {
            format!("python -m pip install --user {program}")
        }),
        "rust-analyzer" => Some("rustup component add rust-analyzer".into()),
        "cargo" => None,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "forge-editor-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn paths_stay_inside() {
        let root = PathBuf::from(if cfg!(windows) { "C:\\x" } else { "/x" });
        assert!(inside(&root, "../etc").is_err());
        assert!(inside(&root, "a/../../b").is_err());
        assert!(inside(&root, if cfg!(windows) { "C:\\y" } else { "/y" }).is_err());
        assert_eq!(inside(&root, "").unwrap(), root);
        assert_eq!(
            inside(&root, "src\\a.py").unwrap(),
            root.join("src").join("a.py")
        );
    }

    #[test]
    fn lists_folders_first_and_hides_rebuilt_ones() {
        let d = tmp();
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join("b.py"), "x").unwrap();
        std::fs::write(d.join("A.md"), "y").unwrap();
        let (l, more) = list(&d, "").unwrap();
        assert!(!more);
        let names: Vec<&str> = l.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["src", "A.md", "b.py"]);
        std::fs::write(d.join("src").join("m.rs"), "").unwrap();
        let (l, _) = list(&d, "src").unwrap();
        assert_eq!(l[0].path, "src/m.rs");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn save_refuses_to_overwrite_a_change_on_disk_and_keeps_versions() {
        let d = tmp();
        let data = d.join("data");
        let root = d.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.py"), "one\r\ntwo\r\n").unwrap();
        let o = open(&root, "a.py").unwrap();
        assert!(o.crlf);
        assert_eq!(o.text, "one\ntwo\n");
        assert_eq!(o.language, "python");
        // Saved over the version opened: fine, CRLF kept.
        let s = save(&data, &root, "a.py", "one\nTWO\n", Some(&o.hash), true).unwrap();
        let Saved::Saved { hash } = s else {
            panic!("{s:?}")
        };
        assert_eq!(
            std::fs::read_to_string(root.join("a.py")).unwrap(),
            "one\r\nTWO\r\n"
        );
        // A task changes it meanwhile: the save is refused.
        std::fs::write(root.join("a.py"), "changed by a task\n").unwrap();
        match save(&data, &root, "a.py", "mine\n", Some(&hash), false).unwrap() {
            Saved::Changed { text, .. } => assert_eq!(text, "changed by a task\n"),
            other => panic!("{other:?}"),
        }
        // Saving without a base (you chose to keep yours) writes it.
        save(&data, &root, "a.py", "mine\n", None, false).unwrap();
        let v = versions(&data, &root, "a.py").unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(
            version(&data, &root, "a.py", v[0].id).unwrap(),
            "changed by a task\n"
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn binary_and_huge_files_are_not_opened() {
        let d = tmp();
        std::fs::write(d.join("x.bin"), [0u8, 1, 2]).unwrap();
        assert!(open(&d, "x.bin")
            .unwrap_err()
            .to_string()
            .contains("isn't a text file"));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn command_lines() {
        let d = tmp();
        let root = d.as_path();
        assert_eq!(
            command_line(&Target::Pc, root, "src/fetch.py", Mode::File, None).unwrap(),
            "python -i \"src/fetch.py\""
        );
        assert_eq!(
            command_line(&Target::Pc, root, "tests/test_a.py", Mode::Test, None).unwrap(),
            "python -m pytest -q \"tests/test_a.py\""
        );
        assert_eq!(
            command_line(&Target::Pc, root, "a.py", Mode::Check, Some("make check")).unwrap(),
            "make check"
        );
        assert!(command_line(&Target::Venv, root, "a.py", Mode::File, None).is_err());
        assert!(command_line(&Target::Pc, root, "a\"b.py", Mode::File, None).is_err());
        // Rust runs with cargo from the crate.
        std::fs::create_dir_all(root.join("tool/src/bin")).unwrap();
        std::fs::write(root.join("tool/Cargo.toml"), "[package]").unwrap();
        assert_eq!(
            command_line(&Target::Pc, root, "tool/src/bin/fix.rs", Mode::File, None).unwrap(),
            "cargo run --manifest-path \"tool/Cargo.toml\" --bin fix"
        );
        assert_eq!(
            command_line(&Target::Cargo, root, "tool/src/main.rs", Mode::Test, None).unwrap(),
            "cargo test --manifest-path \"tool/Cargo.toml\""
        );
        assert!(command_line(&Target::Pc, root, "lone.rs", Mode::File, None).is_err());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn cells_go_as_base64() {
        let line = cell_line("x = \"hi\"\nprint(x)\n", "Daily highs!");
        assert!(line.starts_with("exec(__import__('base64').b64decode('"));
        assert!(!line.contains('\n') && !line.contains('"'));
        let inner = line.split('\'').nth(3).unwrap();
        let wrapper = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(inner)
                .unwrap(),
        )
        .unwrap();
        assert!(wrapper.contains("'<Daily highs>'"));
        let start = cell_start(&Target::Pc, Path::new("/x"), "print(1)", "c").unwrap();
        assert!(start.starts_with("python -i -c \"exec("));
    }

    #[test]
    fn finds_files_and_lines() {
        let d = std::env::temp_dir().join(format!("forge-ed-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("src/app.py"), "import os\nTOTAL = 3\n").unwrap();
        std::fs::write(d.join("node_modules/x/a.js"), "total").unwrap();
        std::fs::write(d.join("pic.bin"), [0u8, 1, 2]).unwrap();
        let (files, more) = all_files(&d, 100);
        assert_eq!(files, vec!["pic.bin".to_string(), "src/app.py".to_string()]);
        assert!(!more);
        let (hits, _) = search(&d, "total", 10).unwrap();
        assert_eq!(
            hits,
            vec![Hit {
                path: "src/app.py".into(),
                line: 2,
                text: "TOTAL = 3".into()
            }]
        );
        assert!(search(&d, "t", 10).is_err());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn prompt_lines_go_through_the_helper() {
        let d = std::env::temp_dir().join(format!("forge-ed-prompt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = new_prompt(&d).unwrap();
        assert_eq!(std::fs::read_to_string(&p.helper).unwrap(), PROMPT_HELPER);
        let line = prompt_line(&Target::Pc, &d, &p, Some("src/a.py"), None).unwrap();
        assert!(line.starts_with("python -i \""), "{line}");
        assert!(line.ends_with(" \"src/a.py\""), "{line}");
        assert!(line.contains("--dir \""));
        write_cell(&p, 2, "x = 1\n", 7, &d.join("a.py")).unwrap();
        let cell = std::fs::read_to_string(p.dir.join("cell-2.py")).unwrap();
        assert!(cell.starts_with("# forge-cell 7 "));
        assert_eq!(cell_call(2, "Daily highs!"), "_cell(2)  # Daily highs");
        assert!(prompt_line(&Target::Container, &d, &p, None, None).is_err());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn answers_split_into_code_and_words() {
        let (code, words) = split_answer("Here:\n```python\nx = 1\ny = 2\n```\nRenamed a.");
        assert_eq!(code.as_deref(), Some("x = 1\ny = 2"));
        assert_eq!(words, "Here: Renamed a.");
        assert_eq!(split_answer("Just words").0, None);
        assert_eq!(
            keep_indent("    a = 1\n", "b = 2\n\nc = 3"),
            "    b = 2\n\n    c = 3"
        );
        assert_eq!(keep_indent("    a = 1", "    b = 2"), "    b = 2");
        let a = Ask {
            kind: AskKind::Change,
            path: "a.py",
            language: "python",
            file: "a = 1\n",
            first_line: 1,
            last_line: 1,
            selection: "a = 1",
            note: "make it 2",
            notes: "Notes the person left on these lines (take them into account):\n- line 1: keep it small",
        };
        let (_, user) = ask_messages(&a);
        assert!(user.contains("make it 2") && user.contains("lines 1-1"));
        assert!(user.contains("line 1: keep it small"));
        assert!(AskKind::parse("tidy").unwrap().edits());
        assert!(!AskKind::parse("explain").unwrap().edits());
    }

    #[test]
    fn completions_are_trimmed_to_the_new_text() {
        assert_eq!(
            clean_completion("total = sum(xs)\n", "    total = "),
            "sum(xs)"
        );
        assert_eq!(
            clean_completion("```python\nreturn x\n```", "    "),
            "return x"
        );
        assert_eq!(clean_completion("a\nb\nc\nd", ""), "a\nb\nc");
        let (_, user) = complete_messages("python", "def f(", "):\n");
        assert!(user.ends_with("def f(<CURSOR>):\n"));
        assert!(is_plot_name("plot-0003.png"));
        assert!(!is_plot_name("../plot-0003.png") && !is_plot_name("plot-3.png"));
    }

    #[test]
    fn run_setups_and_packages_are_checked() {
        let env = vec![
            ("DEBUG".to_string(), "1".to_string()),
            ("CITY".to_string(), "Auckland".to_string()),
        ];
        assert_eq!(
            env_prefix(&env, true).unwrap(),
            "set \"DEBUG=1\" && set \"CITY=Auckland\" && "
        );
        assert_eq!(
            env_prefix(&env, false).unwrap(),
            "DEBUG='1' CITY='Auckland' "
        );
        assert!(env_prefix(&[("1X".into(), "a".into())], false).is_err());
        assert!(env_prefix(&[("X".into(), "$(rm)".into())], false).is_err());
        assert_eq!(run_args("  --days 3 ").unwrap(), "--days 3");
        assert!(run_args("a\nb").is_err());
        assert_eq!(package_name(" pandas==2.2 ").unwrap(), "pandas==2.2");
        assert!(package_name("--index-url x").is_err());
        assert!(package_name("a;b").is_err());
        let line = pip_line(&Target::Pc, Path::new("/x"), "requests", false, false).unwrap();
        assert_eq!(line, "python -m pip install \"requests\"");
        assert_eq!(
            pip_line(&Target::Pc, Path::new("/x"), "requests", true, false).unwrap(),
            "python -m pip uninstall -y \"requests\""
        );
        let d = std::env::temp_dir().join(format!("forge-ed-dbg-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        write_breaks(&d, Path::new("/w/a.py"), &[7, 3, 7]).unwrap();
        let b: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("breaks.json")).unwrap()).unwrap();
        assert_eq!(b["/w/a.py"], serde_json::json!([3, 7]));
        assert_eq!(debug_state(&d)["running"], true);
        assert!(debug_command(&d, 1, "next").is_err(), "not stopped yet");
        std::fs::write(
            d.join("stop.json"),
            r#"{"seq": 2, "file": "/w/a.py", "line": 3}"#,
        )
        .unwrap();
        assert!(debug_command(&d, 1, "next").is_err(), "an old stop");
        assert!(debug_command(&d, 2, "rm -rf").is_err());
        debug_command(&d, 2, "next").unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("cmd-2.txt")).unwrap(),
            "next"
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn targets_round_trip() {
        for w in [
            "pc",
            "venv",
            "container",
            "cargo",
            "epic:4",
            "conda:/opt/envs/a",
        ] {
            assert_eq!(Target::parse(w).unwrap().word(), w);
        }
        assert!(Target::parse("nope").is_err());
    }

    #[test]
    fn focus_note_is_for_the_same_project_only() {
        set_focus(Focus {
            project: "weather".into(),
            folder: "D:/code/weather".into(),
            file: "fetch.py".into(),
            from_line: 6,
            to_line: 10,
            excerpt: "def fetch_week(city):".into(),
        });
        let n = focus_note("Weather").unwrap();
        assert!(
            n.contains("fetch.py") && n.contains("lines 6 to 10") && n.contains("def fetch_week")
        );
        assert!(focus_note("other").is_none());
        set_focus(Focus::default());
        assert!(focus_note("weather").is_none());
    }
}
