//! Saved project commands: the commands you run again and again for a
//! project (build, test, deploy a preview), saved once and run with a
//! click, in the project's folder or in a container, in the background
//! with a time limit. `{ask:What}` in a command asks for a value each
//! time it runs; `{pick:What=kind}` asks you to pick one from a list
//! Forge fills (your containers, conda environments, models; see
//! `toolkit::pick_list`).
//!
//! "My tools" are saved commands that belong to no project: the ones you
//! use anywhere on this PC. They show in Library › Tools.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::quiet::NoWindow;
use crate::store::Store;

/// Runs kept for each project.
pub const RUNS_KEPT: usize = 10;
/// The longest a saved command may run.
pub const MAX_MINUTES: u64 = 120;

/// One saved command.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// Empty in a tool file means the file's name.
    #[serde(default)]
    pub name: String,
    pub command: String,
    /// Minutes before it is stopped.
    #[serde(default = "ten")]
    pub minutes: u64,
    #[serde(default)]
    pub note: String,
    /// A conda environment it runs in (its name), or empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conda_env: String,
    /// The group it shows under in Library › Tools (My tools only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// When it runs by itself, as a cron time ("0 9 * * 0"); empty for
    /// only when you run it. Saved from plain words ("every Sunday at 9am").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub every: String,
    /// The other PC it runs on (a backend with `forge agent`), or empty
    /// for this PC.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pc: String,
    /// The file it was read from, for tools kept as files.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
}

fn ten() -> u64 {
    10
}

/// One run of a saved command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub name: String,
    pub command: String,
    pub started: DateTime<Utc>,
    #[serde(default)]
    pub finished: Option<DateTime<Utc>>,
    /// running, passed, failed or timed out.
    pub state: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub output: String,
}

fn key(project: &str) -> String {
    format!("project_commands:{project}")
}

/// The setting My tools are kept in.
const MINE: &str = "my_tools";

fn runs_key(project: &str) -> String {
    format!("project_command_runs:{project}")
}

pub fn load(store: &Store, project: &str) -> Result<Vec<Saved>> {
    Ok(store
        .get_setting(&key(project))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Save a project's commands, checked: a name and a command each, names
/// unique, and a time limit within reach.
pub fn save(store: &Store, project: &str, list: &[Saved]) -> Result<Vec<Saved>> {
    let out = checked(list)?;
    store.set_setting(&key(project), &json!(out))?;
    Ok(out)
}

/// My tools: saved commands for anywhere on this PC.
pub fn load_mine(store: &Store) -> Result<Vec<Saved>> {
    Ok(store
        .get_setting(MINE)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save_mine(store: &Store, list: &[Saved]) -> Result<Vec<Saved>> {
    let out = checked(list)?;
    store.set_setting(MINE, &json!(out))?;
    Ok(out)
}

/// Add one to My tools (from the history or the library), or replace the
/// one with its name.
pub fn add_mine(store: &Store, s: Saved) -> Result<Vec<Saved>> {
    let mut list = load_mine(store)?;
    list.retain(|o| !o.name.trim().eq_ignore_ascii_case(s.name.trim()));
    list.push(s);
    save_mine(store, &list)
}

/// The folder of tools kept as files in Forge's data folder.
pub fn tools_dir(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("tools")
}

/// The folder of a project's tools kept as files, inside the project's own
/// folder so they travel with it (and its git repository).
pub fn project_tools_dir(root: &Path) -> std::path::PathBuf {
    root.join(".forge").join("tools")
}

/// Tools kept as files: one `.toml` file each, with `command` and
/// optionally `name` (else the file's name), `note`, `group`, `conda_env`,
/// `minutes`, `every` (plain words) and `pc`. Files that can't be read are
/// listed as problems instead.
pub fn load_files(dir: &Path) -> (Vec<Saved>, Vec<String>) {
    let mut found: Vec<Saved> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (found, problems);
    };
    let mut paths: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    paths.sort();
    for path in paths {
        let shown = path.display().to_string();
        let read = std::fs::read_to_string(&path)
            .map_err(anyhow::Error::from)
            .and_then(|t| toml::from_str::<Saved>(&t).map_err(anyhow::Error::from));
        let mut s = match read {
            Ok(s) => s,
            Err(e) => {
                problems.push(format!("{shown}: {e}"));
                continue;
            }
        };
        if s.name.trim().is_empty() {
            s.name = path
                .file_stem()
                .map(|x| x.to_string_lossy().replace(['-', '_'], " "))
                .unwrap_or_default();
        }
        match checked(std::slice::from_ref(&s)) {
            Ok(mut ok) if !found.iter().any(|f| f.name.eq_ignore_ascii_case(&s.name)) => {
                let mut one = ok.remove(0);
                one.file = shown;
                found.push(one);
            }
            Ok(_) => problems.push(format!("{shown}: another file is also called {}", s.name)),
            Err(e) => problems.push(format!("{shown}: {e:#}")),
        }
    }
    (found, problems)
}

/// A tool as the text of a `.toml` file.
pub fn to_file_text(s: &Saved) -> Result<String> {
    let mut plain = s.clone();
    plain.file = String::new();
    Ok(toml::to_string_pretty(&plain)?)
}

/// Keep one of My tools as a file in Forge's tools folder instead of in
/// its settings: it moves there. Returns the file.
pub fn move_to_file(store: &Store, data_dir: &Path, name: &str) -> Result<std::path::PathBuf> {
    let mut list = load_mine(store)?;
    let i = list
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| anyhow::anyhow!("there is no tool of yours called {name}"))?;
    let dir = tools_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let stem: String = list[i]
        .name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let path = dir.join(format!(
        "{}.toml",
        if stem.is_empty() { "tool" } else { &stem }
    ));
    if path.exists() {
        bail!(
            "{} already exists: rename the tool or that file first",
            path.display()
        );
    }
    std::fs::write(&path, to_file_text(&list[i])?)?;
    list.remove(i);
    save_mine(store, &list)?;
    Ok(path)
}

/// My tools: the ones in settings, then the ones kept as files (a file
/// with the same name as a saved one is left out).
pub fn mine_with_files(store: &Store, data_dir: &Path) -> Result<Vec<Saved>> {
    let mut list = load_mine(store)?;
    for f in load_files(&tools_dir(data_dir)).0 {
        if !list.iter().any(|s| s.name.eq_ignore_ascii_case(&f.name)) {
            list.push(f);
        }
    }
    Ok(list)
}

/// A project's saved commands, then the ones kept as files in its folder.
pub fn project_with_files(store: &Store, project: &str, root: Option<&str>) -> Result<Vec<Saved>> {
    let mut list = load(store, project)?;
    if let Some(root) = root.filter(|r| !r.trim().is_empty()) {
        for f in load_files(&project_tools_dir(Path::new(root))).0 {
            if !list.iter().any(|s| s.name.eq_ignore_ascii_case(&f.name)) {
                list.push(f);
            }
        }
    }
    Ok(list)
}

fn checked(list: &[Saved]) -> Result<Vec<Saved>> {
    let mut out: Vec<Saved> = Vec::new();
    for s in list {
        let name = s.name.trim();
        let command = s.command.trim();
        if name.is_empty() || command.is_empty() {
            bail!("each saved command needs a name and a command");
        }
        if out.iter().any(|o| o.name.eq_ignore_ascii_case(name)) {
            bail!("two saved commands are called {name}");
        }
        for slot in slots(command) {
            if let Some(kind) = &slot.pick {
                if !crate::toolkit::PICK_KINDS.iter().any(|(k, _)| k == kind) {
                    bail!(
                        "{name}: there is no list called {kind} to pick from; use one of {}",
                        crate::toolkit::PICK_KINDS
                            .iter()
                            .map(|(k, _)| *k)
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
            }
        }
        let every = if s.every.trim().is_empty() {
            String::new()
        } else {
            let cron = crate::schedule::from_words(&s.every)
                .with_context(|| format!("{name}: when should it run by itself"))?;
            if let Some(slot) = slots(command)
                .iter()
                .find(|x| x.pick.is_some() || x.default.is_none())
            {
                bail!(
                    "{name} runs by itself, so nobody is there to fill in {}: give it a value ({{ask:{}|value}}) or take it out",
                    slot.label,
                    slot.label
                );
            }
            cron
        };
        out.push(Saved {
            name: name.to_string(),
            command: command.to_string(),
            minutes: s.minutes.clamp(1, MAX_MINUTES),
            note: s.note.trim().to_string(),
            conda_env: s.conda_env.trim().to_string(),
            group: s.group.trim().to_string(),
            every,
            pc: s.pc.trim().to_string(),
            file: String::new(),
        });
    }
    Ok(out)
}

/// A value a command needs each time it runs: typed (`{ask:Branch}`) or
/// picked from a list (`{pick:Container=containers}`, or `{pick:containers}`
/// where the list's own name is the label).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slot {
    pub label: String,
    /// The list to pick from (see `toolkit::PICK_KINDS`), if any.
    pub pick: Option<String>,
    /// The value used when you give none (`{ask:Lines|200}`).
    pub default: Option<String>,
    #[serde(skip)]
    token: String,
}

/// The values a command needs, in order, once each.
pub fn slots(command: &str) -> Vec<Slot> {
    let mut out: Vec<Slot> = Vec::new();
    let mut rest = command;
    loop {
        let a = rest.find("{ask:");
        let p = rest.find("{pick:");
        let (i, picked) = match (a, p) {
            (None, None) => break,
            (Some(a), None) => (a, false),
            (None, Some(p)) => (p, true),
            (Some(a), Some(p)) => (a.min(p), p < a),
        };
        let skip = if picked { 6 } else { 5 };
        let after = &rest[i + skip..];
        let Some(end) = after.find('}') else { break };
        let (inner, default) = match after[..end].split_once('|') {
            Some((i, d)) => (
                i.trim(),
                Some(d.trim().to_string()).filter(|d| !d.is_empty()),
            ),
            None => (after[..end].trim(), None),
        };
        let token = rest[i..i + skip + end + 1].to_string();
        rest = &after[end + 1..];
        let (label, pick) = if picked {
            match inner.split_once('=') {
                Some((l, k)) => (l.trim().to_string(), Some(k.trim().to_string())),
                None => (inner.to_string(), Some(inner.to_string())),
            }
        } else {
            (inner.to_string(), None)
        };
        if label.is_empty() || out.iter().any(|s| s.token == token) {
            continue;
        }
        out.push(Slot {
            label,
            pick,
            default,
            token,
        });
    }
    out
}

/// The labels of the values a command needs, in order, once each.
pub fn asks(command: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in slots(command) {
        if !out.contains(&s.label) {
            out.push(s.label);
        }
    }
    out
}

/// Characters a value may not hold: they would change what the command
/// does, not only what it works on.
const UNSAFE: &[char] = &[
    '&', '|', ';', '<', '>', '`', '$', '%', '^', '"', '\'', '\n', '\r', '(', ')', '!',
];

/// The command with its `{ask:…}` and `{pick:…}` values filled in. A
/// value with shell characters in it is refused rather than quoted, since
/// quoting differs between cmd and sh.
pub fn fill(command: &str, values: &std::collections::HashMap<String, String>) -> Result<String> {
    let mut out = command.to_string();
    for slot in slots(command) {
        let label = &slot.label;
        let v = values
            .get(label)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .or(slot.default.as_deref())
            .with_context(|| format!("{label} needs a value"))?;
        if let Some(c) = v.chars().find(|c| UNSAFE.contains(c)) {
            bail!("{label} can't contain {c:?}: put that in the saved command itself");
        }
        out = out.replace(&slot.token, v);
    }
    Ok(out)
}

pub fn runs(store: &Store, project: &str) -> Result<Vec<Run>> {
    Ok(store
        .get_setting(&runs_key(project))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Keep a run (newest first), replacing one with the same id.
pub fn keep_run(store: &Store, project: &str, run: &Run) -> Result<()> {
    let mut list = runs(store, project)?;
    list.retain(|r| r.id != run.id);
    list.insert(0, run.clone());
    list.truncate(RUNS_KEPT);
    store.set_setting(&runs_key(project), &json!(list))
}

/// Run a command line in a folder on this PC, quietly, with a time limit.
/// Its output shows in the Terminal panel as it prints, under `title`.
/// Returns (exit code, output, timed out).
pub async fn run_here(
    dir: &Path,
    command: &str,
    minutes: u64,
) -> Result<(Option<i32>, String, bool)> {
    run_shown(dir, command, minutes, "").await
}

/// [`run_here`], with where it came from (a saved command's or tool's
/// name) for the command history.
pub async fn run_shown(
    dir: &Path,
    command: &str,
    minutes: u64,
    source: &str,
) -> Result<(Option<i32>, String, bool)> {
    use tokio::io::AsyncReadExt;
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd.no_window()
        .current_dir(dir)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().with_context(|| format!("starting {command}"))?;
    let id = crate::live::open(
        crate::live::New {
            kind: crate::live::Kind::Background,
            task_id: None,
            epic_id: None,
            background: None,
            title: command.to_string(),
            place: dir.display().to_string(),
            contained: false,
        },
        None,
    );
    crate::live::set_source(id, source);
    if let Some(pid) = child.id() {
        crate::live::set_stop(id, Box::new(move || crate::tools::kill_tree(pid)));
    }
    let text = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let pump = |mut r: Box<dyn tokio::io::AsyncRead + Send + Unpin>| {
        let text = text.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 8192];
            while let Ok(n) = r.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                crate::live::append(id, &buf[..n]);
                let mut t = text.lock().unwrap_or_else(|e| e.into_inner());
                if t.len() < 4 * 1024 * 1024 {
                    t.extend_from_slice(&buf[..n]);
                }
            }
        })
    };
    let out = pump(Box::new(child.stdout.take().context("no output")?));
    let err = pump(Box::new(child.stderr.take().context("no output")?));
    let limit = Duration::from_secs(minutes.clamp(1, MAX_MINUTES) * 60);
    let waited = tokio::time::timeout(limit, child.wait()).await;
    let (code, timed_out) = match waited {
        Err(_) => {
            if let Some(pid) = child.id() {
                crate::tools::kill_tree(pid);
            }
            let _ = child.kill().await;
            (None, true)
        }
        Ok(status) => (status.ok().and_then(|s| s.code()), false),
    };
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        let _ = out.await;
        let _ = err.await;
    })
    .await;
    crate::live::end(id, code);
    let bytes = text.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if timed_out {
        text.push_str(&format!("\nStopped after {minutes} minutes."));
    }
    Ok((
        code,
        crate::tools::truncate_middle(&text, 20_000),
        timed_out,
    ))
}

/// What a task in the project is told about its saved commands, or None.
pub fn note_for_model(list: &[Saved]) -> Option<String> {
    if list.is_empty() {
        return None;
    }
    let lines: Vec<String> = list
        .iter()
        .take(12)
        .map(|c| {
            let note = if c.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", c.note)
            };
            format!("- {}: `{}`{note}", c.name, c.command)
        })
        .collect();
    Some(format!(
        "The person's saved commands for this project, the usual way to do these here ({{ask:…}} is a value to fill in):\n{}",
        lines.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn asks_are_found_once_each_and_filled_safely() {
        let c = "git switch {ask:Branch} && cargo test {ask:Test} -- {ask:Branch}";
        assert_eq!(asks(c), vec!["Branch", "Test"]);
        let mut v = HashMap::new();
        v.insert("Branch".to_string(), "feature/x".to_string());
        v.insert("Test".to_string(), "importer".to_string());
        assert_eq!(
            fill(c, &v).unwrap(),
            "git switch feature/x && cargo test importer -- feature/x"
        );
        v.insert("Test".to_string(), "x & del /q *".to_string());
        assert!(fill(c, &v)
            .unwrap_err()
            .to_string()
            .contains("can't contain"));
        v.remove("Test");
        assert!(fill(c, &v)
            .unwrap_err()
            .to_string()
            .contains("needs a value"));
    }

    #[test]
    fn saved_commands_are_checked_and_kept() {
        let store = Store::open_in_memory().unwrap();
        let s = |n: &str, c: &str| Saved {
            name: n.into(),
            command: c.into(),
            minutes: 500,
            note: String::new(),
            conda_env: String::new(),
            group: String::new(),
            ..Default::default()
        };
        assert!(save(&store, "app", &[s("Test", "")]).is_err());
        assert!(save(&store, "app", &[s("Test", "a"), s("test", "b")]).is_err());
        let kept = save(&store, "app", &[s(" Test ", "cargo test")]).unwrap();
        assert_eq!(kept[0].name, "Test");
        assert_eq!(kept[0].minutes, MAX_MINUTES);
        assert_eq!(load(&store, "app").unwrap(), kept);
        assert!(load(&store, "other").unwrap().is_empty());
    }

    #[test]
    fn tasks_are_told_the_saved_commands() {
        assert!(note_for_model(&[]).is_none());
        let n = note_for_model(&[Saved {
            name: "Test".into(),
            command: "cargo test".into(),
            minutes: 10,
            note: "fast".into(),
            conda_env: String::new(),
            group: String::new(),
            ..Default::default()
        }])
        .unwrap();
        assert!(n.contains("- Test: `cargo test` (fast)"));
    }

    #[test]
    fn runs_keep_the_newest() {
        let store = Store::open_in_memory().unwrap();
        for i in 0..12 {
            let r = Run {
                id: i.to_string(),
                name: "t".into(),
                command: "c".into(),
                started: Utc::now(),
                finished: None,
                state: "running".into(),
                exit_code: None,
                output: String::new(),
            };
            keep_run(&store, "app", &r).unwrap();
        }
        let mut r = runs(&store, "app").unwrap();
        assert_eq!(r.len(), RUNS_KEPT);
        assert_eq!(r[0].id, "11");
        r[0].state = "passed".into();
        keep_run(&store, "app", &r[0]).unwrap();
        assert_eq!(runs(&store, "app").unwrap()[0].state, "passed");
    }

    #[test]
    fn picks_are_slots_too() {
        let c = "docker logs --tail {ask:Lines|200} {pick:Container=containers} && docker inspect {pick:Container=containers} {pick:conda_envs}";
        let s = slots(c);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].label, "Lines");
        assert_eq!(s[0].pick, None);
        assert_eq!(s[0].default.as_deref(), Some("200"));
        assert_eq!(s[1].label, "Container");
        assert_eq!(s[1].pick.as_deref(), Some("containers"));
        assert_eq!(s[2].label, "conda_envs");
        let mut v = HashMap::new();
        v.insert("Container".to_string(), "open-webui".to_string());
        v.insert("conda_envs".to_string(), "ml".to_string());
        assert_eq!(
            fill(c, &v).unwrap(),
            "docker logs --tail 200 open-webui && docker inspect open-webui ml"
        );
    }

    #[test]
    fn tools_kept_as_files_and_on_a_timetable() {
        let store = Store::open_in_memory().unwrap();
        let dir = std::env::temp_dir().join(format!("forge-tool-files-{}", std::process::id()));
        let tools = tools_dir(&dir);
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::write(
            tools.join("clean-docker.toml"),
            "command = \"docker system prune -f\"\nnote = \"Tidy Docker\"\nevery = \"every sunday at 9am\"\n",
        )
        .unwrap();
        std::fs::write(tools.join("broken.toml"), "command = [").unwrap();
        std::fs::write(
            tools.join("asks.toml"),
            "name = \"Asks\"\ncommand = \"echo {ask:Who}\"\nevery = \"daily at 7am\"\n",
        )
        .unwrap();
        let (found, problems) = load_files(&tools);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "clean docker");
        assert_eq!(found[0].every, "0 9 * * SUN");
        assert!(found[0].file.ends_with("clean-docker.toml"));
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("nobody is there to fill in Who")),
            "{problems:?}"
        );
        // My tools and the files, together; a saved one wins a name clash.
        add_mine(
            &store,
            Saved {
                name: "Clean docker".into(),
                command: "docker image prune -f".into(),
                ..Default::default()
            },
        )
        .unwrap();
        add_mine(
            &store,
            Saved {
                name: "Logs".into(),
                command: "docker logs {pick:containers}".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let all = mine_with_files(&store, &dir).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].command, "docker image prune -f");
        // Moving one of My tools to a file.
        let path = move_to_file(&store, &dir, "Logs").unwrap();
        assert!(path.ends_with("logs.toml"));
        assert_eq!(load_mine(&store).unwrap().len(), 1);
        assert!(load_files(&tools).0.iter().any(|t| t.name == "Logs"));
        assert!(move_to_file(&store, &dir, "Logs").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn my_tools_are_kept_and_checked() {
        let store = Store::open_in_memory().unwrap();
        let t = |n: &str, c: &str| Saved {
            name: n.into(),
            command: c.into(),
            minutes: 5,
            note: String::new(),
            conda_env: "ml".into(),
            group: "Mine".into(),
            ..Default::default()
        };
        add_mine(&store, t("Logs", "docker logs {pick:containers}")).unwrap();
        add_mine(&store, t("logs", "docker logs -f {pick:containers}")).unwrap();
        let mine = load_mine(&store).unwrap();
        assert_eq!(mine.len(), 1);
        assert!(mine[0].command.contains("-f"));
        assert_eq!(mine[0].conda_env, "ml");
        assert!(save_mine(&store, &[t("x", "echo {pick:nonsense}")]).is_err());
    }

    #[tokio::test]
    async fn a_command_runs_in_its_folder() {
        let dir = std::env::temp_dir();
        let (code, out, timed_out) = run_here(&dir, "echo hello", 1).await.unwrap();
        assert_eq!(code, Some(0));
        assert!(out.contains("hello"));
        assert!(!timed_out);
        // It showed in the Terminal panel, with where it came from.
        let (code, _, _) = run_shown(&dir, "echo shown-here", 1, "Test tool")
            .await
            .unwrap();
        assert_eq!(code, Some(0));
        let s = crate::live::list()
            .into_iter()
            .find(|i| i.command == "echo shown-here")
            .unwrap();
        assert_eq!(s.source, "Test tool");
        assert!(s.ended.is_some());
    }
}
