//! The newest pictures in a task's or a project's folder: screenshots,
//! renders, charts and mockups a task made or you dropped there, newest
//! first, for the Newest pictures card.
//!
//! The look is kept light: it never searches your home folder itself or a
//! whole drive, skips folders full of things that are never yours to look
//! at (`.git`, `node_modules`, `target`, virtual environments), stops after
//! a few thousand files, and a big folder is looked through less often
//! (what was found is kept for a while). Only the names, times and sizes
//! are read here; a picture's bytes are read when the window shows it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use serde::Serialize;

/// Most pictures kept for the card.
pub const MOST: usize = 12;
/// Files looked at in one search before it stops.
const MOST_FILES: usize = 20_000;
/// How deep into the folder it looks.
const DEPTH: usize = 6;
/// A picture bigger than this isn't shown.
pub const MAX_BYTES: u64 = 25 * 1024 * 1024;
/// Folders never looked in.
const SKIP: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".tox",
    "dist-packages",
    "site-packages",
    ".cache",
    ".idea",
    ".vs",
    "obj",
];

/// One picture found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Picture {
    /// Its path inside the folder, with `/` between parts.
    pub rel: String,
    pub name: String,
    pub modified: DateTime<Utc>,
    pub bytes: u64,
}

/// What a search found.
#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub pictures: Vec<Picture>,
    /// Files it looked at.
    pub looked_at: usize,
    /// It stopped before the end of a very big folder.
    pub cut_short: bool,
    /// Why it didn't look at all (home folder, a drive, no folder).
    pub skipped: Option<String>,
}

/// The picture types the card shows, and how each is served.
pub fn mime_of(name: &str) -> Option<&'static str> {
    match name.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

/// Why a folder is too big a place to search: a whole drive or the home
/// folder itself.
pub fn too_wide(folder: &Path, home: Option<&Path>) -> Option<&'static str> {
    if folder.parent().is_none() || folder.components().count() <= 1 {
        return Some("it is a whole drive");
    }
    if home.is_some_and(|h| same(h, folder)) {
        return Some("it is your home folder");
    }
    None
}

fn same(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// Search a folder now.
pub fn search(folder: &Path, home: Option<&Path>) -> Found {
    if let Some(why) = too_wide(folder, home) {
        return Found {
            pictures: Vec::new(),
            looked_at: 0,
            cut_short: false,
            skipped: Some(format!(
                "Forge doesn't search {} for pictures because {why}.",
                folder.display()
            )),
        };
    }
    let mut found: Vec<Picture> = Vec::new();
    let mut looked_at = 0;
    let mut cut_short = false;
    let mut stack: Vec<(PathBuf, usize)> = vec![(folder.to_path_buf(), 0)];
    'walk: while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            looked_at += 1;
            if looked_at > MOST_FILES {
                cut_short = true;
                break 'walk;
            }
            let Ok(kind) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().to_string();
            if kind.is_dir() {
                if depth + 1 < DEPTH && !SKIP.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                    stack.push((e.path(), depth + 1));
                }
                continue;
            }
            if !kind.is_file() || mime_of(&name).is_none() {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if meta.len() == 0 || meta.len() > MAX_BYTES {
                continue;
            }
            let modified: DateTime<Utc> = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH).into();
            let rel = e
                .path()
                .strip_prefix(folder)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| name.clone());
            found.push(Picture {
                rel,
                name,
                modified,
                bytes: meta.len(),
            });
        }
    }
    found.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.rel.cmp(&b.rel)));
    found.truncate(MOST);
    Found {
        pictures: found,
        looked_at,
        cut_short,
        skipped: None,
    }
}

/// Your home folder, which is never searched itself.
pub fn home_folder() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}

/// How long a search is kept: a few seconds for a small folder, up to a
/// couple of minutes for one with thousands of files.
fn keep_for(looked_at: usize) -> Duration {
    Duration::from_secs((5 + looked_at as u64 / 100).min(120))
}

static KEPT: Mutex<Option<HashMap<PathBuf, (Instant, Found)>>> = Mutex::new(None);

/// The newest pictures, from a recent search of the same folder when
/// there is one.
pub fn newest(folder: &Path, home: Option<&Path>) -> Found {
    let now = Instant::now();
    if let Ok(mut kept) = KEPT.lock() {
        let map = kept.get_or_insert_with(HashMap::new);
        if let Some((at, f)) = map.get(folder) {
            if now.duration_since(*at) < keep_for(f.looked_at) {
                return f.clone();
            }
        }
    }
    let f = search(folder, home);
    if let Ok(mut kept) = KEPT.lock() {
        let map = kept.get_or_insert_with(HashMap::new);
        map.retain(|_, (at, f)| now.duration_since(*at) < keep_for(f.looked_at));
        if map.len() < 64 {
            map.insert(folder.to_path_buf(), (now, f.clone()));
        }
    }
    f
}

/// A picture's file, when `rel` names a picture inside the folder: never
/// a path out of it.
pub fn file_in(folder: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains(':')
        || rel.split('/').any(|p| p == ".." || p.is_empty())
        || mime_of(&rel).is_none()
    {
        return None;
    }
    let path = folder.join(&rel);
    let real = path.canonicalize().ok()?;
    let root = folder.canonicalize().ok()?;
    (real.starts_with(&root) && real.is_file()).then_some(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh empty folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge-pics-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_the_newest_and_skips_what_isnt_yours() {
        let dir = scratch("newest");
        let d = dir.as_path();
        std::fs::create_dir_all(d.join("shots")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/pkg")).unwrap();
        std::fs::write(d.join("old.png"), b"x").unwrap();
        std::fs::write(d.join("node_modules/pkg/logo.png"), b"x").unwrap();
        std::fs::write(d.join("notes.txt"), b"x").unwrap();
        std::fs::write(d.join("empty.png"), b"").unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(d.join("old.png"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        std::fs::write(d.join("shots/new.JPG"), b"x").unwrap();
        let f = search(d, None);
        let names: Vec<&str> = f.pictures.iter().map(|p| p.rel.as_str()).collect();
        assert_eq!(names, vec!["shots/new.JPG", "old.png"]);
        assert!(!f.cut_short);
    }

    #[test]
    fn never_the_home_folder_or_a_drive() {
        let dir = scratch("home");
        let f = search(&dir, Some(&dir));
        assert!(f.skipped.unwrap().contains("home folder"));
        assert!(too_wide(Path::new("/"), None).is_some());
    }

    #[test]
    fn only_pictures_inside_the_folder() {
        let dir = scratch("inside");
        let d = dir.join("p");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.png"), b"x").unwrap();
        std::fs::write(dir.join("out.png"), b"x").unwrap();
        std::fs::write(d.join("a.txt"), b"x").unwrap();
        assert!(file_in(&d, "a.png").is_some());
        assert!(file_in(&d, "../out.png").is_none());
        assert!(file_in(&d, "a.txt").is_none());
        assert!(file_in(&d, "/etc/passwd.png").is_none());
        assert!(file_in(&d, "C:/x.png").is_none());
    }
}
