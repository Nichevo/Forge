//! Snapshots for folders without git, so a task's changes can be undone.
//!
//! In a git project a task works on its own branch and nothing it does
//! touches your copy until you merge. A folder without git is changed in
//! place, so Forge keeps a copy of each file before a task first changes it,
//! and, before the task's first command, of the whole folder (up to a size
//! limit). **Undo** puts every file back as it was and removes the files
//! the task added.
//!
//! One snapshot per task, under `snapshots/task-N` in Forge's data folder.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Folders left out of a whole-folder copy: they are rebuilt, not written.
const SKIP: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".forge",
];
/// Most a whole-folder copy takes; past this, commands' changes are only
/// partly covered.
pub const MAX_COPY_BYTES: u64 = 300 * 1024 * 1024;
pub const MAX_COPY_FILES: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Before {
    /// The file was there; its copy is under `files/`.
    Existed,
    /// The file was not there.
    Absent,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    root: String,
    created: Option<DateTime<Utc>>,
    files: BTreeMap<String, Before>,
    /// Every file in the folder before the first command, so files a
    /// command adds can be found.
    listed: Option<BTreeSet<String>>,
    /// The folder was too big to copy whole.
    partial: bool,
}

/// What a task changed, as found now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub path: String,
    /// "changed", "added" or "removed".
    pub kind: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Undone {
    pub restored: usize,
    pub removed: usize,
}

pub struct Snapshot {
    dir: PathBuf,
    root: PathBuf,
    state: Mutex<Manifest>,
}

pub fn dir_for(data_dir: &Path, task_id: i64) -> PathBuf {
    data_dir.join("snapshots").join(format!("task-{task_id}"))
}

/// True if the task has a snapshot to undo.
pub fn exists(data_dir: &Path, task_id: i64) -> bool {
    dir_for(data_dir, task_id).join("manifest.json").is_file()
}

fn rel_of(root: &Path, path: &Path) -> Option<String> {
    let r = path.strip_prefix(root).ok()?;
    let s = r.to_string_lossy().replace('\\', "/");
    (!s.is_empty() && !s.split('/').any(|p| p == "..")).then_some(s)
}

fn skipped(rel: &str) -> bool {
    rel.split('/').any(|p| SKIP.contains(&p))
}

/// Every file under `root` (relative, with `/`), leaving out `SKIP` folders.
fn walk(root: &Path, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Some(rel) = rel_of(root, &p) else {
                continue;
            };
            if skipped(&rel) {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                Ok(t) if t.is_file() => {
                    out.push(rel);
                    if out.len() >= limit {
                        return out;
                    }
                }
                _ => {}
            }
        }
    }
    out
}

impl Snapshot {
    /// The task's snapshot of `root`, made empty if it is new.
    pub fn open(data_dir: &Path, task_id: i64, root: &Path) -> Result<Self> {
        let dir = dir_for(data_dir, task_id);
        let mut m: Manifest = std::fs::read(dir.join("manifest.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if m.root.is_empty() {
            m.root = root.to_string_lossy().to_string();
            m.created = Some(Utc::now());
        }
        Ok(Self {
            dir,
            root: PathBuf::from(&m.root),
            state: Mutex::new(m),
        })
    }

    /// `path` relative to the folder. The task's tools may name it by its
    /// full, canonical form (on Windows a long name where the folder was
    /// given with a short one, or with a `\\?\` prefix), so both are tried.
    fn relative(&self, path: &Path) -> Option<String> {
        if let Some(r) = rel_of(&self.root, path) {
            return Some(r);
        }
        let root = self.root.canonicalize().ok()?;
        let name = path.file_name()?;
        let parent = path.parent()?.canonicalize().ok()?;
        rel_of(&root, &parent.join(name))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn save(&self, m: &Manifest) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join("manifest.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(m)?)?;
        std::fs::rename(&tmp, self.dir.join("manifest.json"))?;
        Ok(())
    }

    fn keep(&self, m: &mut Manifest, rel: &str) -> Result<u64> {
        if m.files.contains_key(rel) {
            return Ok(0);
        }
        let src = self.root.join(rel);
        if src.is_file() {
            let dst = self.dir.join("files").join(rel);
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p)?;
            }
            let n =
                std::fs::copy(&src, &dst).with_context(|| format!("keeping a copy of {rel}"))?;
            m.files.insert(rel.to_string(), Before::Existed);
            Ok(n)
        } else {
            m.files.insert(rel.to_string(), Before::Absent);
            Ok(0)
        }
    }

    /// Keep a copy of `path` before it is written, the first time only.
    pub fn before_write(&self, path: &Path) -> Result<()> {
        let Some(rel) = self.relative(path) else {
            return Ok(());
        };
        let mut m = self.state.lock().unwrap();
        if m.files.contains_key(&rel) {
            return Ok(());
        }
        self.keep(&mut m, &rel)?;
        self.save(&m)
    }

    /// Before the task's first command: copy the whole folder, so whatever
    /// the command changes can be put back.
    pub fn before_command(&self) -> Result<()> {
        let mut m = self.state.lock().unwrap();
        if m.listed.is_some() {
            return Ok(());
        }
        let all = walk(&self.root, MAX_COPY_FILES + 1);
        if all.len() > MAX_COPY_FILES {
            m.partial = true;
        }
        let mut bytes = 0u64;
        for rel in &all {
            if bytes > MAX_COPY_BYTES {
                m.partial = true;
                break;
            }
            bytes += self.keep(&mut m, rel)?;
        }
        m.listed = Some(all.into_iter().collect());
        self.save(&m)
    }

    /// True when commands ran on a folder too big to copy whole.
    pub fn partial(&self) -> bool {
        self.state.lock().unwrap().partial
    }

    /// What differs now from before the task.
    pub fn changes(&self) -> Vec<Change> {
        let m = self.state.lock().unwrap();
        let mut out = Vec::new();
        for (rel, before) in &m.files {
            let now = self.root.join(rel);
            match before {
                Before::Existed => {
                    if !now.is_file() {
                        out.push(Change {
                            path: rel.clone(),
                            kind: "removed".into(),
                        });
                    } else if std::fs::read(&now).ok()
                        != std::fs::read(self.dir.join("files").join(rel)).ok()
                    {
                        out.push(Change {
                            path: rel.clone(),
                            kind: "changed".into(),
                        });
                    }
                }
                Before::Absent => {
                    if now.is_file() {
                        out.push(Change {
                            path: rel.clone(),
                            kind: "added".into(),
                        });
                    }
                }
            }
        }
        if let Some(listed) = &m.listed {
            for rel in walk(&self.root, MAX_COPY_FILES * 2) {
                if !listed.contains(&rel) && !m.files.contains_key(&rel) {
                    out.push(Change {
                        path: rel,
                        kind: "added".into(),
                    });
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    /// Put the folder back as it was before the task, then drop the
    /// snapshot.
    pub fn undo(&self) -> Result<Undone> {
        let changes = self.changes();
        let m = self.state.lock().unwrap();
        let mut done = Undone::default();
        for c in &changes {
            let now = self.root.join(&c.path);
            match (c.kind.as_str(), m.files.get(&c.path)) {
                ("added", _) => {
                    std::fs::remove_file(&now).with_context(|| format!("removing {}", c.path))?;
                    done.removed += 1;
                }
                (_, Some(Before::Existed)) => {
                    if let Some(p) = now.parent() {
                        std::fs::create_dir_all(p)?;
                    }
                    std::fs::copy(self.dir.join("files").join(&c.path), &now)
                        .with_context(|| format!("putting back {}", c.path))?;
                    done.restored += 1;
                }
                _ => {}
            }
        }
        drop(m);
        let _ = std::fs::remove_dir_all(&self.dir);
        Ok(done)
    }
}

/// Drop snapshots of tasks last touched more than `days` ago.
pub fn prune(data_dir: &Path, days: i64) {
    let Ok(rd) = std::fs::read_dir(data_dir.join("snapshots")) else {
        return;
    };
    let cutoff =
        std::time::SystemTime::now() - std::time::Duration::from_secs(days.max(1) as u64 * 86_400);
    for e in rd.flatten() {
        let old = e
            .path()
            .join("manifest.json")
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| t < cutoff)
            .unwrap_or(false);
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("forge-snap-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (data, root) = (base.join("data"), base.join("folder"));
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("notes").join("a.txt"), "first").unwrap();
        std::fs::write(root.join("b.txt"), "keep me").unwrap();
        std::fs::write(root.join("node_modules").join("x.js"), "skip").unwrap();
        (data, root)
    }

    #[test]
    fn file_writes_and_commands_are_undone() {
        let (data, root) = dirs("undo");
        let snap = Snapshot::open(&data, 7, &root).unwrap();
        // A file tool changes one file and adds another.
        snap.before_write(&root.join("notes/a.txt")).unwrap();
        std::fs::write(root.join("notes/a.txt"), "changed").unwrap();
        snap.before_write(&root.join("new.txt")).unwrap();
        std::fs::write(root.join("new.txt"), "new").unwrap();
        // A command removes one file and makes another.
        snap.before_command().unwrap();
        std::fs::remove_file(root.join("b.txt")).unwrap();
        std::fs::write(root.join("made-by-command.txt"), "x").unwrap();
        // Reopened later, as the window would.
        assert!(exists(&data, 7));
        let snap = Snapshot::open(&data, 7, Path::new("/ignored")).unwrap();
        let kinds: Vec<(String, String)> = snap
            .changes()
            .into_iter()
            .map(|c| (c.path, c.kind))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("b.txt".into(), "removed".into()),
                ("made-by-command.txt".into(), "added".into()),
                ("new.txt".into(), "added".into()),
                ("notes/a.txt".into(), "changed".into()),
            ]
        );
        assert!(!snap.partial());
        let done = snap.undo().unwrap();
        assert_eq!(
            done,
            Undone {
                restored: 2,
                removed: 2
            }
        );
        assert_eq!(
            std::fs::read_to_string(root.join("notes/a.txt")).unwrap(),
            "first"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.txt")).unwrap(),
            "keep me"
        );
        assert!(!root.join("new.txt").exists() && !root.join("made-by-command.txt").exists());
        assert!(root.join("node_modules/x.js").exists());
        assert!(!exists(&data, 7));
    }

    #[test]
    fn a_file_named_another_way_is_still_kept() {
        let (data, root) = dirs("alias");
        let snap = Snapshot::open(&data, 9, &root).unwrap();
        // The same file, reached through its full, canonical path.
        let other = root.canonicalize().unwrap().join("notes").join("a.txt");
        let alias = root.join("notes").join("..").join("notes").join("a.txt");
        snap.before_write(&other).unwrap();
        snap.before_write(&alias).unwrap();
        std::fs::write(&other, "changed").unwrap();
        let kinds: Vec<String> = snap.changes().into_iter().map(|c| c.path).collect();
        assert_eq!(kinds, vec!["notes/a.txt".to_string()]);
    }

    #[test]
    fn paths_outside_the_folder_are_ignored() {
        let (data, root) = dirs("outside");
        let snap = Snapshot::open(&data, 8, &root).unwrap();
        snap.before_write(&root.join("../elsewhere.txt")).unwrap();
        snap.before_write(Path::new("/tmp/x")).unwrap();
        assert!(snap.changes().is_empty());
    }
}
