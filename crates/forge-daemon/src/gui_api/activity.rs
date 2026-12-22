//! The activity page, queue reasons, coding-agent sessions and tools inside tasks.

use super::*;

/// Why each queued task has not started, in plain words: the step or
/// parts it waits for (and what those wait on), or why there is no room
/// for it yet, as the worker last found.
pub(crate) fn queue_reasons(
    tasks: &[forge_core::store::Task],
    reasons: &std::collections::HashMap<i64, String>,
) -> std::collections::HashMap<i64, String> {
    use forge_core::store::TaskStatus;
    // By id: a linear search per lookup made this quadratic in the queue.
    let by_id: std::collections::HashMap<i64, &forge_core::store::Task> =
        tasks.iter().map(|t| (t.id, t)).collect();
    let find = |id: i64| by_id.get(&id).copied();
    let open = |id: &i64| {
        find(*id).is_some_and(|t| !matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled))
    };
    let describe = |id: i64| -> String {
        let Some(t) = find(id) else {
            return format!("#{id}");
        };
        let state = match t.status {
            TaskStatus::Waiting if t.backend.as_deref() == Some("you") => {
                "yours to do: reply on it or press Mark done".to_string()
            }
            TaskStatus::Waiting => "waiting for you".to_string(),
            TaskStatus::Running | TaskStatus::Checking => "running".to_string(),
            TaskStatus::Queued | TaskStatus::HandedBack => match reasons.get(&t.id) {
                Some(r) => format!("queued: {r}"),
                None => "queued".to_string(),
            },
            TaskStatus::Failed => "failed".to_string(),
            TaskStatus::NeedsReview => "waiting for your review".to_string(),
            other => format!("{other:?}").to_lowercase(),
        };
        format!("#{id} \"{}\" ({state})", t.title.trim())
    };
    let mut out = std::collections::HashMap::new();
    for t in tasks
        .iter()
        .filter(|t| matches!(t.status, TaskStatus::Queued | TaskStatus::HandedBack))
    {
        let parts = tasks
            .iter()
            .filter(|c| c.parent_id == Some(t.id) && open(&c.id))
            .count();
        let before: Vec<String> = t
            .wait_for
            .iter()
            .chain(t.after_task.iter())
            .filter(|id| open(id) && find(**id).is_none_or(|c| c.parent_id != Some(t.id)))
            .map(|id| describe(*id))
            .collect();
        let why = if parts > 0 {
            format!("waits for its {parts} part(s) to finish, then puts them together")
        } else if !before.is_empty() {
            format!(
                "not waiting for the GPU: it waits for {} to finish first",
                before.join(", ")
            )
        } else if let Some(r) = reasons.get(&t.id) {
            r.clone()
        } else {
            "about to start: Forge checks for room every few seconds".to_string()
        };
        out.insert(t.id, why);
    }
    out
}

/// Everything in motion, for the activity map: one lane per place a model
/// runs, with what runs there now and what is queued for it; then what is
/// queued for wherever has room, what waits for you, and what just ended.
pub async fn activity(State(shared): State<Arc<Shared>>) -> ApiResult {
    use forge_core::store::TaskStatus;
    let store = shared.store()?;
    let running: Vec<crate::RunningTask> = shared
        .running
        .locked()
        .values()
        .map(|(t, _)| t.snapshot())
        .collect();
    let reasons = shared.waiting_reasons.locked().clone();
    let tasks = store.list_tasks(None)?;
    let brief = |t: &forge_core::store::Task| {
        json!({
            "id": t.id,
            "title": t.title,
            "project": t.project,
            "status": t.status,
            "backend": t.backend,
            "model": t.model,
            "epic_id": t.epic_id,
            "parent_id": t.parent_id,
            "updated_at": t.updated_at,
            "not_before": t.not_before,
            "away": t.away,
        })
    };
    let mut queued: Vec<&forge_core::store::Task> = tasks
        .iter()
        .filter(|t| matches!(t.status, TaskStatus::Queued | TaskStatus::HandedBack))
        .collect();
    queued.sort_by_key(|t| t.id);
    let why_queued = queue_reasons(&tasks, &reasons);
    let queued_json = |t: &forge_core::store::Task| {
        let mut v = brief(t);
        v["why"] = json!(why_queued.get(&t.id));
        v
    };
    let lanes: Vec<Value> = shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.kind != forge_core::backend::BackendKind::Human)
        .map(|b| {
            let here: Vec<Value> = running
                .iter()
                .filter(|r| r.backend == b.name)
                .map(|r| {
                    let mut v = json!(r);
                    v["project"] =
                        json!(tasks.iter().find(|t| t.id == r.task_id).map(|t| &t.project));
                    v
                })
                .collect();
            json!({
                "name": b.name,
                "cloud": b.cloud,
                "local": b.is_local(),
                "agent": b.agent_url.is_some(),
                "running": here,
                "queued": queued
                    .iter()
                    .filter(|t| t.backend.as_deref() == Some(b.name.as_str()))
                    .map(|t| queued_json(t))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let named: std::collections::HashSet<&str> = shared
        .env
        .config
        .backends
        .iter()
        .map(|b| b.name.as_str())
        .collect();
    let anywhere: Vec<Value> = queued
        .iter()
        .filter(|t| {
            t.backend
                .as_deref()
                .is_none_or(|b| !named.contains(b) || b == "you")
        })
        .map(|t| queued_json(t))
        .collect();
    let waiting: Vec<Value> = tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Waiting)
        .map(|t| {
            let mut v = brief(t);
            v["why"] = json!(forge_core::waiting::for_task(&store, t).ok().flatten());
            v
        })
        .collect();
    let since = chrono::Utc::now() - chrono::Duration::hours(24);
    let mut ended: Vec<&forge_core::store::Task> = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Done
                    | TaskStatus::Failed
                    | TaskStatus::NeedsReview
                    | TaskStatus::Cancelled
            ) && t.updated_at > since
        })
        .collect();
    ended.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
    Ok(Json(json!({
        "lanes": lanes,
        "queued": anywhere,
        "waiting": waiting,
        "ended": ended.into_iter().take(100).map(brief).collect::<Vec<_>>(),
        "approvals": store.list_approvals(Some(forge_core::store::ApprovalStatus::Pending))?.len(),
    })))
}

#[derive(Deserialize)]
pub struct SessionsQuery {
    /// How many days back; 30 if left out.
    days: Option<i64>,
}

/// Your Claude Code and Codex sessions on this PC, with what each would
/// cost at API prices, in your currency too.
pub async fn sessions(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<SessionsQuery>,
) -> ApiResult {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let since = chrono::Utc::now() - chrono::Duration::days(days);
    let cfg = shared.env.config.clone();
    let costs = forge_core::costs::effective(&shared.store()?, &cfg.costs)?;
    let (list, claude, codex) = tokio::task::spawn_blocking(move || {
        (
            forge_core::sessions::scan(&cfg.sessions, &cfg.cloud, since),
            forge_core::sessions::claude_dirs(&cfg.sessions),
            forge_core::sessions::codex_dirs(&cfg.sessions),
        )
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let zone = forge_core::everyday::local_zone(shared.env.config.timezone.as_deref());
    let total = |tool: &str| -> f64 {
        list.iter()
            .filter(|s| s.tool == tool)
            .map(|s| s.cost_usd)
            .sum::<f64>()
            + 0.0
    };
    let (cc, cx) = (total("claude-code"), total("codex"));
    let mut unpriced: Vec<String> = list
        .iter()
        .flat_map(|s| s.models.iter())
        .filter(|u| u.cost_usd.is_none())
        .map(|u| u.model.clone())
        .collect();
    unpriced.sort();
    unpriced.dedup();
    Ok(Json(json!({
        "since": since,
        "days": days,
        "daily": forge_core::sessions::by_day(&list, zone),
        "totals": {
            "claude_code_usd": cc,
            "codex_usd": cx,
            "sessions": list.len(),
            "tokens": list.iter().map(|s| s.tokens()).sum::<u64>(),
        },
        "currency": costs.currency,
        "per_usd": costs.per_usd,
        "unpriced": unpriced,
        "looked_in": {"claude_code": claude, "codex": codex},
        "off": shared.env.config.sessions.off,
        "sessions": list.into_iter().take(200).collect::<Vec<_>>(),
    })))
}

/// Tools that tasks can reach beyond Forge's own: MCP servers, coding
/// agents to hand work to, and the local model that gives a second opinion
/// on approvals.
pub async fn task_tools(State(shared): State<Arc<Shared>>) -> ApiResult {
    let cfg = &shared.env.config;
    let mut profiles = cfg.profiles.clone();
    for p in forge_core::permissions::builtin_profiles() {
        if !profiles.iter().any(|c| c.name == p.name) {
            profiles.push(p);
        }
    }
    let mcp_profiles: Vec<Value> = profiles
        .iter()
        .filter(|p| p.mcp != forge_core::permissions::Mode::Off)
        .map(|p| json!({"name": p.name, "mode": p.mcp}))
        .collect();
    let servers: Vec<Value> = cfg
        .mcp_servers
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "command": std::iter::once(s.command.clone()).chain(s.args.iter().cloned()).collect::<Vec<_>>().join(" "),
                "tools": s.tools,
                "read_only": s.read_only,
                "trusted": s.trusted,
                "disabled": s.disabled,
            })
        })
        .collect();
    let configured = !cfg.delegates.is_empty();
    let delegates: Vec<Value> = forge_core::tools::DelegateConfig::available(&cfg.delegates)
        .iter()
        .map(|d| json!({"name": d.name, "label": forge_core::tools::delegate_label(&d.name), "command": d.command, "found": !configured}))
        .collect();
    let screen = cfg
        .screen
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    Ok(Json(json!({
        "mcp_servers": servers,
        "mcp_profiles": mcp_profiles,
        "delegates": delegates,
        "screen_model": screen,
        "screen_backend": cfg.screen.backend,
        "web_search": {
            "provider": forge_core::web_searches::provider(&shared.store()?, &cfg.search.provider),
            "in_toml": cfg.search.provider,
            "choices": forge_core::web_searches::PROVIDERS
                .iter()
                .map(|(n, l, paid)| json!({"name": n, "label": l, "paid": paid}))
                .collect::<Vec<_>>(),
            "key": shared.env.secrets.resolve_reference(&cfg.search.api_key).is_ok(),
        },
    })))
}

/// Start one MCP server, list its tools, and stop it again.
pub async fn check_mcp_server(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let cfg = shared
        .env
        .config
        .mcp_servers
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                format!("no MCP server called {name}"),
            )
        })?
        .clone();
    let server = forge_core::mcp_client::McpServer::start(&cfg, &shared.env.secrets)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let tools = server.tools(&cfg).await;
    server.stop().await;
    let tools = tools.map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({
        "tools": tools
            .iter()
            .map(|t| json!({
                "name": t.tool,
                "about": t.spec.description,
                "read_only": t.read_only,
            }))
            .collect::<Vec<_>>(),
    })))
}

// ---------- Inbox ----------

#[derive(serde::Deserialize)]
pub struct YearQuery {
    #[serde(default)]
    project: String,
}

/// The year calendar: for each day of the last 53 weeks (this PC's local
/// days), how many runs there were, how they came out, and their minutes.
pub async fn year(
    State(shared): State<Arc<Shared>>,
    axum::extract::Query(q): axum::extract::Query<YearQuery>,
) -> ApiResult {
    let today = chrono::Local::now().date_naive();
    let first = today - chrono::Duration::days(370);
    let since = first
        .and_hms_opt(0, 0, 0)
        .and_then(|d| d.and_local_timezone(chrono::Local).earliest())
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(chrono::Utc::now);
    let runs = shared.store()?.runs_since(since)?;
    Ok(Json(year_days(&runs, &q.project, first, today)))
}

use forge_core::store::RunBrief;

pub(crate) fn year_days(
    runs: &[RunBrief],
    project: &str,
    first: chrono::NaiveDate,
    today: chrono::NaiveDate,
) -> Value {
    use std::collections::{BTreeMap, HashSet};
    #[derive(Default)]
    struct Day {
        runs: u32,
        done: u32,
        failed: u32,
        minutes: f64,
        tasks: HashSet<i64>,
    }
    let mut days: BTreeMap<chrono::NaiveDate, Day> = BTreeMap::new();
    for (task, proj, started, finished, outcome) in runs {
        if !project.is_empty() && proj != project {
            continue;
        }
        let day = started.with_timezone(&chrono::Local).date_naive();
        if day < first || day > today {
            continue;
        }
        let d = days.entry(day).or_default();
        d.runs += 1;
        d.tasks.insert(*task);
        match outcome.as_deref() {
            Some("done") => d.done += 1,
            Some("failed") => d.failed += 1,
            _ => {}
        }
        if let Some(f) = finished {
            d.minutes += (*f - *started).num_seconds().max(0) as f64 / 60.0;
        }
    }
    let list: Vec<Value> = days
        .iter()
        .map(|(day, d)| {
            json!({"day": day.to_string(), "runs": d.runs, "done": d.done, "failed": d.failed,
                   "minutes": (d.minutes * 10.0).round() / 10.0, "tasks": d.tasks.len()})
        })
        .collect();
    // The longest run of days in a row with work, and the current one.
    let (mut best, mut now, mut prev) = (0u32, 0u32, None::<chrono::NaiveDate>);
    for day in days.keys() {
        now = match prev {
            Some(p) if *day - p == chrono::Duration::days(1) => now + 1,
            _ => 1,
        };
        best = best.max(now);
        prev = Some(*day);
    }
    let current = match prev {
        Some(p) if today - p <= chrono::Duration::days(1) => now,
        _ => 0,
    };
    json!({
        "first": first.to_string(),
        "today": today.to_string(),
        "days": list,
        "active_days": days.len(),
        "runs": days.values().map(|d| d.runs).sum::<u32>(),
        "done": days.values().map(|d| d.done).sum::<u32>(),
        "hours": (days.values().map(|d| d.minutes).sum::<f64>() / 6.0).round() / 10.0,
        "longest_streak": best,
        "streak": current,
    })
}

#[cfg(test)]
mod year_tests {
    use super::*;

    #[test]
    fn the_year_counts_days_outcomes_and_streaks() {
        let today = chrono::Local::now().date_naive();
        let at = |days_ago: i64| {
            (today - chrono::Duration::days(days_ago))
                .and_hms_opt(12, 0, 0)
                .unwrap()
                .and_local_timezone(chrono::Local)
                .unwrap()
                .with_timezone(&chrono::Utc)
        };
        let runs: Vec<RunBrief> = vec![
            (
                1,
                "app".into(),
                at(0),
                Some(at(0) + chrono::Duration::minutes(30)),
                Some("done".into()),
            ),
            (2, "app".into(), at(0), None, Some("failed".into())),
            (3, "app".into(), at(1), None, Some("done".into())),
            (4, "web".into(), at(5), None, None),
        ];
        let y = year_days(&runs, "", today - chrono::Duration::days(370), today);
        assert_eq!(y["active_days"], 3);
        assert_eq!(y["runs"], 4);
        assert_eq!(y["streak"], 2);
        assert_eq!(y["longest_streak"], 2);
        let last = y["days"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["done"], 1);
        assert_eq!(last["failed"], 1);
        assert_eq!(last["minutes"], 30.0);
        let app = year_days(&runs, "web", today - chrono::Duration::days(370), today);
        assert_eq!(app["runs"], 1);
    }
}
