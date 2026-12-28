//! Done means checked. Which check a finished step gets, where it runs (the
//! task's container or this PC), a second run on a fresh copy of a git
//! branch so leftovers can't make it pass, and the files a step was
//! expected to leave behind. A failed check runs again on its own to tell
//! busy from broken (`rerun.rs`), and a step that changed its tests or
//! check is checked against the old ones too (`kept.rs`).

pub mod kept;
pub mod rerun;

use std::path::{Path, PathBuf};

use anyhow::Result;

#[cfg(windows)]
use crate::quiet::NoWindow;
use crate::tools::Toolbox;
use crate::workspace::{self, CheckResult, Workspace};

/// The line in a step's spec that names the files it must leave behind.
pub const EXPECTED: &str = "Expected files:";

/// The files a step's spec says it must leave behind, from a line such as
/// `Expected files: report.md, out/summary.csv`.
pub fn expected_files(spec: &str) -> Vec<String> {
    spec.lines()
        .filter_map(|l| l.trim().strip_prefix(EXPECTED))
        .flat_map(|rest| rest.split(','))
        .map(|f| f.trim().trim_matches('`').trim().to_string())
        .filter(|f| !f.is_empty() && !f.contains(".."))
        .collect()
}

/// Expected files that are missing or empty in `dir`.
pub fn missing_files(dir: &Path, files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|f| {
            let p = dir.join(f.trim_start_matches(['/', '\\']));
            match std::fs::metadata(&p) {
                Ok(m) if m.is_dir() => {
                    std::fs::read_dir(&p).map_or(true, |mut d| d.next().is_none())
                }
                Ok(m) => m.len() == 0,
                Err(_) => true,
            }
        })
        .cloned()
        .collect()
}

/// Run a check where the task's commands run: in its container when it has
/// one for this command, else on this PC.
pub async fn run_where(toolbox: &Toolbox, dir: &Path, cmd: &str) -> CheckResult {
    if let Some(plan) = toolbox.sandbox.as_ref().filter(|_| toolbox.contained(cmd)) {
        return match crate::sandbox::run_shell(
            plan,
            cmd,
            &[],
            std::time::Duration::from_secs(30 * 60),
        )
        .await
        {
            Ok(r) => {
                let mut out = r.stdout;
                out.push_str(&r.stderr);
                if r.timed_out {
                    out.push_str("\n(stopped after 30 minutes)");
                }
                CheckResult {
                    command: cmd.to_string(),
                    passed: !r.timed_out && r.exit_code == Some(0),
                    output: crate::tools::truncate_middle(&out, 8_000),
                }
            }
            Err(e) => failed(cmd, &format!("{e:#}")),
        };
    }
    workspace::run_check(dir, cmd)
        .await
        .unwrap_or_else(|e| failed(cmd, &format!("{e:#}")))
}

fn failed(cmd: &str, why: &str) -> CheckResult {
    CheckResult {
        command: cmd.to_string(),
        passed: false,
        output: why.to_string(),
    }
}

/// Folders of installed packages a fresh copy borrows from the task's
/// folder rather than install again.
const BORROWED: [&str; 3] = ["node_modules", ".venv", "venv"];

/// Run the check again on a fresh copy of a git task's work: the branch,
/// its uncommitted changes and new files, but nothing git ignores (build
/// leftovers, caches). Package folders are borrowed and Rust builds share
/// the task's `target`. None when there is no branch to copy.
pub async fn fresh_check(w: &Workspace, cmd: &str) -> Result<Option<CheckResult>> {
    if w.branch.is_none() {
        return Ok(None);
    }
    let dir = std::env::temp_dir().join(format!(
        "forge-fresh-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let dir_s = dir.to_string_lossy().to_string();
    // The working changes as a commit, without touching the folder.
    let stash = workspace::git(&w.path, &["stash", "create"]).await?;
    let at = if stash.trim().is_empty() {
        "HEAD".to_string()
    } else {
        stash.trim().to_string()
    };
    workspace::git(&w.path, &["worktree", "add", "--detach", &dir_s, &at]).await?;
    let mut links: Vec<PathBuf> = Vec::new();
    let result = async {
        // New files git does not ignore.
        let new = workspace::git(&w.path, &["ls-files", "--others", "--exclude-standard"]).await?;
        for f in new.lines().map(str::trim).filter(|f| !f.is_empty()) {
            let to = dir.join(f);
            if let Some(p) = to.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::copy(w.path.join(f), &to)?;
        }
        for b in BORROWED {
            let from = w.path.join(b);
            let to = dir.join(b);
            if from.is_dir() && !to.exists() && link_dir(&from, &to).await.is_ok() {
                links.push(to);
            }
        }
        let mut env = Vec::new();
        if w.path.join("Cargo.toml").is_file() {
            env.push((
                "CARGO_TARGET_DIR".to_string(),
                w.path.join("target").to_string_lossy().to_string(),
            ));
        }
        workspace::run_check_env(&dir, cmd, &env).await
    }
    .await;
    // Take the links away first, so removing the copy never reaches into
    // the task's own folders.
    for l in &links {
        unlink_dir(l);
    }
    let _ = workspace::git(&w.path, &["worktree", "remove", "--force", &dir_s]).await;
    let _ = std::fs::remove_dir_all(&dir);
    let _ = workspace::git(&w.path, &["worktree", "prune"]).await;
    Ok(Some(result?))
}

async fn link_dir(from: &Path, to: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        // A junction needs no admin rights.
        let ok = tokio::process::Command::new("cmd")
            .no_window()
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(to)
            .arg(from)
            .output()
            .await?
            .status
            .success();
        anyhow::ensure!(ok, "could not link {}", from.display());
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(from, to)?;
        Ok(())
    }
}

fn unlink_dir(link: &Path) {
    #[cfg(windows)]
    {
        // Removing a junction as a folder removes only the junction.
        let _ = std::fs::remove_dir(link);
    }
    #[cfg(not(windows))]
    {
        let _ = std::fs::remove_file(link);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_files_are_read_from_the_spec() {
        let spec =
            "Write the report.\nExpected files: report.md, `out/sum.csv`\nexpected files: no";
        assert_eq!(expected_files(spec), vec!["report.md", "out/sum.csv"]);
        assert!(expected_files("Expected files: ../secret").is_empty());
        let d = tempfile_dir();
        std::fs::write(d.join("report.md"), "hi").unwrap();
        std::fs::write(d.join("empty.txt"), "").unwrap();
        let want = vec![
            "report.md".to_string(),
            "empty.txt".into(),
            "gone.md".into(),
        ];
        assert_eq!(missing_files(&d, &want), vec!["empty.txt", "gone.md"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn plain_python_tests_get_a_check() {
        let d = tempfile_dir();
        std::fs::create_dir_all(d.join("tests")).unwrap();
        std::fs::write(d.join("tests").join("test_tool.py"), "").unwrap();
        let c = crate::feedback::guess_check(&d).unwrap();
        assert!(c.contains("unittest discover -s tests"), "{c}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    async fn sh(dir: &Path, cmd: &str) {
        let ok = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .current_dir(dir)
            .output()
            .await
            .unwrap()
            .status
            .success();
        assert!(ok, "{cmd}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_fresh_copy_catches_leftovers() {
        let d = tempfile_dir();
        sh(
            &d,
            "git init -q && git config user.email t@t && git config user.name t \
                && printf 'cache/\\n' > .gitignore && mkdir cache && echo x > cache/needed \
                && echo a > kept.txt && git add -A && git commit -qm one",
        )
        .await;
        // New, not yet committed: carried over to the copy.
        std::fs::write(d.join("new.txt"), "b").unwrap();
        let w = Workspace {
            path: d.clone(),
            branch: Some("main".into()),
            base: None,
            repo: Some(d.clone()),
            fresh: false,
        };
        let ok = fresh_check(&w, "test -f kept.txt && test -f new.txt")
            .await
            .unwrap()
            .unwrap();
        assert!(ok.passed, "{}", ok.output);
        // Passes in the folder only because of an ignored leftover.
        let bad = fresh_check(&w, "test -f cache/needed")
            .await
            .unwrap()
            .unwrap();
        assert!(!bad.passed);
        assert!(
            d.join("cache/needed").is_file(),
            "the task's folder is untouched"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    fn tempfile_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "forge-checks-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}
