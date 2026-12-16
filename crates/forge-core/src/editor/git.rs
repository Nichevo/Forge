//! The Code page's git panel: what changed in the folder since the last
//! commit, one file's diff and history, and committing picked files. It
//! runs your own `git` with your own name and settings.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::quiet::NoWindow;

const TIMEOUT: Duration = Duration::from_secs(60);

async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.no_window()
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .kill_on_drop(true);
    let out = tokio::time::timeout(TIMEOUT, cmd.output())
        .await
        .context("git took too long")?
        .context("running git: is it installed?")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            first_lines(&err, 6)
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn first_lines(text: &str, n: usize) -> String {
    text.lines().take(n).collect::<Vec<_>>().join("\n")
}

/// One changed file.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Changed {
    /// From the folder, with `/`.
    pub path: String,
    /// modified, added, deleted, renamed or new (not yet in git).
    pub kind: String,
}

/// The folder's git state.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Status {
    pub repo: bool,
    pub branch: String,
    pub changed: Vec<Changed>,
    pub more: bool,
}

/// Most changed files listed.
const MAX_CHANGED: usize = 300;

/// What `git status --porcelain` says, for files inside `prefix` (the
/// folder's place in its repository, ending in `/` or empty).
pub fn parse_status(porcelain: &str, prefix: &str) -> (String, Vec<Changed>, bool) {
    let mut branch = String::new();
    let mut changed = Vec::new();
    let mut more = false;
    for line in porcelain.lines() {
        if let Some(b) = line.strip_prefix("## ") {
            branch = b
                .split("...")
                .next()
                .unwrap_or(b)
                .trim_start_matches("No commits yet on ")
                .to_string();
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let (code, path) = line.split_at(2);
        let mut path = path.trim().to_string();
        if let Some((_, to)) = path.split_once(" -> ") {
            path = to.to_string();
        }
        let path = path.trim_matches('"').to_string();
        let Some(rel) = path.strip_prefix(prefix) else {
            continue;
        };
        let kind = match code {
            "??" => "new",
            c if c.contains('D') => "deleted",
            c if c.contains('R') => "renamed",
            c if c.contains('A') => "added",
            _ => "modified",
        };
        if changed.len() >= MAX_CHANGED {
            more = true;
            break;
        }
        changed.push(Changed {
            path: rel.to_string(),
            kind: kind.to_string(),
        });
    }
    (branch, changed, more)
}

async fn prefix(root: &Path) -> Result<String> {
    Ok(git(root, &["rev-parse", "--show-prefix"])
        .await?
        .trim()
        .to_string())
}

/// What changed in the folder since the last commit.
pub async fn status(root: &Path) -> Result<Status> {
    if git(root, &["rev-parse", "--is-inside-work-tree"])
        .await
        .is_err()
    {
        return Ok(Status {
            repo: false,
            branch: String::new(),
            changed: Vec::new(),
            more: false,
        });
    }
    let prefix = prefix(root).await?;
    let out = git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-b",
            "--untracked-files=all",
            ".",
        ],
    )
    .await?;
    let (branch, changed, more) = parse_status(&out, &prefix);
    Ok(Status {
        repo: true,
        branch,
        changed,
        more,
    })
}

/// One file's change since the last commit, as a unified diff.
pub async fn diff(root: &Path, rel: &str) -> Result<String> {
    let file = super::inside(root, rel)?;
    let rel = rel.replace('\\', "/");
    let tracked = git(root, &["ls-files", "--error-unmatch", "--", &rel])
        .await
        .is_ok();
    if !tracked {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let lines: Vec<String> = text.lines().take(2000).map(|l| format!("+{l}")).collect();
        return Ok(format!("new file {rel}\n{}", lines.join("\n")));
    }
    git(root, &["diff", "HEAD", "--no-color", "--", &rel]).await
}

/// One commit in a file's history.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub author: String,
    pub when: String,
    pub subject: String,
}

/// A file's last commits, newest first.
pub async fn history(root: &Path, rel: &str) -> Result<Vec<Commit>> {
    super::inside(root, rel)?;
    let rel = rel.replace('\\', "/");
    let out = git(
        root,
        &[
            "log",
            "-n",
            "20",
            "--format=%h%x09%an%x09%ar%x09%s",
            "--",
            &rel,
        ],
    )
    .await
    .unwrap_or_default();
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(4, '\t');
            Some(Commit {
                hash: p.next()?.to_string(),
                author: p.next()?.to_string(),
                when: p.next()?.to_string(),
                subject: p.next().unwrap_or("").to_string(),
            })
        })
        .collect())
}

/// Commit the picked files with your message (your own git name).
pub async fn commit(root: &Path, paths: &[String], message: &str) -> Result<String> {
    let message = message.trim();
    if message.is_empty() {
        bail!("write what the commit does first");
    }
    if paths.is_empty() {
        bail!("pick at least one file to commit");
    }
    let mut rels = Vec::new();
    for p in paths {
        super::inside(root, p)?;
        rels.push(p.replace('\\', "/"));
    }
    let mut add = vec!["add", "-A", "--"];
    add.extend(rels.iter().map(String::as_str));
    git(root, &add).await?;
    let mut commit = vec!["commit", "-m", message, "--"];
    commit.extend(rels.iter().map(String::as_str));
    git(root, &commit).await?;
    Ok(git(root, &["rev-parse", "--short", "HEAD"])
        .await?
        .trim()
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_lists_this_folders_changes() {
        let out = "## main...origin/main [ahead 1]\n M tool/a.py\n?? tool/new.py\nR  tool/old.py -> tool/b.py\n D other/x.py\nA  tool/c.py\n";
        let (branch, changed, more) = parse_status(out, "tool/");
        assert_eq!(branch, "main");
        assert!(!more);
        let kinds: Vec<(&str, &str)> = changed
            .iter()
            .map(|c| (c.path.as_str(), c.kind.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("a.py", "modified"),
                ("new.py", "new"),
                ("b.py", "renamed"),
                ("c.py", "added")
            ]
        );
        assert_eq!(parse_status("## No commits yet on main\n", "").0, "main");
    }
}
