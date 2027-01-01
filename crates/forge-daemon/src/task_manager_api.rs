//! Every program on this PC for This PC › Live use and the quick window:
//! the list with what stands out, one program in detail, ending one, what
//! was busy at a moment, the drives, and what starts with Windows.
//! See `forge_core::programs`, `drives_now` and `startup`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::{DateTime, Duration, Utc};
use forge_core::programs::{self, end, network, usual};
use forge_core::store::Device;
use forge_core::{drives_now, startup, Locked};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, e.to_string())
}

/// Received and sent, added up, for each program.
fn net_by_key(list: &[network::AppNet]) -> HashMap<&str, u64> {
    list.iter()
        .map(|a| (a.key.as_str(), a.down + a.up))
        .collect()
}

fn net_state(shared: &Shared) -> (Option<network::Use>, Option<String>) {
    match shared.program_net.locked().clone() {
        Some(Ok(u)) => (Some(u), None),
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    }
}

/// Every program now, busiest first, each with its graph, usual range and
/// marks.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let (net, net_error) = net_state(&shared);
    let today = net.as_ref().map(|u| net_by_key(&u.today));
    let month = net.as_ref().map(|u| net_by_key(&u.month));
    let t = shared.programs.locked();
    let apps: Vec<Value> = t
        .apps
        .iter()
        .map(|a| {
            let mut v = json!(a);
            v["marks"] = json!(t.marks(a));
            v["graph"] = json!(t.graph(&a.key));
            v["usual"] = json!(t.usual.get(&a.key).filter(|u| u.known()));
            let sum = |m: &Option<HashMap<&str, u64>>| {
                m.as_ref()
                    .map(|m| m.get(a.key.as_str()).copied().unwrap_or(0))
            };
            v["net_today"] = json!(sum(&today));
            v["net_month"] = json!(sum(&month));
            v
        })
        .collect();
    Ok(Json(json!({
        "at": t.at,
        "apps": apps,
        "processes": t.procs.len(),
        "days_watched": t.days_watched(Utc::now()),
        "min_days": usual::MIN_DAYS,
        "net_at": net.map(|u| u.at),
        "net_error": net_error,
    })))
}

#[derive(Deserialize)]
pub struct AppQuery {
    app: String,
}

/// One program in detail: its processes and what started each, its usual
/// range, the last day by the hour and its network use.
pub async fn detail(State(shared): State<Arc<Shared>>, Query(q): Query<AppQuery>) -> ApiResult {
    let now = Utc::now();
    let hours = shared
        .store()?
        .program_hours(Some(&q.app), now - Duration::hours(23))?
        .remove(&q.app)
        .unwrap_or_default();
    // One slot an hour, so a time it wasn't running shows as a gap.
    let this_hour = now.timestamp().div_euclid(3600);
    let mut slots: Vec<Value> = vec![Value::Null; 24];
    for (at, s) in &hours {
        let back = this_hour - at.timestamp().div_euclid(3600);
        if let Some(slot) = usize::try_from(23 - back)
            .ok()
            .and_then(|i| slots.get_mut(i))
        {
            *slot = json!({"avg": s.avg(), "max": s.max});
        }
    }
    let (net, _) = net_state(&shared);
    let find = |list: &[network::AppNet]| list.iter().find(|a| a.key == q.app).cloned();
    let t = shared.programs.locked();
    let by_pid: HashMap<u32, &programs::Proc> = t.procs.iter().map(|p| (p.pid, p)).collect();
    let mut processes: Vec<(&programs::Proc, Value)> = t
        .procs
        .iter()
        .filter(|p| programs::key_of(p) == q.app)
        .map(|p| {
            let line: Vec<Value> = programs::parents(p, &by_pid)
                .iter()
                .map(|x| json!({"pid": x.pid, "name": x.name}))
                .collect();
            let started = DateTime::<Utc>::from_timestamp(p.started as i64, 0);
            let mut v = json!(p);
            v["parents"] = json!(line);
            v["started_at"] = json!(started);
            (p, v)
        })
        .collect();
    processes.sort_by(|(a, _), (b, _)| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then(b.ram_mb.cmp(&a.ram_mb))
    });
    let more = processes.len().saturating_sub(40);
    processes.truncate(40);
    Ok(Json(json!({
        "app": t.apps.iter().find(|a| a.key == q.app),
        "processes": processes.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
        "more_processes": more,
        "usual": t.usual.get(&q.app),
        "usual_known": t.usual.get(&q.app).is_some_and(usual::Usual::known),
        "hours": slots,
        "net_today": net.as_ref().and_then(|u| find(&u.today)),
        "net_month": net.as_ref().and_then(|u| find(&u.month)),
    })))
}

#[derive(Deserialize)]
pub struct EndBody {
    app: String,
    /// Only this process of it, by id and start time.
    #[serde(default)]
    process: Option<(u32, u64)>,
    /// And everything it started.
    #[serde(default)]
    tree: bool,
    #[serde(default)]
    force: bool,
}

/// End a program, or one process of it. Main PC only.
pub async fn end_program(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<EndBody>,
) -> ApiResult {
    require_local(&device)?;
    let all = shared.programs.locked().procs.clone();
    let (mut pick, mut name) = {
        let t = shared.programs.locked();
        let pick: Vec<programs::Proc> = all
            .iter()
            .filter(|p| programs::key_of(p) == b.app)
            .cloned()
            .collect();
        let name = t.apps.iter().find(|a| a.key == b.app).map_or_else(
            || b.app.clone(),
            |a| a.title.clone().unwrap_or(a.name.clone()),
        );
        (pick, name)
    };
    if let Some(one) = b.process {
        pick = end::still_there(&[one], &pick);
        name = format!("{name} (process {})", one.0);
    }
    let (tree, force) = (b.tree, b.force);
    let shown = name.clone();
    let r = tokio::task::spawn_blocking(move || {
        end::end(&name, &pick, &all, tree, force, &mut end::ThisPc)
    })
    .await
    .map_err(|e| anyhow::anyhow!("ending it failed: {e}"))?
    .map_err(|e| ApiError(StatusCode::CONFLICT, e))?;
    forge_core::log_err!(
        "End pressed for {shown}{}{}: {}",
        if tree { ", with all it started" } else { "" },
        if force { ", by force" } else { "" },
        r.words
    );
    Ok(Json(json!(r)))
}

#[derive(Deserialize)]
pub struct AtQuery {
    at: DateTime<Utc>,
    /// Look this many minutes either side for a kept minute.
    #[serde(default)]
    within: Option<i64>,
}

/// The busiest programs at a moment of the last 30 days.
pub async fn busy_at(State(shared): State<Arc<Shared>>, Query(q): Query<AtQuery>) -> ApiResult {
    let store = shared.store()?;
    let within = Duration::minutes(q.within.unwrap_or(2).clamp(1, 720));
    let Some((at, top)) = store.busy_at(q.at, within)? else {
        return Ok(Json(json!({"at": null, "top": []})));
    };
    let names = store.program_names()?;
    let top: Vec<Value> = top
        .into_iter()
        .map(|b| {
            let mut v = json!(b);
            v["name"] = json!(names.get(&b.app).unwrap_or(&b.app));
            v
        })
        .collect();
    Ok(Json(json!({"at": at, "top": top})))
}

/// Each drive now. Listing them can wait on a sleeping disk, so it runs
/// off the async threads.
pub async fn drives() -> ApiResult {
    let drives = tokio::time::timeout(
        StdDuration::from_secs(5),
        tokio::task::spawn_blocking(drives_now::all),
    )
    .await
    .map_err(|_| bad("The drives took too long to answer; one may be asleep or unplugged."))?
    .map_err(|e| anyhow::anyhow!("reading the drives failed: {e}"))?;
    Ok(Json(json!({"drives": drives})))
}

/// What starts with Windows, each with its switch and what it uses now.
pub async fn startup_list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let items = match tokio::task::spawn_blocking(startup::list).await {
        Ok(Ok(l)) => l,
        Ok(Err(e)) => return Ok(Json(json!({"items": [], "note": e.to_string()}))),
        Err(e) => return Err(anyhow::anyhow!("reading the start-up list failed: {e}").into()),
    };
    let t = shared.programs.locked();
    let items: Vec<Value> = items
        .iter()
        .map(|i| {
            let file = i
                .program
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or("")
                .to_lowercase();
            let key = file.trim_end_matches(".exe");
            let app = t.apps.iter().find(|a| !key.is_empty() && a.key == key);
            let mut v = json!(i);
            v["now"] =
                json!(app.map(|a| json!({"cpu_percent": a.cpu_percent, "ram_mb": a.ram_mb})));
            v["usual_ram_mb"] = json!(t
                .usual
                .get(key)
                .filter(|u| u.hours >= 3)
                .map(|u| u.high.ram_mb));
            v
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

#[derive(Deserialize)]
pub struct SwitchBody {
    place: startup::Place,
    id: String,
    on: bool,
}

/// Switch something that starts with Windows on or off. Main PC only; one
/// that starts for everyone asks for an administrator's OK.
pub async fn startup_switch(
    Extension(device): Extension<Device>,
    Json(b): Json<SwitchBody>,
) -> ApiResult {
    require_local(&device)?;
    let find = |b: &SwitchBody| -> anyhow::Result<startup::Item> {
        startup::list()?
            .into_iter()
            .find(|i| i.place == b.place && i.id == b.id)
            .ok_or_else(|| {
                anyhow::anyhow!("It is not in the start-up list any more; refresh the page.")
            })
    };
    // Only what is really in the list can be switched.
    let item = find(&b).map_err(bad)?;
    if item.for_everyone {
        let script = startup::switch_script(&item, b.on)?;
        crate::pccare_api::run_ps(&script, true, 120)
            .await
            .map_err(bad)?;
    } else {
        startup::switch(&item, b.on)?;
    }
    let now = find(&b).map_err(bad)?;
    if now.on != b.on {
        return Err(bad(format!(
            "Windows took the change, but {} still reads as {}.",
            now.name,
            if now.on { "on" } else { "off" }
        )));
    }
    Ok(Json(json!({"item": now})))
}
