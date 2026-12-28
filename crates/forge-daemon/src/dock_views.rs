//! Views for the side dock's card.
//!
//! When you point at Forge's button on the dock, a small card opens beside
//! it. Instead of a picture of the whole window, the card can show a view
//! made for it: a few rows of text with a value at the right (and a bar or
//! a colour), and sometimes a graph. Forge offers several, and you pick one
//! on the dock. Each view answers one question at a glance.
//!
//! Every view is one function in [`VIEWS`], so adding another is one more
//! entry. Settings › Window Dock has a switch for each (all on at first);
//! the ones switched off are left out of the file. The views use only what
//! the file's numbers and alerts already read: nothing is measured or
//! fetched for them.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use forge_core::resources::Reading;
use forge_core::store::TaskStatus;
use forge_core::Locked;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::dock::{cut, size, AiNow, Alert};
use crate::Shared;

/// The views you switched off (store setting): a list of their ids.
const OFF_KEY: &str = "dock_views_off";
/// The dock's limits.
pub(crate) const MOST_VIEWS: usize = 8;
pub(crate) const MOST_ROWS: usize = 14;
pub(crate) const NAME_CHARS: usize = 24;
pub(crate) const LABEL_CHARS: usize = 40;
pub(crate) const VALUE_CHARS: usize = 20;
/// Most graph points; the hour is cut into minutes.
const GRAPH_MINUTES: i64 = 60;

/// One view Forge offers: its id never changes, as the dock remembers your
/// pick by it.
pub(crate) struct ViewDef {
    pub id: &'static str,
    pub name: &'static str,
    /// One line for Settings about what it shows.
    pub about: &'static str,
    build: fn(&Ctx) -> Value,
}

/// The views, the best first.
pub(crate) const VIEWS: &[ViewDef] = &[
    ViewDef {
        id: "waiting",
        name: "Waiting for you",
        about: "Approvals, questions, epic plans to check, and failed tasks and slowdowns you haven't opened, with how long each has waited.",
        build: waiting,
    },
    ViewDef {
        id: "working",
        name: "Working now",
        about: "Each running task with what it is doing and for how long, the ones that stepped aside or wait for you, and how many are queued.",
        build: working,
    },
    ViewDef {
        id: "pc",
        name: "PC right now",
        about: "CPU, RAM, the graphics card, its memory and heat as bars, each with the program using the most, and who uses the graphics card for AI.",
        build: pc_now,
    },
    ViewDef {
        id: "gpu-hour",
        name: "Graphics card, last hour",
        about: "How busy the graphics card was over the last hour, how full its memory is, and who holds that memory now.",
        build: gpu_hour,
    },
];

/// A running task, as the views need it.
#[derive(Debug, Clone)]
pub(crate) struct Job {
    pub id: i64,
    pub title: String,
    pub step: Option<String>,
    pub started: DateTime<Utc>,
    /// Working time so far, leaving out time waiting for an approval.
    pub active: Duration,
    pub waiting: bool,
    /// Stepped aside for another program.
    pub paused: bool,
    /// Its time-left guess, e.g. "about 12 min left".
    pub left: Option<String>,
}

/// What the views are made from.
pub(crate) struct Ctx<'a> {
    pub now: DateTime<Utc>,
    pub tz: &'a chrono_tz::Tz,
    pub reading: Option<&'a Reading>,
    pub ai: Option<&'a AiNow>,
    pub alerts: &'a [Alert],
    pub jobs: Vec<Job>,
    pub queued: usize,
    /// GPU use over the last hour, oldest first.
    pub gpu_hour: Vec<(DateTime<Utc>, u32)>,
}

/// The views for the file, the ones switched off left out.
pub(crate) fn views(
    shared: &Shared,
    reading: Option<&Reading>,
    ai: Option<&AiNow>,
    alerts: &[Alert],
    tz: &chrono_tz::Tz,
) -> Vec<Value> {
    let store = shared.store().ok();
    let off = store.as_ref().map(off_list).unwrap_or_default();
    if VIEWS.iter().all(|v| off.iter().any(|o| o == v.id)) {
        return Vec::new();
    }
    let now = Utc::now();
    let mut jobs: Vec<Job> = shared
        .running
        .locked()
        .values()
        .map(|(t, _)| Job {
            id: t.task_id,
            title: t.title.clone(),
            step: t.step.clone(),
            started: t.started_at,
            active: t.clock.active(),
            waiting: t.waiting,
            paused: t.paused.is_some(),
            // Short, for the card's value column.
            left: t.eta().map(|e| {
                if e.over {
                    "longer than usual".to_string()
                } else {
                    e.text.replace("about ", "~")
                }
            }),
        })
        .collect();
    jobs.sort_by_key(|j| j.started);
    let queued = store
        .as_ref()
        .and_then(|s| s.tasks_with_status(TaskStatus::Queued).ok())
        .map_or(0, |l| l.len());
    let since = now - chrono::Duration::minutes(GRAPH_MINUTES);
    let gpu_hour = shared
        .readings
        .locked()
        .iter()
        .filter(|r| r.at >= since)
        .filter_map(|r| {
            crate::dock::biggest_gpu(r)
                .and_then(|g| g.util_percent)
                .map(|u| (r.at, u))
        })
        .collect();
    let ctx = Ctx {
        now,
        tz,
        reading,
        ai,
        alerts,
        jobs,
        queued,
        gpu_hour,
    };
    build(&ctx, &off)
}

/// The views that are on, made from `ctx`.
pub(crate) fn build(ctx: &Ctx, off: &[String]) -> Vec<Value> {
    VIEWS
        .iter()
        .filter(|v| !off.iter().any(|o| o == v.id))
        .take(MOST_VIEWS)
        .map(|v| {
            let mut out = (v.build)(ctx);
            out["id"] = json!(v.id);
            out["name"] = json!(cut(v.name, NAME_CHARS));
            out
        })
        .collect()
}

fn off_list(store: &forge_core::Store) -> Vec<String> {
    store
        .get_setting(OFF_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// One row: words, and a value at the right with its colour.
fn row(label: &str, value: Option<&str>, level: Option<&str>) -> Value {
    let mut r = json!({"label": cut(label, LABEL_CHARS)});
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        r["value"] = json!(cut(v, VALUE_CHARS));
        if let Some(l) = level.filter(|l| *l != "ok") {
            r["level"] = json!(l);
        }
    }
    r
}

/// A row with a bar.
fn bar(label: &str, value: &str, share: f64, level: &str) -> Value {
    let mut r = row(label, Some(value), Some(level));
    r["share"] = json!((share.clamp(0.0, 1.0) * 100.0).round() / 100.0);
    r
}

/// How long, short: `40 s`, `12 min`, `3 h`, `2 days`.
fn span(d: chrono::Duration) -> String {
    let s = d.num_seconds().max(0);
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        3600..=86_399 => format!("{} h", s / 3600),
        86_400..=172_799 => "1 day".into(),
        _ => format!("{} days", s / 86_400),
    }
}

/// At most `MOST_ROWS` rows: a long list ends in "N more".
fn fit(mut rows: Vec<Value>, more_words: &str) -> Vec<Value> {
    if rows.len() > MOST_ROWS {
        let more = rows.len() - (MOST_ROWS - 1);
        rows.truncate(MOST_ROWS - 1);
        rows.push(row(&format!("{more} {more_words}"), None, None));
    }
    rows
}

/// What waits for you, newest first, with how long it has waited: red after
/// a day, yellow after an hour. A failed task is red, a slowdown yellow.
fn waiting(ctx: &Ctx) -> Value {
    let rows: Vec<Value> = ctx
        .alerts
        .iter()
        .map(|a| {
            let age = ctx.now - a.at;
            let level = if a.id.starts_with("failed-") || age >= chrono::Duration::days(1) {
                "bad"
            } else if a.id.starts_with("slowdown-") || age >= chrono::Duration::hours(1) {
                "warn"
            } else {
                "ok"
            };
            row(&a.short, Some(&span(age)), Some(level))
        })
        .collect();
    if rows.is_empty() {
        return json!({"rows": [row("Nothing is waiting", None, None)]});
    }
    json!({"rows": fit(rows, "more waiting")})
}

/// The running tasks, the earliest first: what each is doing and for how
/// long, then how many are queued.
fn working(ctx: &Ctx) -> Value {
    // Two rows a task (its title and its step), and a row kept for the
    // queue; when they don't all fit, a row says how many more run.
    let groups: Vec<Vec<Value>> = ctx.jobs.iter().map(job_rows).collect();
    let room = MOST_ROWS - 1;
    let mut rows = Vec::new();
    for (i, g) in groups.iter().enumerate() {
        let left = groups.len() - i - 1;
        let keep = if left > 0 { 1 } else { 0 };
        if rows.len() + g.len() + keep > room {
            // The title alone, when its step doesn't fit.
            if rows.len() + 1 + keep <= room {
                rows.push(g[0].clone());
                if left == 0 {
                    break;
                }
                rows.push(row(&format!("{left} more running"), None, None));
            } else {
                rows.push(row(&format!("{} more running", left + 1), None, None));
            }
            break;
        }
        rows.extend(g.iter().cloned());
    }
    if ctx.jobs.is_empty() {
        rows.push(row("Nothing is running", None, None));
    }
    if ctx.queued > 0 {
        rows.push(row("Queued", Some(&ctx.queued.to_string()), None));
    }
    json!({"rows": rows})
}

/// A running task's rows: its title and time, then what it is doing.
fn job_rows(j: &Job) -> Vec<Value> {
    let (value, level) = if j.waiting {
        ("waiting for you".to_string(), "warn")
    } else if j.paused {
        ("stepped aside".to_string(), "warn")
    } else {
        (
            span(chrono::Duration::from_std(j.active).unwrap_or_default()),
            "ok",
        )
    };
    let mut out = vec![row(
        &format!("#{} {}", j.id, j.title),
        Some(&value),
        Some(level),
    )];
    let step = j.step.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match (step, j.left.as_deref()) {
        (Some(step), left) => out.push(row(&format!("· {step}"), left, None)),
        (None, Some(left)) => out.push(row(&format!("· {left}"), None, None)),
        (None, None) => {}
    }
    out
}

/// The PC's numbers as bars, each with who uses the most of it.
fn pc_now(ctx: &Ctx) -> Value {
    let Some(r) = ctx.reading else {
        return json!({"rows": [row("No reading yet", None, None)]});
    };
    let mut rows: Vec<Value> = crate::dock::metrics(r)
        .into_iter()
        .map(|m| {
            let label = match &m.top {
                Some(t) => format!("{} · {t}", m.label),
                None => m.label.to_string(),
            };
            match m.share {
                Some(s) => bar(&label, &m.value, s, m.level),
                None => row(&label, Some(&m.value), Some(m.level)),
            }
        })
        .collect();
    if let Some(u) = ctx.ai.and_then(|a| a.users.first()) {
        let since = u.since.with_timezone(ctx.tz).format("%H:%M").to_string();
        let value = if u.model.is_empty() {
            format!("since {since}")
        } else {
            u.model.clone()
        };
        rows.push(row(&format!("AI · {}", u.app), Some(&value), None));
    }
    json!({"rows": fit(rows, "more")})
}

/// GPU use over the last hour, a point a minute (the minute's average, a
/// gap where Forge has no reading), with the memory and who holds it now.
fn gpu_hour(ctx: &Ctx) -> Value {
    let mut rows = Vec::new();
    let gpu = ctx.reading.and_then(crate::dock::biggest_gpu);
    if let Some(g) = gpu {
        if let Some(u) = g.util_percent {
            rows.push(bar(
                "Busy now",
                &format!("{u}%"),
                f64::from(u) / 100.0,
                "ok",
            ));
        }
        if g.vram_total_mb > 0 {
            let p = g.vram_used_mb as f64 / g.vram_total_mb as f64;
            let level = if p >= 0.95 { "warn" } else { "ok" };
            rows.push(bar(
                "Memory",
                &format!(
                    "{} of {} GB",
                    crate::dock::gb(g.vram_used_mb),
                    crate::dock::gb(g.vram_total_mb)
                ),
                p,
                level,
            ));
        }
        if let Some(users) = ctx.reading.and_then(|r| r.others.gpu_users.as_ref()) {
            for a in users.vram.iter().filter(|a| a.vram_mb >= 256).take(3) {
                rows.push(row(&format!("· {}", a.name), Some(&size(a.vram_mb)), None));
            }
        }
    }
    let start = ctx.now - chrono::Duration::minutes(GRAPH_MINUTES);
    let mut sums = vec![(0u64, 0u32); GRAPH_MINUTES as usize];
    for (at, u) in &ctx.gpu_hour {
        let m = (*at - start).num_minutes();
        if (0..GRAPH_MINUTES).contains(&m) {
            let s = &mut sums[m as usize];
            s.0 += u64::from(*u);
            s.1 += 1;
        }
    }
    let have = sums.iter().filter(|s| s.1 > 0).count();
    if rows.is_empty() && have == 0 {
        return json!({"rows": [row("No graphics card reading", None, None)]});
    }
    let mut out = json!({"rows": rows});
    if have >= 3 {
        let values: Vec<Value> = sums
            .iter()
            .map(|(sum, n)| {
                if *n == 0 {
                    Value::Null
                } else {
                    json!((*sum as f64 / f64::from(*n)).round())
                }
            })
            .collect();
        out["graph"] = json!({
            "values": values,
            "from": start.with_timezone(ctx.tz).format("%H:%M").to_string(),
            "to": "now",
        });
    } else {
        out["rows"].as_array_mut().expect("rows").push(row(
            "The graph starts after a few minutes",
            None,
            None,
        ));
    }
    out
}

// ---------- Settings › Window Dock ----------

fn settings_json(store: &forge_core::Store) -> Value {
    let off = off_list(store);
    let there = crate::dock::dock_dir()
        .and_then(|d| d.parent().map(std::path::Path::is_dir))
        .unwrap_or(false);
    json!({
        "there": there,
        "views": VIEWS.iter().map(|v| json!({
            "id": v.id,
            "name": v.name,
            "about": v.about,
            "on": !off.iter().any(|o| o == v.id),
        })).collect::<Vec<_>>(),
    })
}

/// The views and which are on, and whether the dock is on this PC.
pub(crate) async fn get(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(settings_json(&shared.store()?)))
}

#[derive(Deserialize)]
pub(crate) struct Switch {
    id: String,
    on: bool,
}

/// Switch one view on or off.
pub(crate) async fn set(State(shared): State<Arc<Shared>>, Json(b): Json<Switch>) -> ApiResult {
    if !VIEWS.iter().any(|v| v.id == b.id) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "no such view".into()));
    }
    let store = shared.store()?;
    let mut off = off_list(&store);
    off.retain(|o| *o != b.id);
    if !b.on {
        off.push(b.id);
    }
    store.set_setting(OFF_KEY, &json!(off))?;
    Ok(Json(settings_json(&store)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::monitor::GpuSnapshot;
    use forge_core::resources::{GpuUser, GpuUsers, OtherApp, Others, ProcessUse};

    fn reading(now: DateTime<Utc>) -> Reading {
        let user = |name: &str, gpu_percent: f32, vram_mb: u64| GpuUser {
            name: name.into(),
            gpu_percent,
            vram_mb,
        };
        Reading {
            at: now,
            cpu_percent: 93.0,
            ram_used_mb: 40000,
            ram_total_mb: 65536,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: None,
            gpus: vec![GpuSnapshot {
                index: 0,
                name: "Card".into(),
                vram_used_mb: 20480,
                vram_total_mb: 24576,
                util_percent: Some(87),
                temperature_c: Some(70),
                power_w: Some(250.0),
            }],
            forge: ProcessUse {
                processes: 2,
                ram_mb: 300,
                cpu_percent: 2.0,
            },
            model_server: ProcessUse::default(),
            others: Others {
                top: vec![OtherApp {
                    name: "an editor with a very long program name indeed".into(),
                    cpu_percent: 40.0,
                    ram_mb: 9000,
                    ..Default::default()
                }],
                gpu_users: Some(GpuUsers {
                    gpu: vec![user("game", 80.0, 2000)],
                    vram: vec![user("Model server", 0.0, 14336), user("game", 80.0, 2000)],
                    vram_counted_mb: 16336,
                }),
                ..Default::default()
            },
        }
    }

    fn alert(id: &str, mins: i64, short: &str, now: DateTime<Utc>) -> Alert {
        Alert::new(
            id.into(),
            now - chrono::Duration::minutes(mins),
            short.into(),
            "",
        )
    }

    fn job(id: i64, title: &str, step: Option<&str>) -> Job {
        Job {
            id,
            title: title.into(),
            step: step.map(Into::into),
            started: Utc::now(),
            active: Duration::from_secs(12 * 60),
            waiting: false,
            paused: false,
            left: None,
        }
    }

    /// Check one view against the dock's limits.
    fn check_view(v: &Value) {
        let id = v["id"].as_str().expect("id");
        assert!(!id.is_empty());
        assert!(
            v["name"].as_str().unwrap().chars().count() <= NAME_CHARS,
            "{id}"
        );
        let parts = ["rows", "graph", "picture", "part"];
        assert!(
            parts.iter().any(|p| v.get(p).is_some()),
            "{id} shows nothing"
        );
        if let Some(rows) = v.get("rows") {
            let rows = rows.as_array().unwrap();
            assert!(!rows.is_empty(), "{id}: an empty view says so in a row");
            assert!(rows.len() <= MOST_ROWS, "{id}: {} rows", rows.len());
            for r in rows {
                assert!(
                    r["label"].as_str().unwrap().chars().count() <= LABEL_CHARS,
                    "{r}"
                );
                if let Some(val) = r.get("value") {
                    assert!(val.as_str().unwrap().chars().count() <= VALUE_CHARS, "{r}");
                }
                if let Some(l) = r.get("level") {
                    assert!(
                        ["ok", "warn", "bad", "up", "down"].contains(&l.as_str().unwrap()),
                        "{r}"
                    );
                }
                if let Some(s) = r.get("share") {
                    let s = s.as_f64().unwrap();
                    assert!((0.0..=1.0).contains(&s), "{r}");
                }
            }
        }
        if let Some(g) = v.get("graph") {
            let n = g["values"].as_array().unwrap().len();
            assert!((3..=200).contains(&n), "{id}: {n} points");
            assert!(g["values"]
                .as_array()
                .unwrap()
                .iter()
                .all(|x| x.is_null() || x.is_number()));
        }
    }

    #[test]
    fn the_file_read_back_keeps_to_the_docks_limits() {
        let now = Utc::now();
        let r = reading(now);
        let long = "A task whose title is far too long to fit on one line of the card";
        let alerts: Vec<Alert> = (0..20)
            .map(|i| {
                alert(
                    &format!("waiting-{i}"),
                    i * 90,
                    &format!("Answer: {long}"),
                    now,
                )
            })
            .collect();
        let ai = AiNow {
            users: vec![crate::dock::AiUser {
                app: "Forge".into(),
                model: "a-model-with-a-really-long-name:35b-q4".into(),
                since: now,
            }],
            paused: Vec::new(),
        };
        let ctx = Ctx {
            now,
            tz: &chrono_tz::UTC,
            reading: Some(&r),
            ai: Some(&ai),
            alerts: &alerts,
            jobs: (1..12).map(|i| job(i, long, Some(long))).collect(),
            queued: 5,
            gpu_hour: (0..1200)
                .map(|i| (now - chrono::Duration::seconds(i * 3), 50))
                .collect(),
        };
        let views = build(&ctx, &[]);
        assert_eq!(views.len(), VIEWS.len());
        let feed = json!({"app": "Forge", "profile": "C:\\made\\up", "views": views});

        let dir = std::env::temp_dir().join(format!("forge-dock-views-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let feeds = dir.join("feeds");
        assert!(crate::dock::write_feed(&feeds, &feed));
        let bytes = std::fs::read(feeds.join("forge.json")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(bytes.len() < 100 * 1024, "{} bytes", bytes.len());
        let back: Value = serde_json::from_slice(&bytes).unwrap();

        let views = back["views"].as_array().unwrap();
        assert!(views.len() <= MOST_VIEWS);
        let ids: std::collections::HashSet<&str> =
            views.iter().filter_map(|v| v["id"].as_str()).collect();
        assert_eq!(ids.len(), views.len(), "ids are unique");
        for v in views {
            check_view(v);
        }
        // The best one first.
        assert_eq!(views[0]["id"], "waiting");
        let waiting = views[0]["rows"].as_array().unwrap();
        assert_eq!(waiting.len(), MOST_ROWS);
        assert_eq!(waiting[MOST_ROWS - 1]["label"], "7 more waiting");
        assert_eq!(waiting[0]["value"], "0 s");
        assert_eq!(waiting[2]["level"], "warn", "three hours");
        let working = views[1]["rows"].as_array().unwrap();
        assert_eq!(working.last().unwrap()["label"], "Queued");
        assert_eq!(working.last().unwrap()["value"], "5");
        let gpu = &views[3];
        assert_eq!(gpu["graph"]["values"].as_array().unwrap().len(), 60);
        assert_eq!(gpu["graph"]["to"], "now");
    }

    #[test]
    fn the_views_match_what_forge_shows() {
        let now = Utc::now();
        let r = reading(now);
        let alerts = vec![
            alert("approval-1", 5, "Approve: Tidy the notes", now),
            alert("failed-2", 10, "Failed: Fetch the news", now),
            alert("waiting-3", 60 * 30, "Answer: Pick a name", now),
        ];
        let mut stepped = job(8, "Write the report", None);
        stepped.paused = true;
        let ctx = Ctx {
            now,
            tz: &chrono_tz::UTC,
            reading: Some(&r),
            ai: None,
            alerts: &alerts,
            jobs: vec![job(7, "Sort the photos", Some("Reading a folder")), stepped],
            queued: 0,
            gpu_hour: Vec::new(),
        };
        let views = build(&ctx, &[]);
        let rows = |i: usize| views[i]["rows"].as_array().unwrap().clone();

        let w = rows(0);
        assert_eq!(w[0]["label"], "Approve: Tidy the notes");
        assert_eq!(w[0]["value"], "5 min");
        assert!(w[0].get("level").is_none());
        assert_eq!(w[1]["level"], "bad", "a failed task is red");
        assert_eq!(w[2]["value"], "1 day");
        assert_eq!(w[2]["level"], "bad", "red after a day");

        let j = rows(1);
        assert_eq!(j[0]["label"], "#7 Sort the photos");
        assert_eq!(j[0]["value"], "12 min");
        assert_eq!(j[1]["label"], "· Reading a folder");
        assert_eq!(j[2]["value"], "stepped aside");
        assert_eq!(j[2]["level"], "warn");
        assert_eq!(j.len(), 3, "no queue row with nothing queued");

        let pc = rows(2);
        assert_eq!(pc[0]["label"], "CPU · an editor with a very long progra…");
        assert_eq!(pc[0]["value"], "93%");
        assert_eq!(pc[0]["share"], 0.93);
        assert_eq!(pc[0]["level"], "warn", "the same colours as the numbers");
        assert_eq!(pc[2]["label"], "GPU · game 80%");
        assert_eq!(pc[3]["label"], "VRAM · Model server 14 GB");
        assert!(pc[4].get("share").is_none(), "heat has no bar");

        let g = &views[3];
        let gr = g["rows"].as_array().unwrap();
        assert_eq!(gr[0]["value"], "87%");
        assert_eq!(gr[1]["value"], "20 of 24 GB");
        assert_eq!(gr[2]["label"], "· Model server");
        assert!(g.get("graph").is_none(), "no history yet");
        assert_eq!(
            gr.last().unwrap()["label"],
            "The graph starts after a few minutes"
        );
    }

    #[test]
    fn an_empty_view_says_so_and_switched_off_views_go() {
        let ctx = Ctx {
            now: Utc::now(),
            tz: &chrono_tz::UTC,
            reading: None,
            ai: None,
            alerts: &[],
            jobs: Vec::new(),
            queued: 2,
            gpu_hour: Vec::new(),
        };
        let views = build(&ctx, &["pc".to_string()]);
        let ids: Vec<&str> = views.iter().filter_map(|v| v["id"].as_str()).collect();
        assert_eq!(ids, ["waiting", "working", "gpu-hour"]);
        assert_eq!(views[0]["rows"][0]["label"], "Nothing is waiting");
        assert_eq!(views[1]["rows"][0]["label"], "Nothing is running");
        assert_eq!(views[1]["rows"][1]["value"], "2");
        assert_eq!(views[2]["rows"][0]["label"], "No graphics card reading");
        for v in &views {
            check_view(v);
        }
    }

    #[test]
    fn the_switches_are_kept() {
        let shared = crate::moments_api::tests::shared("dock-views", "");
        let store = shared.store().unwrap();
        let all_on = settings_json(&store);
        assert!(all_on["views"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["on"] == true));
        store.set_setting(OFF_KEY, &json!(["working"])).unwrap();
        let s = settings_json(&store);
        let working = s["views"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "working")
            .unwrap();
        assert_eq!(working["on"], false);
        for v in VIEWS {
            assert!(v.name.chars().count() <= NAME_CHARS, "{}", v.id);
        }
    }
}
