//! One-press Connect: Forge finds the AI tools on this PC (Claude Code,
//! Claude Desktop, Gemini CLI, Codex, Cursor) and adds itself to them as an
//! MCP server (`forge mcp`), so they can hand Forge jobs, use your tools and
//! get your house rules when a session starts. For Claude Code it can also
//! add hooks that tell Forge when a session is working, waiting for you or
//! done (`forge outside … --stdin`), which shows on Home.
//!
//! Each tool's settings file is copied to `<data>/connect-backups/` before
//! it is changed, and Disconnect takes out only what Forge added.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};

/// The name Forge goes by in each tool's list of MCP servers.
pub const SERVER: &str = "forge";
/// Every hook command Forge adds contains this, so it can find its own.
pub const HOOK_MARK: &str = " outside ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// `mcpServers` in a JSON file.
    Json,
    /// `[mcp_servers.forge]` in Codex's config.toml.
    CodexToml,
}

/// A tool Forge knows how to connect.
#[derive(Debug, Clone, Serialize)]
pub struct Target {
    pub id: &'static str,
    pub name: &'static str,
    /// Its settings file.
    pub path: PathBuf,
    /// The folder that shows the tool is installed.
    #[serde(skip)]
    pub marker: PathBuf,
    pub kind: Kind,
    /// It can report working / waiting / done through hooks.
    pub hooks: bool,
    /// Where its hooks live, when not in `path`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hooks_path: Option<PathBuf>,
}

/// How a tool stands, for the window.
#[derive(Debug, Clone, Serialize)]
pub struct Standing {
    #[serde(flatten)]
    pub target: Target,
    pub found: bool,
    pub connected: bool,
    pub reports_in: bool,
    /// Its hooks are from an older Forge: Connect again to update them.
    pub hooks_old: bool,
    /// Why it couldn't be read, if it couldn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// The tools Forge knows, with where their settings live under `home`
/// (and `appdata`, Windows' roaming folder, for Claude Desktop).
pub fn targets(home: &Path, appdata: Option<&Path>) -> Vec<Target> {
    let desktop_dir = appdata.map_or_else(
        || {
            if cfg!(target_os = "macos") {
                home.join("Library/Application Support/Claude")
            } else {
                home.join(".config/Claude")
            }
        },
        |a| a.join("Claude"),
    );
    vec![
        Target {
            id: "claude-code",
            name: "Claude Code",
            path: home.join(".claude.json"),
            marker: home.join(".claude"),
            kind: Kind::Json,
            hooks: true,
            hooks_path: Some(home.join(".claude").join("settings.json")),
        },
        Target {
            id: "claude-desktop",
            name: "Claude Desktop",
            path: desktop_dir.join("claude_desktop_config.json"),
            marker: desktop_dir,
            kind: Kind::Json,
            hooks: false,
            hooks_path: None,
        },
        Target {
            id: "gemini",
            name: "Gemini CLI",
            path: home.join(".gemini").join("settings.json"),
            marker: home.join(".gemini"),
            kind: Kind::Json,
            hooks: false,
            hooks_path: None,
        },
        Target {
            id: "codex",
            name: "Codex",
            path: home.join(".codex").join("config.toml"),
            marker: home.join(".codex"),
            kind: Kind::CodexToml,
            hooks: false,
            hooks_path: None,
        },
        Target {
            id: "cursor",
            name: "Cursor",
            path: home.join(".cursor").join("mcp.json"),
            marker: home.join(".cursor"),
            kind: Kind::Json,
            hooks: false,
            hooks_path: None,
        },
    ]
}

/// This PC's home folder and roaming app data folder.
pub fn home_dirs() -> Option<(PathBuf, Option<PathBuf>)> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let appdata = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        None
    };
    Some((PathBuf::from(home), appdata))
}

fn read_json(path: &Path) -> Result<Value> {
    match std::fs::read_to_string(path) {
        Ok(t) if t.trim().is_empty() => Ok(json!({})),
        Ok(t) => serde_json::from_str(&t).with_context(|| {
            format!(
                "{} isn't plain JSON (comments or a typo?), so Forge won't change it; fix it or add Forge by hand",
                path.display()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Forge's entry in a JSON `mcpServers` list.
pub fn server_entry(forge: &str) -> Value {
    json!({"command": forge, "args": ["mcp"]})
}

/// Add or replace Forge in `mcpServers`. True if it changed anything.
pub fn add_server(doc: &mut Value, forge: &str) -> Result<bool> {
    if !doc.is_object() {
        bail!("the settings file isn't a JSON object");
    }
    let servers = doc
        .as_object_mut()
        .expect("checked")
        .entry("mcpServers")
        .or_insert_with(|| json!({}));
    let Some(map) = servers.as_object_mut() else {
        bail!("its mcpServers isn't a list of servers");
    };
    let entry = server_entry(forge);
    if map.get(SERVER) == Some(&entry) {
        return Ok(false);
    }
    map.insert(SERVER.into(), entry);
    Ok(true)
}

pub fn remove_server(doc: &mut Value) -> bool {
    doc.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .is_some_and(|m| m.remove(SERVER).is_some())
}

pub fn has_server(doc: &Value) -> bool {
    doc.get("mcpServers").and_then(|m| m.get(SERVER)).is_some()
}

/// Claude Code's hooks: working when you send a prompt and at each tool
/// step (with what the step is, and helpers started), waiting when it
/// asks you, a helper finished, done when the turn ends, and the session
/// ended when you close it.
fn hook_events(forge: &str) -> [(&'static str, String); 6] {
    let q = if forge.contains(' ') {
        format!("\"{forge}\"")
    } else {
        forge.to_string()
    };
    let cmd = |state: &str| format!("{q}{HOOK_MARK}{state} --tool \"Claude Code\" --stdin");
    [
        ("UserPromptSubmit", cmd("working")),
        ("PreToolUse", cmd("working")),
        ("SubagentStop", cmd("working")),
        ("Notification", cmd("waiting")),
        ("Stop", cmd("done")),
        ("SessionEnd", cmd("ended")),
    ]
}

/// Forge's hooks are there but from before 1.11 (no tool steps, no
/// session end): Connect again to update them.
pub fn hooks_old(doc: &Value) -> bool {
    has_hooks(doc)
        && !["PreToolUse", "SessionEnd"].iter().all(|e| {
            doc["hooks"][*e]
                .as_array()
                .is_some_and(|a| a.iter().any(is_ours))
        })
}

fn is_ours(group: &Value) -> bool {
    group["hooks"].as_array().is_some_and(|hs| {
        hs.iter().any(|h| {
            h["command"]
                .as_str()
                .is_some_and(|c| c.contains(HOOK_MARK) && c.contains("--tool \"Claude Code\""))
        })
    })
}

/// Add Forge's hooks to Claude Code's settings, replacing older ones of
/// Forge's and leaving yours alone. True if it changed anything.
pub fn add_hooks(doc: &mut Value, forge: &str) -> Result<bool> {
    if !doc.is_object() {
        bail!("Claude Code's settings.json isn't a JSON object");
    }
    let before = doc.clone();
    remove_hooks(doc);
    let hooks = doc
        .as_object_mut()
        .expect("checked")
        .entry("hooks")
        .or_insert_with(|| json!({}));
    let Some(map) = hooks.as_object_mut() else {
        bail!("its hooks setting isn't a list of events");
    };
    for (event, cmd) in hook_events(forge) {
        let list = map.entry(event).or_insert_with(|| json!([]));
        let Some(arr) = list.as_array_mut() else {
            bail!("its {event} hooks aren't a list");
        };
        arr.push(json!({"hooks": [{"type": "command", "command": cmd}]}));
    }
    Ok(*doc != before)
}

/// Take out Forge's hooks only. True if any were there.
pub fn remove_hooks(doc: &mut Value) -> bool {
    let Some(map) = doc.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut any = false;
    for list in map.values_mut() {
        if let Some(arr) = list.as_array_mut() {
            let n = arr.len();
            arr.retain(|g| !is_ours(g));
            any |= arr.len() != n;
        }
    }
    map.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
    if map.is_empty() {
        doc.as_object_mut().map(|o| o.remove("hooks"));
    }
    any
}

pub fn has_hooks(doc: &Value) -> bool {
    doc.get("hooks")
        .and_then(Value::as_object)
        .is_some_and(|m| {
            m.values()
                .filter_map(Value::as_array)
                .flatten()
                .any(is_ours)
        })
}

const CODEX_HEAD: &str = "[mcp_servers.forge]";

pub fn codex_has(text: &str) -> bool {
    text.lines().any(|l| l.trim() == CODEX_HEAD)
}

/// Codex's config with Forge added at the end (comments kept).
pub fn codex_add(text: &str, forge: &str) -> String {
    let mut out = codex_remove(text);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    let cmd = toml::Value::String(forge.to_string());
    out.push_str(&format!(
        "\n{CODEX_HEAD}\ncommand = {cmd}\nargs = [\"mcp\"]\n"
    ));
    out
}

/// Codex's config with Forge's table taken out.
pub fn codex_remove(text: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        let t = line.trim();
        if t == CODEX_HEAD {
            skipping = true;
            // Drop the blank line Forge put before it.
            if out.last().is_some_and(|l: &&str| l.trim().is_empty()) {
                out.pop();
            }
            continue;
        }
        if skipping && t.starts_with('[') {
            skipping = false;
        }
        if !skipping {
            out.push(line);
        }
    }
    let mut s = out.join("\n");
    if text.ends_with('\n') && !s.is_empty() {
        s.push('\n');
    }
    s
}

fn backup(path: &Path, backups: &Path, id: &str) -> Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    std::fs::create_dir_all(backups)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("settings");
    let to = backups.join(format!(
        "{id}-{}-{name}",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    std::fs::copy(path, &to).with_context(|| format!("backing up {}", path.display()))?;
    Ok(Some(to))
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("forge-tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

fn pretty(v: &Value) -> Result<String> {
    Ok(serde_json::to_string_pretty(v)? + "\n")
}

/// How a tool stands now.
pub fn standing(t: &Target) -> Standing {
    let found = t.marker.exists() || t.path.exists();
    let (connected, problem) = match t.kind {
        Kind::Json => match read_json(&t.path) {
            Ok(v) => (has_server(&v), None),
            Err(e) => (false, Some(format!("{e:#}"))),
        },
        Kind::CodexToml => (
            std::fs::read_to_string(&t.path).is_ok_and(|s| codex_has(&s)),
            None,
        ),
    };
    let hooks_doc = t.hooks_path.as_deref().and_then(|p| read_json(p).ok());
    let reports_in = hooks_doc.as_ref().is_some_and(has_hooks);
    let old_hooks = hooks_doc.as_ref().is_some_and(hooks_old);
    Standing {
        target: t.clone(),
        found,
        connected,
        reports_in,
        hooks_old: old_hooks,
        problem,
    }
}

/// Add Forge to a tool (and its hooks, if asked and it has them). Returns
/// what was done, in words.
pub fn connect(t: &Target, forge: &str, backups: &Path, with_hooks: bool) -> Result<Vec<String>> {
    let mut done = Vec::new();
    match t.kind {
        Kind::Json => {
            let mut v = read_json(&t.path)?;
            if add_server(&mut v, forge)? {
                let b = backup(&t.path, backups, t.id)?;
                write(&t.path, &pretty(&v)?)?;
                done.push(format!(
                    "Added Forge to {}'s MCP servers{}",
                    t.name,
                    b.map(|b| format!(" (old file kept as {})", b.display()))
                        .unwrap_or_default()
                ));
            } else {
                done.push(format!("{} already had Forge", t.name));
            }
        }
        Kind::CodexToml => {
            let text = match std::fs::read_to_string(&t.path) {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e).context("reading Codex's config.toml"),
            };
            let new = codex_add(&text, forge);
            if new.parse::<toml::Table>().is_err() {
                bail!("Codex's config.toml doesn't read as TOML, so Forge won't change it; fix it or add Forge by hand");
            }
            if new != text {
                backup(&t.path, backups, t.id)?;
                write(&t.path, &new)?;
                done.push(format!("Added Forge to {}'s MCP servers", t.name));
            } else {
                done.push(format!("{} already had Forge", t.name));
            }
        }
    }
    if let (true, Some(hp)) = (with_hooks && t.hooks, t.hooks_path.as_deref()) {
        let mut v = read_json(hp)?;
        if add_hooks(&mut v, forge)? {
            backup(hp, backups, &format!("{}-hooks", t.id))?;
            write(hp, &pretty(&v)?)?;
            done.push(format!(
                "{} now tells Forge when it is working, waiting for you or done",
                t.name
            ));
        }
    }
    Ok(done)
}

/// Take Forge (and its hooks) out of a tool, leaving the rest as it was.
pub fn disconnect(t: &Target, backups: &Path) -> Result<Vec<String>> {
    let mut done = Vec::new();
    match t.kind {
        Kind::Json => {
            let mut v = read_json(&t.path)?;
            if remove_server(&mut v) {
                backup(&t.path, backups, t.id)?;
                write(&t.path, &pretty(&v)?)?;
                done.push(format!("Took Forge out of {}", t.name));
            }
        }
        Kind::CodexToml => {
            if let Ok(text) = std::fs::read_to_string(&t.path) {
                if codex_has(&text) {
                    backup(&t.path, backups, t.id)?;
                    write(&t.path, &codex_remove(&text))?;
                    done.push(format!("Took Forge out of {}", t.name));
                }
            }
        }
    }
    if let Some(hp) = t.hooks_path.as_deref() {
        if let Ok(mut v) = read_json(hp) {
            if remove_hooks(&mut v) {
                backup(hp, backups, &format!("{}-hooks", t.id))?;
                write(hp, &pretty(&v)?)?;
                done.push(format!("{} no longer reports to Forge", t.name));
            }
        }
    }
    if done.is_empty() {
        done.push(format!("{} didn't have Forge", t.name));
    }
    Ok(done)
}

/// The `forge` program next to the running one (forged or forge), as the
/// command tools should start.
pub fn forge_command() -> String {
    let exe = if cfg!(windows) { "forge.exe" } else { "forge" };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(exe)))
        .filter(|p| p.exists())
        .map_or_else(|| "forge".to_string(), |p| p.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_servers_are_added_once_and_removed_alone() {
        let mut v = json!({"mcpServers": {"other": {"command": "x"}}, "theme": "dark"});
        assert!(add_server(&mut v, "C:/Forge/forge.exe").unwrap());
        assert!(!add_server(&mut v, "C:/Forge/forge.exe").unwrap());
        assert_eq!(v["mcpServers"]["forge"]["args"][0], "mcp");
        assert!(remove_server(&mut v));
        assert_eq!(
            v,
            json!({"mcpServers": {"other": {"command": "x"}}, "theme": "dark"})
        );
        let mut empty = json!({});
        assert!(add_server(&mut empty, "forge").unwrap());
        assert!(has_server(&empty));
    }

    #[test]
    fn hooks_keep_yours_and_replace_forges_own() {
        let mine = json!({"hooks": [{"type": "command", "command": "say done"}]});
        let mut v = json!({"hooks": {"Stop": [mine.clone()]}});
        assert!(add_hooks(&mut v, "C:/Program Files/Forge/forge.exe").unwrap());
        assert!(has_hooks(&v));
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        let cmd = v["hooks"]["Notification"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(cmd.starts_with("\"C:/Program Files/Forge/forge.exe\" outside waiting"));
        // Again: no doubles.
        assert!(!add_hooks(&mut v, "C:/Program Files/Forge/forge.exe").unwrap());
        assert!(!hooks_old(&v));
        assert!(v["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains(" outside working "));
        // Hooks from before 1.11 had no tool steps: they read as old.
        let mut older = v.clone();
        older["hooks"].as_object_mut().unwrap().remove("PreToolUse");
        assert!(hooks_old(&older));
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert!(remove_hooks(&mut v));
        assert_eq!(v, json!({"hooks": {"Stop": [mine]}}));
        let mut only = json!({});
        add_hooks(&mut only, "forge").unwrap();
        remove_hooks(&mut only);
        assert_eq!(only, json!({}));
    }

    #[test]
    fn codex_toml_keeps_comments() {
        let text = "# my settings\nmodel = \"o4\"\n\n[mcp_servers.other]\ncommand = \"x\"\n";
        let added = codex_add(text, "C:\\Forge\\forge.exe");
        assert!(codex_has(&added));
        assert!(added.starts_with("# my settings"));
        let t: toml::Table = added.parse().unwrap();
        assert_eq!(
            t["mcp_servers"]["forge"]["command"].as_str(),
            Some("C:\\Forge\\forge.exe")
        );
        assert_eq!(codex_add(&added, "C:\\Forge\\forge.exe"), added);
        assert_eq!(codex_remove(&added), text);
    }

    #[test]
    fn connect_backs_up_and_disconnect_restores() {
        let d = std::env::temp_dir().join(format!("forge-connect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let ts = targets(&d, Some(&d.join("Roaming")));
        let cc = ts.iter().find(|t| t.id == "claude-code").unwrap();
        std::fs::write(&cc.path, "{\"numStartups\": 3}").unwrap();
        assert!(!standing(cc).connected);
        let backups = d.join("b");
        let said = connect(cc, "forge", &backups, true).unwrap();
        assert_eq!(said.len(), 2);
        let s = standing(cc);
        assert!(s.connected && s.reports_in && s.found);
        assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 1);
        disconnect(cc, &backups).unwrap();
        let back: Value =
            serde_json::from_str(&std::fs::read_to_string(&cc.path).unwrap()).unwrap();
        assert_eq!(back, json!({"numStartups": 3, "mcpServers": {}}));
        assert!(!standing(cc).reports_in);
        // A broken file is left alone.
        let gem = ts.iter().find(|t| t.id == "gemini").unwrap();
        std::fs::create_dir_all(gem.path.parent().unwrap()).unwrap();
        std::fs::write(&gem.path, "{ // comment\n}").unwrap();
        assert!(connect(gem, "forge", &backups, false).is_err());
        assert!(standing(gem).problem.is_some());
        let _ = std::fs::remove_dir_all(&d);
    }
}
