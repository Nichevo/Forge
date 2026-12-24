//! Apps that keep their own AI activity log: one JSON line for every
//! model call they make, in daily `*.jsonl` files in a folder of their
//! own. Forge reads them so This PC › AI use shows each call exactly
//! (job, model, seconds, tokens, power, errors) instead of guessing from
//! who is connected to Ollama, and so Forge can step aside while the app
//! is at work.
//!
//! The line format (version 1), every field but the first four optional
//! here:
//!
//! ```text
//! {"v":1,"ts":"2026-12-08T18:42:07.512Z","start":"2026-12-08T18:41:55.100Z",
//!  "model":"devstral:24b","kind":"summary","provider":"ollama","ok":true,
//!  "error":null,"seconds":12.41,"gpu_watts":412.0,"energy_wh":1.42,
//!  "prompt_tokens":2100,"output_tokens":380,"input_chars":8400,
//!  "output_chars":1500,"items":1,"item_id":"a1","title":"…","source":"…"}
//! ```
//!
//! `ts` is when the call finished. Files are append-only; a last line
//! without its newline may be mid-write and is read next time. Unknown
//! fields are ignored. Forge only reads `*.jsonl` files in the folder.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::AiRun;

/// One app's log, from `[[ai_use.app_logs]]` in forge.toml or added in
/// the window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppLogConfig {
    /// What to call the app.
    pub name: String,
    /// The folder of `*.jsonl` files, or one file. `%VAR%`, `$VAR` and
    /// `~` are filled in.
    pub folder: String,
    /// Step aside while the log shows the app at work.
    pub step_aside: bool,
}

impl Default for AppLogConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            folder: String::new(),
            step_aside: true,
        }
    }
}

impl AppLogConfig {
    /// The app's key in AI use: `log:` and its name.
    pub fn key(&self) -> String {
        app_key(&self.name)
    }
}

pub fn app_key(name: &str) -> String {
    format!("log:{}", name.trim())
}

/// Fill in `%VAR%`, `$VAR`, `${VAR}` and a leading `~`.
pub fn expand(path: &str) -> PathBuf {
    expand_with(path, |k| std::env::var(k).ok())
}

fn expand_with(path: &str, var: impl Fn(&str) -> Option<String>) -> PathBuf {
    let mut s = path.trim().trim_matches('"').to_string();
    if let Some(rest) = s.strip_prefix('~') {
        if rest.is_empty() || rest.starts_with(['/', '\\']) {
            if let Some(home) = var("USERPROFILE").or_else(|| var("HOME")) {
                s = format!("{home}{rest}");
            }
        }
    }
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find(['%', '$']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let (name, used) = if let Some(t) = tail.strip_prefix('%') {
            match t.find('%') {
                Some(j) if j > 0 => (&t[..j], j + 2),
                _ => ("", 0),
            }
        } else if let Some(t) = tail.strip_prefix("${") {
            match t.find('}') {
                Some(j) if j > 0 => (&t[..j], j + 3),
                _ => ("", 0),
            }
        } else {
            let t = &tail[1..];
            let j = t
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(t.len());
            (&t[..j], j + 1)
        };
        match (used, var(name)) {
            (u, Some(v)) if u > 0 && !name.is_empty() => {
                out.push_str(&v);
                rest = &tail[u..];
            }
            _ => {
                out.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    PathBuf::from(out)
}

/// One model call from an app's log.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LogCall {
    pub v: Option<i64>,
    pub ts: String,
    pub start: Option<String>,
    pub host: Option<String>,
    pub kind: Option<String>,
    pub provider: Option<String>,
    pub model: String,
    pub ok: Option<bool>,
    pub error: Option<String>,
    pub seconds: Option<f64>,
    pub gpu_watts: Option<f64>,
    pub energy_wh: Option<f64>,
    pub prompt_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub input_chars: Option<i64>,
    pub output_chars: Option<i64>,
    pub items: Option<i64>,
    pub item_id: Option<String>,
    pub title: Option<String>,
    pub source: Option<String>,
}

/// Read one line; `None` for a line that isn't a call.
pub fn parse_line(line: &str) -> Option<LogCall> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let c: LogCall = serde_json::from_str(line).ok()?;
    if c.v.is_some_and(|v| v > 1) && c.ts.is_empty() {
        return None;
    }
    if c.ts.is_empty() || parse_time(&c.ts).is_none() {
        return None;
    }
    Some(c)
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// A kind of job an app logs, as words: `test_run` is "Test run".
pub fn kind_label(kind: &str) -> String {
    match kind {
        "" | "other" => "Other".into(),
        k => {
            let s = k.replace(['_', '-'], " ");
            let mut c = s.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Words that mean the GPU ran out of room.
pub fn is_out_of_memory(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    e.contains("out of memory")
        || e.contains("cuda error")
        || e.contains("oom")
        || e.contains("cudamalloc")
        || e.contains("insufficient memory")
}

impl LogCall {
    pub fn ended(&self) -> DateTime<Utc> {
        parse_time(&self.ts).unwrap_or_default()
    }

    pub fn started(&self) -> DateTime<Utc> {
        let end = self.ended();
        self.start
            .as_deref()
            .and_then(parse_time)
            .filter(|s| *s <= end)
            .or_else(|| {
                self.seconds
                    .map(|s| end - Duration::milliseconds((s.max(0.0) * 1000.0) as i64))
            })
            .unwrap_or(end)
    }

    pub fn ok(&self) -> bool {
        self.ok.unwrap_or(self.error.is_none())
    }

    /// Kept once, however often the file is read.
    pub fn ext_key(&self) -> String {
        format!(
            "applog:{}|{}|{}|{}|{}|{}",
            self.ts,
            self.start.as_deref().unwrap_or(""),
            self.host.as_deref().unwrap_or(""),
            self.model,
            self.kind.as_deref().unwrap_or(""),
            self.item_id.as_deref().unwrap_or("")
        )
    }

    /// The call as a run of the app's in AI use.
    pub fn to_run(&self, app: &str) -> AiRun {
        let kind = self.kind.clone().unwrap_or_default();
        let label = kind_label(&kind);
        let mut what = label.clone();
        if let Some(t) = self.title.as_deref().filter(|t| !t.is_empty()) {
            what = format!("{what}: {t}");
        }
        if let Some(s) = self.source.as_deref().filter(|s| !s.is_empty()) {
            what = format!("{what} ({s})");
        }
        if self.items.unwrap_or(1) > 1 {
            what = format!("{what}, {} items", self.items.unwrap_or(1));
        }
        if let Some(e) = self.error.as_deref().filter(|_| !self.ok()) {
            what = format!("{what} · {e}");
        }
        let started = self.started();
        let ended = self.ended();
        let seconds = self
            .seconds
            .unwrap_or_else(|| (ended - started).num_milliseconds() as f64 / 1000.0);
        let energy = self
            .energy_wh
            .or_else(|| self.gpu_watts.map(|w| w * seconds / 3600.0))
            .unwrap_or(0.0);
        let provider = self.provider.clone().unwrap_or_default();
        AiRun {
            id: 0,
            app: app.to_string(),
            model: self.model.clone(),
            source: match provider.as_str() {
                "ollama" => "Ollama".into(),
                "anthropic" => "Anthropic (cloud)".into(),
                "" => "Its own log".into(),
                p => p.to_string(),
            },
            started_at: started,
            ended_at: ended,
            requests: 1,
            what,
            energy_wh: energy,
            outcome: if self.ok() { "done" } else { "failed" }.into(),
            ext_key: Some(self.ext_key()),
            task_id: None,
            detail: json!({
                "kind": kind,
                "provider": provider,
                "seconds": seconds,
                "error": self.error,
                "gpu_watts": self.gpu_watts,
                "energy_known": self.energy_wh.is_some() || self.gpu_watts.is_some(),
                "prompt_tokens": self.prompt_tokens,
                "output_tokens": self.output_tokens,
                "items": self.items,
                "title": self.title,
                "source": self.source,
            }),
        }
    }
}

/// Reads new lines from a folder of logs, remembering how far it got in
/// each file.
#[derive(Debug, Default)]
pub struct LogReader {
    offsets: HashMap<PathBuf, u64>,
}

/// What one read found.
#[derive(Debug, Default)]
pub struct ReadOut {
    pub calls: Vec<LogCall>,
    /// Lines that weren't calls.
    pub skipped: usize,
    /// `*.jsonl` files in the folder.
    pub files: usize,
    /// When the newest file last changed.
    pub newest: Option<DateTime<Utc>>,
}

impl LogReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read what was added since the last read. The first read takes
    /// files changed in the last `days` days whole.
    pub fn read_new(&mut self, path: &Path, days: i64) -> anyhow::Result<ReadOut> {
        let mut out = ReadOut::default();
        let files: Vec<(PathBuf, std::fs::Metadata)> = if path.is_file() {
            vec![(path.to_path_buf(), std::fs::metadata(path)?)]
        } else {
            let mut v = Vec::new();
            for e in std::fs::read_dir(path)? {
                let e = e?;
                let p = e.path();
                let is_log = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("jsonl"));
                if !is_log {
                    continue;
                }
                if let Ok(m) = e.metadata() {
                    if m.is_file() {
                        v.push((p, m));
                    }
                }
            }
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
        out.files = files.len();
        let cutoff = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(days.max(1) as u64 * 86_400));
        for (p, m) in files {
            let modified = m.modified().ok();
            if let Some(t) = modified {
                let t: DateTime<Utc> = t.into();
                out.newest = Some(out.newest.map_or(t, |n| n.max(t)));
            }
            if let (Some(c), Some(t)) = (cutoff, modified) {
                if t < c && !self.offsets.contains_key(&p) {
                    continue;
                }
            }
            let len = m.len();
            let mut at = self.offsets.get(&p).copied().unwrap_or(0);
            if len < at {
                at = 0; // the file was started again
            }
            if len == at {
                self.offsets.insert(p, at);
                continue;
            }
            let mut f = std::fs::File::open(&p)?;
            f.seek(SeekFrom::Start(at))?;
            let mut buf = Vec::new();
            // At most 64 MB at a time; the rest next time.
            f.take(64 << 20).read_to_end(&mut buf)?;
            let Some(last_nl) = buf.iter().rposition(|b| *b == b'\n') else {
                self.offsets.insert(p, at);
                continue;
            };
            let text = String::from_utf8_lossy(&buf[..=last_nl]);
            for line in text.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                match parse_line(line) {
                    Some(c) => out.calls.push(c),
                    None => out.skipped += 1,
                }
            }
            self.offsets.insert(p, at + last_nl as u64 + 1);
        }
        // Files the app has deleted.
        self.offsets.retain(|p, _| p.exists());
        Ok(out)
    }
}

/// Apps that use Ollama that a log's calls line up with: for each app
/// key, how many calls one of its runs covered with the same model.
pub fn overlapping_callers(calls: &[AiRun], others: &[AiRun]) -> BTreeMap<String, usize> {
    let pad = Duration::seconds(5);
    let mut out = BTreeMap::new();
    for c in calls {
        let mut seen = std::collections::BTreeSet::new();
        for o in others {
            if o.app == "forge"
                || o.app == "invokeai"
                || o.app == super::tracker::UNKNOWN_GPU
                || o.app.starts_with("log:")
                || o.source != "Ollama"
            {
                continue;
            }
            let overlaps = o.started_at - pad <= c.ended_at && c.started_at <= o.ended_at + pad;
            let same_model = o.model.split(", ").any(|m| m == c.model);
            if overlaps && same_model && seen.insert(o.app.clone()) {
                *out.entry(o.app.clone()).or_default() += 1;
            }
        }
    }
    out
}

/// True when a run by another app covers one of the log's calls: the
/// same work seen twice.
pub fn covered_by(run: &AiRun, calls: &[AiRun]) -> bool {
    let pad = Duration::seconds(5);
    calls
        .iter()
        .any(|c| run.started_at - pad <= c.ended_at && c.started_at <= run.ended_at + pad)
}

/// One kind of job, model, failure or source in a log's summary.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Group {
    pub name: String,
    pub calls: usize,
    pub seconds: f64,
    pub failed: usize,
    pub wh: f64,
    /// Output tokens a second, for models.
    pub tokens_per_s: Option<f64>,
    /// The model, for failures.
    pub model: String,
    pub last: Option<DateTime<Utc>>,
}

/// What an app's log says over a range.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Summary {
    pub calls: usize,
    pub failed: usize,
    pub seconds: f64,
    pub wh: f64,
    pub items: i64,
    pub output_tokens: i64,
    pub by_kind: Vec<Group>,
    pub by_model: Vec<Group>,
    pub failures: Vec<Group>,
    pub sources: Vec<Group>,
    pub last_call: Option<DateTime<Utc>>,
}

fn secs_of(r: &AiRun) -> f64 {
    r.detail
        .get("seconds")
        .and_then(Value::as_f64)
        .unwrap_or(r.seconds() as f64)
}

/// Sum up a log's calls: by kind of job, by model with its speed,
/// failures by error, and which sources took the most time.
pub fn summarise(runs: &[&AiRun]) -> Summary {
    let mut s = Summary::default();
    let mut kinds: BTreeMap<String, Group> = BTreeMap::new();
    let mut models: BTreeMap<String, (Group, f64, i64)> = BTreeMap::new();
    let mut fails: BTreeMap<(String, String), Group> = BTreeMap::new();
    let mut sources: BTreeMap<String, Group> = BTreeMap::new();
    for r in runs {
        let d = &r.detail;
        let secs = secs_of(r);
        let failed = r.outcome == "failed";
        s.calls += 1;
        s.seconds += secs;
        s.wh += r.energy_wh;
        s.items += d.get("items").and_then(Value::as_i64).unwrap_or(1);
        let out_tokens = d.get("output_tokens").and_then(Value::as_i64);
        s.output_tokens += out_tokens.unwrap_or(0);
        s.last_call = Some(s.last_call.map_or(r.ended_at, |l| l.max(r.ended_at)));
        let add = |g: &mut Group| {
            g.calls += 1;
            g.seconds += secs;
            g.wh += r.energy_wh;
            g.failed += usize::from(failed);
            g.last = Some(g.last.map_or(r.ended_at, |l| l.max(r.ended_at)));
        };
        let kind = kind_label(d.get("kind").and_then(Value::as_str).unwrap_or(""));
        add(kinds.entry(kind.clone()).or_insert_with(|| Group {
            name: kind,
            ..Default::default()
        }));
        let m = models.entry(r.model.clone()).or_insert_with(|| {
            (
                Group {
                    name: r.model.clone(),
                    ..Default::default()
                },
                0.0,
                0,
            )
        });
        add(&mut m.0);
        if let (Some(t), false) = (out_tokens, failed) {
            if t > 0 && secs > 0.0 {
                m.1 += secs;
                m.2 += t;
            }
        }
        if failed {
            s.failed += 1;
            let err = d
                .get("error")
                .and_then(Value::as_str)
                .filter(|e| !e.is_empty())
                .unwrap_or("no reason given")
                .chars()
                .take(160)
                .collect::<String>();
            add(fails
                .entry((err.clone(), r.model.clone()))
                .or_insert_with(|| Group {
                    name: err,
                    model: r.model.clone(),
                    ..Default::default()
                }));
        }
        if let Some(src) = d
            .get("source")
            .and_then(Value::as_str)
            .filter(|x| !x.is_empty())
        {
            add(sources.entry(src.to_string()).or_insert_with(|| Group {
                name: src.to_string(),
                ..Default::default()
            }));
        }
    }
    let by_time = |v: &mut Vec<Group>| {
        v.sort_by(|a, b| {
            b.seconds
                .partial_cmp(&a.seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    };
    s.by_kind = kinds.into_values().collect();
    by_time(&mut s.by_kind);
    s.by_model = models
        .into_values()
        .map(|(mut g, secs, toks)| {
            g.tokens_per_s = (secs > 0.0).then_some(toks as f64 / secs);
            g
        })
        .collect();
    by_time(&mut s.by_model);
    s.failures = fails.into_values().collect();
    s.failures
        .sort_by(|a, b| b.calls.cmp(&a.calls).then(b.last.cmp(&a.last)));
    s.sources = sources.into_values().collect();
    by_time(&mut s.sources);
    s.sources.truncate(10);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"v":1,"ts":"2026-12-08T18:42:07.512Z","start":"2026-12-08T18:41:55.100Z","host":"PC","helper":"0.16.0","kind":"summary","provider":"ollama","model":"devstral:24b","ok":true,"error":null,"seconds":12.41,"gpu_watts":412.0,"energy_wh":1.42,"prompt_tokens":2100,"output_tokens":380,"input_chars":8400,"output_chars":1500,"items":1,"item_id":"a1","title":"A title","source":"A feed","new_field":3}"#;

    #[test]
    fn a_line_becomes_a_run() {
        let c = parse_line(LINE).unwrap();
        let r = c.to_run("log:Helper");
        assert_eq!(r.model, "devstral:24b");
        assert_eq!(r.source, "Ollama");
        assert_eq!(r.outcome, "done");
        assert_eq!(r.what, "Summary: A title (A feed)");
        assert!((r.energy_wh - 1.42).abs() < 1e-9);
        assert_eq!(r.seconds(), 12);
        assert_eq!(r.detail["output_tokens"], 380);
        assert!(r
            .ext_key
            .unwrap()
            .starts_with("applog:2026-12-08T18:42:07.512Z|"));
        assert!(parse_line("not json").is_none());
        assert!(parse_line(r#"{"v":1,"model":"x"}"#).is_none());
        let bad = parse_line(
            r#"{"ts":"2026-12-08T18:42:07Z","seconds":3,"model":"m","ok":false,"error":"CUDA error: out of memory","gpu_watts":300}"#,
        )
        .unwrap();
        let r = bad.to_run("log:x");
        assert_eq!(r.outcome, "failed");
        assert!(r.what.contains("out of memory"));
        assert_eq!(r.seconds(), 3);
        assert!((r.energy_wh - 0.25).abs() < 1e-9);
        assert!(is_out_of_memory("CUDA error: out of memory"));
    }

    #[test]
    fn paths_fill_in_variables() {
        let var = |k: &str| match k {
            "LOCALAPPDATA" => Some(r"C:\Users\u\AppData\Local".to_string()),
            "HOME" => Some("/home/u".to_string()),
            _ => None,
        };
        assert_eq!(
            expand_with(r"%LOCALAPPDATA%\App\logs", var),
            PathBuf::from(r"C:\Users\u\AppData\Local\App\logs")
        );
        assert_eq!(expand_with("~/logs", var), PathBuf::from("/home/u/logs"));
        assert_eq!(expand_with("${HOME}/a", var), PathBuf::from("/home/u/a"));
        assert_eq!(expand_with("$HOME/a", var), PathBuf::from("/home/u/a"));
        assert_eq!(expand_with("100%sure", var), PathBuf::from("100%sure"));
        assert_eq!(expand_with("%NOPE%/x", var), PathBuf::from("%NOPE%/x"));
    }

    #[test]
    fn the_reader_follows_files_and_waits_for_whole_lines() {
        let dir = std::env::temp_dir().join(format!("forge-applog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("ai-activity-2026-12-08.jsonl");
        std::fs::write(&f, format!("{LINE}\n{}", &LINE[..40])).unwrap();
        std::fs::write(dir.join("helper.log"), "not ours").unwrap();
        let mut r = LogReader::new();
        let o = r.read_new(&dir, 30).unwrap();
        assert_eq!((o.calls.len(), o.skipped, o.files), (1, 0, 1));
        // The half line is finished; a new file starts.
        let l2 = LINE.replace("18:42:07.512Z", "18:43:00.000Z");
        std::fs::write(&f, format!("{LINE}\n{l2}\n")).unwrap();
        std::fs::write(
            dir.join("ai-activity-2026-12-09.jsonl"),
            format!("{}\nbroken\n", LINE.replace("12-08", "12-09")),
        )
        .unwrap();
        let o = r.read_new(&dir, 30).unwrap();
        assert_eq!((o.calls.len(), o.skipped), (2, 1));
        assert_eq!(o.calls[0].ts, "2026-12-08T18:43:00.000Z");
        assert!(r.read_new(&dir, 30).unwrap().calls.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summary_by_kind_model_failure_and_source() {
        let mk = |kind: &str, model: &str, ok: bool, secs: f64, toks: i64, src: &str| {
            let mut c = parse_line(LINE).unwrap();
            c.kind = Some(kind.into());
            c.model = model.into();
            c.ok = Some(ok);
            c.error = (!ok).then(|| "timed out".to_string());
            c.seconds = Some(secs);
            c.output_tokens = Some(toks);
            c.source = Some(src.into());
            c.to_run("log:h")
        };
        let runs = [
            mk("summary", "a", true, 10.0, 200, "One"),
            mk("summary", "a", true, 10.0, 300, "Two"),
            mk("embed", "e", true, 2.0, 0, "One"),
            mk("ask", "a", false, 30.0, 0, "Two"),
        ];
        let refs: Vec<&AiRun> = runs.iter().collect();
        let s = summarise(&refs);
        assert_eq!((s.calls, s.failed), (4, 1));
        assert_eq!(s.by_kind[0].name, "Ask");
        let a = s.by_model.iter().find(|g| g.name == "a").unwrap();
        assert_eq!(a.calls, 3);
        assert!((a.tokens_per_s.unwrap() - 25.0).abs() < 1e-9);
        assert_eq!(s.failures[0].name, "timed out");
        assert_eq!(s.sources[0].name, "Two");
    }

    #[test]
    fn calls_line_up_with_the_program_that_made_them() {
        let call = |s: i64| AiRun {
            model: "m".into(),
            started_at: DateTime::from_timestamp(1_765_000_000 + s, 0).unwrap(),
            ended_at: DateTime::from_timestamp(1_765_000_010 + s, 0).unwrap(),
            ..Default::default()
        };
        let other = |app: &str, model: &str| AiRun {
            app: app.into(),
            model: model.into(),
            source: "Ollama".into(),
            started_at: DateTime::from_timestamp(1_765_000_000, 0).unwrap(),
            ended_at: DateTime::from_timestamp(1_765_000_100, 0).unwrap(),
            ..Default::default()
        };
        let calls = [call(0), call(30), call(500)];
        let m = overlapping_callers(
            &calls,
            &[
                other("proc:app.exe", "m"),
                other("docker:open-webui", "x"),
                other("forge", "m"),
            ],
        );
        assert_eq!(m.get("proc:app.exe"), Some(&2));
        assert_eq!(m.len(), 1);
        assert!(covered_by(&other("proc:app.exe", "m"), &calls));
    }
}
