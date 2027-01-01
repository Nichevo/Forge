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

mod approvals;
mod devices;
mod status;
mod task_actions;
mod tasks;
use approvals::*;
use devices::*;
use status::*;
use task_actions::*;
use tasks::*;

pub struct ApiError(pub(crate) StatusCode, pub(crate) String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        let msg = format!("{e:#}");
        if forge_core::store::is_query_fault(&e) {
            forge_core::log_err!("Window request failed in Forge's own query: {msg}");
            return ApiError(StatusCode::INTERNAL_SERVER_ERROR, msg);
        }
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

#[allow(clippy::too_many_lines)] // the table of routes
pub fn router(shared: Arc<Shared>) -> Router {
    let api = Router::new()
        .route("/api/status", get(status))
        .route("/api/tasks", get(list_tasks).post(add_task))
        .route("/api/tasks/:id", get(get_task))
        .route("/api/tasks/:id/model", post(set_task_model))
        .route("/api/tasks/:id/place", post(set_task_place))
        .route("/api/tasks/:id/minds", post(set_task_minds))
        .route("/api/tasks/:id/think", post(tasks::set_task_think))
        .route("/api/minds", get(minds_settings).post(save_minds_settings))
        .route("/api/pair", get(pair_settings).post(save_pair_settings))
        .route("/api/tasks/:id/pair-style", post(save_pair_style))
        .route("/api/tasks/:id/pair-more", post(pair_more))
        .route("/api/tasks/:id/pair-models", post(save_pair_models))
        .route("/api/pairs/agreement", get(pair_agreement))
        .route("/api/tasks/:id/queue", post(queue_task))
        .route("/api/tasks/:id/allow-web", post(allow_web))
        .route("/api/tasks/:id/pause", post(pause_task))
        .route("/api/tasks/:id/resume", post(resume_task))
        .route("/api/tasks/:id/close", post(close_task))
        .route("/api/tasks/:id/reopen", post(reopen_task))
        .route("/api/tasks/:id/notes", post(add_note))
        .route(
            "/api/tasks/:id/next-ask",
            post(crate::next_ask_api::next_ask),
        )
        .route("/api/tasks/:id/branch", post(task_actions::branch_task))
        .route("/api/quick", post(crate::quick_api::ask))
        .route(
            "/api/moments",
            get(crate::moments_api::list).post(crate::moments_api::add),
        )
        .route("/api/moments/:id", post(crate::moments_api::change))
        .route(
            "/api/home",
            get(crate::home_api::get).post(crate::home_api::save),
        )
        .route(
            "/api/snips",
            post(crate::snips_api::upload).layer(axum::extract::DefaultBodyLimit::max(
                crate::snips_api::MAX_BYTES,
            )),
        )
        .route(
            "/api/clips",
            post(crate::clips_api::upload).layer(axum::extract::DefaultBodyLimit::max(
                crate::clips_api::MAX_BYTES,
            )),
        )
        .route("/api/ask/sharpen", post(crate::vocab_api::sharpen))
        .route("/api/ask/terms", post(crate::vocab_api::terms))
        .route("/api/ask/words", get(crate::vocab_api::words))
        .route(
            "/api/guardrails",
            get(crate::guardrails_api::status).post(crate::guardrails_api::apply),
        )
        .route("/api/tasks/:id/start-over", post(review_api::start_over))
        .route(
            "/api/tasks/:id/race",
            get(crate::race_api::view).post(crate::race_api::start),
        )
        .route("/api/preview/ports", get(crate::preview_api::ports))
        .route("/api/preview/act", post(crate::preview_api::act))
        .route("/api/preview/place", get(crate::preview_api::place))
        .route("/api/preview/pick", post(crate::preview_api::pick))
        .route("/api/preview/outline", post(crate::preview_api::outline))
        .route("/api/preview/change", post(crate::preview_api::change))
        .route(
            "/api/tasks/:id/carry-on",
            get(crate::carry_on_api::choices).post(crate::carry_on_api::carry_on),
        )
        .route("/api/snips/:name", get(crate::snips_api::picture))
        .route("/api/snips/:name/path", get(crate::snips_api::path_of))
        .route("/api/snips/:name/marks", post(crate::snips_api::save_marks))
        .route(
            "/api/voice",
            get(crate::voice_api::ready)
                .post(crate::voice_api::transcribe)
                .layer(axum::extract::DefaultBodyLimit::max(
                    crate::voice_api::MAX_BYTES,
                )),
        )
        .route(
            "/api/events",
            get(crate::events_api::list).post(crate::events_api::save),
        )
        .route(
            "/api/events/:id",
            axum::routing::delete(crate::events_api::remove),
        )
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
            "/api/schedules/:name/web",
            post(crate::schedule_api::set_web),
        )
        .route(
            "/api/schedules/:name/folder",
            post(crate::schedule_api::set_folder),
        )
        .route(
            "/api/schedules/:name/show-as",
            post(crate::reports_api::set_show_as),
        )
        .route("/api/reports", get(crate::reports_api::list))
        .route("/api/reports/:name", get(crate::reports_api::one))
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
            "/api/projects/:name/pictures",
            get(crate::pictures_api::for_project),
        )
        .route(
            "/api/projects/:name/pictures/file",
            get(crate::pictures_api::project_file),
        )
        .route(
            "/api/tasks/:id/pictures",
            get(crate::pictures_api::for_task),
        )
        .route(
            "/api/tasks/:id/pictures/file",
            get(crate::pictures_api::task_file),
        )
        .route(
            "/api/projects/:name/branches",
            get(crate::projects_api::branches).post(crate::projects_api::clean_branches),
        )
        .route(
            "/api/projects/:name/commands",
            get(crate::projects_api::commands).post(crate::projects_api::save_commands),
        )
        .route(
            "/api/projects/:name/commands/run",
            post(crate::projects_api::run_command),
        )
        .route("/api/projects/guess", get(crate::notes_api::guess))
        .route("/api/projects/unsorted", get(crate::notes_api::unsorted))
        .route(
            "/api/projects/:name/summary",
            get(crate::notes_api::summary).put(crate::notes_api::edit),
        )
        .route(
            "/api/projects/:name/summary/refresh",
            post(crate::notes_api::refresh_now),
        )
        .route(
            "/api/projects/:name/group",
            post(crate::notes_api::set_group),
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
        .route(
            "/api/outside",
            get(crate::outside_api::board).post(crate::outside_api::report),
        )
        .route("/api/outside/dismiss", post(crate::outside_api::dismiss))
        .route(
            "/api/house-rules",
            get(crate::outside_api::house).post(crate::outside_api::set_house),
        )
        .route(
            "/api/connect",
            get(crate::outside_api::tools).post(crate::outside_api::add),
        )
        .route("/api/connect/remove", post(crate::outside_api::remove))
        .route(
            "/api/helper-models",
            get(crate::helpers_api::get).post(crate::helpers_api::set),
        )
        .route("/api/tasks/:id/split", post(plan_api::split_task))
        .route(
            "/api/tasks/:id/split-decision",
            post(plan_api::split_decision),
        )
        .route(
            "/api/dock/views",
            get(crate::dock_views::get).post(crate::dock_views::set),
        )
        .route(
            "/api/settings/split",
            get(plan_api::get_split_mode).post(plan_api::set_split_mode),
        )
        .route("/api/tasks/:id/move", post(crate::projects_api::move_task))
        .route("/api/tasks/bin", post(crate::bin_api::bin))
        .route("/api/tasks/unbin", post(crate::bin_api::unbin))
        .route("/api/bin", get(crate::bin_api::list))
        .route("/api/oldchats", get(crate::oldchats_api::list))
        .route("/api/oldchats/find", get(crate::oldchats_api::find))
        .route(
            "/api/oldchats/openwebui",
            post(crate::oldchats_api::from_openwebui),
        )
        .route(
            "/api/oldchats/upload",
            post(crate::oldchats_api::upload).layer(axum::extract::DefaultBodyLimit::max(
                crate::oldchats_api::MAX_BYTES,
            )),
        )
        .route(
            "/api/oldchats/:id",
            get(crate::oldchats_api::get).delete(crate::oldchats_api::remove),
        )
        .route(
            "/api/oldchats/:id/project",
            post(crate::oldchats_api::set_project),
        )
        .route("/api/oldchats/:id/facts", post(crate::oldchats_api::facts))
        .route("/api/tasks/:id/bump", post(crate::projects_api::bump))
        .route("/api/resources", get(gui_api::resources))
        .route("/api/resources/history", get(gui_api::resources_history))
        .route("/api/resources/free-model", post(gui_api::free_model))
        .route(
            "/api/commands/background",
            get(gui_api::background_commands),
        )
        .route(
            "/api/commands/background/:id/stop",
            post(gui_api::stop_background_command),
        )
        .route("/api/tools", get(crate::toolkit_api::list))
        .route("/api/tools/pick/:kind", get(crate::toolkit_api::pick))
        .route("/api/tools/preview", post(crate::toolkit_api::preview))
        .route("/api/tools/run", post(crate::toolkit_api::run))
        .route(
            "/api/tools/run-by-name",
            post(crate::toolkit_api::run_by_name),
        )
        .route(
            "/api/tools/mine/to-file",
            post(crate::toolkit_api::mine_to_file),
        )
        .route(
            "/api/tools/mine",
            get(crate::toolkit_api::mine).post(crate::toolkit_api::save_mine),
        )
        .route("/api/tools/mine/add", post(crate::toolkit_api::add_mine))
        .route("/api/history", get(crate::toolkit_api::history))
        .route("/api/docker", get(crate::docker_api::list))
        .route(
            "/api/programs",
            get(crate::programs_api::list).put(crate::programs_api::save),
        )
        .route(
            "/api/programs/:name/start",
            post(crate::programs_api::start_now),
        )
        .route("/api/docker/space", get(crate::docker_api::space))
        .route(
            "/api/docker/at-start",
            post(crate::docker_api::set_start_at_launch),
        )
        .route("/api/docker/free", post(crate::docker_api::free))
        .route("/api/docker/:name/why", get(crate::docker_api::why))
        .route("/api/docker/:name/update", post(crate::docker_api::update))
        .route("/api/docker/:name/watch", post(crate::docker_api::watch))
        .route("/api/docker/:name/vram", post(crate::docker_api::set_vram))
        .route("/api/docker/:name/do/:what", post(crate::docker_api::act))
        .route("/api/timetable", get(crate::timetable_api::list))
        .route(
            "/api/runbooks",
            get(crate::runbooks_api::list).post(crate::runbooks_api::save),
        )
        .route("/api/runbooks/start", post(crate::runbooks_api::start))
        .route(
            "/api/runbooks/runs/:id/:what",
            post(crate::runbooks_api::act),
        )
        .route("/api/conda", get(crate::toolkit_api::conda_envs))
        .route("/api/conda/where", post(crate::toolkit_api::conda_where))
        .route(
            "/api/conda/:name/packages",
            get(crate::toolkit_api::conda_packages),
        )
        .route(
            "/api/conda/:name/export",
            post(crate::toolkit_api::conda_export),
        )
        .route(
            "/api/conda/:name/remove",
            post(crate::toolkit_api::conda_remove),
        )
        .route("/api/editor/places", get(crate::editor_api::places))
        .route("/api/editor/list", get(crate::editor_api::list))
        .route(
            "/api/editor/file",
            get(crate::editor_api::read).post(crate::editor_api::save),
        )
        .route("/api/editor/new", post(crate::editor_api::create))
        .route("/api/editor/rename", post(crate::editor_api::rename))
        .route("/api/editor/versions", get(crate::editor_api::versions))
        .route("/api/editor/version", get(crate::editor_api::version))
        .route("/api/editor/info", get(crate::editor_api::info))
        .route("/api/editor/run", post(crate::editor_api::run))
        .route("/api/editor/vars", get(crate::editor_api::vars))
        .route("/api/editor/running", get(crate::editor_api::running))
        .route("/api/editor/files", get(crate::editor_api::files))
        .route("/api/editor/search", get(crate::editor_api::search))
        .route("/api/editor/ask", post(crate::editor_api::ask))
        .route(
            "/api/editor/notes",
            get(crate::code_notes_api::list).post(crate::code_notes_api::add),
        )
        .route(
            "/api/editor/notes/:id",
            axum::routing::put(crate::code_notes_api::edit).delete(crate::code_notes_api::remove),
        )
        .route("/api/editor/notes/fix", get(crate::code_notes_api::fix))
        .route("/api/editor/notes/hand", post(crate::code_notes_api::hand))
        .route("/api/editor/asks", get(crate::code_notes_api::asks))
        .route("/api/editor/asks/:id", post(crate::code_notes_api::outcome))
        .route("/api/editor/plot", get(crate::editor_api::plot))
        .route("/api/editor/stat", get(crate::editor_api::stat))
        .route("/api/editor/git", get(crate::editor_api::git_status))
        .route("/api/editor/git/file", get(crate::editor_api::git_file))
        .route(
            "/api/editor/git/commit",
            post(crate::editor_api::git_commit),
        )
        .route("/api/editor/complete", post(crate::editor_api::complete))
        .route("/api/editor/models", get(crate::editor_api::models))
        .route(
            "/api/editor/debug",
            get(crate::editor_api::debug_state).post(crate::editor_api::debug_step),
        )
        .route(
            "/api/editor/debug/breaks",
            post(crate::editor_api::debug_breaks),
        )
        .route("/api/editor/packages", get(crate::editor_api::packages))
        .route("/api/editor/usage", get(crate::editor_api::usage))
        .route("/api/editor/focus", post(crate::editor_api::focus))
        .route("/api/editor/ruff", post(crate::editor_api::ruff))
        .route("/api/editor/install", post(crate::editor_api::install))
        .route("/api/editor/folder", post(crate::editor_api::check_folder))
        .route("/api/editor/lsp", post(crate::editor_api::lsp_start))
        .route("/api/editor/lsp/:id", get(crate::editor_api::lsp_read))
        .route(
            "/api/editor/lsp/:id/send",
            post(crate::editor_api::lsp_send),
        )
        .route(
            "/api/editor/lsp/:id/stop",
            post(crate::editor_api::lsp_stop),
        )
        .route("/api/terminal", get(crate::terminal_api::list))
        .route("/api/terminal/shell", post(crate::terminal_api::open_shell))
        .route(
            "/api/terminal/outside",
            post(crate::terminal_api::open_outside),
        )
        .route("/api/terminal/:id", get(crate::terminal_api::read))
        .route("/api/terminal/:id/input", post(crate::terminal_api::input))
        .route(
            "/api/terminal/:id/resize",
            post(crate::terminal_api::resize),
        )
        .route("/api/terminal/:id/stop", post(crate::terminal_api::stop))
        .route(
            "/api/terminal/:id/close-input",
            post(crate::terminal_api::close_input),
        )
        .route("/api/winlog", get(crate::winlog_api::summary))
        .route("/api/pc/overview", get(crate::pccare_api::overview))
        .route("/api/controls", get(crate::pccare_api::controls))
        .route("/api/pc/look", post(crate::pccare_api::look_now))
        .route("/api/pc/ignore", post(crate::pccare_api::ignore))
        .route("/api/pc/open", post(crate::pccare_api::open_target))
        .route("/api/pc/fix", post(crate::pccare_api::fix))
        .route("/api/pc/drive-check", post(crate::pccare_api::drive_check))
        .route("/api/pc/games", get(crate::pccare_api::games_page))
        .route("/api/pc/game-time", post(crate::pccare_api::set_game_time))
        .route("/api/pc/ping", post(crate::pccare_api::set_ping))
        .route("/api/pc/hardware", get(crate::pccare_api::hardware))
        .route("/api/pc/changes", get(crate::pccare_api::changes_page))
        .route("/api/pc/speed", post(crate::pccare_api::speed_now))
        .route("/api/pc/trouble", get(crate::trouble_api::page))
        .route("/api/pc/trouble/run", post(crate::trouble_api::run))
        .route("/api/pc/trouble/fix", post(crate::trouble_api::fix))
        .route("/api/pc/trouble/clear", post(crate::trouble_api::clear))
        .route(
            "/api/pc/trouble/report",
            get(crate::trouble_api::report).post(crate::trouble_api::save_report),
        )
        .route("/api/pc/trouble/open", post(crate::trouble_api::open))
        .route(
            "/api/pc/trouble/killer",
            post(crate::trouble_api::add_killer),
        )
        .route("/api/pc/code", get(crate::trouble_api::code))
        .route("/api/pc/programs", get(crate::task_manager_api::list))
        .route(
            "/api/pc/programs/detail",
            get(crate::task_manager_api::detail),
        )
        .route(
            "/api/pc/programs/end",
            post(crate::task_manager_api::end_program),
        )
        .route("/api/pc/programs/at", get(crate::task_manager_api::busy_at))
        .route("/api/pc/drives", get(crate::task_manager_api::drives))
        .route(
            "/api/pc/startup",
            get(crate::task_manager_api::startup_list)
                .post(crate::task_manager_api::startup_switch),
        )
        .route("/api/slowdowns", get(crate::slowdowns_api::page))
        .route(
            "/api/slowdowns/settings",
            post(crate::slowdowns_api::settings),
        )
        .route(
            "/api/slowdowns/presentmon",
            post(crate::slowdowns_api::get_presentmon),
        )
        .route("/api/slowdowns/allow", post(crate::slowdowns_api::allow))
        .route(
            "/api/slowdowns/step-aside",
            post(crate::slowdowns_api::always_step_aside),
        )
        .route(
            "/api/slowdowns/carry-on",
            post(crate::slowdowns_api::carry_on),
        )
        .route("/api/winlog/kind", get(crate::winlog_api::kind_events))
        .route("/api/winlog/hide", post(crate::winlog_api::hide))
        .route("/api/winlog/on", post(crate::winlog_api::set_on))
        .route("/api/winlog/look", post(crate::winlog_api::look_now))
        .route("/api/ai-use", get(gui_api::ai_use))
        .route("/api/ai-use/name", post(gui_api::ai_use_name))
        .route("/api/ai-use/logs", post(gui_api::ai_use_log_add))
        .route("/api/ai-use/logs/remove", post(gui_api::ai_use_log_remove))
        .route("/api/ai-use/pause-apps", post(gui_api::pause_app_add))
        .route(
            "/api/ai-use/pause-apps/remove",
            post(gui_api::pause_app_remove),
        )
        .route("/api/ai-use/runs.csv", get(gui_api::ai_use_csv))
        .route("/api/gpu-sharing", get(gui_api::gpu_sharing))
        .route("/api/gpu-sharing/rules", post(gui_api::gpu_sharing_rules))
        .route("/api/gpu-sharing/turn", post(gui_api::gpu_sharing_turn))
        .route("/api/gpu-sharing/order", post(gui_api::gpu_sharing_order))
        .route(
            "/api/gpu-sharing/blockouts",
            get(crate::blockout_api::get).post(crate::blockout_api::post_save),
        )
        .route(
            "/api/gpu-sharing/blockouts/remove",
            post(crate::blockout_api::post_remove),
        )
        .route("/api/activity", get(gui_api::activity))
        .route("/api/activity/year", get(gui_api::year))
        .route("/api/inbox/read", post(gui_api::inbox_read))
        .route("/api/tasks/:id/important", post(gui_api::task_important))
        .route(
            "/api/important",
            get(gui_api::important_settings).post(gui_api::save_important),
        )
        .route("/api/changelog", get(gui_api::changelog))
        .route("/api/sessions", get(gui_api::sessions))
        .route(
            "/api/epics",
            get(plan_api::list_epics).post(plan_api::add_epic),
        )
        .route("/api/epics/import", post(plan_api::import_epic))
        .route("/api/epics/:id", get(plan_api::get_epic))
        .route("/api/epics/:id/graph", get(plan_api::epic_graph))
        .route("/api/epics/:id/markdown", get(plan_api::epic_markdown))
        .route("/api/epics/:id/approve", post(plan_api::approve_epic))
        .route("/api/epics/:id/space", post(plan_api::set_epic_space))
        .route("/api/epics/:id/models", post(plan_api::set_epic_models))
        .route("/api/epics/:id/open", post(plan_api::open_epic_folder))
        .route("/api/epics/:id/git", post(plan_api::make_epic_repo))
        .route("/api/tasks/:id/profile", post(plan_api::set_task_profile))
        .route("/api/epics/:id/replan", post(plan_api::replan_epic))
        .route("/api/epics/:id/stop", post(plan_api::stop_epic))
        .route("/api/epics/:id/pause", post(plan_api::pause_epic))
        .route("/api/epics/:id/commands", post(plan_api::set_epic_commands))
        .route("/api/epics/:id/resume", post(plan_api::resume_epic))
        .route("/api/epics/:id/budget", post(plan_api::set_epic_budget))
        .route(
            "/api/epics/:id/budget/carry-on",
            post(plan_api::carry_on_budget),
        )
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
        .route("/api/step-aside/never", post(plan_api::set_never_aside))
        .route("/api/report", get(plan_api::report))
        .route("/api/sandbox", get(sandbox_api::overview))
        .route("/api/sandbox/enabled", post(sandbox_api::set_enabled))
        .route("/api/sandbox/shared", post(sandbox_api::start_shared))
        .route(
            "/api/sandbox/containers/:name/stop",
            post(sandbox_api::stop),
        )
        .route(
            "/api/sandbox/containers/:name/check",
            post(sandbox_api::check_now),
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
        .route("/api/tasks/:id/code/reviewed", post(code_api::reviewed))
        .route("/api/tasks/:id/code/viewed", post(code_api::viewed))
        .route(
            "/api/tasks/:id/bughunt",
            get(code_api::bughunt).post(code_api::start_bughunt),
        )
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
        .route("/api/tasks/:id/code/survival", get(code_api::survival))
        .route("/api/epics/:id/code/survival", get(code_api::epic_survival))
        .route("/api/tasks/:id/changes/merge", post(review_api::accept))
        .route("/api/tasks/:id/changes/discard", post(review_api::discard))
        .route("/api/tasks/:id/snapshot", get(review_api::snapshot))
        .route(
            "/api/tasks/:id/snapshot/undo",
            post(review_api::undo_snapshot),
        )
        .route("/api/tasks/:id/changes/pr", post(review_api::pull_request))
        .route(
            "/api/tasks/:id/changes/pr/status",
            get(review_api::pr_status),
        )
        .route(
            "/api/tasks/:id/changes/pr/merge",
            post(review_api::pr_merge),
        )
        .route("/api/notices", get(gui_api::notices))
        .route("/api/notices/history", get(crate::notices_api::history))
        .route("/api/notices/quiet", post(crate::notices_api::quiet))
        .route(
            "/api/notices/:id/feedback",
            post(crate::notices_api::feedback),
        )
        .route("/api/models/installed", get(models_api::installed))
        .route("/api/models/pull", post(models_api::pull))
        .route("/api/models/remove", post(models_api::remove))
        .route("/api/models/trial", post(models_api::trial))
        .route("/api/models/avoid", post(models_api::set_avoid))
        .route("/api/lineup", get(crate::lineup_api::page))
        .route("/api/lineup/place", post(crate::lineup_api::place))
        .route("/api/lineup/unpromote", post(crate::lineup_api::unpromote))
        .route("/api/lineup/turn", post(crate::lineup_api::turn))
        .route("/api/lineup/snooze", post(crate::lineup_api::snooze))
        .route(
            "/api/lineup/card",
            get(crate::lineup_api::model_card).post(crate::lineup_api::save_card),
        )
        .route("/api/lineup/vote", post(crate::lineup_api::vote))
        .route("/api/hold", post(gui_api::set_hold))
        .route("/api/pause-all", get(crate::pause_all_api::get))
        .route(
            "/api/pause-all/start",
            post(crate::pause_all_api::post_start),
        )
        .route("/api/pause-all/end", post(crate::pause_all_api::post_end))
        .route("/api/notify", post(gui_api::set_notify))
        .route(
            "/api/window/minimize",
            get(gui_api::window_prefs).post(gui_api::set_window_prefs),
        )
        .route("/api/window/mini", post(gui_api::mini_now))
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
        .route(
            "/api/noticed/openwebui/off",
            post(crate::noticed_api::openwebui_off),
        )
        .route(
            "/api/noticed/openwebui/undo",
            post(crate::noticed_api::openwebui_undo),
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
        .route("/api/bench/lock", post(crate::bench_api::lock))
        .route(
            "/api/bench/new-version",
            post(crate::bench_api::new_version),
        )
        .route("/api/bench/lean", post(crate::bench_api::save_lean))
        .route("/api/tuning", get(crate::tuning_api::page))
        .route("/api/tuning/trial", post(crate::tuning_api::trial))
        .route("/api/tuning/stop", post(crate::tuning_api::stop))
        .route("/api/tuning/set", post(crate::tuning_api::set))
        .route("/api/tuning/window", post(crate::tuning_api::window))
        .route("/api/tuning/freehand", post(crate::tuning_api::freehand))
        .route("/api/bench/stop", post(crate::bench_api::stop))
        .route("/api/bench/skip", post(crate::bench_api::skip))
        .route("/api/health-report", get(crate::health_api::page))
        .route("/api/web-searches", get(crate::health_api::web_searches))
        .route(
            "/api/web-searches/provider",
            post(crate::health_api::set_web_search_provider),
        )
        .route(
            "/api/web-searches/limits",
            post(crate::health_api::set_web_search_limits),
        )
        .route(
            "/api/use",
            post(crate::health_api::count_page).get(crate::health_api::use_summary),
        )
        .route("/api/tool-use", get(crate::health_api::tool_use))
        .route("/api/tool-offer", post(crate::health_api::set_tool_offer))
        .route("/api/tool-pins", post(crate::health_api::set_tool_pins))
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
        .route("/api/grading/test", post(crate::grading_api::test_judge))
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
        .route("/api/memory/:id/reword", post(gui_api::memory_reword))
        .route("/api/memory/:id/archive", post(gui_api::memory_archive))
        .route("/api/memory/:id/privacy", post(gui_api::memory_privacy))
        .route("/api/memory/:id/project", post(gui_api::memory_project))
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
            "/api/docs/search-settings",
            post(crate::docs_api::save_search_settings),
        )
        .route("/api/docs/section", get(crate::docs_api::section))
        .route("/api/docs/source", get(crate::docs_api::open_source))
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
        .route(
            "/api/feedback/flaky/clear",
            post(crate::feedback_api::clear_flaky),
        )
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
        // An event trigger's own key opens its webhook.
        .route("/hook/:id", post(crate::events_api::hook))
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
