//! Your Claude Code and Codex sessions, read from the logs those tools
//! keep on this PC, with the tokens each used and what that would cost at
//! API list prices. On a subscription you don't pay per token; the cost
//! shows what the same work would cost through the API, next to what
//! Forge's local models cost.
//!
//! Claude Code keeps one JSON line per message under `~/.claude/projects`
//! (or `CLAUDE_CONFIG_DIR`); each reply carries its model and token usage.
//! Codex keeps a "rollout" file per session under `~/.codex/sessions` (or
//! `CODEX_HOME`), with running token totals.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cloud::CloudConfig;

/// `[sessions]`: more places to look, such as a WSL home seen from
/// Windows (`\\wsl.localhost\Ubuntu\home\you\.claude`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SessionsConfig {
    /// Folders holding Claude Code's `projects` folder (or that folder).
    pub claude_dirs: Vec<String>,
    /// Codex home folders (holding `sessions`), or a `sessions` folder.
    pub codex_dirs: Vec<String>,
    /// Leave other tools' sessions out of Forge.
    pub off: bool,
}

/// Tokens one model used in a session.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Usage {
    pub model: String,
    /// Fresh input tokens (not read from the prompt cache).
    pub input: u64,
    pub output: u64,
    /// Tokens written to the prompt cache (Claude only).
    pub cache_write: u64,
    /// Tokens read from the prompt cache.
    pub cache_read: u64,
    pub turns: u64,
    /// At API list prices, in US dollars; `None` when the price is unknown.
    pub cost_usd: Option<f64>,
}

/// One session of Claude Code or Codex.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Session {
    /// "claude-code" or "codex".
    pub tool: String,
    pub id: String,
    /// The folder it worked in.
    pub folder: String,
    pub started: DateTime<Utc>,
    pub ended: DateTime<Utc>,
    /// The first thing you asked, shortened.
    pub title: String,
    pub models: Vec<Usage>,
    /// What it all would cost at API prices, in US dollars. Leaves out
    /// models whose price is unknown.
    pub cost_usd: f64,
    /// True when some model's price is unknown.
    pub unpriced: bool,
}

impl Session {
    pub fn tokens(&self) -> u64 {
        self.models
            .iter()
            .map(|u| u.input + u.output + u.cache_write + u.cache_read)
            .sum()
    }
}

/// Where Claude Code's logs are: each `projects` folder that exists.
pub fn claude_dirs(cfg: &SessionsConfig) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(v) = std::env::var("CLAUDE_CONFIG_DIR") {
        roots.extend(
            v.split([',', ';'])
                .filter(|s| !s.trim().is_empty())
                .map(|s| PathBuf::from(s.trim())),
        );
    }
    if let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) {
        roots.push(home.join(".claude"));
        roots.push(home.join(".config").join("claude"));
    }
    roots.extend(cfg.claude_dirs.iter().map(PathBuf::from));
    existing(roots.into_iter().map(|r| {
        if r.ends_with("projects") {
            r
        } else {
            r.join("projects")
        }
    }))
}

/// Where Codex's session logs are.
pub fn codex_dirs(cfg: &SessionsConfig) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(v) = std::env::var("CODEX_HOME") {
        roots.push(PathBuf::from(v));
    }
    if let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) {
        roots.push(home.join(".codex"));
    }
    roots.extend(cfg.codex_dirs.iter().map(PathBuf::from));
    existing(roots.into_iter().map(|r| {
        if r.ends_with("sessions") {
            r
        } else {
            r.join("sessions")
        }
    }))
}

fn existing(dirs: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    dirs.filter(|d| d.is_dir())
        .filter(|d| seen.insert(d.canonicalize().unwrap_or_else(|_| d.clone())))
        .collect()
}

/// Every `.jsonl` file under `dir` changed since `since`.
fn logs(dir: &Path, since: DateTime<Utc>, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            if depth < 6 {
                logs(&p, since, out, depth + 1);
            }
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            let fresh = meta
                .modified()
                .map(|m| DateTime::<Utc>::from(m) >= since)
                .unwrap_or(true);
            if fresh {
                out.push(p);
            }
        }
    }
}

/// All sessions with activity since `since`, newest first.
pub fn scan(cfg: &SessionsConfig, cloud: &CloudConfig, since: DateTime<Utc>) -> Vec<Session> {
    if cfg.off {
        return Vec::new();
    }
    let mut out = Vec::new();
    for d in claude_dirs(cfg) {
        out.extend(scan_claude(&d, cloud, since));
    }
    for d in codex_dirs(cfg) {
        out.extend(scan_codex(&d, cloud, since));
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.ended));
    out
}

fn time(v: &Value) -> Option<DateTime<Utc>> {
    v.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc))
}

fn short(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 90 {
        format!("{}…", one.chars().take(89).collect::<String>())
    } else {
        one
    }
}

/// The text of a user message, if it is one you typed (not a tool result).
fn typed(content: &Value) -> Option<String> {
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(" "),
        _ => return None,
    };
    let t = text.trim();
    // Commands, hook output and caveats Claude Code adds are not your words.
    if t.is_empty() || t.starts_with('<') || t.starts_with("Caveat:") {
        return None;
    }
    Some(t.to_string())
}

#[derive(Default)]
struct Building {
    folder: String,
    title: String,
    started: Option<DateTime<Utc>>,
    ended: Option<DateTime<Utc>>,
    models: BTreeMap<String, Usage>,
}

impl Building {
    fn seen(&mut self, at: Option<DateTime<Utc>>) {
        if let Some(t) = at {
            self.started = Some(self.started.map_or(t, |s| s.min(t)));
            self.ended = Some(self.ended.map_or(t, |e| e.max(t)));
        }
    }

    fn finish(self, tool: &str, id: String, cloud: &CloudConfig) -> Option<Session> {
        let (started, ended) = (self.started?, self.ended?);
        let mut cost = 0.0;
        let mut unpriced = false;
        let models: Vec<Usage> = self
            .models
            .into_values()
            .map(|mut u| {
                u.cost_usd = price(cloud, tool, &u);
                match u.cost_usd {
                    Some(c) => cost += c,
                    None => unpriced = true,
                }
                u
            })
            .collect();
        if models.is_empty() {
            return None;
        }
        Some(Session {
            tool: tool.into(),
            id,
            folder: self.folder,
            started,
            ended,
            title: self.title,
            models,
            cost_usd: cost,
            unpriced,
        })
    }
}

/// A model's price: exact, else without a date suffix
/// (`claude-sonnet-4-5-20250929`), else the longest known prefix.
fn find_price(cloud: &CloudConfig, model: &str) -> Option<crate::cloud::Price> {
    if let Some(p) = cloud.price(model) {
        return Some(p);
    }
    let trimmed = model
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .trim_end_matches('-');
    if trimmed != model {
        if let Some(p) = cloud.price(trimmed) {
            return Some(p);
        }
    }
    let mut cut = model;
    while let Some(i) = cut.rfind(['-', '.', ':', '@']) {
        cut = &cut[..i];
        if let Some(p) = cloud.price(cut) {
            return Some(p);
        }
    }
    None
}

/// What the usage would cost at API prices. Claude bills cache writes at
/// 1.25 times input and cache reads at a tenth; OpenAI bills cached input
/// at a tenth.
fn price(cloud: &CloudConfig, tool: &str, u: &Usage) -> Option<f64> {
    let p = find_price(cloud, &u.model)?;
    let write = if tool == "codex" { 0.0 } else { 1.25 };
    Some(
        (u.input as f64 * p.input_per_mtok
            + u.cache_write as f64 * p.input_per_mtok * write
            + u.cache_read as f64 * p.input_per_mtok * 0.1
            + u.output as f64 * p.output_per_mtok)
            / 1_000_000.0,
    )
}

fn num(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// Claude Code's sessions in one `projects` folder.
pub fn scan_claude(dir: &Path, cloud: &CloudConfig, since: DateTime<Utc>) -> Vec<Session> {
    let mut files = Vec::new();
    logs(dir, since, &mut files, 0);
    let mut sessions: HashMap<String, Building> = HashMap::new();
    // A reply can be written more than once as it streams; count it once.
    let mut counted: HashSet<String> = HashSet::new();
    for f in files {
        let Ok(file) = std::fs::File::open(&f) else {
            continue;
        };
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let Some(sid) = v["sessionId"].as_str() else {
                continue;
            };
            let at = time(&v["timestamp"]);
            if at.is_some_and(|t| t < since) {
                continue;
            }
            let s = sessions.entry(sid.to_string()).or_default();
            if s.folder.is_empty() {
                if let Some(cwd) = v["cwd"].as_str() {
                    s.folder = cwd.to_string();
                }
            }
            match v["type"].as_str() {
                Some("user")
                    if s.title.is_empty() && v["isSidechain"] != true && v["isMeta"] != true =>
                {
                    if let Some(t) = typed(&v["message"]["content"]) {
                        s.title = short(&t);
                    }
                    s.seen(at);
                }
                Some("assistant") => {
                    let m = &v["message"];
                    let usage = &m["usage"];
                    if usage.is_null() {
                        continue;
                    }
                    let key = format!(
                        "{}:{}",
                        m["id"].as_str().unwrap_or(""),
                        v["requestId"].as_str().unwrap_or("")
                    );
                    if key != ":" && !counted.insert(key) {
                        continue;
                    }
                    let model = m["model"].as_str().unwrap_or("unknown");
                    if model == "<synthetic>" {
                        continue;
                    }
                    s.seen(at);
                    let u = s.models.entry(model.to_string()).or_insert_with(|| Usage {
                        model: model.to_string(),
                        ..Default::default()
                    });
                    u.input += num(&usage["input_tokens"]);
                    u.output += num(&usage["output_tokens"]);
                    u.cache_write += num(&usage["cache_creation_input_tokens"]);
                    u.cache_read += num(&usage["cache_read_input_tokens"]);
                    u.turns += 1;
                }
                _ => {}
            }
        }
    }
    sessions
        .into_iter()
        .filter_map(|(id, b)| b.finish("claude-code", id, cloud))
        .collect()
}

/// Codex's sessions in one `sessions` folder.
pub fn scan_codex(dir: &Path, cloud: &CloudConfig, since: DateTime<Utc>) -> Vec<Session> {
    let mut files = Vec::new();
    logs(dir, since, &mut files, 0);
    let mut out = Vec::new();
    for f in files {
        let Ok(file) = std::fs::File::open(&f) else {
            continue;
        };
        let mut b = Building::default();
        let mut id = f
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut model = String::from("unknown");
        let mut last = (0u64, 0u64, 0u64); // input, cached, output so far
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let at = time(&v["timestamp"]);
            let p = &v["payload"];
            match v["type"].as_str() {
                Some("session_meta") => {
                    if let Some(i) = p["id"].as_str() {
                        id = i.to_string();
                    }
                    if let Some(c) = p["cwd"].as_str() {
                        b.folder = c.to_string();
                    }
                }
                Some("turn_context") => {
                    if let Some(m) = p["model"].as_str() {
                        model = m.to_string();
                    }
                    if b.folder.is_empty() {
                        if let Some(c) = p["cwd"].as_str() {
                            b.folder = c.to_string();
                        }
                    }
                }
                Some("event_msg") if p["type"] == "user_message" && b.title.is_empty() => {
                    if let Some(t) = p["message"].as_str().filter(|t| !t.trim().is_empty()) {
                        b.title = short(t);
                    }
                }
                Some("event_msg") if p["type"] == "token_count" => {
                    let total = &p["info"]["total_token_usage"];
                    if total.is_null() {
                        continue;
                    }
                    let now = (
                        num(&total["input_tokens"]),
                        num(&total["cached_input_tokens"]),
                        num(&total["output_tokens"]),
                    );
                    // Totals only grow; a repeat of the same total adds nothing.
                    let d = (
                        now.0.saturating_sub(last.0),
                        now.1.saturating_sub(last.1),
                        now.2.saturating_sub(last.2),
                    );
                    last = (last.0.max(now.0), last.1.max(now.1), last.2.max(now.2));
                    if d == (0, 0, 0) || at.is_some_and(|t| t < since) {
                        continue;
                    }
                    b.seen(at);
                    let u = b.models.entry(model.clone()).or_insert_with(|| Usage {
                        model: model.clone(),
                        ..Default::default()
                    });
                    // Codex counts cached tokens inside input_tokens.
                    u.input += d.0.saturating_sub(d.1);
                    u.cache_read += d.1;
                    u.output += d.2;
                    u.turns += 1;
                }
                _ => {}
            }
        }
        if let Some(s) = b.finish("codex", id, cloud) {
            out.push(s);
        }
    }
    out
}

/// Totals per day (in `tz`) and per tool, for a chart.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Day {
    pub day: String,
    pub claude_code_usd: f64,
    pub codex_usd: f64,
    pub sessions: usize,
    pub tokens: u64,
}

pub fn by_day(sessions: &[Session], tz: chrono_tz::Tz) -> Vec<Day> {
    let mut days: BTreeMap<String, Day> = BTreeMap::new();
    for s in sessions {
        let day = s.ended.with_timezone(&tz).format("%Y-%m-%d").to_string();
        let d = days.entry(day.clone()).or_insert_with(|| Day {
            day,
            ..Default::default()
        });
        if s.tool == "codex" {
            d.codex_usd += s.cost_usd;
        } else {
            d.claude_code_usd += s.cost_usd;
        }
        d.sessions += 1;
        d.tokens += s.tokens();
    }
    days.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge-sessions-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn claude_code_sessions_are_counted_once_per_reply() {
        let d = dir("claude");
        let p = d.join("projects").join("-home-me-app");
        std::fs::create_dir_all(p.join("abc").join("subagents")).unwrap();
        let reply = |id: &str, model: &str, t: &str| {
            serde_json::json!({"type": "assistant", "sessionId": "abc", "cwd": "/home/me/app", "timestamp": t,
                "requestId": format!("req_{id}"), "message": {"id": id, "model": model,
                "usage": {"input_tokens": 1000, "output_tokens": 100, "cache_creation_input_tokens": 2000, "cache_read_input_tokens": 10000}}})
            .to_string()
        };
        let lines = [
            serde_json::json!({"type": "user", "sessionId": "abc", "cwd": "/home/me/app", "timestamp": "2026-11-29T01:00:00Z",
                "message": {"role": "user", "content": "<command-name>/clear</command-name>"}}).to_string(),
            serde_json::json!({"type": "user", "sessionId": "abc", "cwd": "/home/me/app", "timestamp": "2026-11-29T01:00:01Z",
                "message": {"role": "user", "content": [{"type": "text", "text": "Fix the   login page"}]}}).to_string(),
            reply("m1", "claude-opus-5-5", "2026-11-29T01:00:05Z"),
            // The same reply again, as it streamed.
            reply("m1", "claude-opus-5-5", "2026-11-29T01:00:05Z"),
            reply("m2", "claude-sonnet-4-5-20250929", "2026-11-29T01:10:00Z"),
        ];
        std::fs::write(p.join("abc.jsonl"), lines.join("\n")).unwrap();
        // A subagent's log belongs to the same session.
        std::fs::write(
            p.join("abc").join("subagents").join("agent-1.jsonl"),
            reply("m3", "claude-opus-5-5", "2026-11-29T01:05:00Z"),
        )
        .unwrap();
        let since = DateTime::parse_from_rfc3339("2026-11-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let cfg = SessionsConfig {
            claude_dirs: vec![d.to_string_lossy().to_string()],
            ..Default::default()
        };
        let s = scan_claude(
            &claude_dirs(&cfg)
                .into_iter()
                .find(|x| x.starts_with(&d))
                .unwrap(),
            &CloudConfig::default(),
            since,
        );
        assert_eq!(s.len(), 1);
        let s = &s[0];
        assert_eq!(s.title, "Fix the login page");
        assert_eq!(s.folder, "/home/me/app");
        let opus = s
            .models
            .iter()
            .find(|u| u.model == "claude-opus-5-5")
            .unwrap();
        assert_eq!((opus.turns, opus.input, opus.cache_read), (2, 2000, 20000));
        // Opus 5.5 at $4/$20: 1000 in, 2000 written at 1.25x, 10000 read at 0.1x, 100 out.
        let one = (1000.0 * 4.0 + 2000.0 * 5.0 + 10000.0 * 0.4 + 100.0 * 20.0) / 1e6;
        assert!((opus.cost_usd.unwrap() - 2.0 * one).abs() < 1e-9);
        // Unknown dated model: priced by its prefix if known, else marked.
        let sonnet = s
            .models
            .iter()
            .find(|u| u.model.starts_with("claude-sonnet-4-5"))
            .unwrap();
        assert_eq!(sonnet.cost_usd.is_none(), s.unpriced);
        assert_eq!(s.ended.to_rfc3339(), "2026-11-29T01:10:00+00:00");
    }

    #[test]
    fn codex_sessions_add_up_running_totals_per_model() {
        let d = dir("codex");
        let day = d.join("sessions").join("2026").join("11").join("29");
        std::fs::create_dir_all(&day).unwrap();
        let tokens = |t: &str, i: u64, c: u64, o: u64| {
            serde_json::json!({"timestamp": t, "type": "event_msg", "payload": {"type": "token_count",
                "info": {"total_token_usage": {"input_tokens": i, "cached_input_tokens": c, "output_tokens": o}}}})
            .to_string()
        };
        let lines = [
            serde_json::json!({"timestamp": "2026-11-29T02:00:00Z", "type": "session_meta", "payload": {"id": "s-1", "cwd": "C:\\code\\app"}}).to_string(),
            serde_json::json!({"timestamp": "2026-11-29T02:00:00Z", "type": "turn_context", "payload": {"model": "my-codex"}}).to_string(),
            serde_json::json!({"timestamp": "2026-11-29T02:00:01Z", "type": "event_msg", "payload": {"type": "user_message", "message": "Add tests"}}).to_string(),
            serde_json::json!({"timestamp": "2026-11-29T02:00:02Z", "type": "event_msg", "payload": {"type": "token_count", "info": null}}).to_string(),
            tokens("2026-11-29T02:00:03Z", 1000, 400, 50),
            tokens("2026-11-29T02:00:03Z", 1000, 400, 50),
            tokens("2026-11-29T02:01:00Z", 3000, 2000, 150),
        ];
        std::fs::write(day.join("rollout-2026-11-29-s-1.jsonl"), lines.join("\n")).unwrap();
        let cloud = CloudConfig {
            prices: vec![crate::cloud::Price {
                model: "my-codex".into(),
                input_per_mtok: 1.0,
                output_per_mtok: 10.0,
            }],
            ..Default::default()
        };
        let since = DateTime::parse_from_rfc3339("2026-11-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let s = scan_codex(&d.join("sessions"), &cloud, since);
        assert_eq!(s.len(), 1);
        let s = &s[0];
        assert_eq!(
            (s.id.as_str(), s.folder.as_str(), s.title.as_str()),
            ("s-1", "C:\\code\\app", "Add tests")
        );
        let u = &s.models[0];
        assert_eq!(
            (u.input, u.cache_read, u.output, u.turns),
            (1000, 2000, 150, 2)
        );
        assert!((s.cost_usd - (1000.0 + 200.0 + 1500.0) / 1e6).abs() < 1e-12);
        assert!(!s.unpriced);
        let days = by_day(std::slice::from_ref(s), chrono_tz::Pacific::Auckland);
        assert_eq!(days[0].day, "2026-11-29");
        assert_eq!(days[0].sessions, 1);
    }
}
