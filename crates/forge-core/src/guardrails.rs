//! The guardrails kit: a linter, a type check and tests set up in a code
//! folder before models work in it, so mistakes are caught by tools and
//! not argued about in chat.
//!
//! The kit is one file, `.forge/guardrails.py`. It looks at the folder each
//! time it runs and checks what is there: Python with ruff, ty and pytest
//! (or a compile of every file when there are no tests yet), Rust with
//! clippy and cargo test, JavaScript and TypeScript with tsc and the
//! project's own lint and test scripts. A tool that isn't installed where
//! the check runs is skipped and said so, never failed. With the file in a
//! folder, Forge uses it as the folder's check (unless the project has its
//! own check command set): a step is only done when it passes.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::quiet::NoWindow;

/// Where the kit lives in a folder.
pub const FILE: &str = ".forge/guardrails.py";

/// The check command that runs it.
pub const COMMAND: &str = "python .forge/guardrails.py";

/// The kit itself.
pub const SCRIPT: &str = include_str!("guardrails.py");

/// The kit's path in `dir`.
pub fn path_in(dir: &Path) -> PathBuf {
    dir.join(".forge").join("guardrails.py")
}

/// A folder the kit may look in or write to: a full path with no `..`
/// steps (project and epic folders always are), so a bad setting can't send
/// it somewhere else.
pub fn usable(dir: &Path) -> Result<PathBuf> {
    use std::path::Component;
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir)) {
        anyhow::bail!("{} is not a full folder path", dir.display());
    }
    Ok(dir.components().collect())
}

/// The check command for `dir` when the kit is set up there.
pub fn command_in(dir: &Path) -> Option<String> {
    path_in(dir).is_file().then(|| COMMAND.to_string())
}

/// One check the kit runs, for the window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Piece {
    /// `lint`, `types` or `tests`.
    pub key: &'static str,
    /// What it checks, in plain words.
    pub label: String,
    /// The program that does it.
    pub tool: String,
    /// Found on this PC (it may still be in a task's container).
    pub on_pc: bool,
}

/// The kit in a folder: what it would check, and whether it is there.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub folder: String,
    pub installed: bool,
    /// Set up from an older Forge: Set up again brings the new one.
    pub outdated: bool,
    /// `python`, `rust`, `javascript`; empty for a folder with no code yet.
    pub languages: Vec<&'static str>,
    pub pieces: Vec<Piece>,
    pub command: &'static str,
}

/// Folders the kit never looks in.
const SKIP: [&str; 9] = [
    ".git",
    ".forge",
    ".venv",
    "venv",
    "node_modules",
    "target",
    "__pycache__",
    ".ruff_cache",
    "dist",
];

/// Whether `dir` has a file ending `ext` within a few levels.
fn has_ext(dir: &Path, ext: &str, depth: usize) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let p = e.path();
        if p.is_dir() {
            if depth > 0 && !SKIP.contains(&name.as_str()) && has_ext(&p, ext, depth - 1) {
                return true;
            }
        } else if name.to_lowercase().ends_with(ext) {
            return true;
        }
    }
    false
}

/// The languages in a folder, as the kit sees them.
pub fn languages(dir: &Path) -> Vec<&'static str> {
    let mut out = Vec::new();
    if dir.join("pyproject.toml").is_file() || has_ext(dir, ".py", 3) {
        out.push("python");
    }
    if dir.join("Cargo.toml").is_file() {
        out.push("rust");
    }
    if dir.join("package.json").is_file() {
        out.push("javascript");
    }
    out
}

fn found(name: &str) -> bool {
    crate::tools::on_path(name).is_some()
}

/// What the kit would run in `dir`.
pub fn status(dir: &Path) -> Status {
    let langs = languages(dir);
    let uv = found("uvx");
    let mut pieces = Vec::new();
    for l in &langs {
        match *l {
            "python" => {
                pieces.push(Piece {
                    key: "lint",
                    label: "Python lint: unused names, likely bugs, bad imports".into(),
                    tool: "ruff".into(),
                    on_pc: found("ruff") || uv,
                });
                pieces.push(Piece {
                    key: "types",
                    label: "Python type check: wrong types, missing attributes, typos in names"
                        .into(),
                    tool: "ty".into(),
                    on_pc: found("ty") || uv,
                });
                pieces.push(Piece {
                    key: "tests",
                    label: "Python tests (pytest), or a compile of every file while there are none"
                        .into(),
                    tool: "pytest".into(),
                    on_pc: found("pytest") || found("python"),
                });
            }
            "rust" => {
                pieces.push(Piece {
                    key: "lint",
                    label: "Rust lint, warnings count as errors".into(),
                    tool: "cargo clippy".into(),
                    on_pc: found("cargo"),
                });
                pieces.push(Piece {
                    key: "tests",
                    label: "Rust tests".into(),
                    tool: "cargo test".into(),
                    on_pc: found("cargo"),
                });
            }
            _ => {
                pieces.push(Piece {
                    key: "types",
                    label: "TypeScript type check, when there is a tsconfig.json".into(),
                    tool: "tsc".into(),
                    on_pc: found("npx"),
                });
                pieces.push(Piece {
                    key: "tests",
                    label: "The project's own lint and test scripts".into(),
                    tool: "npm".into(),
                    on_pc: found("npm"),
                });
            }
        }
    }
    let path = path_in(dir);
    let installed = path.is_file();
    let outdated = installed
        && std::fs::read_to_string(&path)
            .map(|t| t.replace("\r\n", "\n") != SCRIPT.replace("\r\n", "\n"))
            .unwrap_or(true);
    Status {
        folder: dir.to_string_lossy().into_owned(),
        installed,
        outdated,
        languages: langs,
        pieces,
        command: COMMAND,
    }
}

/// What setting the kit up did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Applied {
    pub written: String,
    /// Committed to the folder's git repository, so task branches have it.
    pub committed: bool,
    /// Why it was not committed, when the folder is a repository.
    pub commit_problem: Option<String>,
}

/// Write the kit into `dir`. In a git repository it is committed (that one
/// file only), because tasks work on branches made from commits and would
/// not see a file that is only on disk.
pub async fn apply(dir: &Path) -> Result<Applied> {
    if !dir.is_dir() {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    }
    let path = path_in(dir);
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).with_context(|| format!("making {}", p.display()))?;
    }
    std::fs::write(&path, SCRIPT).with_context(|| format!("writing {}", path.display()))?;
    let mut out = Applied {
        written: path.to_string_lossy().into_owned(),
        ..Default::default()
    };
    if crate::workspace::is_git_repo(dir).await {
        match commit(dir).await {
            Ok(()) => out.committed = true,
            Err(e) => out.commit_problem = Some(format!("{e:#}")),
        }
    }
    Ok(out)
}

async fn git(dir: &Path, args: &[&str]) -> Result<std::process::Output> {
    tokio::process::Command::new("git")
        .no_window()
        .current_dir(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .context("starting git")
}

async fn commit(dir: &Path) -> Result<()> {
    let add = git(dir, &["add", "--", FILE]).await?;
    if !add.status.success() {
        anyhow::bail!(
            "git add failed: {}",
            String::from_utf8_lossy(&add.stderr).trim()
        );
    }
    // Nothing to commit when the same kit is already committed.
    let diff = git(dir, &["diff", "--cached", "--quiet", "--", FILE]).await?;
    if diff.status.success() {
        return Ok(());
    }
    let c = git(
        dir,
        &[
            "commit",
            "-m",
            "Add Forge guardrails: lint, type check and tests",
            "--",
            FILE,
        ],
    )
    .await?;
    if !c.status.success() {
        let err = String::from_utf8_lossy(&c.stderr);
        anyhow::bail!(
            "git commit failed: {}",
            err.lines().last().unwrap_or("").trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usable_needs_a_full_path_without_parent_steps() {
        assert!(usable(Path::new("relative/folder")).is_err());
        let here = std::env::temp_dir();
        assert!(usable(&here.join("a").join("..").join("b")).is_err());
        assert_eq!(usable(&here.join("a")).unwrap(), here.join("a"));
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge-guard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn sees_each_language_and_skips_build_folders() {
        let d = scratch("langs");
        let d = d.as_path();
        assert!(languages(d).is_empty());
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("node_modules/x/a.py"), "").unwrap();
        assert!(languages(d).is_empty(), "node_modules doesn't count");
        std::fs::create_dir_all(d.join("src/app")).unwrap();
        std::fs::write(d.join("src/app/main.py"), "print(1)").unwrap();
        std::fs::write(d.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(languages(d), vec!["python", "rust"]);
        let s = status(d);
        assert!(!s.installed);
        assert_eq!(
            s.pieces.iter().map(|p| p.key).collect::<Vec<_>>(),
            vec!["lint", "types", "tests", "lint", "tests"]
        );
    }

    #[tokio::test]
    async fn apply_writes_the_kit_and_it_becomes_the_check() {
        let d = scratch("apply");
        let d = d.as_path();
        assert_eq!(command_in(d), None);
        let a = apply(d).await.unwrap();
        assert!(!a.committed && a.commit_problem.is_none());
        assert_eq!(command_in(d).as_deref(), Some(COMMAND));
        let s = status(d);
        assert!(s.installed && !s.outdated);
        std::fs::write(path_in(d), "# old").unwrap();
        assert!(status(d).outdated);
    }

    #[test]
    fn the_kit_is_python_that_names_each_check() {
        for want in ["ruff", "ty", "pytest", "compile(", "clippy", "tsc", "SKIP"] {
            assert!(SCRIPT.contains(want), "{want}");
        }
    }
}
