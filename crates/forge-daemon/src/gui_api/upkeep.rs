//! Backups and updating Forge from the window.

use super::*;

/// Make a backup now (also used by the nightly one).
pub(crate) fn make_backup(shared: &Shared) -> anyhow::Result<forge_core::backup::Backup> {
    let store = shared.store()?;
    let memory = shared.env.memory(&store).ok();
    forge_core::backup::run(
        &store,
        &shared.env.config.backup,
        &shared.paths.data_dir,
        Some(&shared.paths.config),
        memory.as_ref().map(|m| m.dir.as_path()),
    )
}

pub async fn backups(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let cfg = &shared.env.config.backup;
    Ok(Json(json!({
        "dir": forge_core::backup::dir(cfg, &shared.paths.data_dir),
        "keep": cfg.keep,
        "cron": cfg.cron,
        "backups": forge_core::backup::list(cfg, &shared.paths.data_dir),
    })))
}

pub async fn backup_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let b = make_backup(&shared)?;
    Ok(Json(json!(b)))
}

#[derive(Deserialize, Default)]
pub struct InstallUpdate {
    /// Stop running tasks and update now (they run again afterwards).
    #[serde(default)]
    now: bool,
    /// Update once no task is working; nothing new starts meanwhile.
    #[serde(default)]
    when_quiet: bool,
    /// Take back an "update when quiet".
    #[serde(default)]
    cancel: bool,
}

/// Look for a new release now, instead of waiting for the daily check.
pub async fn check_update(State(shared): State<Arc<Shared>>) -> ApiResult {
    let found = crate::worker::check_for_update(&shared)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    Ok(Json(json!({
        "found": found,
        "version": forge_core::update::CURRENT_VERSION,
        "update_available": *shared.update.locked(),
        "checked": *shared.update_checked.locked(),
    })))
}

/// How an update started from the window is going. The window asks while
/// the service restarts; once this answers again with a new `version`, the
/// update is in.
pub async fn update_progress(State(shared): State<Arc<Shared>>) -> ApiResult {
    let data = &shared.paths.data_dir;
    let progress = forge_core::update::read_progress(data);
    // When it failed, the end of the log says more than the message.
    let log = progress
        .as_ref()
        .filter(|p| p.stage == forge_core::update::Stage::Failed)
        .and_then(|_| std::fs::read_to_string(data.join("update.log")).ok())
        .map(|text| {
            let lines: Vec<&str> = text.lines().collect();
            lines[lines.len().saturating_sub(15)..].join("\n")
        });
    Ok(Json(json!({
        "version": forge_core::update::CURRENT_VERSION,
        "progress": progress,
        "log": log.map(|l| shared.env.secrets.redact(&l)),
    })))
}

/// Install the newest release: starts `forge update`, which downloads it,
/// stops this service, swaps the programs and starts Forge again. The
/// window follows along with `GET /api/update/progress`.
pub async fn install_update(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    body: Option<Json<InstallUpdate>>,
) -> ApiResult {
    require_local(&device)?;
    let body = body.map(|b| b.0).unwrap_or_default();
    if body.cancel {
        *shared.update_when_quiet.locked() = None;
        shared.wake.notify_one();
        return Ok(Json(json!({"cancelled": true})));
    }
    let working = crate::worker::working(&shared);
    if working > 0 && body.when_quiet && !body.now {
        let at = *shared
            .update_when_quiet
            .locked()
            .get_or_insert_with(chrono::Utc::now);
        return Ok(Json(json!({"when_quiet": at, "working": working})));
    }
    if working > 0 && !body.now {
        return Err(crate::api::conflict(&format!(
            "{working} task(s) are working; update when they finish, or update now (they run again afterwards)"
        )));
    }
    let to = spawn_update(&shared, true)?;
    Ok(Json(json!({"updating": true, "to": to})))
}

/// Start `forge update`, which stops this service, swaps the programs and
/// starts Forge again. `now` lets it stop tasks still running (they are
/// queued again).
pub(crate) fn spawn_update(shared: &Shared, now: bool) -> Result<Option<String>, ApiError> {
    *shared.update_when_quiet.locked() = None;
    let dir = forge_core::update::install_dir()?;
    let [forge, _, _] = forge_core::update::program_names();
    let to = shared.update.locked().as_ref().map(|u| u.version.clone());
    // Written now so the window never sees the last update's result.
    forge_core::update::write_progress(
        &shared.paths.data_dir,
        forge_core::update::Stage::Starting,
        to.as_deref(),
        "Starting the update",
    );
    // A fresh log, so a failure shows this attempt's steps only.
    let _ = std::fs::write(shared.paths.data_dir.join("update.log"), "");
    let mut args = vec!["update"];
    if now {
        args.push("--now");
    }
    if let Err(e) = forge_core::service::spawn_hidden(
        &dir.join(forge),
        &args,
        &shared.paths.data_dir.join("update.log"),
    ) {
        let msg = format!("{e:#}");
        forge_core::update::write_progress(
            &shared.paths.data_dir,
            forge_core::update::Stage::Failed,
            to.as_deref(),
            &msg,
        );
        return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, msg));
    }
    Ok(to)
}
