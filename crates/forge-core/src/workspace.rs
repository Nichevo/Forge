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

use crate::quiet::NoWindow;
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
    /// Made just now (a new worktree), so the project's setup script runs.
    #[serde(skip)]
    pub fresh: bool,
}

const GIT_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.no_window()
        .args(args)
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

/// Make `dir` a git repository holding what is in it now, so each task
/// works on a branch of its own. Leaves out what `.gitignore` already does
/// and refuses a folder that is a repository already. Returns the first
/// commit's short id.
pub async fn make_repo(dir: &Path) -> Result<String> {
    if !dir.is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    if is_git_repo(dir).await {
        bail!("{} is a git repository already", dir.display());
    }
    git(dir, &["init", "-b", "main"]).await?;
    git(dir, &["add", "-A"]).await?;
    git(
        dir,
        &[
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "The folder as it was before Forge",
        ],
    )
    .await?;
    git(dir, &["rev-parse", "--short", "HEAD"]).await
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
                    // A child step works in its parent's folder, on the
                    // parent's branch: use whatever that folder is on.
                    let on = git(Path::new(e), &["rev-parse", "--abbrev-ref", "HEAD"])
                        .await
                        .ok()
                        .filter(|b| !b.is_empty() && b != "HEAD")
                        .unwrap_or(branch);
                    return Ok(Workspace {
                        path: PathBuf::from(e),
                        branch: Some(on),
                        base: Some(base),
                        repo: Some(repo),
                        fresh: false,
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
                // Remember where it began, so Merge puts it back there.
                let _ = git(
                    &repo,
                    &["config", &format!("branch.{branch}.forgebase"), &base],
                )
                .await;
            }
            return Ok(Workspace {
                path,
                branch: Some(branch),
                base: Some(base),
                repo: Some(repo),
                fresh: true,
            });
        }
        return Ok(Workspace {
            path: root.to_path_buf(),
            branch: None,
            base: None,
            repo: None,
            fresh: false,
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
        fresh: false,
    })
}

/// The result of a project's check command.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct CheckResult {
    pub command: String,
    pub passed: bool,
    pub output: String,
}

/// Run the project's check command (e.g. `cargo test`) in the workspace.
pub async fn run_check(dir: &Path, command: &str) -> Result<CheckResult> {
    run_check_env(dir, command, &[]).await
}

/// [`run_check`] with extra environment variables.
pub async fn run_check_env(
    dir: &Path,
    command: &str,
    env: &[(String, String)],
) -> Result<CheckResult> {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd.no_window().current_dir(dir).kill_on_drop(true);
    for (k, v) in env {
        cmd.env(k, v);
    }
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

/// The values a project's setup script gets, so each task folder can have
/// its own settings: `FORGE_TASK_ID`, `FORGE_TASK_PATH`, `FORGE_REPO_PATH`,
/// `FORGE_BRANCH`, and `FORGE_PORT`, a port of its own (20000 plus the
/// task number's last four digits) for a dev server.
pub fn setup_env(ws: &Workspace, task_id: i64) -> Vec<(String, String)> {
    let mut env = vec![
        ("FORGE_TASK_ID".to_string(), task_id.to_string()),
        (
            "FORGE_TASK_PATH".to_string(),
            ws.path.to_string_lossy().into_owned(),
        ),
        ("FORGE_PORT".to_string(), task_port(task_id).to_string()),
    ];
    if let Some(r) = &ws.repo {
        env.push((
            "FORGE_REPO_PATH".to_string(),
            r.to_string_lossy().into_owned(),
        ));
    }
    if let Some(b) = &ws.branch {
        env.push(("FORGE_BRANCH".to_string(), b.clone()));
    }
    env
}

/// The port a task's dev server should use, kept apart from other tasks'.
pub fn task_port(task_id: i64) -> u16 {
    20_000 + (task_id.rem_euclid(10_000)) as u16
}

/// Run a project's setup script in a task's new folder: install packages,
/// copy a `.env`, pick its port. Like the check, it runs on this PC with
/// the folder as its working folder, for at most 30 minutes.
pub async fn run_setup(ws: &Workspace, task_id: i64, command: &str) -> Result<CheckResult> {
    run_check_env(&ws.path, command, &setup_env(ws, task_id)).await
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
        // Push the branch it merged into, by name: a bare push follows
        // whatever push settings the copy has, which may be another branch.
        if let Some(remote) = push_remote(repo).await? {
            match git(repo, &["push", &remote, &format!("{base}:{base}")]).await {
                Ok(_) => {
                    out.pushed = true;
                    out.summary
                        .push_str(&format!(" Pushed {base} to {remote}."));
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

/// One changed file in a task's work.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChangedFile {
    pub path: String,
    /// added, changed, removed, renamed or new (not yet committed).
    pub status: String,
    pub added: u64,
    pub removed: u64,
}

/// A task's changes, for review before they reach your copy.
#[derive(Debug, Clone, Serialize)]
pub struct Changes {
    pub branch: String,
    /// The branch your copy of the project is on.
    pub base: String,
    /// Commits on the task's branch that `base` does not have.
    pub ahead: usize,
    /// Files changed in the task's folder but not committed yet.
    pub uncommitted: usize,
    /// True once everything on the branch is in `base`.
    pub merged: bool,
    pub files: Vec<ChangedFile>,
    /// The unified diff, cut down if it is very long.
    pub diff: String,
    pub truncated: bool,
}

/// The longest diff the window is sent.
const DIFF_LIMIT: usize = 400_000;

/// What a task changed on its branch (and, if its folder still exists, what
/// it has not committed yet), compared with where it left your branch.
pub async fn changes(repo: &Path, branch: &str, worktree: Option<&Path>) -> Result<Changes> {
    git(repo, &["rev-parse", "--verify", "--quiet", branch])
        .await
        .with_context(|| format!("the task's branch {branch} is gone"))?;
    let base = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    let fork = git(repo, &["merge-base", "HEAD", branch]).await?;
    let ahead: usize = git(repo, &["rev-list", "--count", &format!("HEAD..{branch}")])
        .await?
        .parse()
        .unwrap_or(0);
    let worktree = worktree.filter(|w| w.is_dir());
    // In the task's folder, diff its files (committed or not) against the
    // fork point; otherwise diff the branch.
    let (dir, target): (&Path, Vec<&str>) = match worktree {
        Some(w) => (w, vec![fork.as_str()]),
        None => (repo, vec![fork.as_str(), branch]),
    };
    let mut numstat_args = vec!["diff", "--numstat", "-M"];
    numstat_args.extend(&target);
    let mut status_args = vec!["diff", "--name-status", "-M"];
    status_args.extend(&target);
    let mut diff_args = vec!["diff", "-M", "--no-color"];
    diff_args.extend(&target);
    let numstat = git(dir, &numstat_args).await?;
    let names = git(dir, &status_args).await?;
    let mut diff = git(dir, &diff_args).await?;

    let mut files: Vec<ChangedFile> = Vec::new();
    for (stat, name) in numstat.lines().zip(names.lines()) {
        let mut n = stat.split('\t');
        let added = n.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let removed = n.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut parts = name.split('\t');
        let code = parts.next().unwrap_or("M");
        let path = parts.next_back().unwrap_or_default().to_string();
        let status = match code.chars().next() {
            Some('A') => "added",
            Some('D') => "removed",
            Some('R') => "renamed",
            _ => "changed",
        };
        files.push(ChangedFile {
            path,
            status: status.into(),
            added,
            removed,
        });
    }
    let mut uncommitted = 0;
    if let Some(w) = worktree {
        let status = git(w, &["status", "--porcelain"]).await?;
        uncommitted = status.lines().filter(|l| !l.trim().is_empty()).count();
        // New files git does not track yet are not in the diff: list them
        // and show their text.
        for line in status.lines().filter(|l| l.starts_with("??")) {
            let rel = line[3..].trim().trim_matches('"').to_string();
            let full = w.join(&rel);
            let paths: Vec<(String, PathBuf)> = if full.is_dir() {
                walk(&full)
                    .into_iter()
                    .map(|p| {
                        let r = p
                            .strip_prefix(w)
                            .unwrap_or(&p)
                            .to_string_lossy()
                            .replace('\\', "/");
                        (r, p)
                    })
                    .collect()
            } else {
                vec![(rel, full)]
            };
            for (rel, full) in paths {
                let text = std::fs::read(&full)
                    .ok()
                    .filter(|b| b.len() < 200_000 && !b.contains(&0))
                    .map(|b| String::from_utf8_lossy(&b).into_owned());
                let lines = text.as_deref().map_or(0, |t| t.lines().count() as u64);
                if diff.len() < DIFF_LIMIT {
                    diff.push_str(&format!(
                        "\ndiff --git a/{rel} b/{rel}\nnew file\n--- /dev/null\n+++ b/{rel}\n"
                    ));
                    match &text {
                        Some(t) => {
                            diff.push_str(&format!("@@ -0,0 +1,{lines} @@\n"));
                            for l in t.lines() {
                                diff.push('+');
                                diff.push_str(l);
                                diff.push('\n');
                            }
                        }
                        None => diff.push_str("Binary or large file\n"),
                    }
                }
                files.push(ChangedFile {
                    path: rel,
                    status: "new".into(),
                    added: lines,
                    removed: 0,
                });
            }
        }
    }
    let truncated = diff.len() > DIFF_LIMIT;
    if truncated {
        let mut cut = DIFF_LIMIT;
        while !diff.is_char_boundary(cut) {
            cut -= 1;
        }
        diff.truncate(cut);
    }
    let merged = ahead == 0 && uncommitted == 0;
    Ok(Changes {
        branch: branch.to_string(),
        base,
        ahead,
        uncommitted,
        merged,
        files,
        diff,
        truncated,
    })
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if out.len() < 500 {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Bring a task's work into your branch after you reviewed it. Anything
/// left uncommitted in its folder is committed first. Your copy must be
/// clean; a merge that conflicts is undone and nothing changes.
pub async fn accept(
    repo: &Path,
    branch: &str,
    worktree: Option<&Path>,
    message: &str,
    squash: bool,
) -> Result<String> {
    if let Some(w) = worktree.filter(|w| w.is_dir()) {
        if !git(w, &["status", "--porcelain"]).await?.is_empty() {
            git(w, &["add", "-A"]).await?;
            git(w, &["commit", "-q", "-m", message]).await?;
        }
    }
    let base = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    // The task began on another branch than the one your copy is on now:
    // its work goes back where it began, never onto whatever is checked out.
    if let Some(start) = started_from(repo, branch).await.filter(|b| *b != base) {
        let ahead: usize = git(
            repo,
            &["rev-list", "--count", &format!("{start}..{branch}")],
        )
        .await?
        .parse()
        .unwrap_or(0);
        if ahead == 0 {
            return Ok(format!("{start} already has everything from {branch}."));
        }
        let fast_forward = git(repo, &["merge-base", "--is-ancestor", &start, branch])
            .await
            .is_ok();
        if squash || !fast_forward {
            bail!(
                "the task started from {start}, but your copy of the project is on {base}. \
                 Switch to {start} and merge again, so its work lands where it began"
            );
        }
        // Moves {start} forward without touching the branch you are on.
        git(repo, &["fetch", "-q", ".", &format!("{branch}:{start}")]).await?;
        return Ok(format!(
            "Merged {ahead} commit(s) from {branch} into {start}, where the task began \
             (your copy stays on {base})."
        ));
    }
    if !git(repo, &["status", "--porcelain", "--untracked-files=no"])
        .await?
        .is_empty()
    {
        bail!("your copy of the project has changes of its own; commit or stash them first");
    }
    let ahead: usize = git(repo, &["rev-list", "--count", &format!("HEAD..{branch}")])
        .await?
        .parse()
        .unwrap_or(0);
    if ahead == 0 {
        return Ok(format!("{base} already has everything from {branch}."));
    }
    if squash {
        if let Err(e) = git(repo, &["merge", "--squash", "-q", branch]).await {
            let _ = git(repo, &["reset", "-q", "--merge"]).await;
            bail!("{branch} does not merge cleanly into {base}, so nothing was changed: {e:#}");
        }
        if git(repo, &["diff", "--cached", "--quiet"]).await.is_ok() {
            // Nothing staged: base already has the same content.
            return Ok(format!("{base} already has everything from {branch}."));
        }
        git(repo, &["commit", "-q", "-m", message]).await?;
        // The branch's commits are not in base after a squash, so it would
        // look unmerged for ever: remove it and its folder.
        if let Some(w) = worktree.filter(|w| w.is_dir()) {
            let _ = git(
                repo,
                &["worktree", "remove", "--force", &w.to_string_lossy()],
            )
            .await;
        }
        let _ = git(repo, &["worktree", "prune"]).await;
        let _ = git(repo, &["branch", "-D", "-q", branch]).await;
        return Ok(format!(
            "Squashed {ahead} commit(s) from {branch} into one commit on {base}, and removed the branch."
        ));
    }
    if git(repo, &["merge", "--ff-only", "-q", branch])
        .await
        .is_ok()
    {
        return Ok(format!(
            "Merged {ahead} commit(s) from {branch} into {base}."
        ));
    }
    let msg = format!("Merge {branch}: {message}");
    if let Err(e) = git(repo, &["merge", "--no-ff", "-q", "-m", &msg, branch]).await {
        let _ = git(repo, &["merge", "--abort"]).await;
        bail!("{branch} does not merge cleanly into {base}, so nothing was changed: {e:#}");
    }
    Ok(format!(
        "Merged {ahead} commit(s) from {branch} into {base} with a merge commit."
    ))
}

/// The branch a task's branch was made from, if Forge noted it and it is
/// still there.
pub async fn started_from(repo: &Path, branch: &str) -> Option<String> {
    let base = git(
        repo,
        &["config", "--get", &format!("branch.{branch}.forgebase")],
    )
    .await
    .ok()
    .filter(|b| !b.trim().is_empty())?;
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{base}"),
        ],
    )
    .await
    .ok()?;
    Some(base)
}

/// The remote to push to: origin when there is one, else the first.
async fn push_remote(repo: &Path) -> Result<Option<String>> {
    let remotes = git(repo, &["remote"]).await?;
    let list: Vec<&str> = remotes
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .collect();
    Ok(list
        .iter()
        .find(|r| **r == "origin")
        .or(list.first())
        .map(|r| r.to_string()))
}

/// A branch Forge made for a task, for tidying up.
#[derive(Debug, Clone, Serialize)]
pub struct TaskBranch {
    pub name: String,
    pub task_id: Option<i64>,
    /// Everything on it is already in the branch your copy is on.
    pub merged: bool,
    /// Commits on it that your branch does not have.
    pub ahead: usize,
    /// When its last commit was made (unix seconds).
    pub last_commit: i64,
    /// Its task folder, if it still has one.
    pub worktree: Option<String>,
}

/// The branch a repository's own copy is on.
pub async fn current_branch(repo: &Path) -> Result<String> {
    git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await
}

/// Forge's task branches (`forge/task-<id>`) in a repository.
pub async fn task_branches(repo: &Path) -> Result<Vec<TaskBranch>> {
    let refs = git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname:short)|%(committerdate:unix)",
            "refs/heads/forge/",
        ],
    )
    .await?;
    let worktrees = git(repo, &["worktree", "list", "--porcelain"]).await?;
    let mut folder_of = std::collections::HashMap::new();
    let mut path: Option<String> = None;
    for line in worktrees.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(p.to_string());
        } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
            if let Some(p) = path.take() {
                folder_of.insert(b.to_string(), p);
            }
        }
    }
    let mut out = Vec::new();
    for line in refs.lines().filter(|l| !l.trim().is_empty()) {
        let (name, when) = line.split_once('|').unwrap_or((line, "0"));
        let ahead: usize = git(repo, &["rev-list", "--count", &format!("HEAD..{name}")])
            .await
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        out.push(TaskBranch {
            name: name.to_string(),
            task_id: name
                .strip_prefix("forge/task-")
                .and_then(|n| n.split(['/', '-']).next())
                .and_then(|n| n.parse().ok()),
            merged: ahead == 0,
            ahead,
            last_commit: when.trim().parse().unwrap_or(0),
            worktree: folder_of.get(name).cloned(),
        });
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.last_commit));
    Ok(out)
}

/// Delete one of Forge's task branches and its folder. Only `forge/`
/// branches can be removed this way.
pub async fn delete_task_branch(repo: &Path, branch: &str) -> Result<()> {
    if !branch.starts_with("forge/") {
        bail!("{branch} is not one of Forge's task branches");
    }
    git(repo, &["rev-parse", "--verify", "--quiet", branch])
        .await
        .with_context(|| format!("there is no branch {branch}"))?;
    let current = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    if current == branch {
        bail!("your copy of the project is on {branch}; switch away from it first");
    }
    if let Some(b) = task_branches(repo)
        .await?
        .into_iter()
        .find(|b| b.name == branch)
    {
        if let Some(w) = b.worktree {
            git(repo, &["worktree", "remove", "--force", &w]).await?;
        }
    }
    git(repo, &["worktree", "prune"]).await?;
    git(repo, &["branch", "-D", "-q", branch]).await?;
    Ok(())
}

/// Throw a task's work away: remove its folder and delete its branch.
pub async fn discard(repo: &Path, branch: &str, worktree: Option<&Path>) -> Result<()> {
    if let Some(w) = worktree.filter(|w| w.is_dir()) {
        git(
            repo,
            &["worktree", "remove", "--force", &w.to_string_lossy()],
        )
        .await?;
    }
    git(repo, &["worktree", "prune"]).await?;
    git(repo, &["branch", "-D", branch]).await?;
    Ok(())
}

/// A pull request opened for a task's branch, or the page to open one.
#[derive(Debug, Clone, Serialize)]
pub struct PullRequest {
    /// The pull request, or GitHub's page to open one by hand.
    pub url: String,
    /// "gh" (the GitHub CLI made it), "api" (made with your token), or
    /// "link" (the branch is pushed; finish on GitHub).
    pub how: String,
    pub base: String,
    /// Why it fell back to the link, when a token was refused.
    pub note: Option<String>,
}

/// The GitHub `owner/repo` an `origin` address points at.
pub fn github_repo(remote: &str) -> Option<String> {
    let r = remote.trim().trim_end_matches('/').trim_end_matches(".git");
    let path = r
        .strip_prefix("https://github.com/")
        .or_else(|| r.strip_prefix("http://github.com/"))
        .or_else(|| r.strip_prefix("git@github.com:"))
        .or_else(|| r.strip_prefix("ssh://git@github.com/"))?;
    let mut parts = path.split('/');
    let (owner, repo) = (parts.next()?, parts.next()?);
    (parts.next().is_none() && !owner.is_empty() && !repo.is_empty())
        .then(|| format!("{owner}/{repo}"))
}

/// The GitHub `owner/repo` this repository's `origin` is, if it is on GitHub.
pub async fn origin_on_github(repo: &Path) -> Option<String> {
    github_repo(&git(repo, &["remote", "get-url", "origin"]).await.ok()?)
}

/// Push a task's branch to GitHub and open a pull request for it into the
/// branch your copy is on. Uses the GitHub CLI if it is signed in, else a
/// token (a fine-grained token with pull request access), else gives back
/// GitHub's page to open it yourself. Pushing uses your own git sign-in.
pub async fn open_pull_request(
    repo: &Path,
    branch: &str,
    worktree: Option<&Path>,
    title: &str,
    body: &str,
    token: Option<&str>,
) -> Result<PullRequest> {
    if let Some(w) = worktree.filter(|w| w.is_dir()) {
        if !git(w, &["status", "--porcelain"]).await?.is_empty() {
            git(w, &["add", "-A"]).await?;
            git(w, &["commit", "-q", "-m", title]).await?;
        }
    }
    let remote = git(repo, &["remote", "get-url", "origin"])
        .await
        .context("this project has no 'origin' remote to push to")?;
    let Some(gh_repo) = github_repo(&remote) else {
        bail!("origin is {remote}, which is not on GitHub; push {branch} yourself");
    };
    let base = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    if base == branch {
        bail!("your copy is on {branch} itself; switch to the branch it should go into");
    }
    git(repo, &["push", "-u", "origin", branch])
        .await
        .context("pushing the branch (is git signed in to GitHub on this PC?)")?;
    let link = format!("https://github.com/{gh_repo}/compare/{base}...{branch}?expand=1");

    // The GitHub CLI, if it is installed and signed in.
    let mut cmd = tokio::process::Command::new("gh");
    cmd.no_window()
        .args([
            "pr", "create", "--repo", &gh_repo, "--head", branch, "--base", &base, "--title",
            title, "--body", body,
        ])
        .current_dir(repo)
        .env("GH_PROMPT_DISABLED", "1")
        .kill_on_drop(true);
    if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
        let text = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        let found = text
            .lines()
            .chain(err.lines())
            .find_map(|l| {
                l.split_whitespace()
                    .find(|w| w.starts_with("https://github.com/") && w.contains("/pull/"))
            })
            .map(str::to_string);
        if let Some(url) = found {
            return Ok(PullRequest {
                url,
                how: "gh".into(),
                base,
                note: None,
            });
        }
    }

    // A token, through GitHub's API.
    let mut note = None;
    if let Some(token) = token.filter(|t| !t.trim().is_empty()) {
        let resp = reqwest::Client::new()
            .post(format!("https://api.github.com/repos/{gh_repo}/pulls"))
            .bearer_auth(token.trim())
            .header("User-Agent", "forge")
            .header("Accept", "application/vnd.github+json")
            .json(&serde_json::json!({"title": title, "head": branch, "base": base, "body": body}))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .context("reaching GitHub")?;
        let status = resp.status();
        let v: serde_json::Value = resp.json().await.unwrap_or_default();
        if let Some(url) = v["html_url"].as_str() {
            return Ok(PullRequest {
                url: url.into(),
                how: "api".into(),
                base,
                note: None,
            });
        }
        note = Some(format!(
            "GitHub refused the token ({status}: {})",
            v["message"].as_str().unwrap_or("no reason given")
        ));
    }
    Ok(PullRequest {
        url: link,
        how: "link".into(),
        base,
        note,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn github_remotes_are_recognised() {
        assert_eq!(
            super::github_repo("https://github.com/Owner/Forge.git").as_deref(),
            Some("Owner/Forge")
        );
        assert_eq!(
            super::github_repo("git@github.com:o/r.git").as_deref(),
            Some("o/r")
        );
        assert_eq!(super::github_repo("https://gitlab.com/o/r"), None);
        assert_eq!(super::github_repo("https://github.com/o"), None);
    }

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
    async fn a_plain_folder_can_become_a_repo_once() {
        let dir = std::env::temp_dir().join(format!("forge-ws-make-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "kept\n").unwrap();
        let id = make_repo(&dir).await.unwrap();
        assert!(!id.is_empty());
        assert!(is_git_repo(&dir).await);
        let files = git(&dir, &["ls-files"]).await.unwrap();
        assert_eq!(files, "notes.txt", "what was there is in the first commit");
        assert!(make_repo(&dir).await.is_err(), "not twice");
        let _ = std::fs::remove_dir_all(&dir);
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
    async fn merge_goes_to_where_the_task_began() {
        let repo = temp_repo("began").await;
        let data = std::env::temp_dir().join(format!("forge-ws-began-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let ws = prepare(&data, "p", Some(&repo), 9, None).await.unwrap();
        std::fs::write(ws.path.join("fix.txt"), "fixed\n").unwrap();
        // Meanwhile you switched your copy to another branch.
        git(&repo, &["checkout", "-q", "-b", "experiment"])
            .await
            .unwrap();
        assert_eq!(
            started_from(&repo, "forge/task-9").await.as_deref(),
            Some("main")
        );
        let said = accept(&repo, "forge/task-9", Some(&ws.path), "Forge task 9", false)
            .await
            .unwrap();
        assert!(said.contains("into main, where the task began"), "{said}");
        assert_eq!(
            git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"])
                .await
                .unwrap(),
            "experiment",
            "your copy stays where it was"
        );
        assert!(!repo.join("fix.txt").exists());
        let on_main = git(&repo, &["show", "main:fix.txt"]).await.unwrap();
        assert_eq!(on_main, "fixed");
        // A squash onto a branch you are not on is refused, plainly.
        let ws2 = prepare(&data, "p", Some(&repo), 10, None).await.unwrap();
        std::fs::write(ws2.path.join("two.txt"), "2\n").unwrap();
        git(&repo, &["checkout", "-q", "main"]).await.unwrap();
        let ws3 = prepare(&data, "p", Some(&repo), 11, None).await.unwrap();
        std::fs::write(ws3.path.join("three.txt"), "3\n").unwrap();
        git(&repo, &["checkout", "-q", "experiment"]).await.unwrap();
        let err = accept(&repo, "forge/task-11", Some(&ws3.path), "t11", true)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("Switch to main"), "{err:#}");
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test]
    async fn checks_report_pass_and_fail() {
        let dir = std::env::temp_dir();
        assert!(run_check(&dir, "echo ok").await.unwrap().passed);
        assert!(!run_check(&dir, "exit 3").await.unwrap().passed);
    }

    #[tokio::test]
    async fn changes_can_be_reviewed_then_merged_or_discarded() {
        if git(Path::new("."), &["--version"]).await.is_err() {
            return;
        }
        let repo = temp_repo("review").await;
        let data = repo
            .join("..")
            .join(format!("forge-ws-review-data-{}", std::process::id()));
        let ws = prepare(&data, "p", Some(&repo), 4, None).await.unwrap();
        std::fs::write(ws.path.join("README.md"), "hi\nmore\n").unwrap();
        std::fs::create_dir_all(ws.path.join("src")).unwrap();
        std::fs::write(ws.path.join("src/new.txt"), "a\nb\n").unwrap();
        let c = changes(&repo, "forge/task-4", Some(&ws.path))
            .await
            .unwrap();
        assert_eq!(c.base, "main");
        assert_eq!(c.ahead, 0);
        assert_eq!(c.uncommitted, 2);
        assert!(!c.merged);
        let readme = c.files.iter().find(|f| f.path == "README.md").unwrap();
        assert_eq!((readme.status.as_str(), readme.added), ("changed", 1));
        let new = c.files.iter().find(|f| f.path == "src/new.txt").unwrap();
        assert_eq!((new.status.as_str(), new.added), ("new", 2));
        assert!(
            c.diff.contains("+more") && c.diff.contains("+b"),
            "{}",
            c.diff
        );

        let said = accept(&repo, "forge/task-4", Some(&ws.path), "Forge task 4", false)
            .await
            .unwrap();
        assert!(said.starts_with("Merged 1 commit"), "{said}");
        assert!(repo.join("src/new.txt").exists());
        let after = changes(&repo, "forge/task-4", Some(&ws.path))
            .await
            .unwrap();
        assert!(after.merged && after.files.is_empty(), "{after:?}");

        // A second task is thrown away.
        let ws5 = prepare(&data, "p", Some(&repo), 5, None).await.unwrap();
        std::fs::write(ws5.path.join("junk.txt"), "x\n").unwrap();
        discard(&repo, "forge/task-5", Some(&ws5.path))
            .await
            .unwrap();
        assert!(!ws5.path.exists());
        assert!(changes(&repo, "forge/task-5", None).await.is_err());
        assert!(!repo.join("junk.txt").exists());
    }

    #[tokio::test]
    async fn squash_merges_and_old_branches_are_tidied() {
        let repo = temp_repo("squash").await;
        let data = std::env::temp_dir().join(format!("forge-ws-sq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        // Task 7 makes two commits, then is squashed into one.
        let ws = prepare(&data, "p", Some(&repo), 7, None).await.unwrap();
        std::fs::write(ws.path.join("a.txt"), "a\n").unwrap();
        git(&ws.path, &["add", "-A"]).await.unwrap();
        git(&ws.path, &["commit", "-q", "-m", "one"]).await.unwrap();
        std::fs::write(ws.path.join("b.txt"), "b\n").unwrap();
        git(&ws.path, &["add", "-A"]).await.unwrap();
        git(&ws.path, &["commit", "-q", "-m", "two"]).await.unwrap();
        let before: usize = git(&repo, &["rev-list", "--count", "HEAD"])
            .await
            .unwrap()
            .parse()
            .unwrap();
        let said = accept(
            &repo,
            "forge/task-7",
            Some(&ws.path),
            "Forge task 7: both",
            true,
        )
        .await
        .unwrap();
        assert!(said.starts_with("Squashed 2 commit"), "{said}");
        let after: usize = git(&repo, &["rev-list", "--count", "HEAD"])
            .await
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(after, before + 1, "one new commit");
        assert!(repo.join("a.txt").exists() && repo.join("b.txt").exists());
        assert_eq!(
            git(&repo, &["log", "-1", "--format=%s"]).await.unwrap(),
            "Forge task 7: both"
        );
        assert!(!ws.path.exists(), "the task folder is removed");
        assert!(task_branches(&repo).await.unwrap().is_empty());

        // Task 8 is merged normally; task 9 is not merged.
        let ws8 = prepare(&data, "p", Some(&repo), 8, None).await.unwrap();
        std::fs::write(ws8.path.join("c.txt"), "c\n").unwrap();
        accept(
            &repo,
            "forge/task-8",
            Some(&ws8.path),
            "Forge task 8",
            false,
        )
        .await
        .unwrap();
        let ws9 = prepare(&data, "p", Some(&repo), 9, None).await.unwrap();
        std::fs::write(ws9.path.join("d.txt"), "d\n").unwrap();
        git(&ws9.path, &["add", "-A"]).await.unwrap();
        git(&ws9.path, &["commit", "-q", "-m", "d"]).await.unwrap();
        let list = task_branches(&repo).await.unwrap();
        assert_eq!(list.len(), 2);
        let b8 = list.iter().find(|b| b.name == "forge/task-8").unwrap();
        let b9 = list.iter().find(|b| b.name == "forge/task-9").unwrap();
        assert!(b8.merged && b8.task_id == Some(8));
        assert!(!b9.merged && b9.ahead == 1 && b9.worktree.is_some());
        delete_task_branch(&repo, "forge/task-9").await.unwrap();
        assert!(!ws9.path.exists());
        assert!(delete_task_branch(&repo, "main").await.is_err());
        let left: Vec<String> = task_branches(&repo)
            .await
            .unwrap()
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert_eq!(left, vec!["forge/task-8".to_string()]);
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn setup_script_runs_in_a_new_task_folder_with_its_values() {
        let dir = std::env::temp_dir().join(format!("forge-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]).await.unwrap();
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        git(&repo, &["add", "-A"]).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "first"]).await.unwrap();
        let data = dir.join("data");
        let ws = prepare(&data, "p", Some(&repo), 42, None).await.unwrap();
        assert!(ws.fresh);
        let r = run_setup(
            &ws,
            42,
            "echo $FORGE_TASK_ID $FORGE_PORT $FORGE_BRANCH > setup.txt",
        )
        .await
        .unwrap();
        assert!(r.passed, "{}", r.output);
        let got = std::fs::read_to_string(ws.path.join("setup.txt")).unwrap();
        assert_eq!(got.trim(), "42 20042 forge/task-42");
        // The same task again reuses its folder: no second setup.
        let again = prepare(
            &data,
            "p",
            Some(&repo),
            42,
            Some(&ws.path.to_string_lossy()),
        )
        .await
        .unwrap();
        assert!(!again.fresh);
        assert_eq!(task_port(10_007), 20_007);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
