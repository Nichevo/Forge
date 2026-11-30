//! The mockup studio: every HTML mockup a task writes is kept as a
//! numbered version, with a screenshot, so you can look at it in the
//! window, compare versions, pin comments on it and approve it before
//! anything is built.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Result;

use crate::store::{Mockup, Store};

/// Most mockups kept from one run.
const MAX_PER_RUN: usize = 10;
/// Largest mockup file kept.
const MAX_BYTES: u64 = 3 * 1024 * 1024;

/// Folders never searched for mockups.
const SKIP: [&str; 8] = [
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
];

/// HTML files under `workspace` changed since `since`, as paths relative
/// to it, newest first.
pub fn changed_html(workspace: &Path, since: SystemTime) -> Vec<PathBuf> {
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut stack = vec![(workspace.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(meta) = e.metadata() else { continue };
            let name = e.file_name().to_string_lossy().to_string();
            if meta.is_dir() {
                if depth < 4 && !SKIP.contains(&name.as_str()) && !name.starts_with('.') {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let html = name.to_ascii_lowercase();
            if !(html.ends_with(".html") || html.ends_with(".htm")) || meta.len() > MAX_BYTES {
                continue;
            }
            if let Ok(modified) = meta.modified() {
                if modified >= since {
                    if let Ok(rel) = path.strip_prefix(workspace) {
                        found.push((modified, rel.to_path_buf()));
                    }
                }
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found
        .into_iter()
        .map(|(_, p)| p)
        .take(MAX_PER_RUN)
        .collect()
}

/// Where a task's saved mockups live.
pub fn dir_for(data_dir: &Path, task_id: i64) -> PathBuf {
    data_dir.join("mockups").join(format!("task-{task_id}"))
}

/// Keep each HTML file the run wrote as a new version, with a screenshot
/// when a browser is available. Returns the versions saved.
pub async fn capture(
    store: &mut Store,
    data_dir: &Path,
    task_id: i64,
    run_id: i64,
    workspace: &Path,
    since: SystemTime,
    browser: Option<(&Path, &Path)>,
) -> Result<Vec<Mockup>> {
    let mut saved = Vec::new();
    let dir = dir_for(data_dir, task_id);
    for rel in changed_html(workspace, since) {
        let name = rel.to_string_lossy().replace('\\', "/");
        let src = workspace.join(&rel);
        // Skip a file that has not changed since its last version.
        let bytes = std::fs::read(&src)?;
        let latest = store
            .list_mockups(Some(task_id))?
            .into_iter()
            .find(|m| m.name == name);
        if let Some(m) = &latest {
            if std::fs::read(&m.file).ok().as_deref() == Some(bytes.as_slice()) {
                continue;
            }
        }
        std::fs::create_dir_all(&dir)?;
        let next = latest.map(|m| m.version + 1).unwrap_or(1);
        let stem: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let file = dir.join(format!("v{next}-{stem}"));
        std::fs::write(&file, &bytes)?;
        let mut shot = None;
        if let Some((browser, profile)) = browser {
            let png = file.with_extension("png");
            let url = url_for(&file);
            if crate::browser::screenshot(browser, profile, &url, &png, 1280, 800)
                .await
                .is_ok()
            {
                shot = Some(png.to_string_lossy().into_owned());
            }
        }
        saved.push(store.add_mockup(
            task_id,
            Some(run_id),
            &name,
            &file.to_string_lossy(),
            shot.as_deref(),
        )?);
    }
    Ok(saved)
}

fn url_for(file: &Path) -> String {
    let p = file.to_string_lossy().replace('\\', "/");
    if p.starts_with('/') {
        format!("file://{p}")
    } else {
        format!("file:///{p}")
    }
}

/// The note a task gets when you ask for changes: each pinned comment,
/// where it is, and what was there.
pub fn change_request(
    m: &Mockup,
    comments: &[crate::store::MockupComment],
    general: &str,
) -> String {
    let mut out = format!(
        "Changes asked for on mockup {} (version {}). Update that file; keep what is not mentioned.\n",
        m.name, m.version
    );
    if !general.trim().is_empty() {
        out.push_str(&format!("\nOverall: {}\n", general.trim()));
    }
    for (i, c) in comments.iter().enumerate() {
        let place = format!("{} across, {} down", pct(c.x), pct(c.y));
        match &c.target {
            Some(t) if !t.is_empty() => {
                out.push_str(&format!("\n{}. At {t} ({place}): {}", i + 1, c.body))
            }
            _ => out.push_str(&format!("\n{}. At {place}: {}", i + 1, c.body)),
        }
    }
    out
}

fn pct(v: f64) -> String {
    format!("{}%", (v * 100.0).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewTask;

    #[tokio::test]
    async fn html_a_run_writes_becomes_numbered_versions() {
        let tmp = std::env::temp_dir().join(format!("forge-mockups-{}", std::process::id()));
        let ws = tmp.join("ws");
        std::fs::create_dir_all(ws.join("design")).unwrap();
        std::fs::create_dir_all(ws.join("node_modules")).unwrap();
        std::fs::write(ws.join("node_modules/skip.html"), "x").unwrap();
        let mut store = Store::open_in_memory().unwrap();
        let task = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Mock up settings".into(),
                ..Default::default()
            })
            .unwrap();
        let since = SystemTime::now() - std::time::Duration::from_secs(1);
        std::fs::write(ws.join("design/settings.html"), "<h1>One</h1>").unwrap();
        let v = capture(&mut store, &tmp, task.id, 1, &ws, since, None)
            .await
            .unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "design/settings.html");
        assert_eq!(v[0].version, 1);
        // Unchanged: no new version.
        assert!(capture(&mut store, &tmp, task.id, 2, &ws, since, None)
            .await
            .unwrap()
            .is_empty());
        std::fs::write(ws.join("design/settings.html"), "<h1>Two</h1>").unwrap();
        let v = capture(&mut store, &tmp, task.id, 3, &ws, since, None)
            .await
            .unwrap();
        assert_eq!(v[0].version, 2);
        assert_eq!(std::fs::read_to_string(&v[0].file).unwrap(), "<h1>Two</h1>");

        let id = v[0].id;
        store
            .add_mockup_comment(id, 0.5, 0.1, Some("button \"Save\""), "Make it bigger")
            .unwrap();
        let note = change_request(&v[0], &store.list_mockup_comments(id).unwrap(), "Darker");
        assert!(note.contains("version 2"));
        assert!(note.contains("At button \"Save\" (50% across, 10% down): Make it bigger"));
        assert!(note.contains("Overall: Darker"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
