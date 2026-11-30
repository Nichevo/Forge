//! Backups: a copy of Forge's database, its settings and the memory folder
//! (with the memory's history), made every night and on demand. The
//! newest ones are kept. Point `[backup] dir` at another drive, or at a
//! OneDrive or Dropbox folder, to have them kept off this PC too.
//!
//! To bring one back: stop Forge, copy `forge.db` and `forge.toml` back
//! into the data folder and `memory` over the memory folder, and start it.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// `[backup]` settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BackupConfig {
    /// When to make one (cron form). Empty turns nightly backups off.
    pub cron: String,
    /// How many to keep; older ones are removed.
    pub keep: usize,
    /// Where they go. Defaults to `backups` in the data folder.
    pub dir: Option<String>,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            cron: "30 2 * * *".into(),
            keep: 14,
            dir: None,
        }
    }
}

/// One backup.
#[derive(Debug, Clone, Serialize)]
pub struct Backup {
    pub name: String,
    pub path: PathBuf,
    /// Total size in bytes.
    pub bytes: u64,
    /// When it was made (from the folder's name), local time.
    pub made: String,
}

/// Where backups go.
pub fn dir(cfg: &BackupConfig, data_dir: &Path) -> PathBuf {
    match cfg.dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => data_dir.join("backups"),
    }
}

/// A backup folder's name: the local date and time, `2026-11-30-0230`.
fn is_backup_name(name: &str) -> bool {
    let b = name.as_bytes();
    name.len() >= 15
        && b[..15].iter().enumerate().all(|(i, c)| match i {
            4 | 7 | 10 => *c == b'-',
            _ => c.is_ascii_digit(),
        })
}

/// Make a backup now. `config` is the settings file, if there is one.
pub fn run(
    store: &Store,
    cfg: &BackupConfig,
    data_dir: &Path,
    config: Option<&Path>,
    memory_dir: Option<&Path>,
) -> Result<Backup> {
    let root = dir(cfg, data_dir);
    std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
    let stamp = Local::now().format("%Y-%m-%d-%H%M").to_string();
    let mut name = stamp.clone();
    let mut n = 2;
    while root.join(&name).exists() {
        name = format!("{stamp}-{n}");
        n += 1;
    }
    let target = root.join(&name);
    // Written to a temporary name first, so a half-made backup is never
    // mistaken for a whole one.
    let partial = root.join(format!(".{name}.partial"));
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir_all(&partial)?;
    let made = (|| -> Result<()> {
        store
            .vacuum_into(&partial.join("forge.db"))
            .context("copying the database")?;
        if let Some(c) = config.filter(|c| c.is_file()) {
            std::fs::copy(c, partial.join("forge.toml")).context("copying forge.toml")?;
        }
        if let Some(m) = memory_dir.filter(|m| m.is_dir()) {
            if partial.starts_with(m) {
                bail!("the backup folder is inside the memory folder");
            }
            copy_dir(m, &partial.join("memory")).context("copying the memory folder")?;
        }
        Ok(())
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, &target)?;
    prune(&root, cfg.keep.max(1))?;
    Ok(Backup {
        bytes: size(&target),
        made: made_from(&name),
        name,
        path: target,
    })
}

fn made_from(name: &str) -> String {
    // 2026-11-30-0230 -> 2026-11-30 02:30
    if name.len() >= 15 {
        format!("{} {}:{}", &name[..10], &name[11..13], &name[13..15])
    } else {
        name.to_string()
    }
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let kind = e.file_type()?;
        let dest = to.join(e.file_name());
        if kind.is_dir() {
            copy_dir(&e.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(e.path(), &dest)?;
        }
    }
    Ok(())
}

fn size(p: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    std::fs::read_dir(p)
        .map(|rd| rd.flatten().map(|e| size(&e.path())).sum())
        .unwrap_or(0)
}

/// Backups, newest first.
pub fn list(cfg: &BackupConfig, data_dir: &Path) -> Vec<Backup> {
    let root = dir(cfg, data_dir);
    let mut out: Vec<Backup> = std::fs::read_dir(&root)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().join("forge.db").is_file())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    is_backup_name(&name).then(|| Backup {
                        bytes: size(&e.path()),
                        made: made_from(&name),
                        path: e.path(),
                        name,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

/// When the newest backup was made.
pub fn last_made(cfg: &BackupConfig, data_dir: &Path) -> Option<chrono::DateTime<chrono::Utc>> {
    let b = list(cfg, data_dir).into_iter().next()?;
    let t = chrono::NaiveDateTime::parse_from_str(&b.name[..15], "%Y-%m-%d-%H%M").ok()?;
    use chrono::TimeZone;
    Local
        .from_local_datetime(&t)
        .earliest()
        .map(|d| d.with_timezone(&chrono::Utc))
}

/// Remove all but the newest `keep` backups. Only folders Forge made
/// (a dated name with a database in it) are ever removed.
fn prune(root: &Path, keep: usize) -> Result<()> {
    let mut names: Vec<String> = std::fs::read_dir(root)?
        .flatten()
        .filter(|e| e.path().join("forge.db").is_file())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| is_backup_name(n))
        .collect();
    names.sort();
    let extra = names.len().saturating_sub(keep);
    for n in names.into_iter().take(extra) {
        std::fs::remove_dir_all(root.join(&n))
            .with_context(|| format!("removing the old backup {n}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewTask;

    #[test]
    fn a_backup_copies_the_database_settings_and_memory_and_old_ones_go() {
        let tmp = std::env::temp_dir().join(format!("forge-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let data = tmp.join("data");
        std::fs::create_dir_all(data.join("memory/facts")).unwrap();
        std::fs::write(data.join("memory/facts/a.md"), "fact").unwrap();
        std::fs::write(data.join("forge.toml"), "default_model='m'\n").unwrap();
        let db = data.join("forge.db");
        let store = Store::open(&db).unwrap();
        store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Keep me".into(),
                ..Default::default()
            })
            .unwrap();
        let cfg = BackupConfig {
            keep: 2,
            dir: Some(tmp.join("elsewhere").to_string_lossy().into_owned()),
            ..Default::default()
        };
        let first = run(
            &store,
            &cfg,
            &data,
            Some(&data.join("forge.toml")),
            Some(&data.join("memory")),
        )
        .unwrap();
        assert!(first.path.starts_with(tmp.join("elsewhere")));
        assert_eq!(
            std::fs::read_to_string(first.path.join("memory/facts/a.md")).unwrap(),
            "fact"
        );
        assert!(first.path.join("forge.toml").is_file());
        let copy = Store::open(&first.path.join("forge.db")).unwrap();
        assert_eq!(copy.list_tasks(None).unwrap()[0].title, "Keep me");
        drop(copy);
        // Something that is not a backup is never removed.
        std::fs::create_dir_all(tmp.join("elsewhere/my-notes")).unwrap();
        for _ in 0..2 {
            run(&store, &cfg, &data, None, None).unwrap();
        }
        let left = list(&cfg, &data);
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(!left.iter().any(|b| b.name == first.name));
        assert!(tmp.join("elsewhere/my-notes").is_dir());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
