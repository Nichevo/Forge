//! This PC > AI use: every AI model run on this PC by any app, with time,
//! power and cost, the problems that came with them and what they had in
//! common, and the apps Forge has found using models.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, TimeZone, Utc};
use forge_core::ai_use::{self, AiRun};

use super::*;

#[derive(Deserialize)]
pub struct AiUseRange {
    /// today, 7d or 30d.
    #[serde(default = "today")]
    range: String,
}

fn today() -> String {
    "today".into()
}

fn since_for(shared: &Shared, range: &str) -> DateTime<Utc> {
    let now = Utc::now();
    match range {
        "7d" => now - Duration::days(7),
        "30d" => now - Duration::days(30),
        _ => {
            let tz = forge_core::everyday::local_zone(shared.env.config.timezone.as_deref());
            let local = now
                .with_timezone(&tz)
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap_or_default();
            tz.from_local_datetime(&local)
                .earliest()
                .map(|t| t.with_timezone(&Utc))
                .unwrap_or(now - Duration::days(1))
        }
    }
}

/// Every run from `since`: Forge's own on this PC's backends, other apps'
/// kept runs, and the ones going on now.
pub(crate) fn all_runs(shared: &Shared, since: DateTime<Utc>) -> anyhow::Result<Vec<AiRun>> {
    let store = shared.store()?;
    let local: BTreeSet<&str> = shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.is_local())
        .map(|b| b.name.as_str())
        .collect();
    let mut runs: Vec<AiRun> = store
        .forge_ai_runs_since(since)?
        .into_iter()
        .filter(|r| r.source.is_empty() || local.contains(r.source.as_str()))
        .collect();
    runs.extend(store.ai_runs_since(since)?);
    // A program going now that is an app with its own log: the log has
    // its calls already.
    let now = shared.ai_now.locked();
    runs.extend(
        now.runs
            .iter()
            .filter(|r| {
                now.log_links
                    .get(&r.app)
                    .is_none_or(|log| !now.log_busy.iter().any(|(b, _)| &b.app == log))
            })
            .cloned(),
    );
    drop(now);
    // Work apps report in their gpu-state.json that Ollama can't see.
    runs.extend(
        shared
            .pausing
            .locked()
            .own_runs
            .values()
            .filter(|r| r.ended_at >= since)
            .cloned(),
    );
    runs.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    Ok(runs)
}

/// The window's AI use page.
pub async fn ai_use(State(shared): State<Arc<Shared>>, Query(q): Query<AiUseRange>) -> ApiResult {
    let since = since_for(&shared, &q.range);
    let store = shared.store()?;
    let names = store.caller_names()?;
    let costs = forge_core::costs::effective(&store, &shared.env.config.costs)?;
    let rate = costs.electricity_per_kwh;
    let runs = all_runs(&shared, since)?;
    let name = |k: &str| ai_use::app_name(k, &names);
    let cost = |wh: f64| wh / 1000.0 * rate;

    // By app.
    let mut by_app: BTreeMap<String, Vec<&AiRun>> = BTreeMap::new();
    for r in &runs {
        by_app.entry(r.app.clone()).or_default().push(r);
    }
    let mut apps: Vec<Value> = by_app
        .iter()
        .map(|(k, list)| {
            let owned: Vec<AiRun> = list.iter().map(|r| (*r).clone()).collect();
            let wh: f64 = list.iter().map(|r| r.energy_wh).sum();
            let n = name(k);
            json!({
                "key": k, "name": n, "color": ai_use::app_color(k, &n),
                "seconds": ai_use::busy_seconds(&owned),
                "runs": list.len(),
                "requests": list.iter().map(|r| r.requests).sum::<i64>(),
                "failed": list.iter().filter(|r| r.outcome == "failed").count(),
                "wh": wh, "cost": cost(wh),
            })
        })
        .collect();
    apps.sort_by(|a, b| b["seconds"].as_i64().cmp(&a["seconds"].as_i64()));

    // By model.
    let mut by_model: BTreeMap<String, (i64, f64, BTreeMap<String, i64>)> = BTreeMap::new();
    for r in &runs {
        let ms: Vec<&str> = r.model.split(", ").filter(|m| !m.is_empty()).collect();
        let share = 1.0 / ms.len().max(1) as f64;
        for m in ms {
            let e = by_model.entry(m.to_string()).or_default();
            e.0 += r.seconds();
            e.1 += r.energy_wh * share;
            *e.2.entry(name(&r.app)).or_default() += r.seconds();
        }
    }
    let mut models: Vec<Value> = by_model
        .into_iter()
        .map(|(m, (secs, wh, used))| {
            let mut used: Vec<(String, i64)> = used.into_iter().collect();
            used.sort_by_key(|u| std::cmp::Reverse(u.1));
            json!({"model": m, "seconds": secs, "wh": wh, "cost": cost(wh), "used_by": used})
        })
        .collect();
    models.sort_by(|a, b| b["seconds"].as_i64().cmp(&a["seconds"].as_i64()));

    // Problems, with what to try and what was running then.
    let events = store.ai_events_since(since)?;
    let minutes = store.usage_minutes(since)?;
    let patterns = ai_use::patterns(&events, &runs, &minutes, &names);
    let ev: Vec<Value> = events
        .iter()
        .take(200)
        .map(|e| {
            let then: Vec<String> = match e.context.get("running").and_then(Value::as_array) {
                Some(a) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                None => ai_use::running_at(&runs, e.at)
                    .into_iter()
                    .map(|r| if r.model.is_empty() { name(&r.app) } else { format!("{} on {}", name(&r.app), r.model) })
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            };
            json!({
                "id": e.id, "at": e.at, "kind": e.kind, "words": ai_use::kind_words(&e.kind),
                "serious": ai_use::is_serious(&e.kind), "source": e.source, "summary": e.summary,
                "detail": e.detail, "context": e.context, "running_then": then, "tips": ai_use::tips(&e.kind),
            })
        })
        .collect();
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &events {
        *kinds.entry(ai_use::kind_words(&e.kind)).or_default() += 1;
    }

    // Apps found using models, with their usual times over 30 days.
    let tz = forge_core::everyday::local_zone(shared.env.config.timezone.as_deref());
    let month = store.ai_runs_since(Utc::now() - Duration::days(30))?;
    let mut found: Vec<Value> = store
        .callers()?
        .into_iter()
        .map(|c| {
            let mine: Vec<&AiRun> = month.iter().filter(|r| r.app == c.key).collect();
            let starts: Vec<DateTime<Utc>> = mine.iter().map(|r| r.started_at).collect();
            let models: BTreeSet<&str> = mine
                .iter()
                .flat_map(|r| r.model.split(", "))
                .filter(|m| !m.is_empty())
                .collect();
            let n = name(&c.key);
            json!({
                "key": c.key, "name": n, "own_name": c.name, "color": ai_use::app_color(&c.key, &n),
                "hint": c.hint, "first_seen": c.first_seen, "last_seen": c.last_seen,
                "runs_30d": mine.len(), "models": models, "usual": ai_use::usual_time(&starts, tz),
            })
        })
        .collect();
    found.sort_by(|a, b| b["last_seen"].as_str().cmp(&a["last_seen"].as_str()));
    let now = shared.ai_now.locked().clone();
    let containers: Vec<Value> = now
        .containers
        .iter()
        .filter(|c| c.uses_gpu || c.calls_ollama || ai_use::sources::friendly_name(&c.name).is_some())
        .map(|c| json!({"name": c.name, "image": c.image, "status": c.status, "uses_gpu": c.uses_gpu, "calls_ollama": c.calls_ollama, "ports": c.ports}))
        .collect();
    let vram_programs: Vec<Value> = shared
        .reading()
        .map(|r| {
            r.others
                .top
                .iter()
                .filter(|a| a.vram_mb.unwrap_or(0) >= 300)
                .map(|a| json!({"name": a.name, "vram_mb": a.vram_mb}))
                .collect()
        })
        .unwrap_or_default();
    let mut sources = vec![
        json!({"name": "forge", "ok": true, "note": "Forge's own runs: every task, with its model, tokens and GPU power"}),
    ];
    sources.extend(now.sources.values().map(|s| json!(s)));
    if shared.env.config.ai_use.off {
        sources = vec![
            json!({"name": "off", "ok": false, "note": "Looking at other apps is turned off ([ai_use] off = true)"}),
        ];
    }

    let app_logs = app_logs_section(&shared, &runs, &names, rate);

    let total_wh: f64 = runs.iter().map(|r| r.energy_wh).sum();
    let list: Vec<Value> = runs
        .iter()
        .take(1000)
        .map(|r| {
            let n = name(&r.app);
            json!({
                "app": r.app, "name": n, "color": ai_use::app_color(&r.app, &n), "model": r.model, "source": r.source,
                "started_at": r.started_at, "ended_at": r.ended_at, "seconds": r.seconds(), "requests": r.requests,
                "what": r.what, "wh": r.energy_wh, "cost": cost(r.energy_wh), "outcome": r.outcome, "task_id": r.task_id,
            })
        })
        .collect();
    Ok(Json(json!({
        "range": q.range,
        "since": since,
        "until": Utc::now(),
        "currency": costs.currency,
        "rate": rate,
        "total": {
            "seconds": ai_use::busy_seconds(&runs),
            "wh": total_wh,
            "cost": cost(total_wh),
            "runs": runs.len(),
            "apps": by_app.len(),
            "problems": events.len(),
            "problem_kinds": kinds,
        },
        "apps": apps,
        "models": models,
        "runs": list,
        "events": ev,
        "patterns": patterns,
        "found": found,
        "containers": containers,
        "vram_programs": vram_programs,
        "sources": sources,
        "app_logs": app_logs,
        "pause": super::pause_apps::pause_section(&shared),
    })))
}

/// Each app that keeps its own AI activity log: where it is, how the
/// last read went, and what its calls in the range add up to.
fn app_logs_section(
    shared: &Shared,
    runs: &[AiRun],
    names: &BTreeMap<String, String>,
    rate: f64,
) -> Vec<Value> {
    let now = shared.ai_now.locked().clone();
    crate::worker::app_logs(shared)
        .into_iter()
        .map(|(cfg, from_window)| {
            let key = cfg.key();
            let mine: Vec<&AiRun> = runs.iter().filter(|r| r.app == key).collect();
            let sum = ai_use::applog::summarise(&mine);
            let src = now.sources.get(&format!("applog:{}", cfg.name.trim()));
            let n = ai_use::app_name(&key, names);
            let linked: Vec<String> = now
                .log_links
                .iter()
                .filter(|(_, l)| **l == key)
                .map(|(c, _)| c.strip_prefix("proc:").unwrap_or(c).to_string())
                .collect();
            json!({
                "key": key, "name": n, "color": ai_use::app_color(&key, &n),
                "folder": cfg.folder, "path": ai_use::applog::expand(&cfg.folder),
                "step_aside": cfg.step_aside, "from_window": from_window,
                "ok": src.map(|s| s.ok), "note": src.map(|s| s.note.clone()),
                "busy": now.log_busy.iter().any(|(r, _)| r.app == key),
                "linked": linked,
                "cost": sum.wh / 1000.0 * rate,
                "summary": sum,
            })
        })
        .collect()
}

#[derive(Deserialize)]
pub struct AppLogBody {
    name: String,
    #[serde(default)]
    folder: String,
    #[serde(default = "yes")]
    step_aside: bool,
}

fn yes() -> bool {
    true
}

fn window_logs(
    store: &forge_core::store::Store,
) -> anyhow::Result<Vec<ai_use::applog::AppLogConfig>> {
    Ok(store
        .get_setting(crate::worker::APP_LOGS_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Add an app's AI activity log, or change one added here.
pub async fn ai_use_log_add(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<AppLogBody>,
) -> ApiResult {
    let name = b.name.trim().to_string();
    let folder = b.folder.trim().trim_matches('"').to_string();
    if name.is_empty() || folder.is_empty() {
        return Err(anyhow::anyhow!("Give the app a name and the folder its AI log is in").into());
    }
    if shared
        .env
        .config
        .ai_use
        .app_logs
        .iter()
        .any(|l| l.key() == ai_use::applog::app_key(&name))
    {
        return Err(anyhow::anyhow!(
            "{name} is set in forge.toml under [[ai_use.app_logs]]: change it there"
        )
        .into());
    }
    let store = shared.store()?;
    let mut list = window_logs(&store)?;
    list.retain(|l| l.key() != ai_use::applog::app_key(&name));
    let cfg = ai_use::applog::AppLogConfig {
        name,
        folder,
        step_aside: b.step_aside,
    };
    let path = ai_use::applog::expand(&cfg.folder);
    list.push(cfg);
    store.set_setting(crate::worker::APP_LOGS_KEY, &json!(list))?;
    shared.ai_now.locked().reload_logs = true;
    Ok(Json(json!({
        "ok": true,
        "path": path,
        "found": path.exists(),
        "note": if path.exists() {
            "Forge reads it within 10 seconds.".to_string()
        } else {
            format!("{} isn't there yet. Forge keeps looking, so if the app makes it at its first AI call, that's fine.", path.display())
        },
    })))
}

/// Stop reading an app log added here. Its calls already kept stay.
pub async fn ai_use_log_remove(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<AppLogBody>,
) -> ApiResult {
    let store = shared.store()?;
    let mut list = window_logs(&store)?;
    let key = ai_use::applog::app_key(&b.name);
    let before = list.len();
    list.retain(|l| l.key() != key);
    if list.len() == before {
        return Err(
            anyhow::anyhow!("No app log named {} was added in the window", b.name.trim()).into(),
        );
    }
    store.set_setting(crate::worker::APP_LOGS_KEY, &json!(list))?;
    shared.ai_now.locked().reload_logs = true;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct NameApp {
    key: String,
    name: String,
}

/// Give an app your own name, such as "Newsletter" for `python main.py`.
pub async fn ai_use_name(State(shared): State<Arc<Shared>>, Json(b): Json<NameApp>) -> ApiResult {
    if b.key.trim().is_empty() {
        return Err(anyhow::anyhow!("Say which app to name").into());
    }
    shared.store()?.name_caller(b.key.trim(), &b.name)?;
    Ok(Json(json!({"ok": true})))
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Every run in the range as CSV, for a spreadsheet.
pub async fn ai_use_csv(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<AiUseRange>,
) -> Result<Response, ApiError> {
    let since = since_for(&shared, &q.range);
    let store = shared.store()?;
    let names = store.caller_names()?;
    let rate = forge_core::costs::effective(&store, &shared.env.config.costs)?.electricity_per_kwh;
    let mut out =
        String::from("started,ended,app,model,where,seconds,requests,what,wh,cost,outcome\n");
    for r in all_runs(&shared, since)? {
        out.push_str(
            &[
                r.started_at.to_rfc3339(),
                r.ended_at.to_rfc3339(),
                csv_field(&ai_use::app_name(&r.app, &names)),
                csv_field(&r.model),
                csv_field(&r.source),
                r.seconds().to_string(),
                r.requests.to_string(),
                csv_field(&r.what),
                format!("{:.2}", r.energy_wh),
                format!("{:.4}", r.energy_wh / 1000.0 * rate),
                r.outcome.clone(),
            ]
            .join(","),
        );
        out.push('\n');
    }
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"ai-use-{}.csv\"", q.range),
        )
        .body(Body::from(out))
        .map_err(anyhow::Error::from)?)
}
