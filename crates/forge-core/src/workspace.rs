//! Where a task does its work.
//!
//! - A project whose folder is a git repository: each task gets its own git
//!   worktree on a branch `forge/task-<id>`, so tasks never touch your
//!   working copy or each other.
//! - A project folder that is not a git repository: the folder itself.
//! - No project folder: a fresh folder under Forge's data folder.
//!
//! When a task finishes, its changes are committed, merged or left alone
//! according to the profile's git freedom.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::permissions::GitFreedom;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Workspace {
    pub path: PathBuf,
    /// The task's branch, for git projects.
    pub branch: Option<String>,
    /// The branch the task started from.
    pub base: Option<String>,
    /// The repository's main folder, for git projects.
    pub repo: Option<PathBuf>,
}

const GIT_TIMEOUT: Duration = Duration::from_secs(120);

async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Forge")
        .env("GIT_AUTHOR_EMAIL", "forge@localhost")
        .env("GIT_COMMITTER_NAME", "Forge")
        .env("GIT_COMMITTER_EMAIL", "forge@localhost")
        .kill_on_drop(true);
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .context("git took too long")?
        .context("running git; is it installed?")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// True if `dir` is inside a git repository.
pub async fn is_git_repo(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--show-toplevel"]).await.is_ok()
}

fn safe_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

/// Set up (or reuse) the workspace for a task.
pub async fn prepare(
    data_dir: &Path,
    project: &str,
    root: Option<&Path>,
    task_id: i64,
    existing: Option<&str>,
) -> Result<Workspace> {
    if let Some(root) = root {
        if !root.is_dir() {
            bail!("project folder {} does not exist", root.display());
        }
        if is_git_repo(root).await {
            let repo = PathBuf::from(git(root, &["rev-parse", "--show-toplevel"]).await?);
            let base = git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
            let branch = format!("forge/task-{task_id}");
            let path = data_dir
                .join("worktrees")
                .join(format!("{}-task-{task_id}", safe_name(project)));
            if let Some(e) = existing {
                if Path::new(e).is_dir() {
                    return Ok(Workspace {
                        path: PathBuf::from(e),
                        branch: Some(branch),
                        base: Some(base),
                        repo: Some(repo),
                    });
                }
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let path_s = path.to_string_lossy().to_string();
            let branch_exists = git(&repo, &["rev-parse", "--verify", "--quiet", &branch])
                .await
                .is_ok();
            if branch_exists {
                git(&repo, &["worktree", "add", &path_s, &branch]).await?;
            } else {
                git(&repo, &["worktree", "add", "-b", &branch, &path_s, "HEAD"]).await?;
            }
            return Ok(Workspace {
                path,
                branch: Some(branch),
                base: Some(base),
                repo: Some(repo),
            });
        }
        return Ok(Workspace {
            path: root.to_path_buf(),
            branch: None,
            base: None,
            repo: None,
        });
    }
    let path = match existing {
        Some(e) => PathBuf::from(e),
        None => data_dir
            .join("workspaces")
            .join(format!("{}-task-{task_id}", safe_name(project))),
    };
    std::fs::create_dir_all(&path)?;
    Ok(Workspace {
        path,
        branch: None,
        base: None,
        repo: None,
    })
}

/// The result of a project's check command.
#[derive(Debug, Clone, Serialize)]
pub struct CheckResult {
    pub command: String,
    pub passed: bool,
    pub output: String,
}

/// Run the project's check command (e.g. `cargo test`) in the workspace.
pub async fn run_check(dir: &Path, command: &str) -> Result<CheckResult> {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd.current_dir(dir).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30 * 60), cmd.output())
        .await
        .context("the check took longer than 30 minutes")?
        .context("starting the check command")?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok(CheckResult {
        command: command.to_string(),
        passed: out.status.success(),
        output: crate::tools::truncate_middle(&text, 8_000),
    })
}

/// What happened to the task's changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Outcome {
    pub changed_files: usize,
    pub committed: bool,
    pub merged: bool,
    pub pushed: bool,
    pub summary: String,
}

/// Commit, merge and push the task's work as far as its git freedom allows.
/// Merging needs the check to have passed (`checks_passed`).
pub async fn finish(
    ws: &Workspace,
    freedom: GitFreedom,
    message: &str,
    checks_passed: bool,
) -> Result<Outcome> {
    let (Some(branch), Some(repo), Some(base)) = (&ws.branch, &ws.repo, &ws.base) else {
        return Ok(Outcome {
            changed_files: 0,
            committed: false,
            merged: false,
            pushed: false,
            summary: format!("Work is in {}.", ws.path.display()),
        });
    };
    let status = git(&ws.path, &["status", "--porcelain"]).await?;
    let changed_files = status.lines().filter(|l| !l.trim().is_empty()).count();
    let mut out = Outcome {
        changed_files,
        committed: false,
        merged: false,
        pushed: false,
        summary: String::new(),
    };
    if freedom < GitFreedom::Branch {
        out.summary = format!(
            "{changed_files} file(s) changed in {} and left uncommitted (git freedom: advise).",
            ws.path.display()
        );
        return Ok(out);
    }
    if changed_files > 0 {
        git(&ws.path, &["add", "-A"]).await?;
        git(&ws.path, &["commit", "-m", message]).await?;
        out.committed = true;
    }
    let ahead: usize = git(repo, &["rev-list", "--count", &format!("{base}..{branch}")])
        .await?
        .parse()
        .unwrap_or(0);
    if ahead == 0 {
        out.summary = "No changes to commit.".into();
        return Ok(out);
    }
    out.summary = format!("{ahead} commit(s) on branch {branch}.");
    if freedom < GitFreedom::MergeOnGreen {
        return Ok(out);
    }
    if !checks_passed {
        out.summary
            .push_str(" Not merged: the checks did not pass.");
        return Ok(out);
    }
    let current = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    let dirty = !git(repo, &["status", "--porcelain", "--untracked-files=no"])
        .await?
        .is_empty();
    if current != *base || dirty {
        out.summary.push_str(&format!(
            " Not merged: your copy of the project is not on a clean '{base}', so Forge left it alone."
        ));
        return Ok(out);
    }
    match git(repo, &["merge", "--ff-only", branch]).await {
        Ok(_) => {
            out.merged = true;
            out.summary = format!("Merged {ahead} commit(s) from {branch} into {base}.");
        }
        Err(_) => {
            out.summary.push_str(&format!(
                " Not merged: {base} has moved on; rebase or merge {branch} yourself."
            ));
            return Ok(out);
        }
    }
    if freedom >= GitFreedom::Full {
        let has_remote = !git(repo, &["remote"]).await?.is_empty();
        if has_remote {
            match git(repo, &["push"]).await {
                Ok(_) => {
                    out.pushed = true;
                    out.summary.push_str(" Pushed.");
                }
                Err(e) => out.summary.push_str(&format!(" Push failed: {e:#}")),
            }
        }
    }
    Ok(out)
}

/// Remove a task's worktree (its branch is kept).
pub async fn remove(ws: &Workspace) -> Result<()> {
    if let Some(repo) = &ws.repo {
        git(
            repo,
            &["worktree", "remove", "--force", &ws.path.to_string_lossy()],
        )
        .await?;
    }
    Ok(())
}

/// The task worktrees Forge has made: each task id with its folder.
pub fn task_worktrees(data_dir: &Path) -> Vec<(i64, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(data_dir.join("worktrees")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let id = name.rsplit_once("-task-")?.1.parse().ok()?;
            Some((id, e.path()))
        })
        .collect()
}

/// Remove a finished task's worktree folder. Its branch, with everything
/// it committed, stays in the project's repository.
pub async fn remove_worktree(path: &Path) -> Result<()> {
    let common = git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    let repo = Path::new(&common)
        .parent()
        .context("finding the project's repository")?
        .to_path_buf();
    git(
        &repo,
        &["worktree", "remove", "--force", &path.to_string_lossy()],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn temp_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("forge-ws-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]).await.unwrap();
        std::fs::write(dir.join("README.md"), "hi\n").unwrap();
        git(&dir, &["add", "-A"]).await.unwrap();
        git(&dir, &["commit", "-q", "-m", "start"]).await.unwrap();
        dir
    }

    #[tokio::test]
    async fn plain_tasks_get_their_own_folder() {
        let data = std::env::temp_dir().join(format!("forge-ws-data-{}", std::process::id()));
        let ws = prepare(&data, "My Project", None, 7, None).await.unwrap();
        assert!(
            ws.path.ends_with("workspaces/my-project-task-7")
                || ws.path.ends_with("workspaces\\my-project-task-7")
        );
        assert!(ws.path.is_dir());
        assert!(ws.branch.is_none());
        let done = finish(&ws, GitFreedom::Full, "x", true).await.unwrap();
        assert!(!done.committed);
    }

    #[tokio::test]
    async fn git_tasks_work_on_a_branch_and_merge_on_green() {
        if git(Path::new("."), &["--version"]).await.is_err() {
            return;
        }
        let repo = temp_repo("merge").await;
        let data = repo
            .join("..")
            .join(format!("forge-ws-merge-data-{}", std::process::id()));
        let ws = prepare(&data, "p", Some(&repo), 3, None).await.unwrap();
        assert_eq!(ws.branch.as_deref(), Some("forge/task-3"));
        assert_eq!(ws.base.as_deref(), Some("main"));
        std::fs::write(ws.path.join("new.txt"), "from forge\n").unwrap();

        // Advise leaves changes uncommitted.
        let advise = finish(&ws, GitFreedom::Advise, "m", true).await.unwrap();
        assert_eq!(advise.changed_files, 1);
        assert!(!advise.committed);

        // Failing checks block the merge.
        let red = finish(&ws, GitFreedom::MergeOnGreen, "Forge task 3", false)
            .await
            .unwrap();
        assert!(red.committed && !red.merged, "{red:?}");
        assert!(!repo.join("new.txt").exists());

        let green = finish(&ws, GitFreedom::MergeOnGreen, "unused", true)
            .await
            .unwrap();
        assert!(green.merged, "{green:?}");
        assert!(repo.join("new.txt").exists());

        // Reusing the workspace works.
        let again = prepare(&data, "p", Some(&repo), 3, Some(&ws.path.to_string_lossy()))
            .await
            .unwrap();
        assert_eq!(again.path, ws.path);
        let found = task_worktrees(&data);
        assert_eq!(found, vec![(3, ws.path.clone())]);
        remove_worktree(&ws.path).await.unwrap();
        assert!(!ws.path.exists());
        assert!(task_worktrees(&data).is_empty());
        // The branch, with its work, stays.
        assert!(git(&repo, &["rev-parse", "--verify", "forge/task-3"])
            .await
            .is_ok());
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test]
    async fn checks_report_pass_and_fail() {
        let dir = std::env::temp_dir();
        assert!(run_check(&dir, "echo ok").await.unwrap().passed);
        assert!(!run_check(&dir, "exit 3").await.unwrap().passed);
    }
}
