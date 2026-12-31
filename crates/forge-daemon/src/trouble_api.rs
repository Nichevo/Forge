//! This PC › What's wrong: looking into an everyday problem, running a fix
//! the way that proves itself, the fix log, the PC report and the code
//! explainer. See `forge_core::pccare::trouble`.
//!
//! Every fix, here and on Overview, runs the same way: check again first
//! (and stop if things changed or it's already fine), note it down, run it
//! once, check again and say Fixed, Didn't change, Didn't work or Not
//! sure. A "Not sure" holds the same fix back until you press Clear, and a
//! fix still running when Forge stopped becomes "Not sure" at the next
//! start, never run again by itself. One fix runs at a time.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration as StdDuration;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::Utc;
use forge_core::pccare::trouble::repairs::{self, FixRecord, Outcome};
use forge_core::pccare::trouble::{self, killer, Diagnosis, State as EState};
use forge_core::pccare::{codes, Level};
use forge_core::store::{Device, Store};
use forge_core::Locked;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

/// The last problem looked into.
const LAST_KEY: &str = "pc_trouble_last";
/// Each problem's last state and time, for the PC picture.
const STATES_KEY: &str = "pc_trouble_states";

/// One fix at a time, here and on Overview.
static FIXING: AtomicBool = AtomicBool::new(false);

pub(crate) struct FixTurn;
impl FixTurn {
    pub(crate) fn take() -> Result<Self, ApiError> {
        if FIXING.swap(true, Ordering::SeqCst) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Another fix is running: wait for it to finish.".into(),
            ));
        }
        Ok(FixTurn)
    }
}
impl Drop for FixTurn {
    fn drop(&mut self) {
        FIXING.store(false, Ordering::SeqCst);
    }
}

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, e.to_string())
}

fn last(store: &Store) -> Option<Diagnosis> {
    store
        .get_setting(LAST_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
}

fn keep(store: &Store, d: &Diagnosis) {
    let _ = store.set_setting(LAST_KEY, &json!(d));
    let mut states: serde_json::Map<String, Value> = store
        .get_setting(STATES_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    states.insert(d.problem.clone(), json!({ "state": d.state(), "at": d.at }));
    let _ = store.set_setting(STATES_KEY, &Value::Object(states));
}

fn fix_json(f: &FixRecord) -> Value {
    json!({
        "id": f.id, "at": f.at, "source": f.source, "key": f.key, "label": f.label,
        "command": f.command, "admin": f.admin, "outcome": f.outcome, "words": f.outcome.words(),
        "note": f.note, "before": f.before, "after": f.after, "done_at": f.done_at,
        "cleared": f.cleared, "locks": f.locks(),
    })
}

/// Fixes left running when Forge stopped: "Not sure" now. Called once at
/// start.
pub(crate) fn on_start(shared: &Shared) {
    if let Ok(s) = shared.store() {
        match s.pc_fixes_interrupted() {
            Ok(n) if n > 0 => forge_core::log_err!(
                "{n} PC fix(es) were running when Forge stopped; marked Not sure, not run again"
            ),
            _ => {}
        }
    }
}

/// KillerBench and KillerMCP: found, and whether forge.toml has it.
fn killer_json(shared: &Shared) -> Value {
    let f = if cfg!(windows) {
        killer::find()
    } else {
        killer::Found::default()
    };
    json!({
        "mcp": f.mcp, "bench": f.bench,
        "added": killer::in_config(&shared.env.config.mcp_servers),
        "site": killer::SITE,
    })
}

/// The page: the problems, the PC picture's parts and their last state,
/// the last diagnosis, the fix log and KillerBench.
pub async fn page(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let states = store.get_setting(STATES_KEY)?.unwrap_or(json!({}));
    let problems: Vec<Value> = trouble::PROBLEMS
        .iter()
        .map(|p| json!({ "id": p.id, "title": p.title, "part": p.part, "last": states.get(p.id) }))
        .collect();
    let parts: Vec<Value> = trouble::PARTS
        .iter()
        .map(|(part, label, problem)| json!({ "part": part, "label": label, "problem": problem, "last": states.get(*problem) }))
        .collect();
    let fixes: Vec<Value> = store.pc_fixes(30)?.iter().map(fix_json).collect();
    let checks: Vec<Value> = trouble::probes::CHECKS
        .iter()
        .map(|c| json!({ "id": c.id, "title": c.title, "reads": c.reads, "network": c.network }))
        .collect();
    let killer = tokio::task::spawn_blocking({
        let shared = shared.clone();
        move || killer_json(&shared)
    })
    .await
    .unwrap_or(Value::Null);
    Ok(Json(json!({
        "windows": cfg!(windows),
        "problems": problems,
        "parts": parts,
        "checks": checks,
        "last": last(&store),
        "fixes": fixes,
        "repairs": repairs::REPAIRS,
        "killer": killer,
        "fixing": FIXING.load(Ordering::SeqCst),
    })))
}

#[derive(Deserialize)]
pub struct RunBody {
    /// A problem's id (the picture, a chip).
    #[serde(default)]
    problem: Option<String>,
    /// Your words.
    #[serde(default)]
    text: Option<String>,
    /// Where it came from: words, picture, chip, ctrlk.
    #[serde(default)]
    by: Option<String>,
}

/// A local model picks the problem when your words match none of them.
async fn model_pick(shared: &Shared, text: &str) -> Option<(&'static trouble::Problem, String)> {
    let cfg = shared.env.config.pick(None).ok()?;
    let backend =
        forge_core::backend::Backend::connect_with(cfg, Some(&shared.env.secrets)).ok()?;
    let model = crate::quick_api::choose(shared, &backend, None).await?;
    let list: Vec<String> = trouble::PROBLEMS
        .iter()
        .map(|p| format!("{}: {}", p.id, p.title))
        .collect();
    let prompt = format!(
        "Someone describes a problem with their Windows PC. Pick the one id below that fits best, or none.\n\n{}\n\nTheir words: \"{}\"\n\nReply with the id only, or none.",
        list.join("\n"),
        text.chars().take(300).collect::<String>()
    );
    let messages = vec![forge_core::chat::ChatMessage::user(&prompt)];
    let options = forge_core::chat::ChatOptions {
        num_ctx: Some(4096),
        temperature: Some(0.0),
        think: None,
        ..Default::default()
    };
    let reply = tokio::time::timeout(
        StdDuration::from_secs(45),
        backend.chat(&model, &messages, &[], &options, |_| {}),
    )
    .await
    .ok()?
    .ok()?;
    let answer = forge_core::variety::strip_thinking(&reply.content).to_lowercase();
    trouble::PROBLEMS
        .iter()
        .find(|p| {
            answer
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|w| w == p.id)
        })
        .map(|p| (p, model))
}

/// Look into a problem: by id, or by your words (matched, else a local
/// model picks). Runs its checks now.
pub async fn run(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<RunBody>,
) -> ApiResult {
    require_local(&device)?;
    let text = b.text.as_deref().map(str::trim).unwrap_or("").to_string();
    let by = b.by.as_deref().unwrap_or("words");
    let mut others: Vec<Value> = Vec::new();
    let (p, picked_by) = if let Some(p) = b.problem.as_deref().and_then(trouble::problem) {
        (
            p,
            match by {
                "picture" => "the PC picture".to_string(),
                "ctrlk" => "Ctrl+K".into(),
                _ => "your pick".into(),
            },
        )
    } else if text.is_empty() {
        return Err(bad("Say what's wrong, or pick a problem."));
    } else {
        let found = trouble::matching(&text);
        others = found
            .iter()
            .skip(1)
            .take(3)
            .map(|(p, _)| json!({ "id": p.id, "title": p.title }))
            .collect();
        match found.first() {
            Some((p, _)) => (*p, "your words".to_string()),
            None => match model_pick(&shared, &text).await {
                Some((p, model)) => (p, format!("{model}, from your words")),
                None => {
                    return Ok(Json(json!({
                        "matched": false,
                        "note": "Forge doesn't know that problem yet. Pick the closest one below, or ask it as a task: tasks can use these checks too.",
                    })))
                }
            },
        }
    };
    let asked = text.clone();
    let d = tokio::task::spawn_blocking(move || trouble::diagnose(p, &picked_by, &asked))
        .await
        .map_err(|e| bad(format!("the checks stopped: {e}")))?;
    let store = shared.store()?;
    keep(&store, &d);
    Ok(Json(
        json!({ "matched": true, "diagnosis": d, "others": others }),
    ))
}

#[derive(Deserialize)]
pub struct FixBody {
    key: String,
}

/// The evidence a fix acts on, from a fresh run of its check.
fn fresh(
    check: &str,
    key: &str,
    focus: &[&str],
) -> Option<Option<(EState, Option<f64>, trouble::Evidence)>> {
    let run = trouble::run_check(check, focus, Utc::now())?;
    if run.couldnt.is_some() {
        return None;
    }
    Some(
        run.evidence
            .into_iter()
            .find(|e| e.key == key)
            .map(|e| (e.state, e.value, e)),
    )
}

/// Run the fix for a piece of evidence from the last diagnosis.
pub async fn fix(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<FixBody>,
) -> ApiResult {
    require_local(&device)?;
    if !cfg!(windows) {
        return Ok(Json(
            json!({ "ok": false, "note": "Fixes are for Windows only." }),
        ));
    }
    let store = shared.store()?;
    let d = last(&store).ok_or_else(|| bad("Look into a problem first."))?;
    let (run, e) = d
        .find(&b.key)
        .ok_or_else(|| bad("That finding has gone: look into the problem again."))?;
    let r = e
        .repair
        .as_deref()
        .and_then(repairs::repair)
        .ok_or_else(|| bad("Forge has no fix for that."))?;
    if let Some(lock) = store.pc_fix_lock(&b.key)? {
        return Ok(Json(
            json!({ "ok": false, "outcome": "locked", "words": "Held back",
            "note": format!("This fix ended \"{}\" on {}. Forge won't run it again until you look at the fix log and press Clear.", lock.outcome.words(), lock.at.with_timezone(&chrono::Local).format("%-d %b %-I:%M %p")) }),
        ));
    }
    let _turn = FixTurn::take()?;
    let problem = trouble::problem(&d.problem);
    let focus: Vec<&str> = problem.map(|p| p.focus.to_vec()).unwrap_or_default();
    let (check, key) = (run.check.clone(), b.key.clone());
    // 1. Check again, right before.
    let before = {
        let (check, key, focus) = (check.clone(), key.clone(), focus.clone());
        tokio::task::spawn_blocking(move || fresh(&check, &key, &focus))
            .await
            .ok()
            .flatten()
    };
    let label = r.label;
    let finish_stopped = |note: &str| -> ApiResult {
        let id = store.add_pc_fix("trouble", &key, label, "", r.admin, &e.title)?;
        store.finish_pc_fix(id, Outcome::Stopped, note, "")?;
        Ok(Json(
            json!({ "ok": true, "outcome": "stopped", "words": Outcome::Stopped.words(), "note": note }),
        ))
    };
    let target = match before {
        None => return finish_stopped("Forge couldn't check again just before, so it didn't run the fix."),
        Some(None) => return finish_stopped("Checked again just before: that problem is gone, so nothing was run."),
        Some(Some((EState::Ok, _, _))) => return finish_stopped("Checked again just before: it already reads fine, so nothing was run."),
        Some(Some((_, _, fresh_e))) if fresh_e.repair.as_deref() != Some(r.id) || fresh_e.target != e.target => {
            return finish_stopped("Checked again just before: things changed since you looked, so nothing was run. Look into it again.")
        }
        Some(Some((_, value, fresh_e))) => (fresh_e.target.unwrap_or_default(), value, fresh_e.title),
    };
    let (target, before_value, before_title) = target;
    let command = repairs::command(r.id, &target).map_err(bad)?;
    // 2. Note it down before it runs.
    let id = store.add_pc_fix("trouble", &key, label, &command, r.admin, &before_title)?;
    // 3. Run it once.
    let ran =
        crate::pccare_api::run_ps(&format!("{command}\nexit $LASTEXITCODE"), r.admin, 300).await;
    if let Err(note) = ran {
        store.finish_pc_fix(id, Outcome::Failed, &note, "")?;
        return Ok(Json(
            json!({ "ok": false, "outcome": "failed", "words": Outcome::Failed.words(), "note": note }),
        ));
    }
    // 4. Read it back from Windows.
    tokio::time::sleep(StdDuration::from_secs(3)).await;
    let after = {
        let (check, key, focus) = (check.clone(), key.clone(), focus.clone());
        tokio::task::spawn_blocking(move || fresh(&check, &key, &focus))
            .await
            .ok()
            .flatten()
    };
    let after_words = match &after {
        None => "couldn't check".to_string(),
        Some(None) => "gone".into(),
        Some(Some((_, _, a))) => a.title.clone(),
    };
    let (outcome, note) = repairs::judge(
        r.verify,
        before_value,
        after.map(|a| a.map(|(s, v, _)| (s, v))),
    );
    store.finish_pc_fix(id, outcome, note, &after_words)?;
    // The diagnosis again, so the page shows what's true now.
    if let Some(p) = problem {
        let (picked, asked) = (d.picked_by.clone(), d.asked.clone());
        if let Ok(nd) =
            tokio::task::spawn_blocking(move || trouble::diagnose(p, &picked, &asked)).await
        {
            keep(&store, &nd);
        }
    }
    Ok(Json(
        json!({ "ok": outcome == Outcome::Fixed, "outcome": outcome, "words": outcome.words(), "note": note }),
    ))
}

#[derive(Deserialize)]
pub struct IdBody {
    id: i64,
}

/// You looked at a "Not sure" fix: it no longer holds the fix back.
pub async fn clear(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<IdBody>,
) -> ApiResult {
    require_local(&device)?;
    let ok = shared.store()?.clear_pc_fix(b.id)?;
    Ok(Json(json!({ "ok": ok })))
}

#[derive(Deserialize)]
pub struct CodeQuery {
    #[serde(default)]
    q: String,
}

/// Explain the error codes in some text.
pub async fn code(Query(q): Query<CodeQuery>) -> ApiResult {
    let text = q.q.chars().take(2000).collect::<String>();
    let list = tokio::task::spawn_blocking(move || codes::explain(&text))
        .await
        .unwrap_or_default();
    Ok(Json(json!({ "codes": list })))
}

/// Your user folder and sign-in name, replaced in a report.
fn identity() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(p) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        out.push((p, "%USERPROFILE%".into()));
    }
    for k in ["USERNAME", "USER", "COMPUTERNAME"] {
        if let Ok(n) = std::env::var(k) {
            out.push((
                n,
                if k == "COMPUTERNAME" {
                    "<this PC>"
                } else {
                    "<you>"
                }
                .into(),
            ));
        }
    }
    out
}

#[derive(Deserialize)]
pub struct OpenBody {
    /// The evidence whose link to open.
    key: String,
}

/// Open the Windows Settings page or web page a piece of evidence in the
/// last result points to. The address comes from Forge's own result, never
/// from the request.
pub async fn open(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<OpenBody>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let d = last(&store).ok_or_else(|| bad("Look into a problem first"))?;
    let Some(link) = d.find(&b.key).and_then(|(_, e)| e.link.clone()) else {
        return Err(bad("That result has nothing to open. Look into it again."));
    };
    let target = link.href;
    if target.starts_with('#') || !forge_core::pccare::may_open(&target) || !cfg!(windows) {
        return Err(bad(
            "Forge only opens Windows Settings pages and web pages, on Windows",
        ));
    }
    use forge_core::quiet::NoWindow;
    tokio::process::Command::new("explorer.exe")
        .arg(&target)
        .no_window()
        .spawn()
        .map_err(|e| bad(format!("couldn't open {target}: {e}")))?;
    Ok(Json(json!({ "ok": true })))
}

/// The PC report, as Markdown: the last diagnosis, the checkup's open
/// findings and what it couldn't read, and the fixes run in 30 days. Your
/// user folder and names are left out.
pub async fn report(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!({ "markdown": report_text(&shared)? })))
}

/// Save the PC report to Forge's data folder, under reports.
pub async fn save_report(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let text = report_text(&shared)?;
    let dir = shared.paths.data_dir.join("reports");
    std::fs::create_dir_all(&dir)
        .map_err(|e| bad(format!("couldn't make {}: {e}", dir.display())))?;
    let path = dir.join(format!(
        "pc-report-{}.md",
        chrono::Local::now().format("%Y%m%d-%H%M")
    ));
    std::fs::write(&path, text).map_err(|e| bad(format!("couldn't save the report: {e}")))?;
    Ok(Json(json!({ "ok": true, "path": path })))
}

fn report_text(shared: &Shared) -> Result<String, ApiError> {
    let store = shared.store()?;
    let d = last(&store);
    let ign: Vec<String> = store
        .get_setting("pc_ignored")?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let (findings, failed) = {
        let pc = shared.pc.locked();
        (
            pc.findings.clone(),
            pc.facts
                .as_ref()
                .map(|f| f.failed.clone())
                .unwrap_or_default(),
        )
    };
    let checkup: Vec<(String, String, String)> = findings
        .iter()
        .filter(|f| matches!(f.level, Level::Fix | Level::Look) && !ign.contains(&f.key))
        .map(|f| {
            (
                if f.level == Level::Fix {
                    "worth fixing"
                } else {
                    "worth a look"
                }
                .to_string(),
                f.title.clone(),
                f.words.clone(),
            )
        })
        .collect();
    let since = Utc::now() - chrono::Duration::days(30);
    let fixes: Vec<_> = store
        .pc_fixes(50)?
        .into_iter()
        .filter(|f| f.at >= since)
        .map(|f| (f.at, f.label, f.outcome.words().to_string(), f.note))
        .collect();
    let text = trouble::report(&trouble::ReportParts {
        version: forge_core::update::CURRENT_VERSION,
        diagnosis: d.as_ref(),
        checkup: &checkup,
        checkup_unknown: &failed,
        fixes: &fixes,
    });
    Ok(trouble::redact(&text, &identity()))
}

/// Add KillerMCP to forge.toml (a copy of the file is kept). Forge reads
/// it at its next start.
pub async fn add_killer(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    if killer::in_config(&shared.env.config.mcp_servers) {
        return Ok(Json(
            json!({ "ok": true, "note": "KillerMCP is already one of your MCP servers." }),
        ));
    }
    let found = tokio::task::spawn_blocking(killer::find)
        .await
        .unwrap_or_default();
    let exe = found
        .mcp
        .ok_or_else(|| bad("Forge can't find KillerMCP on this PC. Install it first (winget install killermcp), then press this again."))?;
    let cfg = forge_core::config::config_path().map_err(bad)?;
    let backup = killer::add(&cfg, &exe).map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(json!({
        "ok": true,
        "note": format!("Added to forge.toml{}. Restart Forge (tray › Quit, then open it) and tasks get KillerBench's checks; each call asks first.",
            backup.map(|b| format!(" (the old file is kept as {})", b.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())).unwrap_or_default()),
    })))
}
