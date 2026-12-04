//! The JSON API used by the CLI on this PC and by paired devices.

use forge_core::Locked;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use forge_core::runner::Answer;
use forge_core::store::{ApprovalStatus, Device, NewTask, Store, Task, TaskStatus};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::{hash_token, new_token};
use crate::{code_api, gui_api, models_api, plan_api, review_api, sandbox_api, Shared};

pub struct ApiError(pub(crate) StatusCode, pub(crate) String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        let msg = format!("{e:#}");
        let code = if msg.starts_with("no ") || msg.contains("not found") {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::BAD_REQUEST
        };
        ApiError(code, msg)
    }
}

pub(crate) type ApiResult = Result<Json<Value>, ApiError>;

fn forbidden(msg: &str) -> ApiError {
    ApiError(StatusCode::FORBIDDEN, msg.into())
}

pub(crate) fn conflict(msg: &str) -> ApiError {
    ApiError(StatusCode::CONFLICT, msg.into())
}

pub fn router(shared: Arc<Shared>) -> Router {
    let api = Router::new()
        .route("/api/status", get(status))
        .route("/api/tasks", get(list_tasks).post(add_task))
        .route("/api/tasks/:id", get(get_task))
        .route("/api/tasks/:id/model", post(set_task_model))
        .route("/api/tasks/:id/place", post(set_task_place))
        .route("/api/tasks/:id/minds", post(set_task_minds))
        .route("/api/minds", get(minds_settings).post(save_minds_settings))
        .route("/api/tasks/:id/queue", post(queue_task))
        .route("/api/tasks/:id/allow-web", post(allow_web))
        .route("/api/tasks/:id/pause", post(pause_task))
        .route("/api/tasks/:id/resume", post(resume_task))
        .route("/api/tasks/:id/close", post(close_task))
        .route("/api/tasks/:id/reopen", post(reopen_task))
        .route("/api/tasks/:id/notes", post(add_note))
        .route("/api/tasks/:id/stop", post(stop_task))
        .route("/api/tasks/:id/drop", post(drop_task))
        .route("/api/tasks/:id/done", post(done_task))
        .route("/api/runs/:id/events", get(run_events))
        .route("/api/approvals", get(list_approvals))
        .route("/api/approvals/:id", post(decide))
        .route(
            "/api/schedules",
            get(crate::schedule_api::list).post(crate::schedule_api::add),
        )
        .route("/api/schedules/preview", post(crate::schedule_api::preview))
        .route(
            "/api/schedules/upcoming",
            get(crate::schedule_api::upcoming),
        )
        .route("/api/schedules/day", get(crate::schedule_api::day))
        .route(
            "/api/schedules/starters",
            get(crate::schedule_api::starters).post(crate::schedule_api::add_starters),
        )
        .route(
            "/api/schedules/starters/remove",
            post(crate::schedule_api::remove_starters),
        )
        .route(
            "/api/schedule-tools",
            get(crate::schedule_tools_api::summary),
        )
        .route(
            "/api/schedule-tools/practice",
            post(crate::schedule_tools_api::set_practice),
        )
        .route("/api/schedules/:name/runs", get(crate::schedule_api::runs))
        .route(
            "/api/schedules/:name/skip",
            post(crate::schedule_api::skip_next),
        )
        .route("/api/schedules/:name/edit", post(crate::schedule_api::edit))
        .route(
            "/api/schedules/:name",
            axum::routing::delete(crate::schedule_api::delete),
        )
        .route(
            "/api/schedules/:name/enabled",
            post(crate::schedule_api::set_enabled),
        )
        .route(
            "/api/schedules/:name/run",
            post(crate::schedule_api::run_now),
        )
        .route(
            "/api/quiet-hours",
            post(crate::schedule_api::set_quiet_hours),
        )
        .route("/api/tasks/:id/later", post(crate::schedule_api::run_later))
        .route("/api/devices", get(list_devices).post(pair_device))
        .route("/api/devices/address", get(device_address))
        .route("/api/notify/send", post(send_notice))
        .route("/api/devices/:name", axum::routing::delete(revoke_device))
        .route("/api/shutdown", post(shutdown))
        .route(
            "/api/projects",
            get(crate::projects_api::overview).post(crate::projects_api::save),
        )
        .route(
            "/api/projects/:name/branches",
            get(crate::projects_api::branches).post(crate::projects_api::clean_branches),
        )
        .route(
            "/api/projects/:name/ignore",
            get(crate::projects_api::ignore).post(crate::projects_api::save_ignore),
        )
        .route("/api/mockups", get(crate::mockups_api::list))
        .route("/api/mockups/:id", get(crate::mockups_api::one))
        .route("/api/mockups/:id/html", get(crate::mockups_api::html))
        .route("/api/mockups/:id/shot", get(crate::mockups_api::shot))
        .route("/api/mockups/:id/ticket", post(crate::mockups_api::ticket))
        .route(
            "/api/mockups/:id/comments",
            post(crate::mockups_api::comment),
        )
        .route(
            "/api/mockups/comments/:cid",
            axum::routing::delete(crate::mockups_api::delete_comment),
        )
        .route(
            "/api/mockups/:id/changes",
            post(crate::mockups_api::changes),
        )
        .route(
            "/api/mockups/:id/approve",
            post(crate::mockups_api::approve),
        )
        .route(
            "/api/rules",
            get(crate::projects_api::rules).post(crate::projects_api::save_rule),
        )
        .route("/api/tasks/:id/split", post(plan_api::split_task))
        .route(
            "/api/tasks/:id/split-decision",
            post(plan_api::split_decision),
        )
        .route(
            "/api/settings/split",
            get(plan_api::get_split_mode).post(plan_api::set_split_mode),
        )
        .route("/api/tasks/:id/move", post(crate::projects_api::move_task))
        .route("/api/tasks/:id/bump", post(crate::projects_api::bump))
        .route("/api/resources", get(gui_api::resources))
        .route("/api/resources/history", get(gui_api::resources_history))
        .route("/api/activity", get(gui_api::activity))
        .route("/api/inbox/read", post(gui_api::inbox_read))
        .route("/api/changelog", get(gui_api::changelog))
        .route("/api/sessions", get(gui_api::sessions))
        .route(
            "/api/epics",
            get(plan_api::list_epics).post(plan_api::add_epic),
        )
        .route("/api/epics/import", post(plan_api::import_epic))
        .route("/api/epics/:id", get(plan_api::get_epic))
        .route("/api/epics/:id/markdown", get(plan_api::epic_markdown))
        .route("/api/epics/:id/approve", post(plan_api::approve_epic))
        .route("/api/epics/:id/space", post(plan_api::set_epic_space))
        .route("/api/epics/:id/models", post(plan_api::set_epic_models))
        .route("/api/epics/:id/open", post(plan_api::open_epic_folder))
        .route("/api/tasks/:id/profile", post(plan_api::set_task_profile))
        .route("/api/epics/:id/replan", post(plan_api::replan_epic))
        .route("/api/epics/:id/stop", post(plan_api::stop_epic))
        .route("/api/epics/:id/pause", post(plan_api::pause_epic))
        .route("/api/epics/:id/resume", post(plan_api::resume_epic))
        .route("/api/epics/:id/back", post(plan_api::back_epic))
        .route("/api/epics/:id/goal", post(plan_api::change_goal))
        .route("/api/epics/:id/add", post(plan_api::add_to_epic))
        .route("/api/epics/:id/archive", post(plan_api::archive_epic))
        .route("/api/epics/:id/delete", post(plan_api::delete_epic))
        .route("/api/prompts", get(plan_api::prompts))
        .route("/api/prompts/:name", post(plan_api::save_prompt))
        .route("/api/prompts/:name/restore", post(plan_api::restore_prompt))
        .route(
            "/api/prompts/:name/trial",
            post(plan_api::start_prompt_trial).delete(plan_api::stop_prompt_trial),
        )
        .route("/api/tasks/:id/escalate", post(plan_api::escalate))
        .route("/api/spend", get(plan_api::spend))
        .route(
            "/api/step-aside",
            get(plan_api::step_aside).post(plan_api::set_step_aside),
        )
        .route("/api/report", get(plan_api::report))
        .route("/api/sandbox", get(sandbox_api::overview))
        .route("/api/sandbox/enabled", post(sandbox_api::set_enabled))
        .route("/api/sandbox/shared", post(sandbox_api::start_shared))
        .route(
            "/api/sandbox/containers/:name/stop",
            post(sandbox_api::stop),
        )
        .route("/api/sandbox/profiles", post(sandbox_api::save_profile))
        .route(
            "/api/sandbox/profiles/:name",
            axum::routing::delete(sandbox_api::delete_profile),
        )
        .route(
            "/api/sandbox/profiles/:name/build",
            post(sandbox_api::build),
        )
        .route("/api/tasks/:id/sandbox", post(sandbox_api::set_task))
        .route("/api/tasks/:id/changes", get(review_api::changes))
        .route("/api/tasks/:id/code", get(code_api::overview))
        .route("/api/tasks/:id/code/files", get(code_api::files))
        .route("/api/tasks/:id/code/diff", get(code_api::diff))
        .route("/api/tasks/:id/code/patch", get(code_api::patch))
        .route("/api/tasks/:id/code/revert", post(code_api::revert))
        .route("/api/tasks/:id/code/open", post(code_api::open))
        .route("/api/tasks/:id/code/take", post(code_api::take))
        .route("/api/tasks/:id/code/compare/:other", get(code_api::compare))
        .route(
            "/api/tasks/:id/code/compare/:other/diff",
            get(code_api::compare_diff),
        )
        .route("/api/epics/:id/code", get(code_api::epic_log))
        .route("/api/tasks/:id/changes/merge", post(review_api::accept))
        .route("/api/tasks/:id/changes/discard", post(review_api::discard))
        .route("/api/tasks/:id/snapshot", get(review_api::snapshot))
        .route(
            "/api/tasks/:id/snapshot/undo",
            post(review_api::undo_snapshot),
        )
        .route("/api/tasks/:id/changes/pr", post(review_api::pull_request))
        .route("/api/notices", get(gui_api::notices))
        .route("/api/models/installed", get(models_api::installed))
        .route("/api/models/pull", post(models_api::pull))
        .route("/api/models/remove", post(models_api::remove))
        .route("/api/models/trial", post(models_api::trial))
        .route("/api/models/avoid", post(models_api::set_avoid))
        .route("/api/hold", post(gui_api::set_hold))
        .route("/api/notify", post(gui_api::set_notify))
        .route(
            "/api/command-rules",
            get(gui_api::command_rules).post(gui_api::set_command_rules),
        )
        .route(
            "/api/command-rules/remove",
            post(gui_api::remove_command_kind),
        )
        .route("/api/notify/test", post(gui_api::test_notification))
        .route("/api/try", get(crate::try_api::list))
        .route("/api/try/enabled", post(crate::try_api::set_enabled))
        .route("/api/try/:key", post(crate::try_api::start))
        .route("/api/tray/report", post(gui_api::tray_report))
        .route("/api/costs", get(plan_api::costs))
        .route("/api/costs/settings", post(plan_api::save_cost_settings))
        .route(
            "/api/connections",
            get(crate::connections_api::page).post(crate::connections_api::save),
        )
        .route("/api/connections/reads", get(crate::connections_api::reads))
        .route(
            "/api/connections/places",
            get(crate::connections_api::places),
        )
        .route("/api/connections/brief", get(crate::connections_api::brief))
        .route(
            "/api/connections/:name",
            axum::routing::delete(crate::connections_api::remove),
        )
        .route(
            "/api/connections/:name/test",
            post(crate::connections_api::test),
        )
        .route("/api/noticed", get(crate::noticed_api::page))
        .route("/api/noticed/look", post(crate::noticed_api::look_now))
        .route(
            "/api/noticed/settings",
            post(crate::noticed_api::save_settings),
        )
        .route(
            "/api/noticed/day/pause",
            post(crate::noticed_api::pause_day),
        )
        .route(
            "/api/noticed/day/forget",
            post(crate::noticed_api::forget_today),
        )
        .route("/api/noticed/:id", post(crate::noticed_api::act))
        .route("/api/problems", get(plan_api::problems))
        .route("/api/problems/seen", post(plan_api::problems_seen))
        .route("/api/diagnostics", get(plan_api::diagnostics))
        .route("/api/scores", get(gui_api::scores))
        .route(
            "/api/grading",
            get(crate::grading_api::settings).post(crate::grading_api::save_settings),
        )
        .route("/api/grading/quality", get(crate::grading_api::quality))
        .route(
            "/api/variety",
            get(crate::variety_api::map).post(crate::variety_api::save_settings),
        )
        .route("/api/variety/now", post(crate::variety_api::map_now))
        .route(
            "/api/bench",
            get(crate::bench_api::page).post(crate::bench_api::save_settings),
        )
        .route("/api/bench/run", post(crate::bench_api::run_now))
        .route("/api/bench/lean", post(crate::bench_api::save_lean))
        .route("/api/bench/stop", post(crate::bench_api::stop))
        .route("/api/bench/tasks", post(crate::bench_api::put_task))
        .route(
            "/api/bench/tasks/:key",
            post(crate::bench_api::set_active).delete(crate::bench_api::remove),
        )
        .route("/api/tasks/:id/bench", post(crate::bench_api::from_task))
        .route(
            "/api/scout",
            get(crate::scout_api::page).post(crate::scout_api::save_settings),
        )
        .route("/api/scout/now", post(crate::scout_api::look_now))
        .route("/api/scout/decide", post(crate::scout_api::decide))
        .route("/api/scout/try", post(crate::scout_api::try_now))
        .route("/api/scout/skip", post(crate::scout_api::skip))
        .route("/api/scout/add", post(crate::scout_api::add))
        .route("/api/variety/twins", get(crate::variety_api::twins))
        .route(
            "/api/reading",
            get(crate::reading_api::settings).post(crate::reading_api::save_settings),
        )
        .route("/api/reading/setup", post(crate::reading_api::setup))
        .route("/api/reading/try", post(crate::reading_api::try_file))
        .route("/api/grading/past", post(crate::grading_api::score_past))
        .route(
            "/api/tasks/:id/scores",
            get(crate::grading_api::task_scores),
        )
        .route("/api/runs/:id/score", post(crate::grading_api::score_now))
        .route(
            "/api/runs/:id/your-score",
            post(crate::grading_api::your_score),
        )
        .route("/api/models", get(gui_api::models))
        .route("/api/roles", get(gui_api::roles))
        .route("/api/playbooks", get(gui_api::playbooks))
        .route("/api/playbooks/:name/run", post(gui_api::run_playbook))
        .route("/api/runs/:id/walkthrough", get(gui_api::walkthrough))
        .route("/api/runs/:id/files/:name", get(gui_api::run_file))
        .route("/api/runs/:id/rate", post(gui_api::rate))
        .route(
            "/api/memory",
            get(gui_api::memory_list).post(gui_api::memory_add),
        )
        .route("/api/memory/:id/approve", post(gui_api::memory_approve))
        .route("/api/memory/:id/archive", post(gui_api::memory_archive))
        .route("/api/memory/:id/privacy", post(gui_api::memory_privacy))
        .route("/api/memory/:id/history", get(gui_api::memory_history))
        .route("/api/memory/:id/restore", post(gui_api::memory_restore))
        .route("/api/memory/:id/keep", post(gui_api::memory_keep))
        .route("/api/memory/:id/confirm", post(gui_api::memory_confirm))
        .route("/api/memory/settle", post(gui_api::memory_settle))
        .route("/api/memory/export", get(gui_api::memory_export))
        .route(
            "/api/memory/keys",
            get(crate::memory_api::keys).post(crate::memory_api::add_key),
        )
        .route(
            "/api/memory/keys/:name",
            axum::routing::delete(crate::memory_api::remove_key),
        )
        .route("/api/memory/reads", get(crate::memory_api::reads))
        .route("/api/memory/sync", post(crate::memory_api::sync_now))
        .route("/api/task-tools", get(gui_api::task_tools))
        .route(
            "/api/task-tools/mcp/:name/check",
            post(gui_api::check_mcp_server),
        )
        .route(
            "/api/rules/suggestions/dismiss",
            post(gui_api::dismiss_rule_suggestion),
        )
        .route(
            "/api/backups",
            get(gui_api::backups).post(gui_api::backup_now),
        )
        .route("/api/update/install", post(gui_api::install_update))
        .route("/api/update/check", post(gui_api::check_update))
        .route("/api/update/progress", get(gui_api::update_progress))
        .route(
            "/api/docs",
            get(crate::docs_api::list).post(crate::docs_api::add),
        )
        .route("/api/docs/search", get(crate::docs_api::search))
        .route(
            "/api/docs/catalog/:slug",
            post(crate::docs_api::add_catalog),
        )
        .route(
            "/api/docs/:slug",
            axum::routing::delete(crate::docs_api::remove),
        )
        .route("/api/docs/:slug/build", post(crate::docs_api::rebuild))
        .route("/api/docs/:slug/links", post(crate::docs_api::set_links))
        .route("/api/tasks/:id/docs", post(crate::docs_api::set_task_docs))
        .route("/api/feedback", get(crate::feedback_api::overview))
        .route(
            "/api/feedback/settings",
            post(crate::feedback_api::save_settings),
        )
        .route("/api/feedback/run", post(crate::feedback_api::run_now))
        .route("/api/feedback/replay", post(crate::feedback_api::replay))
        .route("/api/findings/:id/apply", post(crate::feedback_api::apply))
        .route(
            "/api/findings/:id/dismiss",
            post(crate::feedback_api::dismiss),
        )
        .route(
            "/api/wishes/:name/dismiss",
            post(crate::feedback_api::dismiss_wish),
        )
        .route(
            "/api/tasks/:id/ask-claude",
            post(crate::feedback_api::ask_claude),
        )
        .layer(middleware::from_fn_with_state(shared.clone(), authenticate));
    Router::new()
        .route(
            "/api/health",
            get(|| async { Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})) }),
        )
        // Memory keys, not device tokens, open these.
        .route("/mcp/memory", post(crate::memory_api::mcp))
        .route("/metrics", get(crate::metrics::metrics))
        .route(
            "/memory/sync",
            get(crate::memory_api::sync_list).post(crate::memory_api::sync_take),
        )
        .merge(api)
        .merge(crate::ui::router())
        .with_state(shared)
}

/// Every API call needs a device token. Requests through `tailscale serve`
/// can also be limited to named Tailscale logins.
async fn authenticate(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(_peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| {
            ApiError(
                StatusCode::UNAUTHORIZED,
                "a device token is needed; pair this device with `forge devices pair`".into(),
            )
        })?;
    let store = shared.store()?;
    let device = store.device_for_token(&hash_token(token))?.ok_or_else(|| {
        ApiError(
            StatusCode::UNAUTHORIZED,
            "unknown or revoked device token".into(),
        )
    })?;
    let allowed = &shared.env.config.daemon.tailscale_users;
    if !allowed.is_empty() {
        if let Some(login) = headers
            .get("tailscale-user-login")
            .and_then(|v| v.to_str().ok())
        {
            if !allowed.iter().any(|a| a.eq_ignore_ascii_case(login)) {
                return Err(forbidden("this Tailscale user is not allowed"));
            }
        }
    }
    req.extensions_mut().insert(device);
    Ok(next.run(req).await)
}

pub(crate) fn require_local(d: &Device) -> Result<(), ApiError> {
    if d.role == "local" {
        Ok(())
    } else {
        Err(forbidden("this can only be done on the main PC"))
    }
}

async fn status(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let running: Vec<_> = shared
        .running
        .locked()
        .values()
        .map(|(t, _)| t.snapshot())
        .collect();
    // The sampler's latest reading; NVML is only opened once, by it.
    let reading = shared.reading();
    let gpus = match &reading {
        Some(r) => r.gpus.clone(),
        None => tokio::task::spawn_blocking(|| forge_core::Monitor::new().gpus())
            .await
            .unwrap_or_default(),
    };
    // Which project each running task and each approval belongs to, so
    // the window can show one project at a time.
    let mut task_projects = serde_json::Map::new();
    // And which epic, so an epic's page and list show what waits for you.
    let mut task_epics = serde_json::Map::new();
    let ids = running
        .iter()
        .map(|r| r.task_id)
        .chain(
            store
                .list_approvals(Some(ApprovalStatus::Pending))?
                .iter()
                .map(|a| a.task_id),
        )
        .collect::<Vec<i64>>();
    // And each one's title, for the Inbox list.
    let mut task_titles = serde_json::Map::new();
    for id in ids {
        if let Some(t) = store.get_task(id)? {
            task_titles.insert(id.to_string(), json!(t.title));
            task_projects.insert(id.to_string(), json!(t.project));
            if let Some(e) = t.epic_id {
                task_epics.insert(id.to_string(), json!(e));
            }
        }
    }
    // Every queued task, with why it has not started.
    let mut queued_list = store.tasks_with_status(TaskStatus::Queued)?;
    queued_list.extend(store.tasks_with_status(TaskStatus::HandedBack)?);
    queued_list.sort_by_key(|t| t.id);
    let all = store.list_tasks(None)?;
    let queue_why = {
        let reasons = shared.waiting_reasons.locked().clone();
        crate::gui_api::queue_reasons(&all, &reasons)
    };
    let to_read = crate::gui_api::to_read(&store, &all)?;
    let queued_tasks: Vec<Value> = queued_list
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "project": t.project,
                "status": t.status,
                "bump": t.bump,
                "not_before": t.not_before,
                "why": queue_why.get(&t.id),
            })
        })
        .collect();
    Ok(Json(json!({
        "running": running,
        "queued": queued_list.len(),
        "waiting": store
            .tasks_with_status(TaskStatus::Waiting)?
            .into_iter()
            .map(|t| {
                let why = forge_core::waiting::for_task(&store, &t).ok().flatten();
                let mut v = json!(t);
                // What it asks, or proposes, so Home can answer it in place.
                if why.as_ref().is_some_and(|w| w.kind == "question") {
                    v["asked"] = open_question(&store, &t).unwrap_or(Value::Null);
                }
                v["proposal"] = json!(forge_core::steps::open_proposal(&store, &t).ok().flatten());
                v["web_offer"] = json!(store
                    .list_notes(t.id)
                    .is_ok_and(|n| web_offer(&shared, &t, &n)));
                v["waiting"] = json!(why);
                v
            })
            .collect::<Vec<_>>(),
        // Models the scout tried, waiting for Keep or Remove.
        "scout_decide": crate::scout_api::to_decide(&store)?,
        // Epic plans waiting for your answers and OK.
        "epic_reviews": store
            .list_epics()?
            .into_iter()
            .filter(|e| !e.archived && e.stage == "review" && e.proposal.is_some())
            .map(|e| {
                let p = e.proposal.as_ref().map(|p| &p.plan);
                json!({
                    "id": e.id, "goal": e.goal, "project": e.project,
                    "questions": p.map_or(0, |p| p.questions.len()),
                    "steps": p.map_or(0, |p| p.tasks.len()),
                    "planner_task": e.planner_task,
                })
            })
            .collect::<Vec<_>>(),
        // Paused by you, waiting for Resume.
        "paused": store
            .tasks_with_status(TaskStatus::Paused)?
            .into_iter()
            .map(|t| json!({"id": t.id, "title": t.title, "project": t.project, "updated_at": t.updated_at}))
            .collect::<Vec<_>>(),
        "pending_approvals": store.list_approvals(Some(ApprovalStatus::Pending))?,
        "suggested": suggested_tasks(&store)?,
        "missed_schedules": *shared.missed.locked(),
        // Which project each running task and each approval belongs to,
        // so the window can show one project at a time.
        "task_projects": task_projects,
        "task_titles": task_titles,
        "to_read": to_read,
        "task_epics": task_epics,
        "backends": shared.env.config.backends.iter().map(|b| json!({"name": b.name, "cloud": b.cloud})).collect::<Vec<_>>(),
        "quiet_hours": match store.get_setting("quiet_hours")? {
            Some(Value::String(h)) if !h.is_empty() => Some(h),
            _ => None,
        },
        "gpus": gpus,
        "reading": reading,
        "waiting_reasons": queue_why,
        "queued_tasks": queued_tasks,
        "limits": shared.env.config.limits,
        "cloud_ready": shared.env.config.cloud.backend.is_some(),
        "stepping_aside": *shared.stepping_aside.locked(),
        "problems_unseen": store.unseen_problems()?,
        "noticed": crate::noticed_api::showing(&store, 5),
        "bench": forge_core::bench::headline(&store).ok().flatten(),
        "currency": forge_core::costs::effective(&store, &shared.env.config.costs)?.currency,
        "cloud_backend": shared.env.config.cloud.backend,
        "cloud_backends": shared
            .env
            .config
            .backends
            .iter()
            .filter(|b| b.cloud)
            .map(|b| b.name.clone())
            .collect::<Vec<_>>(),
        "on_hold": *shared.on_hold.locked(),
        "tray": shared.tray_running(),
        "tray_notify": crate::gui_api::tray_notify(&store)?,
        "tray_report": *shared.tray_report.locked(),
        "latest_notice": shared.notices.locked().back().map(|n| n.id),
        "agents": agents_now(&shared),
        "version": forge_core::update::CURRENT_VERSION,
        "update_available": *shared.update.locked(),
        "update_checked": *shared.update_checked.locked(),
    })))
}

/// The other PCs' last GPU readings, asking again in the background when
/// they are over 5 seconds old. A PC that is off made every status call
/// wait out a 5-second timeout before; now only the background ask waits.
fn agents_now(shared: &Arc<Shared>) -> Value {
    let mut cached = shared.agent_reports.locked();
    let stale = cached
        .0
        .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5));
    if stale
        && shared
            .env
            .config
            .backends
            .iter()
            .any(|b| b.agent_url.is_some())
    {
        // Marked as asked now, so only one ask is out at a time.
        cached.0 = Some(std::time::Instant::now());
        let shared = shared.clone();
        tokio::spawn(async move {
            let fresh = agents(&shared).await;
            let mut c = shared.agent_reports.locked();
            c.0 = Some(std::time::Instant::now());
            c.1 = fresh;
        });
    }
    cached.1.clone()
}

/// GPU readings from the agents on other PCs.
async fn agents(shared: &Shared) -> Value {
    let mut out = Vec::new();
    for b in shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.agent_url.is_some())
    {
        let entry = match forge_core::agent::report(b, &shared.env.secrets).await {
            Ok(Some(r)) => json!({"backend": b.name, "report": r}),
            Ok(None) => continue,
            Err(e) => json!({"backend": b.name, "error": format!("{e:#}")}),
        };
        out.push(entry);
    }
    Value::Array(out)
}

#[derive(Deserialize, Default)]
struct Shutdown {
    /// Stop running tasks too; they are queued again for after the restart.
    #[serde(default)]
    force: bool,
}

/// Stop the service, e.g. to install an update. Main PC only. Refuses while
/// tasks run unless `force`, which puts them back in the queue.
async fn shutdown(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    body: Option<Json<Shutdown>>,
) -> ApiResult {
    require_local(&device)?;
    let force = body.map(|b| b.0.force).unwrap_or_default();
    let running = shared.running.locked().len();
    if running > 0 && !force {
        return Err(conflict(&format!(
            "{running} task(s) are running; wait for them or stop anyway (they will run again afterwards)"
        )));
    }
    let requeued = crate::worker::requeue_running(&shared, "Forge stopped to update")?;
    forge_core::problems::mark_stopping(&shared.paths.data_dir);
    shared.shutdown.notify_one();
    Ok(Json(json!({ "stopping": true, "requeued": requeued })))
}

#[derive(Deserialize)]
struct TaskQuery {
    status: Option<String>,
    project: Option<String>,
    /// Also give the newest tasks' conversations (the Expanded view).
    #[serde(default)]
    expand: bool,
}

/// How many tasks get their conversation in the Expanded list.
const EXPANDED_TASKS: usize = 40;

/// A task as a conversation, oldest first: what you asked, your messages
/// and answers, and each run's answer, question or error with its stats.
pub(crate) fn conversation(
    shared: &Shared,
    store: &Store,
    task: &Task,
) -> anyhow::Result<Vec<Value>> {
    let mut out: Vec<(chrono::DateTime<chrono::Utc>, Value)> = Vec::new();
    let ask = if task.spec.trim().is_empty() {
        task.title.trim()
    } else {
        task.spec.trim()
    };
    out.push((
        task.created_at,
        json!({"who": "you", "kind": "ask", "body": ask}),
    ));
    for n in store.list_notes(task.id)? {
        // Shown in their own places on the task page.
        if matches!(
            n.kind.as_str(),
            "checklist"
                | forge_core::steps::PROPOSAL_NOTE
                | forge_core::steps::WHOLE_NOTE
                | forge_core::feedback::ASK_CLAUDE_NOTE
                | forge_core::feedback::ASK_CLAUDE_DONE_NOTE
        ) {
            continue;
        }
        let who = match (n.author.as_str(), n.kind.as_str()) {
            ("you", "attachment") => "you",
            (_, forge_core::runner::SUGGESTED_NOTE) => "forge",
            ("you", _) => "you",
            (_, "question") => "ask",
            ("forge", _) => "forge",
            _ => "model",
        };
        let body = if n.kind == "attachment" {
            format!("Attached: {}", n.body.trim())
        } else {
            n.body.trim().to_string()
        };
        out.push((
            n.at,
            json!({"who": who, "kind": n.kind, "body": body, "author": n.author}),
        ));
    }
    let costs = forge_core::costs::runs(
        store,
        &shared.env.config,
        chrono::DateTime::<chrono::Utc>::MIN_UTC,
        Some(task.id),
    )?;
    // Questions with answers to pick from, by their text.
    let mut asked: std::collections::HashMap<String, Value> = Default::default();
    for r in store.list_runs(Some(task.id))? {
        let events = store.list_events(r.id)?;
        for e in events.iter().filter(|e| e.kind == "question") {
            if let (Some(q), Some(a)) = (e.data["question"].as_str(), e.data.get("asked")) {
                asked.insert(q.trim().to_string(), a.clone());
            }
        }
        let why = events
            .iter()
            .find(|e| e.kind == "route")
            .map(|e| e.data["why"].clone());
        // How each file was read (see forge_core::reading).
        let read: Vec<&Value> = events
            .iter()
            .filter(|e| e.kind == "read")
            .map(|e| &e.data)
            .collect();
        let stats = json!({
            "run_id": r.id, "model": r.model, "backend": r.backend, "outcome": r.outcome,
            "total_ms": r.total_ms, "prompt_tokens": r.prompt_tokens,
            "completion_tokens": r.completion_tokens, "tokens_per_second": r.tokens_per_second,
            "cost": costs.iter().find(|c| c.run_id == r.id), "why": why, "read": read,
        });
        let Some(at) = r.finished_at else {
            out.push((
                r.started_at,
                json!({"who": "working", "kind": "running", "body": "", "run": stats}),
            ));
            continue;
        };
        // A question is already in the notes.
        if r.outcome.as_deref() == Some("waiting") {
            continue;
        }
        let text = r.output.trim();
        if !text.is_empty() {
            out.push((
                at,
                json!({"who": "model", "kind": "answer", "body": text, "run": stats}),
            ));
        } else if let Some(e) = r.error.as_deref().filter(|e| !e.trim().is_empty()) {
            out.push((
                at,
                json!({"who": "error", "kind": "error", "body": e.trim(), "run": stats}),
            ));
        }
    }
    for (_, v) in out.iter_mut() {
        if v["who"] == "ask" {
            if let Some(a) = v["body"].as_str().and_then(|b| asked.get(b.trim())) {
                v["asked"] = a.clone();
            }
        }
    }
    out.sort_by_key(|(at, _)| *at);
    Ok(out
        .into_iter()
        .map(|(at, mut v)| {
            v["at"] = json!(at);
            v
        })
        .collect())
}

async fn list_tasks(State(shared): State<Arc<Shared>>, Query(q): Query<TaskQuery>) -> ApiResult {
    let store = shared.store()?;
    let tasks = match q.status {
        Some(s) => store
            .tasks_with_status(s.parse()?)?
            .into_iter()
            .filter(|t| q.project.as_deref().is_none_or(|p| t.project == p))
            .collect(),
        None => store.list_tasks(q.project.as_deref())?,
    };
    if !q.expand {
        return Ok(Json(json!(tasks)));
    }
    let mut tasks = tasks;
    tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
    let out: Vec<Value> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut v = json!(t);
            if i < EXPANDED_TASKS {
                v["conversation"] = json!(conversation(&shared, &store, t).unwrap_or_default());
            }
            v
        })
        .collect();
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
struct AddTask {
    project: String,
    title: String,
    #[serde(default)]
    spec: String,
    kind: Option<String>,
    model: Option<String>,
    backend: Option<String>,
    profile: Option<String>,
    reviewer: Option<String>,
    role: Option<String>,
    #[serde(default = "yes")]
    queue: bool,
    /// How it runs Python: "shared", "own" or "off".
    #[serde(default)]
    python: String,
    python_profile: Option<String>,
    /// Start later: "tonight", "in 2 hours", "tomorrow at 6am".
    #[serde(default)]
    at: Option<String>,
    /// Doc packs to search, on top of the project's and role's.
    #[serde(default)]
    docs: Vec<String>,
    /// Two minds: two models answer, then a merge (see `minds.rs`).
    #[serde(default)]
    minds: bool,
}

fn yes() -> bool {
    true
}

async fn add_task(State(shared): State<Arc<Shared>>, Json(mut b): Json<AddTask>) -> ApiResult {
    // "@tester check the importer" hands the task to that role.
    if b.role.is_none() {
        if let Some((role, rest)) = forge_core::roles::mention(&shared.env.config.roles, &b.title) {
            if !rest.is_empty() {
                b.title = rest;
            }
            b.role = Some(role);
        }
    }
    // The project's defaults fill in what the task leaves out.
    if let Some(p) = shared.store()?.get_project(b.project.trim())? {
        let d = p.defaults;
        if b.role.is_none() {
            b.role = d.role;
        }
        if b.profile.is_none() {
            b.profile = d.profile;
        }
        if b.backend.is_none() {
            b.backend = d.backend;
        }
        if b.python.is_empty() {
            if let Some(py) = d.python {
                let (mode, prof) = match py.split_once(':') {
                    Some((m, p)) => (m.to_string(), Some(p.to_string())),
                    None => (py, None),
                };
                b.python = mode;
                if b.python_profile.is_none() {
                    b.python_profile = prof;
                }
            }
        }
    }
    // An ask with a link, a repository or "look up" that says nothing about
    // what it may do would get the chat profile, which has no web: give it
    // the research one (read the web, write notes in its own folder).
    let mut web_why = None;
    if b.profile.is_none()
        && b.role.is_none()
        && shared.env.config.default_profile.is_none()
        && b.kind
            .as_deref()
            .is_none_or(|k| k == "task" || k.is_empty())
    {
        if let Some(why) = forge_core::permissions::web_reason(&format!("{}\n{}", b.title, b.spec))
        {
            b.profile = Some("research".into());
            web_why = Some(why);
        }
    }
    if let Some(p) = &b.profile {
        forge_core::permissions::find_profile(&shared.env.config.profiles, p)?;
    }
    if let Some(be) = &b.backend {
        shared.env.config.pick(Some(be))?;
    }
    if let Some(r) = &b.role {
        forge_core::roles::find_role(&shared.env.config.roles, r)?;
    }
    let sandbox = sandbox_api::choice(&shared, &b.python, b.python_profile.as_deref())?;
    let lib = forge_core::docs::Library::new(&shared.env.data_dir);
    for d in &b.docs {
        lib.get(d)?;
    }
    // "away": start when you have left the PC for a while.
    let away = b.at.as_deref().is_some_and(|a| {
        matches!(
            a.trim().to_lowercase().as_str(),
            "away" | "when i'm away" | "when away"
        )
    });
    let not_before = if away {
        None
    } else {
        crate::schedule_api::parse_at(b.at.as_deref())?
    };
    let store = shared.store()?;
    let mut task = store.add_task(&NewTask {
        project: b.project,
        title: b.title,
        spec: b.spec,
        kind: b.kind,
        model: b.model,
        backend: b.backend,
        profile: b.profile,
        reviewer: b.reviewer,
        role: b.role,
        queued: b.queue,
        sandbox,
        ..Default::default()
    })?;
    if not_before.is_some() {
        store.set_not_before(task.id, not_before)?;
        task.not_before = not_before;
    }
    if away {
        store.set_away(task.id, true)?;
        task.away = true;
    }
    if b.minds && forge_core::minds::allowed(&task) {
        store.set_task_minds(task.id, 1)?;
        task.minds = 1;
    }
    if !b.docs.is_empty() {
        let mut links = forge_core::docs::Links::load(&store)?;
        links.set_for_task(task.id, b.docs);
        links.save(&store)?;
    }
    if let Some(why) = web_why {
        store.add_note(
            task.id,
            "forge",
            "message",
            &format!("This task may read the web (the research permissions) because {why}. Change it on this page before it starts if it should not."),
        )?;
    }
    shared.wake.notify_one();
    let mut out = json!(task);
    out["web_why"] = json!(web_why);
    Ok(Json(out))
}

/// "Allow web for this task and run again": a task that handed back for
/// want of the web gets the research permissions (or keeps its own, if
/// they already reach the web) and runs again.
async fn allow_web(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status == TaskStatus::Running {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is already running".into(),
        ));
    }
    let now = shared.env.profile_for(&task)?;
    let profile = if forge_core::permissions::reaches_web(&now) {
        now.name.clone()
    } else {
        store.set_task_profile(id, Some("research"))?;
        "research".to_string()
    };
    store.add_note(
        id,
        "you",
        "message",
        "You may use the web for this task now (web_search, web_fetch and get_repo for public repositories). Carry on from where you stopped.",
    )?;
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"queued": id, "profile": profile})))
}

/// Whether the task page offers "Allow web and run again": the task can't
/// reach the web, isn't running, and it or you asked for the web.
fn web_offer(shared: &Shared, task: &Task, notes: &[forge_core::store::Note]) -> bool {
    if task.status == TaskStatus::Running || task.status == TaskStatus::Queued {
        return false;
    }
    let Ok(p) = shared.env.profile_for(task) else {
        return false;
    };
    if forge_core::permissions::reaches_web(&p) {
        return false;
    }
    let last_you = notes.iter().rev().find(|n| n.author == "you");
    let handed = notes
        .iter()
        .rev()
        .find(|n| n.kind == "hand-back")
        .is_some_and(|n| {
            let b = n.body.to_lowercase();
            [
                "web",
                "internet",
                "network",
                "url",
                "online",
                "browse",
                "fetch",
                "repository",
                "clone",
            ]
            .iter()
            .any(|w| b.contains(w))
        });
    handed
        || last_you.is_some_and(|n| forge_core::permissions::asks_for_web(&n.body))
        || forge_core::permissions::web_reason(&format!("{}\n{}", task.title, task.spec)).is_some()
}

async fn get_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let (live, now) = shared
        .running
        .locked()
        .get(&id)
        .map(|(t, _)| {
            (
                Some(t.live.clone()),
                json!({"step": t.step, "steps": t.steps, "context": t.context, "started_at": t.started_at}),
            )
        })
        .unwrap_or((None, Value::Null));
    let runs = store.list_runs(Some(id))?;
    let notes = store.list_notes(id)?;
    // Why each run got its model, as the router said.
    let mut why_model = serde_json::Map::new();
    for r in &runs {
        if let Some(e) = store
            .list_events(r.id)?
            .into_iter()
            .find(|e| e.kind == "route")
        {
            why_model.insert(r.id.to_string(), e.data["why"].clone());
        }
    }
    let skill = forge_core::reputation::skill_for(
        task.role.as_deref(),
        &task.kind,
        &task.title,
        &task.spec,
    );
    Ok(Json(json!({
        "task": task,
        "skill": skill,
        "why_model": why_model,
        "web_offer": web_offer(&shared, &task, &notes),
        "closed": is_closed(&notes),
        // A plan this task wrote that waits on the epic's page for you.
        "epic_review": match task.epic_id {
            Some(e) if matches!(task.kind.as_str(), "plan" | "replan") => store
                .get_epic(e)?
                .filter(|e| e.stage == "review" && !e.archived)
                .and_then(|e| e.proposal.map(|p| json!({"epic": e.id, "questions": p.plan.questions.len(), "steps": p.plan.tasks.len()}))),
            _ => None,
        },
        "notes": notes,
        "runs": runs,
        "costs": forge_core::costs::runs(
            &store,
            &shared.env.config,
            chrono::DateTime::<chrono::Utc>::MIN_UTC,
            Some(id),
        )?,
        "live": live,
        // What it is doing now, for the Working now panel.
        "now": now,
        "waiting": forge_core::waiting::for_task(&store, &task)?,
        // Steps split from this one, and the step this one was split from.
        "children": store
            .children_of(id)?
            .iter()
            .map(|c| json!({"id": c.id, "title": c.title, "status": c.status, "wait_for": c.wait_for, "role": c.role, "model": c.model}))
            .collect::<Vec<_>>(),
        "parent": match task.parent_id {
            Some(p) => store.get_task(p)?.map(|p| json!({"id": p.id, "title": p.title})),
            None => None,
        },
        "may_split": forge_core::steps::may_split(&store, &task),
        // Two minds: the two answers this task merges.
        "minds": minds_of(&store, &task)?,
        "proposal": forge_core::steps::open_proposal(&store, &task)?,
        "checklist": checklist(&store, &task)?,
        // What "done" meant and what was shown, and the Ask Claude card.
        "feedback": crate::feedback_api::for_task(&shared, &store, &task)?,
        "docs": crate::docs_api::for_task(&shared, &task),
        "conversation": conversation(&shared, &store, &task)?,
    })))
}

/// The two answers a Two minds task merges, with what each said.
fn minds_of(store: &forge_core::store::Store, task: &Task) -> anyhow::Result<Vec<Value>> {
    if task.minds != 1 {
        return Ok(Vec::new());
    }
    let grades = store.latest_grades()?;
    let mut out = Vec::new();
    for c in store.children_of(task.id)?.iter().filter(|c| c.minds == 2) {
        let run = store
            .list_runs(Some(c.id))?
            .into_iter()
            .filter(|r| !r.output.trim().is_empty())
            .max_by_key(|r| r.id);
        out.push(json!({
            "id": c.id,
            "title": c.title,
            "status": c.status,
            "model": run.as_ref().map(|r| r.model.clone()).or(c.model.clone()),
            "answer": run.as_ref().map(|r| forge_core::tools::truncate_middle(
                forge_core::variety::strip_thinking(&r.output), 2500)),
            "score": run.as_ref().and_then(|r| grades.get(&r.id)).and_then(|g| g.score),
        }));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct SetMinds {
    on: bool,
}

/// Turn Two minds on or off for a task that has not made its two answers.
async fn set_task_minds(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<SetMinds>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if !forge_core::minds::allowed(&task) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Two minds is for ordinary tasks and steps, not an epic's planning or final check."
                .into(),
        ));
    }
    if !store.children_of(id)?.is_empty() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this task already has its two answers (or parts); run it again as it is".into(),
        ));
    }
    store.set_task_minds(id, if b.on { 1 } else { 0 })?;
    Ok(Json(json!({"task": id, "minds": b.on})))
}

/// Settings › Two minds: the model that merges.
async fn minds_settings(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(
        json!({"settings": forge_core::minds::load(&shared.store()?)?}),
    ))
}

async fn save_minds_settings(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<forge_core::minds::Settings>,
) -> ApiResult {
    Ok(Json(
        json!({"settings": forge_core::minds::save(&shared.store()?, &s)?}),
    ))
}

#[derive(Deserialize)]
struct SetModel {
    /// None or empty: let Forge pick the best model for the task.
    model: Option<String>,
}

/// Choose the model a task runs on next, or hand the choice back to Forge.
async fn set_task_model(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<SetModel>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status == TaskStatus::Running {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is running; change its model once it stops".into(),
        ));
    }
    let model = b.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
    store.set_task_model(id, model)?;
    Ok(Json(json!({"task": id, "model": model})))
}

#[derive(Deserialize)]
struct SetPlace {
    /// A place from forge.toml; none lets Forge pick when there is room.
    backend: Option<String>,
}

/// Move a task that has not started to another place to run: another PC,
/// the cloud, or wherever has room. Used by the Board. Its model is left
/// for Forge to pick there, since the one it had may not be on that PC.
async fn set_task_place(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<SetPlace>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is running; move it once it stops".into(),
        ));
    }
    let backend = b
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty());
    if let Some(name) = backend {
        let known = shared.env.config.find(name).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "there is no place called '{name}'; the places are: {}",
                    shared
                        .env
                        .config
                        .backends
                        .iter()
                        .map(|b| b.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })?;
        if known.kind == forge_core::backend::BackendKind::Human {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "a model can't hand a task to you this way; answer or reply to it instead".into(),
            ));
        }
    }
    if task.backend.as_deref() != backend {
        store.set_task_backend(id, backend)?;
        if task.model.is_some() {
            store.set_task_model(id, None)?;
        }
        shared.wake.notify_one();
    }
    Ok(Json(json!({"task": id, "backend": backend})))
}

async fn queue_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status == TaskStatus::Running {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is already running".into(),
        ));
    }
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"queued": id})))
}

#[derive(Deserialize)]
struct AddNote {
    #[serde(default = "message")]
    kind: String,
    body: String,
    /// Also save it to memory, so models are told it next time.
    #[serde(default)]
    remember: bool,
    /// A follow-up: run the task again with this message, carrying on from
    /// what it said before.
    #[serde(default)]
    run: bool,
}

fn message() -> String {
    "message".into()
}

/// Your message on a task: a correction, an answer, an attachment. An
/// answer to a waiting task queues it again.
async fn add_note(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<AddNote>,
) -> ApiResult {
    if !matches!(
        b.kind.as_str(),
        "message" | "correction" | "answer" | "attachment"
    ) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("unknown note kind '{}'", b.kind),
        ));
    }
    if b.kind == "attachment" && device.role != "local" {
        // A remote device can share links, but not paths on this PC.
        if !(b.body.starts_with("http://") || b.body.starts_with("https://")) {
            return Err(forbidden(
                "from another device you can attach web links; attach files on the main PC",
            ));
        }
    }
    let store = shared.store()?;
    // The question this answers, for the memory fact.
    let asked = store
        .list_notes(id)?
        .into_iter()
        .rev()
        .find(|n| n.kind == "question")
        .map(|n| n.body);
    let note = store.add_note(id, "you", &b.kind, &b.body)?;
    let task = store.get_task(id)?.expect("note was added");
    let mut remembered = Value::Null;
    if b.remember && matches!(b.kind.as_str(), "answer" | "correction" | "message") {
        let body = match (&b.kind[..], asked) {
            ("answer", Some(q)) => {
                format!("Asked \"{}\", they answered: {}", q.trim(), b.body.trim())
            }
            _ => b.body.trim().to_string(),
        };
        let fact = shared.env.memory(&store).and_then(|m| {
            m.add(
                &forge_core::memory::NewFact {
                    body,
                    kind: "preference".into(),
                    source: format!("task:{id}"),
                    confidence: "high".into(),
                    tags: vec![forge_core::runner::ABOUT_YOU_TAG.into()],
                    pending: false,
                    privacy: None,
                },
                &shared.env.secrets,
            )
        });
        remembered = match fact {
            Ok(f) => json!({"id": f.id}),
            Err(e) => json!({"error": format!("{e:#}")}),
        };
    }
    let mut requeued = false;
    // A reply on a step that was yours to do: a model picks it up, takes
    // your reply as your decision (or answers your question) and finishes
    // the step, so an epic carries on instead of waiting for Mark done.
    let yours = task.backend.as_deref() == Some("you");
    if yours
        && task.status == TaskStatus::Waiting
        && matches!(b.kind.as_str(), "message" | "answer" | "correction")
    {
        store.set_task_backend(id, None)?;
        store.add_note(
            id,
            "forge",
            "message",
            "You replied, so a model takes this step from here: it goes with what you said, answers any question, and finishes the step.",
        )?;
        store.set_task_status(id, TaskStatus::Queued)?;
        shared.wake.notify_one();
        return Ok(Json(
            json!({"note": note, "requeued": true, "remembered": remembered, "handed_to_model": true}),
        ));
    }
    let finished = matches!(
        task.status,
        TaskStatus::Done
            | TaskStatus::Failed
            | TaskStatus::HandedBack
            | TaskStatus::Cancelled
            | TaskStatus::Ready
            | TaskStatus::NeedsReview
    ) && task.backend.as_deref() != Some("you");
    if b.kind != "attachment" && (task.status == TaskStatus::Waiting || (b.run && finished)) {
        store.set_task_status(id, TaskStatus::Queued)?;
        shared.wake.notify_one();
        requeued = true;
    }
    Ok(Json(
        json!({"note": note, "requeued": requeued, "remembered": remembered}),
    ))
}

async fn stop_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    crate::worker::stop_task(&shared, id, "stopped by you")?;
    Ok(Json(json!({"stopped": id})))
}

/// Pause a task: a running one stops where it is, a queued or waiting one
/// does not start. Nothing is lost; Resume carries on.
async fn pause_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    match task.status {
        TaskStatus::Running | TaskStatus::Checking => {
            drop(store);
            crate::worker::pause_running(&shared, id)?;
        }
        TaskStatus::Queued
        | TaskStatus::Ready
        | TaskStatus::Draft
        | TaskStatus::HandedBack
        | TaskStatus::Waiting
        | TaskStatus::Blocked
        | TaskStatus::Failed => {
            store.set_task_status(id, TaskStatus::Paused)?;
            drop(store);
        }
        s => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("task {id} is {}, so there is nothing to pause", s.as_str()),
            ))
        }
    }
    shared.set_waiting_reason(id, None);
    shared.store()?.add_note(
        id,
        "forge",
        "message",
        "Paused by you. What it has done so far is kept; Resume carries on from there.",
    )?;
    Ok(Json(json!({"paused": id})))
}

#[derive(Deserialize, Default)]
struct Resume {
    /// "tonight", "tomorrow at 8am"…; empty for now.
    #[serde(default)]
    at: Option<String>,
}

async fn resume_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    body: Option<Json<Resume>>,
) -> ApiResult {
    let b = body.map(|b| b.0).unwrap_or_default();
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status != TaskStatus::Paused {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("task {id} is {}, not paused", task.status.as_str()),
        ));
    }
    let at = crate::schedule_api::parse_at(b.at.as_deref().filter(|a| !a.trim().is_empty()))?;
    store.set_not_before(id, at)?;
    store.add_note(
        id,
        "you",
        "message",
        "Carry on from where you stopped before the pause.",
    )?;
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"resumed": id, "not_before": at})))
}

/// Close a conversation: it is finished, leaves the Inbox, and a waiting
/// question or a retry is dropped. Reply, or Reopen, to carry on.
async fn close_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "it is still working: pause or cancel it first".into(),
        ));
    }
    if !task.status.is_finished() {
        for run in store.list_runs(Some(id))? {
            store.expire_approvals(Some(run.id))?;
        }
        store.set_task_status(id, TaskStatus::Done)?;
        shared.set_waiting_reason(id, None);
    }
    store.add_note(id, "forge", "closed", "Closed by you.")?;
    drop(store);
    crate::gui_api::mark_read(&shared, &[id])?;
    Ok(Json(json!({"closed": id})))
}

async fn reopen_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    store.add_note(
        id,
        "forge",
        "message",
        "Reopened by you. Reply to carry on.",
    )?;
    Ok(Json(json!({"reopened": id})))
}

/// Closed: the last note is "Closed by you", with nothing after it.
fn is_closed(notes: &[forge_core::store::Note]) -> bool {
    notes
        .iter()
        .max_by_key(|n| n.id)
        .is_some_and(|n| n.kind == "closed")
}

/// Cancel a task that is not running: one that has not started (such as a
/// follow-up a model suggested), or one waiting on you, handed back or
/// failed. A running task is stopped instead.
async fn drop_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let started = !matches!(
        task.status,
        TaskStatus::Ready | TaskStatus::Draft | TaskStatus::Queued
    );
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        drop(store);
        crate::worker::stop_task(&shared, id, "cancelled by you")?;
        return Ok(Json(json!({"dropped": id})));
    }
    if matches!(task.status, TaskStatus::Done | TaskStatus::Cancelled) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("task {id} is already {}", task.status.as_str()),
        ));
    }
    // Its questions and approvals are no longer waiting for you.
    for run in store.list_runs(Some(id))? {
        store.expire_approvals(Some(run.id))?;
    }
    store.set_task_status(id, TaskStatus::Cancelled)?;
    shared.set_waiting_reason(id, None);
    store.add_note(
        id,
        "forge",
        "message",
        if started {
            "Cancelled by you."
        } else {
            "Dropped by you."
        },
    )?;
    Ok(Json(json!({"dropped": id})))
}

#[derive(Deserialize)]
struct Done {
    #[serde(default)]
    result: String,
}

/// You finished a task that was assigned to you.
async fn done_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Done>,
) -> ApiResult {
    let mut store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let backend = task.backend.clone().unwrap_or_else(|| "you".into());
    let run = forge_core::runner::complete_by_human(&mut store, id, &backend, &b.result)?;
    Ok(Json(json!({"run_id": run})))
}

async fn run_events(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(shared.store()?.list_events(id)?)))
}

#[derive(Deserialize)]
struct ApprovalQuery {
    status: Option<String>,
}

async fn list_approvals(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<ApprovalQuery>,
) -> ApiResult {
    let status = q.status.map(|s| s.parse::<ApprovalStatus>()).transpose()?;
    Ok(Json(json!(shared.store()?.list_approvals(status)?)))
}

#[derive(Deserialize)]
struct Decide {
    allow: bool,
    note: Option<String>,
    /// Also always allow this kind of command from now on.
    #[serde(default)]
    always: bool,
}

/// Approve or refuse an action. A run that is still waiting carries on at
/// once; a task that was set aside is queued to resume.
async fn decide(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<Decide>,
) -> ApiResult {
    let store = shared.store()?;
    if b.allow && b.always {
        let offered = store
            .get_approval(id)?
            .and_then(|a| a.details)
            .is_some_and(|d| !d.always.is_empty());
        if !offered {
            return Err(anyhow::anyhow!(
                "this action can't be always allowed: only commands that stay in the task folder and don't delete, install or use the internet can. Press Allow instead."
            )
            .into());
        }
    }
    let approval = store.decide_approval(id, b.allow, &device.name, b.note.as_deref())?;
    let resumed_live = carry_on(
        &shared,
        &store,
        &approval,
        b.allow,
        &device.name,
        b.note.clone(),
    )?;
    // "Always allow": remember the kind, and let other waiting commands of
    // the same kinds go ahead too.
    let mut also_allowed = Vec::new();
    let mut added = Vec::new();
    if b.allow && b.always {
        let kinds = approval
            .details
            .as_ref()
            .map(|d| d.always.clone())
            .unwrap_or_default();
        let mut rules = forge_core::allow::CommandRules::load(&store);
        let example = approval
            .details
            .as_ref()
            .map(|d| d.command.clone())
            .unwrap_or_default();
        added = rules.add(&kinds, &example, &device.name);
        rules.save(&store)?;
        for other in store.list_approvals(Some(ApprovalStatus::Pending))? {
            let covered = other.details.as_ref().is_some_and(|d| {
                !d.always.is_empty() && d.always.iter().all(|k| rules.allows_kind(k))
            });
            if covered {
                let by = format!("{} (always allow)", device.name);
                let a = store.decide_approval(other.id, true, &by, None)?;
                carry_on(&shared, &store, &a, true, &by, None)?;
                also_allowed.push(other.id);
            }
        }
    }
    Ok(Json(
        json!({"approval": approval, "resumed_live": resumed_live, "always_added": added, "also_allowed": also_allowed}),
    ))
}

/// Tell a waiting run the answer, or queue its task to resume.
fn carry_on(
    shared: &Arc<Shared>,
    store: &forge_core::store::Store,
    approval: &forge_core::store::Approval,
    allow: bool,
    by: &str,
    note: Option<String>,
) -> anyhow::Result<bool> {
    let id = approval.id;
    let sender = shared.approvals.locked().remove(&id);
    let resumed_live = match sender {
        Some(tx) => {
            let answer = if allow {
                Answer::Allow { by: by.to_string() }
            } else {
                Answer::Deny {
                    by: by.to_string(),
                    note,
                }
            };
            tx.send(answer).is_ok()
        }
        None => false,
    };
    if !resumed_live {
        if let Some(task) = store.get_task(approval.task_id)? {
            if task.status == TaskStatus::Waiting {
                store.set_task_status(task.id, TaskStatus::Queued)?;
                shared.wake.notify_one();
            }
        }
    }
    Ok(resumed_live)
}

async fn list_devices(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    Ok(Json(json!(shared.store()?.list_devices()?)))
}

#[derive(Deserialize)]
struct Pair {
    name: String,
    /// Where the device will open Forge, such as this PC's Tailscale name.
    /// With it, the answer carries a link and a QR code to scan.
    #[serde(default)]
    address: Option<String>,
}

#[derive(Deserialize)]
struct NoticeIn {
    #[serde(default)]
    title: Option<String>,
    body: String,
    /// done, failed or info (the default).
    #[serde(default)]
    kind: Option<String>,
}

/// Send yourself a notification, as `forge notify` does: in the tray, the
/// window and through ntfy, like Forge's own.
async fn send_notice(State(shared): State<Arc<Shared>>, Json(b): Json<NoticeIn>) -> ApiResult {
    let body: String = b.body.trim().chars().take(2000).collect();
    if body.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "say what the notification is about".into(),
        ));
    }
    let title: String = b
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Forge")
        .chars()
        .take(120)
        .collect();
    let tags = match b.kind.as_deref() {
        Some("done") => "white_check_mark",
        Some("failed") => "x",
        _ => "bell",
    };
    shared.notify(&title, &body, tags).await;
    Ok(Json(json!({"sent": true})))
}

/// The address a phone or iPad can reach this PC at through Tailscale.
async fn device_address(Extension(device): Extension<Device>) -> ApiResult {
    require_local(&device)?;
    Ok(Json(crate::pairing::tailscale().await))
}

/// Pair a new device. The token is shown once.
async fn pair_device(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Pair>,
) -> ApiResult {
    require_local(&device)?;
    let name = b.name.trim();
    if name.is_empty() || name == crate::auth::LOCAL_DEVICE {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "choose a name for the device, like 'phone'".into(),
        ));
    }
    let token = new_token()?;
    shared
        .store()?
        .add_device(name, &hash_token(&token), "remote")?;
    let address = b
        .address
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());
    let (link, qr) = match address {
        Some(a) => {
            let link = crate::pairing::link(a, &token);
            let qr = crate::pairing::qr_svg(&link)?;
            (Some(link), Some(qr))
        }
        None => (None, None),
    };
    Ok(Json(
        json!({"name": name, "token": token, "link": link, "qr": qr}),
    ))
}

async fn revoke_device(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.revoke_device(&name)?;
    Ok(Json(json!({"revoked": name})))
}

/// The question a waiting task asks, with the answers it offers, if it
/// asked one with the ask_human tool.
pub(crate) fn open_question(store: &Store, task: &Task) -> anyhow::Result<Value> {
    let Some(q) = store
        .list_notes(task.id)?
        .into_iter()
        .rev()
        .find(|n| n.kind == "question")
    else {
        return Ok(Value::Null);
    };
    for r in store.list_runs(Some(task.id))?.iter().rev().take(3) {
        if let Some(e) = store.list_events(r.id)?.into_iter().rev().find(|e| {
            e.kind == "question"
                && e.data["question"].as_str().map(str::trim) == Some(q.body.trim())
        }) {
            return Ok(e.data.get("asked").cloned().unwrap_or(Value::Null));
        }
    }
    Ok(json!({"questions": [{"question": q.body.trim()}]}))
}

/// The newest checklist the model keeps for a task, if any.
fn checklist(store: &Store, task: &Task) -> anyhow::Result<Value> {
    Ok(store
        .list_notes(task.id)?
        .into_iter()
        .rev()
        .find(|n| n.kind == "checklist")
        .and_then(|n| serde_json::from_str(&n.body).ok())
        .unwrap_or(Value::Null))
}

/// Follow-up tasks models suggested that you have not started or dropped.
fn suggested_tasks(store: &Store) -> anyhow::Result<Vec<Value>> {
    let mut out = Vec::new();
    for n in store.notes_of_kind(forge_core::runner::SUGGESTED_NOTE, 50)? {
        if let Some(t) = store.get_task(n.task_id)? {
            if t.status == TaskStatus::Ready {
                out.push(json!({"id": t.id, "title": t.title, "project": t.project, "spec": t.spec, "why": n.body, "at": n.at}));
            }
        }
    }
    Ok(out)
}
