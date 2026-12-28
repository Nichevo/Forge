//! This PC › GPU sharing: every decision about who may use the GPU, in
//! one place. Right now (Forge's tasks and each app, with each check as
//! the reading against its limit), who goes first, a timeline and list of
//! decisions with the near misses, what a week of them says, and the
//! limits, changeable here. The decisions are made in
//! `crate::worker::watch` (Forge stepping aside) and
//! `crate::worker::pause_apps` (pausing apps).

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use forge_core::ai_use::pause::{self, First, PauseRules};
use forge_core::ai_use::sharing::{self, AsideTuning};
use forge_core::ai_use::{self as ai, AiRun};
use forge_core::resources::fmt_mb;

use super::*;

#[derive(Deserialize)]
pub struct SharingRange {
    /// 24h or 7d.
    #[serde(default)]
    range: String,
}

/// One coloured stretch on the timeline.
fn span(from: DateTime<Utc>, to: DateTime<Utc>, label: &str, tone: &str) -> Value {
    json!({"from": from, "to": to, "label": label, "tone": tone})
}

/// Runs merged into stretches: calls less than two minutes apart are one.
fn stretches(runs: &[&AiRun], tone: &str) -> Vec<Value> {
    let mut list: Vec<(DateTime<Utc>, DateTime<Utc>, Vec<String>)> = Vec::new();
    let mut sorted: Vec<&&AiRun> = runs.iter().collect();
    sorted.sort_by_key(|r| r.started_at);
    for r in sorted {
        let end = r.ended_at.max(r.started_at + Duration::seconds(20));
        match list.last_mut() {
            Some(l) if r.started_at <= l.1 + Duration::minutes(2) => {
                l.1 = l.1.max(end);
                if !r.model.is_empty() && !l.2.contains(&r.model) {
                    l.2.push(r.model.clone());
                }
            }
            _ => list.push((r.started_at, end, vec![r.model.clone()])),
        }
    }
    list.into_iter()
        .map(|(f, t, m)| span(f, t, &m.join(", "), tone))
        .collect()
}

/// The tone of an app's pause: for you, a block-out, or waiting its turn.
fn pause_tone(kind: &str) -> &'static str {
    match kind {
        "heavy" => "paused",
        "blockout" => "blocked",
        _ => "held",
    }
}

/// The tone of a step-aside reason: you (a game, your list) or apps.
fn aside_tone(kind: &str) -> &'static str {
    match kind {
        "blockout" => "blocked",
        "full-screen" | "listed" | "battery" => "you",
        "other" | "gpu" => "app",
        _ => "busy",
    }
}

/// Apps on this PC that can be paused (a folder in `%LOCALAPPDATA%` with
/// a gpu-state.json) and aren't added: (name, folder).
fn found_on_pc(shared: &Shared, added: &[String]) -> Vec<(String, String)> {
    let Some(root) = crate::worker::apps_root(shared) else {
        return Vec::new();
    };
    pause::find_apps(&root)
        .into_iter()
        .filter(|(name, path, _)| {
            let p = path.display().to_string().to_ascii_lowercase();
            !added.iter().any(|a| a.to_ascii_lowercase() == p)
                && !added.iter().any(|a| pause::same_app(a, name))
        })
        .map(|(name, path, _)| (name, path.display().to_string()))
        .collect()
}

/// The page.
pub async fn gpu_sharing(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<SharingRange>,
) -> ApiResult {
    let now = Utc::now();
    let hours = if q.range == "7d" { 24 * 7 } else { 24 };
    let since = now - Duration::hours(hours);
    let store = shared.store()?;
    let rules = crate::worker::pause_rules(&shared);
    let tuning = crate::worker::aside_tuning(&shared);
    let limits = tuning.apply(&shared.env.config.limits);
    let section = super::pause_apps::pause_section(&shared);

    // Right now.
    let reading = shared.readings.locked().back().cloned();
    let (seen, holds, turns, blocked) = {
        let p = shared.pausing.locked();
        (
            p.seen.clone(),
            p.holds.clone(),
            p.turns.clone(),
            p.blocked.clone(),
        )
    };
    let aside_now = shared.stepping_aside.locked().clone();
    let paused_tasks = shared
        .running
        .locked()
        .values()
        .filter(|(t, _)| t.paused.is_some())
        .count();
    let right_now = reading.as_ref().map(|r| {
        let g = r.gpus.first();
        json!({
            "at": r.at,
            "gpu_percent": g.and_then(|g| g.util_percent),
            "vram_used": g.map(|g| fmt_mb(g.vram_used_mb)),
            "vram_total": g.map(|g| fmt_mb(g.vram_total_mb)),
            "others_vram": r.others.vram_mb.map(fmt_mb),
            "models_vram": shared.ai_now.locked().ollama_vram_mb.map(fmt_mb),
            "fullscreen": r.others.fullscreen,
            "here": r.others.idle_secs.is_none_or(|s| s < limits.away_minutes.max(1) * 60),
            "forge": {
                "stepping_aside": aside_now,
                "generating": seen.generating,
                "wants": seen.wants,
                "paused_tasks": paused_tasks,
                "checks": sharing::forge_checks(r, &limits, seen.generating, seen.app_work.as_deref()),
                "after_secs": tuning.after_secs(),
                "on": limits.step_aside,
            },
            "apps_checks": sharing::app_checks(r, &limits, &rules, seen.model_work, seen.making_images),
        })
    });

    // The apps, with who goes first and any hold.
    let all = crate::worker::pause_apps(&shared);
    let order = pause::effective_order(
        &all.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>(),
        &pause::load_order(&store),
    );
    let mut apps: Vec<Value> = section["apps"].as_array().cloned().unwrap_or_default();
    for a in &mut apps {
        let name = a["name"].as_str().unwrap_or_default().to_string();
        let key = name.trim().to_ascii_lowercase();
        a["first"] = json!(pause::first_in(&order, &key));
        a["rank"] = json!(pause::rank_in(&order, &key));
        a["held"] = json!(holds.get(&key));
        a["turn_until"] = json!(turns.get(&key));
        a["blocked"] = json!(blocked.get(&key));
    }
    let added: Vec<String> = all
        .iter()
        .flat_map(|(a, _)| [a.name.clone(), a.path().display().to_string()])
        .collect();
    let found = found_on_pc(&shared, &added);

    // The record.
    let aside_log = forge_core::aside::load(&store);
    let mut aside_spans: Vec<forge_core::aside::Span> = aside_log.clone();
    if let Some(open) = shared.aside.locked().so_far(now) {
        aside_spans.push(open);
    }
    let mut pauses = pause::load_log(&store);
    {
        let p = shared.pausing.locked();
        if let Some((why, from)) = &p.open {
            pauses.push(pause::PauseSpan {
                from: *from,
                to: now,
                why: why.clone(),
                apps: p.paused_apps.clone(),
                kind: "heavy".into(),
            });
        }
        for h in p.blocked.values() {
            pauses.push(pause::PauseSpan {
                from: h.since,
                to: now,
                why: h.why.clone(),
                apps: vec![h.name.clone()],
                kind: "blockout".into(),
            });
        }
        for h in p.holds.values() {
            pauses.push(pause::PauseSpan {
                from: h.since,
                to: now,
                why: h.why.clone(),
                apps: vec![h.name.clone()],
                kind: if h.behind.is_some() { "app" } else { "forge" }.into(),
            });
        }
    }
    let misses = pause::load_misses(&store);

    // Timeline lanes.
    let runs = super::ai_use::all_runs(&shared, since).unwrap_or_default();
    let names = store.caller_names().unwrap_or_default();
    let mut lanes: Vec<Value> = Vec::new();
    let forge_runs: Vec<&AiRun> = runs.iter().filter(|r| r.app == "forge").collect();
    lanes.push(
        json!({"name": "Forge's tasks", "kind": "work", "spans": stretches(&forge_runs, "forge")}),
    );
    lanes.push(json!({
        "name": "Forge stepped aside", "kind": "aside",
        "spans": aside_spans.iter().filter(|s| s.to >= since)
            .map(|s| span(s.from, s.to, &s.why, aside_tone(&s.kind))).collect::<Vec<_>>(),
    }));
    let mut other: BTreeMap<String, Vec<&AiRun>> = BTreeMap::new();
    for r in runs.iter().filter(|r| r.app != "forge") {
        other
            .entry(ai::app_name(&r.app, &names))
            .or_default()
            .push(r);
    }
    let mut other: Vec<(String, Vec<&AiRun>)> = other.into_iter().collect();
    other.sort_by_key(|(_, l)| std::cmp::Reverse(l.iter().map(|r| r.seconds()).sum::<i64>()));
    for (name, list) in other.iter().take(6) {
        let paused: Vec<Value> = pauses
            .iter()
            .filter(|p| p.to >= since && p.apps.iter().any(|a| pause::same_app(a, name)))
            .map(|p| span(p.from, p.to, &p.why, pause_tone(&p.kind)))
            .collect();
        let mut spans = stretches(list, "app");
        spans.extend(paused);
        lanes.push(json!({"name": name, "kind": "app", "spans": spans}));
    }
    // Managed apps with no runs in range still get a lane for their pauses.
    for (a, _) in &all {
        if other
            .iter()
            .take(6)
            .any(|(n, _)| pause::same_app(n, &a.name))
        {
            continue;
        }
        let spans: Vec<Value> = pauses
            .iter()
            .filter(|p| p.to >= since && p.apps.iter().any(|n| pause::same_app(n, &a.name)))
            .map(|p| span(p.from, p.to, &p.why, pause_tone(&p.kind)))
            .collect();
        lanes.push(json!({"name": a.name, "kind": "app", "spans": spans}));
    }

    // Decisions, newest first.
    let mut decisions: Vec<(DateTime<Utc>, Value)> = Vec::new();
    for s in aside_spans.iter().filter(|s| s.to >= since) {
        decisions.push((
            s.from,
            json!({
                "at": s.from, "seconds": s.seconds(), "who": "Forge's tasks",
                "did": "stepped aside", "why": s.why, "tone": aside_tone(&s.kind),
                "note": if s.work_waited { "A task waited." } else { "" },
            }),
        ));
    }
    for p in pauses.iter().filter(|p| p.to >= since) {
        let did = match p.kind.as_str() {
            "forge" => "waited for Forge".to_string(),
            "app" => format!(
                "waited for {}",
                p.why.split(" goes first").next().unwrap_or("an app")
            ),
            "blockout" => "paused for a block-out".to_string(),
            _ => "paused".to_string(),
        };
        decisions.push((
            p.from,
            json!({
                "at": p.from, "seconds": (p.to - p.from).num_seconds().max(0),
                "who": p.apps.join(", "),
                "did": did,
                "why": p.why, "tone": pause_tone(&p.kind), "note": "",
            }),
        ));
    }
    for m in misses.iter().filter(|m| m.at >= since) {
        decisions.push((m.at, json!({
            "at": m.at, "seconds": m.seconds, "who": "Apps",
            "did": "not paused", "why": m.why, "tone": "miss",
            "note": format!("It stopped before the {} it must keep up.", mins(rules.after_secs)),
        })));
    }
    decisions.sort_by_key(|d| std::cmp::Reverse(d.0));
    let decisions: Vec<Value> = decisions.into_iter().take(300).map(|d| d.1).collect();

    // The week.
    let week = now - Duration::days(7);
    let wk_aside: Vec<_> = aside_spans.iter().filter(|s| s.to >= week).collect();
    let sum = |kind: &str| -> i64 {
        pauses
            .iter()
            .filter(|p| p.to >= week && p.kind == kind)
            .map(|p| (p.to - p.from).num_seconds().max(0))
            .sum()
    };
    let app_list: Vec<(String, bool)> = all
        .iter()
        .map(|(a, _)| {
            (
                a.name.clone(),
                pause::first_in(&order, &a.key()) == First::Forge && a.on,
            )
        })
        .collect();
    // Apps you removed aren't suggested again.
    let removed = crate::worker::removed_apps(&shared);
    let suggest: Vec<(String, String)> = found
        .iter()
        .filter(|(_, f)| !removed.contains(&f.to_ascii_lowercase()))
        .cloned()
        .collect();
    let mut findings = sharing::findings(
        &aside_log, &pauses, &misses, &limits, &app_list, &suggest, now,
    );
    // An app whose own setting makes it ignore pause files.
    for a in &apps {
        if a["pause_ignored"].as_bool() == Some(true) && a["running"].as_bool() == Some(true) {
            let name = a["name"].as_str().unwrap_or("An app");
            findings.insert(0, sharing::Finding {
                title: format!("{name} ignores pauses"),
                detail: format!("Its own setting to let other programs pause it is off, so Forge's pauses (for games, block-out times or Forge's tasks) do nothing and Forge's tasks step aside for it instead. Turn that setting on in {name} (in Worldmodel: Settings › Local AI › Let other programs pause the local AI)."),
                fix: None,
                fix_label: None,
            });
        }
    }

    // A fair go: each one's GPU time and waiting over the week.
    let week_runs = if hours >= 24 * 7 {
        runs.clone()
    } else {
        super::ai_use::all_runs(&shared, week).unwrap_or_default()
    };
    let fair = fair_go(&order, &all, &week_runs, &names, &pauses, &wk_aside, week);
    let order_list: Vec<Value> = order
        .iter()
        .map(|k| {
            let name = if k == pause::FORGE_KEY {
                "Forge's tasks".to_string()
            } else {
                all.iter()
                    .find(|(a, _)| a.key() == *k)
                    .map_or_else(|| k.clone(), |(a, _)| a.name.trim().to_string())
            };
            json!({"key": k, "name": name, "forge": k == pause::FORGE_KEY})
        })
        .collect();

    Ok(Json(json!({
        "now": right_now,
        "order": order_list,
        "fair": fair,
        "apps": apps,
        "found": found.iter().map(|(n, f)| json!({"name": n, "folder": f})).collect::<Vec<_>>(),
        "heavy": section["heavy"], "heavy_since": section["heavy_since"], "paused": section["paused"],
        "range": {"from": since, "to": now},
        "lanes": lanes,
        "decisions": decisions,
        "week": {
            "aside_seconds": wk_aside.iter().map(|s| s.seconds()).sum::<i64>(),
            "aside_times": wk_aside.len(),
            "aside_waited": wk_aside.iter().filter(|s| s.work_waited).count(),
            "paused_seconds": sum("heavy"),
            "held_seconds": sum("forge") + sum("app"),
            "blockout_seconds": sum("blockout"),
            "near_misses": misses.iter().filter(|m| m.at >= week).count(),
        },
        "findings": findings,
        "blockouts": crate::blockout_api::section(&shared),
        "forge_blocked": crate::blockout_api::forge_why_at(&shared, now),
        "rules": rules,
        "rules_default": shared.env.config.ai_use.pause,
        "limits": {
            "max_other_vram_mb": limits.max_other_vram_mb,
            "max_other_gpu_percent": limits.max_other_gpu_percent,
            "max_other_cpu_percent": limits.max_other_cpu_percent,
            "aside_after_secs": tuning.after_secs(),
            "step_aside": limits.step_aside,
        },
        "limits_default": {
            "max_other_vram_mb": shared.env.config.limits.max_other_vram_mb,
            "max_other_gpu_percent": shared.env.config.limits.max_other_gpu_percent,
            "max_other_cpu_percent": shared.env.config.limits.max_other_cpu_percent,
            "aside_after_secs": sharing::ASIDE_AFTER_SECS,
        },
    })))
}

/// One row per app in your order (and Forge's tasks): GPU time, how long
/// it waited for others and for you, and its longest wait, over the week.
#[allow(clippy::too_many_arguments)]
fn fair_go(
    order: &[String],
    all: &[(pause::PausableApp, bool)],
    runs: &[AiRun],
    names: &BTreeMap<String, String>,
    pauses: &[pause::PauseSpan],
    aside: &[&forge_core::aside::Span],
    week: DateTime<Utc>,
) -> Vec<Value> {
    let clip = |from: DateTime<Utc>, to: DateTime<Utc>| (to - from.max(week)).num_seconds().max(0);
    order
        .iter()
        .map(|k| {
            if k == pause::FORGE_KEY {
                let gpu: i64 = runs
                    .iter()
                    .filter(|r| r.app == "forge" && r.ended_at >= week)
                    .map(|r| r.seconds())
                    .sum();
                let waits: Vec<i64> = aside.iter().map(|s| clip(s.from, s.to)).collect();
                return json!({
                    "key": k, "name": "Forge's tasks", "forge": true,
                    "gpu_seconds": gpu,
                    "waited_seconds": waits.iter().sum::<i64>(),
                    "waits": waits.len(),
                    "longest_seconds": waits.iter().max().copied().unwrap_or(0),
                    "for_you_seconds": 0,
                });
            }
            let name = all
                .iter()
                .find(|(a, _)| a.key() == *k)
                .map_or_else(|| k.clone(), |(a, _)| a.name.trim().to_string());
            let gpu: i64 = runs
                .iter()
                .filter(|r| r.app != "forge" && r.ended_at >= week)
                .filter(|r| pause::same_app(&ai::app_name(&r.app, names), &name))
                .map(|r| r.seconds())
                .sum();
            let mine: Vec<&pause::PauseSpan> = pauses
                .iter()
                .filter(|p| p.to >= week && p.apps.iter().any(|a| pause::same_app(a, &name)))
                .collect();
            let waits: Vec<i64> = mine
                .iter()
                .filter(|p| p.kind != "heavy")
                .map(|p| clip(p.from, p.to))
                .collect();
            let for_you: i64 = mine
                .iter()
                .filter(|p| p.kind == "heavy")
                .map(|p| clip(p.from, p.to))
                .sum();
            json!({
                "key": k, "name": name, "forge": false,
                "gpu_seconds": gpu,
                "waited_seconds": waits.iter().sum::<i64>(),
                "waits": waits.len(),
                "longest_seconds": waits.iter().max().copied().unwrap_or(0),
                "for_you_seconds": for_you,
            })
        })
        .collect()
}

fn mins(secs: u64) -> String {
    if secs < 120 {
        format!("{secs} seconds")
    } else {
        format!("{} minutes", secs / 60)
    }
}

#[derive(Deserialize)]
pub struct RulesBody {
    /// Changes to the pause rules (`[ai_use.pause]` names).
    #[serde(default)]
    rules: serde_json::Map<String, Value>,
    /// Changes to Forge's step-aside limits ([`AsideTuning`] names).
    #[serde(default)]
    limits: serde_json::Map<String, Value>,
    /// Go back to forge.toml's values.
    #[serde(default)]
    reset: bool,
}

/// Change the rules from the window. Checked by reading them back.
pub async fn gpu_sharing_rules(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<RulesBody>,
) -> ApiResult {
    let store = shared.store()?;
    if b.reset {
        store.set_setting(pause::RULES_KEY, &json!({}))?;
        store.set_setting(sharing::TUNING_KEY, &json!({}))?;
    } else {
        if !b.rules.is_empty() {
            let mut over = store
                .get_setting(pause::RULES_KEY)?
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            over.extend(b.rules);
            let over = Value::Object(over);
            // Must read as rules.
            let mut base = serde_json::to_value(&shared.env.config.ai_use.pause)
                .map_err(anyhow::Error::from)?;
            if let (Some(m), Some(o)) = (base.as_object_mut(), over.as_object()) {
                for (k, v) in o {
                    if !m.contains_key(k) {
                        return Err(anyhow::anyhow!("There is no rule called {k}").into());
                    }
                    m.insert(k.clone(), v.clone());
                }
            }
            serde_json::from_value::<PauseRules>(base)
                .map_err(|e| anyhow::anyhow!("That value doesn't fit: {e}"))?;
            store.set_setting(pause::RULES_KEY, &over)?;
        }
        if !b.limits.is_empty() {
            let mut over =
                serde_json::to_value(AsideTuning::load(&store)).map_err(anyhow::Error::from)?;
            if let Some(m) = over.as_object_mut() {
                for (k, v) in b.limits {
                    if !m.contains_key(&k) {
                        return Err(anyhow::anyhow!("There is no limit called {k}").into());
                    }
                    m.insert(k, v);
                }
            }
            let t: AsideTuning = serde_json::from_value(over)
                .map_err(|e| anyhow::anyhow!("That value doesn't fit: {e}"))?;
            store.set_setting(
                sharing::TUNING_KEY,
                &serde_json::to_value(t).map_err(anyhow::Error::from)?,
            )?;
        }
    }
    let mut p = shared.pausing.locked();
    p.rules = None;
    p.tuning = None;
    p.reload = true;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct TurnBody {
    name: String,
}

/// Let an app waiting for Forge have its turn now.
pub async fn gpu_sharing_turn(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<TurnBody>,
) -> ApiResult {
    let key = b.name.trim().to_ascii_lowercase();
    let rules = crate::worker::pause_rules(&shared);
    let mut p = shared.pausing.locked();
    let until = Utc::now() + Duration::minutes(rules.turn_minutes.max(5) as i64);
    p.turns.insert(key, until);
    Ok(Json(
        json!({"ok": true, "note": format!("{} has the GPU for {} minutes; Forge steps aside while it works.", b.name.trim(), rules.turn_minutes.max(5))}),
    ))
}

#[derive(Deserialize)]
pub struct OrderBody {
    /// App keys and "forge", first first.
    order: Vec<String>,
}

/// Save your order. Apps below Forge's tasks wait for them; above, Forge
/// steps aside for them. Between apps, the higher one goes first.
pub async fn gpu_sharing_order(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<OrderBody>,
) -> ApiResult {
    let mut order: Vec<String> = Vec::new();
    for k in b.order {
        let k = k.trim().to_ascii_lowercase();
        if !k.is_empty() && !order.contains(&k) {
            order.push(k);
        }
    }
    if !order.iter().any(|k| k == pause::FORGE_KEY) {
        return Err(anyhow::anyhow!("The order must have Forge's tasks in it").into());
    }
    save_order(&shared, order)?;
    Ok(Json(
        json!({"ok": true, "note": "Saved. Forge goes by the new order from the next reading."}),
    ))
}

/// Keep the order, and each app's "who goes first" in step with it.
pub(crate) fn save_order(shared: &Shared, order: Vec<String>) -> anyhow::Result<()> {
    let store = shared.store()?;
    store.set_setting(pause::ORDER_KEY, &json!(order))?;
    let mut list = crate::worker::window_pause_apps(shared);
    let mut changed = false;
    for a in &mut list {
        let first = pause::first_in(&order, &a.key());
        if order.contains(&a.key()) && a.first != first {
            a.first = first;
            changed = true;
        }
    }
    if changed {
        store.set_setting(crate::worker::PAUSE_APPS_KEY, &json!(list))?;
    }
    shared.pausing.locked().reload = true;
    Ok(())
}
