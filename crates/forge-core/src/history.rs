//! Step history: a private record of a task folder after every step, for
//! the code view.
//!
//! Each folder a task works in (a git worktree, a folder without git, an
//! epic's folder or a scratch folder) gets its own bare git store under
//! `history/<key>` in Forge's data folder. Forge records the folder there
//! before a task's first step and again after every run, child step, revert
//! or file taken from another attempt. Each record (a checkpoint) carries
//! the task, run, model, role and backend that made it, so the code view
//! can show one step's changes, which step wrote each line, and undo a
//! hunk, a file or a step.
//!
//! The store never touches your repository: the folder's own `.git`, your
//! branches and their history stay as they are, and squash merges stay
//! clean. Folders without git never get a `.git` of their own.
//! `.gitignore`, `.forgeignore` and rebuilt folders such as `node_modules`
//! are left out, and a folder too big to record is skipped with a note.

use crate::Locked;
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::quiet::NoWindow;
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Folders never recorded: they are rebuilt, not written.
const SKIP: &[&str] = &[
    "node_modules/",
    "target/",
    ".venv/",
    "venv/",
    "__pycache__/",
    ".forge/",
    ".mypy_cache/",
    ".pytest_cache/",
];
/// Most a folder may hold (after ignores) for Forge to record it.
pub const MAX_BYTES: u64 = 300 * 1024 * 1024;
pub const MAX_FILES: usize = 20_000;
/// The longest diff of one file the window is sent.
pub const DIFF_LIMIT: usize = 400_000;
const BRANCH: &str = "refs/heads/steps";
const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// What made a checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The folder before the task's first step.
    Start,
    /// A run or child step.
    Step,
    /// Changes made between steps by you or another program.
    Outside,
    /// You reverted a hunk, file or step from the code view.
    Revert,
    /// You took a file from another attempt.
    Take,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Start => "start",
            Kind::Step => "step",
            Kind::Outside => "outside",
            Kind::Revert => "revert",
            Kind::Take => "take",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "start" => Kind::Start,
            "outside" => Kind::Outside,
            "revert" => Kind::Revert,
            "take" => Kind::Take,
            _ => Kind::Step,
        }
    }
}

/// Who made a checkpoint, written into it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Meta {
    pub task_id: Option<i64>,
    pub run_id: Option<i64>,
    pub title: String,
    pub model: Option<String>,
    pub backend: Option<String>,
    pub role: Option<String>,
    /// done, failed, handed back and so on.
    pub outcome: Option<String>,
}

/// One checkpoint, newest last in a list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    pub sha: String,
    pub parent: Option<String>,
    /// Unix seconds.
    pub at: i64,
    pub kind: Kind,
    #[serde(flatten)]
    pub meta: Meta,
    pub files: usize,
    pub added: u64,
    pub removed: u64,
}

/// A file that changed between two points.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileChange {
    pub path: String,
    /// added, changed, removed or renamed.
    pub status: String,
    pub added: u64,
    pub removed: u64,
    /// Where a renamed file was before.
    pub from: Option<String>,
}

/// One line of a file and the checkpoint that last changed it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Blame {
    pub line: usize,
    /// None for lines not recorded yet (the task is still working).
    pub sha: Option<String>,
}

/// The private history of one folder.
#[derive(Debug, Clone)]
pub struct History {
    git_dir: PathBuf,
    folder: PathBuf,
}

/// Where the history of `folder` is kept.
pub fn dir_for(data_dir: &Path, folder: &Path) -> PathBuf {
    let canon = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let text = canon.to_string_lossy().replace('\\', "/").to_lowercase();
    let hash = Sha256::digest(text.as_bytes());
    let key: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let name = folder
        .file_name()
        .map(|n| {
            n.to_string_lossy()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c
                    } else {
                        '-'
                    }
                })
                .take(40)
                .collect::<String>()
        })
        .unwrap_or_default();
    data_dir.join("history").join(format!("{name}-{key}"))
}

/// One lock per store, so steps working side by side in a folder record
/// one at a time.
fn lock_for(git_dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: Mutex<Option<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = Mutex::new(None);
    let mut g = LOCKS.locked();
    g.get_or_insert_with(HashMap::new)
        .entry(git_dir.to_path_buf())
        .or_default()
        .clone()
}

/// A relative path inside the folder, or an error. Paths come from the
/// window, so `..`, absolute paths and drive letters are refused.
pub fn safe_rel(path: &str) -> Result<PathBuf> {
    let p = Path::new(path.trim());
    if path.trim().is_empty() || p.is_absolute() {
        bail!("'{path}' is not a path inside the task's folder");
    }
    for c in p.components() {
        match c {
            Component::Normal(_) => {}
            _ => bail!("'{path}' is not a path inside the task's folder"),
        }
    }
    Ok(p.to_path_buf())
}

impl History {
    /// The history of `folder`, if Forge has started one.
    pub fn open(data_dir: &Path, folder: &Path) -> Option<Self> {
        let git_dir = dir_for(data_dir, folder);
        git_dir.join("HEAD").is_file().then(|| Self {
            git_dir,
            folder: folder.to_path_buf(),
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// True while the folder is still there (it goes after a squash merge
    /// or when a task's branch is cleaned up).
    pub fn folder_exists(&self) -> bool {
        self.folder.is_dir()
    }

    fn command(&self, args: &[&str], index: Option<&Path>) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new("git");
        cmd.no_window();
        cmd.args(["-c", "core.autocrlf=false", "-c", "core.quotepath=false"])
            .args(args)
            .env("GIT_DIR", &self.git_dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "Forge")
            .env("GIT_AUTHOR_EMAIL", "forge@localhost")
            .env("GIT_COMMITTER_NAME", "Forge")
            .env("GIT_COMMITTER_EMAIL", "forge@localhost")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .kill_on_drop(true);
        if self.folder.is_dir() {
            cmd.env("GIT_WORK_TREE", &self.folder)
                .current_dir(&self.folder);
        } else {
            cmd.current_dir(&self.git_dir);
        }
        if let Some(i) = index {
            cmd.env("GIT_INDEX_FILE", i);
        }
        cmd.stdin(std::process::Stdio::null());
        cmd
    }

    async fn git_with(
        &self,
        args: &[&str],
        index: Option<&Path>,
        input: Option<&[u8]>,
        ok_codes: &[i32],
    ) -> Result<String> {
        let mut cmd = self.command(args, index);
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if input.is_some() {
            cmd.stdin(std::process::Stdio::piped());
        }
        let mut child = cmd.spawn().context("running git; is it installed?")?;
        if let Some(data) = input {
            use tokio::io::AsyncWriteExt;
            let mut stdin = child.stdin.take().context("git's input")?;
            stdin.write_all(data).await?;
            drop(stdin);
        }
        let out = tokio::time::timeout(GIT_TIMEOUT, child.wait_with_output())
            .await
            .context("git took too long")??;
        let code = out.status.code().unwrap_or(-1);
        if !out.status.success() && !ok_codes.contains(&code) {
            bail!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    async fn git(&self, args: &[&str]) -> Result<String> {
        self.git_with(args, None, None, &[]).await
    }

    fn index(&self) -> PathBuf {
        self.git_dir.join("index")
    }

    /// Ignore rules: rebuilt folders, then the folder's `.forgeignore`
    /// (same patterns as `.gitignore`, which git reads by itself).
    fn write_excludes(&self) -> Result<()> {
        let mut text = String::from("# Written by Forge; rewritten before each record.\n");
        for s in SKIP {
            text.push_str(s);
            text.push('\n');
        }
        if let Ok(own) = std::fs::read_to_string(self.folder.join(crate::forgeignore::FILE)) {
            text.push_str(&own);
            text.push('\n');
        }
        let info = self.git_dir.join("info");
        std::fs::create_dir_all(&info)?;
        std::fs::write(info.join("exclude"), text)?;
        Ok(())
    }

    /// Start the history of `folder`. None, with the reason, when the folder
    /// is too big to record.
    pub async fn create(
        data_dir: &Path,
        folder: &Path,
    ) -> Result<std::result::Result<Self, String>> {
        if let Some(h) = Self::open(data_dir, folder) {
            return Ok(Ok(h));
        }
        let git_dir = dir_for(data_dir, folder);
        std::fs::create_dir_all(&git_dir)?;
        let out = tokio::process::Command::new("git")
            .no_window()
            .args(["init", "--bare", "-q"])
            .arg(&git_dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .await
            .context("running git; is it installed?")?;
        if !out.status.success() {
            bail!(
                "could not start the step history: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let h = Self {
            git_dir: git_dir.clone(),
            folder: folder.to_path_buf(),
        };
        h.git(&["symbolic-ref", "HEAD", BRANCH]).await?;
        h.git(&["config", "gc.auto", "0"]).await?;
        std::fs::write(
            git_dir.join("forge-folder"),
            folder.to_string_lossy().as_bytes(),
        )?;
        h.write_excludes()?;
        // Too big? Count what would be recorded.
        let listed = h
            .git(&[
                "ls-files",
                "-z",
                "--others",
                "--cached",
                "--exclude-standard",
            ])
            .await?;
        let mut files = 0usize;
        let mut bytes = 0u64;
        for name in listed.split('\0').filter(|n| !n.is_empty()) {
            files += 1;
            bytes += std::fs::metadata(folder.join(name))
                .map(|m| m.len())
                .unwrap_or(0);
            if files > MAX_FILES || bytes > MAX_BYTES {
                let _ = std::fs::remove_dir_all(&git_dir);
                return Ok(Err(format!(
                    "the folder is too big to keep a step history of (over {MAX_FILES} files or {} MB after ignores)",
                    MAX_BYTES / 1024 / 1024
                )));
            }
        }
        Ok(Ok(h))
    }

    /// The newest checkpoint.
    pub async fn tip(&self) -> Option<String> {
        self.git(&["rev-parse", "--verify", "-q", BRANCH])
            .await
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// The first checkpoint: the folder before the task.
    pub async fn start(&self) -> Option<String> {
        let out = self
            .git(&["rev-list", "--max-parents=0", BRANCH])
            .await
            .ok()?;
        out.lines().next().map(|s| s.trim().to_string())
    }

    /// The folder as it is now, as a tree, without touching the history's
    /// own index.
    async fn tree_now(&self, index: &Path) -> Result<String> {
        if !self.folder.is_dir() {
            bail!("the task's folder {} is gone", self.folder.display());
        }
        self.write_excludes()?;
        self.git_with(&["add", "-A", "."], Some(index), None, &[])
            .await?;
        Ok(self
            .git_with(&["write-tree"], Some(index), None, &[])
            .await?
            .trim()
            .to_string())
    }

    /// The folder now, as a tree id, for diffs that include work not
    /// recorded yet. Falls back to the newest checkpoint when the folder
    /// has gone.
    pub async fn now(&self) -> Result<String> {
        if !self.folder.is_dir() {
            return self
                .tip()
                .await
                .context("this folder has no recorded steps");
        }
        let peek = self.git_dir.join(format!(
            "index-peek-{}-{}",
            std::process::id(),
            PEEK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        if self.index().is_file() {
            let _ = std::fs::copy(self.index(), &peek);
        }
        let tree = self.tree_now(&peek).await;
        let _ = std::fs::remove_file(&peek);
        tree
    }

    /// Record the folder. Returns the new checkpoint, or None when nothing
    /// changed since the last one (a start is always recorded once).
    pub async fn record(&self, kind: Kind, meta: &Meta) -> Result<Option<String>> {
        let lock = lock_for(&self.git_dir);
        let _held = lock.lock().await;
        let index = self.index();
        let tree = self.tree_now(&index).await?;
        let parent = self.tip().await;
        if let Some(p) = &parent {
            let ptree = self.git(&["rev-parse", &format!("{p}^{{tree}}")]).await?;
            if ptree.trim() == tree {
                return Ok(None);
            }
        }
        // No start yet: this record is the start.
        let start_meta;
        let (kind, meta) = if parent.is_none() && kind != Kind::Start {
            start_meta = Meta {
                title: "Before the task".into(),
                ..meta.clone()
            };
            (Kind::Start, &start_meta)
        } else {
            (kind, meta)
        };
        let message = message(kind, meta);
        let mut args = vec!["commit-tree", tree.as_str()];
        if let Some(p) = &parent {
            args.push("-p");
            args.push(p);
        }
        args.push("-F");
        args.push("-");
        let sha = self
            .git_with(&args, None, Some(message.as_bytes()), &[])
            .await?
            .trim()
            .to_string();
        self.git(&["update-ref", BRANCH, &sha]).await?;
        Ok(Some(sha))
    }

    /// Every checkpoint, oldest first.
    pub async fn steps(&self) -> Result<Vec<Step>> {
        if self.tip().await.is_none() {
            return Ok(Vec::new());
        }
        let out = self
            .git(&[
                "log",
                "--reverse",
                "--no-renames",
                "--format=%x1e%H%x1f%P%x1f%ct%x1f%B%x1f",
                "--numstat",
                BRANCH,
            ])
            .await?;
        let mut steps = Vec::new();
        for rec in out.split('\x1e').filter(|r| !r.trim().is_empty()) {
            let mut f = rec.split('\x1f');
            let sha = f.next().unwrap_or_default().trim().to_string();
            let parent = f
                .next()
                .and_then(|p| p.split_whitespace().next())
                .map(str::to_string);
            let at = f.next().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
            let body = f.next().unwrap_or_default();
            let stat = f.next().unwrap_or_default();
            let (kind, meta) = parse_message(body);
            let mut files = 0;
            let mut added = 0;
            let mut removed = 0;
            for l in stat.lines().filter(|l| !l.trim().is_empty()) {
                let mut n = l.split('\t');
                files += 1;
                added += n.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                removed += n.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            }
            steps.push(Step {
                sha,
                parent,
                at,
                kind,
                meta,
                files,
                added,
                removed,
            });
        }
        Ok(steps)
    }

    /// Files changed from one point to another (commits or trees).
    pub async fn files(&self, from: &str, to: &str) -> Result<Vec<FileChange>> {
        let numstat = self
            .git(&["diff", "--numstat", "-z", "-M", from, to])
            .await?;
        let names = self
            .git(&["diff", "--name-status", "-z", "-M", from, to])
            .await?;
        // name-status -z: STATUS\0path\0 or Rnn\0old\0new\0
        let mut status: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
        let mut it = names.split('\0').filter(|s| !s.is_empty());
        while let Some(code) = it.next() {
            let c = code.chars().next().unwrap_or('M');
            if c == 'R' || c == 'C' {
                let old = it.next().unwrap_or_default().to_string();
                let new = it.next().unwrap_or_default().to_string();
                status.insert(new, ("renamed".into(), Some(old)));
            } else {
                let p = it.next().unwrap_or_default().to_string();
                let s = match c {
                    'A' => "added",
                    'D' => "removed",
                    _ => "changed",
                };
                status.insert(p, (s.into(), None));
            }
        }
        // numstat -z: "a\tr\tpath\0" or "a\tr\t\0old\0new\0" for renames.
        let mut out = Vec::new();
        let mut it = numstat.split('\0');
        while let Some(head) = it.next() {
            if head.is_empty() {
                continue;
            }
            let mut n = head.splitn(3, '\t');
            let added = n.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let removed = n.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut path = n.next().unwrap_or_default().to_string();
            if path.is_empty() {
                let _old = it.next();
                path = it.next().unwrap_or_default().to_string();
            }
            let (s, from) = status
                .get(&path)
                .cloned()
                .unwrap_or_else(|| ("changed".into(), None));
            out.push(FileChange {
                path,
                status: s,
                added,
                removed,
                from,
            });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// The unified diff from one point to another, of one file or all.
    /// `binary` makes a patch git can apply to binary files too.
    pub async fn diff(
        &self,
        from: &str,
        to: &str,
        file: Option<&str>,
        binary: bool,
    ) -> Result<String> {
        let mut args = vec!["diff", "-M", "--no-color", "--no-ext-diff"];
        if binary {
            args.push("--binary");
        }
        args.push(from);
        args.push(to);
        let rel;
        if let Some(f) = file {
            rel = safe_rel(f)?.to_string_lossy().replace('\\', "/");
            args.push("--");
            args.push(&rel);
        }
        self.git(&args).await
    }

    /// Which checkpoint last changed each line of `file` as it is now.
    pub async fn blame(&self, file: &str) -> Result<Vec<Blame>> {
        let rel = safe_rel(file)?.to_string_lossy().replace('\\', "/");
        let tip = self.tip().await.context("no steps recorded yet")?;
        let out = if self.folder.join(&rel).is_file() {
            // The file as it is now; lines not recorded yet come back as
            // all zeros.
            self.git_with(
                &["blame", "--porcelain", "--contents", &rel, &tip, "--", &rel],
                None,
                None,
                &[],
            )
            .await?
        } else {
            self.git(&["blame", "--porcelain", &tip, "--", &rel])
                .await?
        };
        let mut lines = Vec::new();
        for l in out.lines() {
            let mut parts = l.split(' ');
            let (Some(sha), Some(_orig), Some(fin)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if sha.len() != 40 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                continue;
            }
            let Ok(line) = fin.parse::<usize>() else {
                continue;
            };
            let sha = (!sha.chars().all(|c| c == '0')).then(|| sha.to_string());
            lines.push(Blame { line, sha });
        }
        Ok(lines)
    }

    /// Apply a patch to the folder in reverse: undo it. Nothing changes if
    /// any part does not apply.
    pub async fn unapply(&self, patch: &str) -> Result<()> {
        if !self.folder.is_dir() {
            bail!("the task's folder is gone, so there is nothing to change");
        }
        if patch.trim().is_empty() {
            bail!("there is nothing to undo there");
        }
        let mut text = patch.to_string();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        // Exactly first; then with less context, for a change next to
        // lines a later step changed. Either way all of it or none.
        let strict = self
            .git_with(
                &["apply", "-R", "--whitespace=nowarn", "-"],
                None,
                Some(text.as_bytes()),
                &[],
            )
            .await;
        if let Err(e) = strict {
            self.git_with(
                &["apply", "-R", "-C1", "--whitespace=nowarn", "-"],
                None,
                Some(text.as_bytes()),
                &[],
            )
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "it no longer undoes cleanly, because a later step changed the same lines; undo that one first, or edit by hand ({e:#})"
                )
            })?;
        }
        Ok(())
    }

    /// The text of `file` at a checkpoint, if it was there.
    pub async fn show(&self, at: &str, file: &str) -> Result<Option<Vec<u8>>> {
        let rel = safe_rel(file)?.to_string_lossy().replace('\\', "/");
        let mut cmd = self.command(&["show", &format!("{at}:{rel}")], None);
        let out = cmd.output().await?;
        Ok(out.status.success().then_some(out.stdout))
    }
}

impl History {
    /// A file's bytes as it is now: from the folder, or from the newest
    /// checkpoint when the folder has gone. None if it is not there.
    pub async fn content_now(&self, file: &str) -> Result<Option<Vec<u8>>> {
        let rel = safe_rel(file)?;
        if self.folder.is_dir() {
            let p = self.folder.join(rel);
            return Ok(p.is_file().then(|| std::fs::read(&p)).transpose()?);
        }
        match self.tip().await {
            Some(t) => self.show(&t, file).await,
            None => Ok(None),
        }
    }

    /// Every file that changed since the start, as it is now.
    pub async fn changed_now(&self) -> Result<Vec<FileChange>> {
        let Some(start) = self.start().await else {
            return Ok(Vec::new());
        };
        let now = self.now().await?;
        self.files(&start, &now).await
    }
}

/// A unified diff between two versions of one file (None: not there).
pub async fn diff_texts(a: Option<&[u8]>, b: Option<&[u8]>, path: &str) -> Result<String> {
    let dir = std::env::temp_dir().join(format!(
        "forge-cmp-{}-{}",
        std::process::id(),
        PEEK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir)?;
    let pa = dir.join("a");
    let pb = dir.join("b");
    std::fs::write(&pa, a.unwrap_or_default())?;
    std::fs::write(&pb, b.unwrap_or_default())?;
    let out = tokio::process::Command::new("git")
        .no_window()
        .args(["diff", "--no-index", "--no-color", "--no-ext-diff"])
        .arg(&pa)
        .arg(&pb)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .await
        .context("running git; is it installed?");
    let _ = std::fs::remove_dir_all(&dir);
    let out = out?;
    let text = String::from_utf8_lossy(&out.stdout);
    // Show the file's own path instead of the temporary names.
    let mut fixed = format!("diff --git a/{path} b/{path}\n");
    for l in text.lines().skip(1) {
        if l.starts_with("--- ") {
            fixed.push_str(&if a.is_some() {
                format!("--- a/{path}\n")
            } else {
                "--- /dev/null\n".into()
            });
        } else if l.starts_with("+++ ") {
            fixed.push_str(&if b.is_some() {
                format!("+++ b/{path}\n")
            } else {
                "+++ /dev/null\n".into()
            });
        } else if l.starts_with("index ")
            || l.starts_with("new file")
            || l.starts_with("deleted file")
        {
            continue;
        } else {
            fixed.push_str(l);
            fixed.push('\n');
        }
    }
    Ok(if text.trim().is_empty() {
        String::new()
    } else {
        fixed
    })
}

static PEEK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn message(kind: Kind, meta: &Meta) -> String {
    let mut m = format!(
        "{}\n\nForge-Kind: {}\n",
        one_line(&meta.title),
        kind.as_str()
    );
    let mut add = |k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
            m.push_str(&format!("Forge-{k}: {}\n", one_line(&v)));
        }
    };
    add("Task", meta.task_id.map(|v| v.to_string()));
    add("Run", meta.run_id.map(|v| v.to_string()));
    add("Model", meta.model.clone());
    add("Backend", meta.backend.clone());
    add("Role", meta.role.clone());
    add("Outcome", meta.outcome.clone());
    m
}

fn one_line(s: &str) -> String {
    let t: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    t.chars().take(200).collect()
}

fn parse_message(body: &str) -> (Kind, Meta) {
    let mut meta = Meta::default();
    let mut kind = Kind::Step;
    let mut lines = body.lines();
    meta.title = lines.next().unwrap_or_default().trim().to_string();
    for l in lines {
        let Some((k, v)) = l.split_once(": ") else {
            continue;
        };
        let v = v.trim().to_string();
        match k.trim() {
            "Forge-Kind" => kind = Kind::parse(&v),
            "Forge-Task" => meta.task_id = v.parse().ok(),
            "Forge-Run" => meta.run_id = v.parse().ok(),
            "Forge-Model" => meta.model = Some(v),
            "Forge-Backend" => meta.backend = Some(v),
            "Forge-Role" => meta.role = Some(v),
            "Forge-Outcome" => meta.outcome = Some(v),
            _ => {}
        }
    }
    (kind, meta)
}

/// Before a run: start the folder's history if it has none, else record
/// anything changed since the last step (by you or another program).
/// Errors and too-big folders come back as a note for the run's log.
pub async fn before_run(data_dir: &Path, folder: &Path, meta: &Meta) -> Option<String> {
    match History::create(data_dir, folder).await {
        Ok(Ok(h)) => {
            let r = if h.tip().await.is_none() {
                h.record(
                    Kind::Start,
                    &Meta {
                        title: "Before the task".into(),
                        ..meta.clone()
                    },
                )
                .await
            } else {
                h.record(
                    Kind::Outside,
                    &Meta {
                        title: "Changed since the last recorded step".into(),
                        task_id: meta.task_id,
                        ..Meta::default()
                    },
                )
                .await
            };
            r.err().map(|e| format!("step history: {e:#}"))
        }
        Ok(Err(why)) => Some(why),
        Err(e) => Some(format!("step history: {e:#}")),
    }
}

/// After a run: record what it changed.
pub async fn after_run(data_dir: &Path, folder: &Path, meta: &Meta) -> Option<String> {
    let h = History::open(data_dir, folder)?;
    h.record(Kind::Step, meta)
        .await
        .err()
        .map(|e| format!("step history: {e:#}"))
}

/// Remove histories whose folder is gone and that were last used more than
/// `days` ago.
pub fn prune(data_dir: &Path, days: i64) {
    let Ok(rd) = std::fs::read_dir(data_dir.join("history")) else {
        return;
    };
    let cutoff =
        std::time::SystemTime::now() - std::time::Duration::from_secs(days.max(1) as u64 * 86_400);
    for e in rd.flatten() {
        let p = e.path();
        let folder = std::fs::read_to_string(p.join("forge-folder")).unwrap_or_default();
        if !folder.is_empty() && Path::new(&folder).is_dir() {
            continue;
        }
        let old = p
            .join("refs/heads/steps")
            .metadata()
            .or_else(|_| p.join("HEAD").metadata())
            .and_then(|m| m.modified())
            .map(|t| t < cutoff)
            .unwrap_or(false);
        if old {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}

/// Cut a unified diff of one file down to its header and one hunk (counted
/// from 0), to undo just that hunk.
pub fn one_hunk(diff: &str, hunk: usize) -> Option<String> {
    let mut header = String::new();
    let mut hunks: Vec<String> = Vec::new();
    for line in diff.split_inclusive('\n') {
        if line.starts_with("@@") {
            hunks.push(line.to_string());
        } else if let Some(h) = hunks.last_mut() {
            h.push_str(line);
        } else {
            header.push_str(line);
        }
    }
    let h = hunks.get(hunk)?;
    Some(format!("{header}{h}"))
}

/// Split a unified diff into one piece per file, keyed by its new path.
pub fn split_files(diff: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in diff.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest
                .trim_end()
                .rsplit_once(" b/")
                .map(|(_, b)| b.to_string())
                .unwrap_or_default();
            out.push((path, String::new()));
        }
        if let Some((_, text)) = out.last_mut() {
            text.push_str(line);
        }
    }
    out
}

/// Cut a long diff at a character boundary. True if it was cut.
pub fn cap(diff: &mut String, limit: usize) -> bool {
    if diff.len() <= limit {
        return false;
    }
    let mut cut = limit;
    while !diff.is_char_boundary(cut) {
        cut -= 1;
    }
    diff.truncate(cut);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let meta = Meta {
            task_id: Some(12),
            run_id: Some(40),
            title: "Add the\nexport endpoint".into(),
            model: Some("qwen3-coder:30b".into()),
            backend: Some("local".into()),
            role: Some("coder".into()),
            outcome: Some("done".into()),
        };
        let (kind, back) = parse_message(&message(Kind::Step, &meta));
        assert_eq!(kind, Kind::Step);
        assert_eq!(back.title, "Add the export endpoint");
        assert_eq!(back.task_id, Some(12));
        assert_eq!(back.model.as_deref(), Some("qwen3-coder:30b"));
        assert_eq!(back.role.as_deref(), Some("coder"));
    }

    #[test]
    fn unsafe_paths_are_refused() {
        assert!(safe_rel("src/a.rs").is_ok());
        assert!(safe_rel("../a").is_err());
        assert!(safe_rel("/etc/passwd").is_err());
        assert!(safe_rel("a/../../b").is_err());
        assert!(safe_rel("").is_err());
    }

    #[test]
    fn one_hunk_keeps_the_header() {
        let d = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n@@ -9 +9 @@\n-c\n+d\n";
        let h = one_hunk(d, 1).unwrap();
        assert!(h.starts_with("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -9 +9 @@"));
        assert!(!h.contains("-a\n"));
        assert!(one_hunk(d, 2).is_none());
    }
}
