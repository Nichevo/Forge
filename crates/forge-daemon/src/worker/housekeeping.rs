//! Background jobs: schedules, trials, reports, backups and tidying.

use super::*;

/// Fire due schedules every half minute, catching up missed ones.
pub(crate) async fn run_schedules(shared: Arc<Shared>) {
    let started = Utc::now();
    let mut worktrees_tidied: Option<std::time::Instant> = None;
    let mut trials_checked: Option<std::time::Instant> = None;
    let mut samples_pruned: Option<std::time::Instant> = None;
    loop {
        if let Err(e) = fire_due(&shared).await {
            shared.error("schedules", &e);
        }
        // Notes whose moment has come.
        if let Err(e) = crate::moments_api::bring_up(&shared).await {
            shared.error("waiting notes", &e);
        }
        if let Err(e) = tidy_memory_if_due(&shared, started).await {
            shared.error("memory tidy", &e);
        }
        if let Err(e) = write_report_if_due(&shared, started).await {
            shared.error("morning report", &e);
        }
        if let Err(e) = backup_if_due(&shared, started) {
            shared.error("backup", &e);
        }
        if worktrees_tidied.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
            worktrees_tidied = Some(std::time::Instant::now());
            if let Err(e) = tidy_worktrees(&shared).await {
                shared.error("worktree tidy", &e);
            }
        }
        if trials_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(15 * 60)) {
            trials_checked = Some(std::time::Instant::now());
            if let Err(e) = trials_if_due(&shared).await {
                shared.error("model trials", &e);
            }
        }
        // PC readings past `[limits] keep_samples_days`, once a day.
        if samples_pruned.is_none_or(|t| t.elapsed() > Duration::from_secs(24 * 3600)) {
            samples_pruned = Some(std::time::Instant::now());
            prune_samples(&shared);
            // Old search results kept for the cache, and old search rows.
            if let Err(e) = shared
                .store()
                .and_then(|s| forge_core::web_searches::prune(&s))
            {
                shared.error("pruning web searches", &e);
            }
        }
        // Forge noticed: the nightly look, once you are away.
        if let Err(e) = crate::noticed_api::look_if_due(&shared).await {
            shared.error("noticed", &e);
        }
        // Stop idle shared containers and remove finished tasks' own ones.
        if let Err(e) = tidy_containers(&shared).await {
            shared.error("containers", &e);
        }
        // A panic inside one task leaves a crash file; log it now.
        if let Ok(store) = shared.store() {
            if let Err(e) = forge_core::problems::import_crashes(
                &store,
                &shared.env.secrets,
                &shared.paths.data_dir,
            ) {
                shared.error("crash files", &e);
            }
        }
        // Edge, which draws the window, crashed: say so, and offer it again.
        if let Err(e) = window_crashes(&shared).await {
            shared.error("window crash check", &e);
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

/// Look for crash dumps Edge left in the window's profile since the last
/// look. Each crash goes on Problems; a recent one also pops up, and
/// pressing it opens the window again.
async fn window_crashes(shared: &Shared) -> Result<()> {
    use forge_core::window_crash as wc;
    let store = shared.store()?;
    let seen: Option<chrono::DateTime<Utc>> = store
        .get_setting(wc::SEEN_KEY)?
        .and_then(|v| serde_json::from_value(v).ok());
    let crashes = wc::new_crashes(&shared.paths.data_dir, seen);
    let Some(newest) = crashes.last().map(|c| c.last) else {
        return Ok(());
    };
    store.set_setting(wc::SEEN_KEY, &serde_json::to_value(newest)?)?;
    drop(store);
    for c in &crashes {
        let when =
            c.at.with_timezone(&chrono::Local)
                .format("%-I:%M %P on %a %-d %b")
                .to_string();
        let what = wc::parts_in_words(&c.parts);
        let whole = wc::whole_window(c);
        let mut detail = format!(
            "Edge, which draws Forge's window, crashed at {when}: {what}.{}\n\
             Forge's service and your tasks were not affected. ",
            c.version
                .as_deref()
                .map(|v| format!(" Edge version {v}."))
                .unwrap_or_default(),
        );
        detail.push_str(if whole {
            "The window closed or went blank. Open it again from the tray icon or the Start menu."
        } else {
            "Only part of the window was hit; if a page is blank, press Reload on it."
        });
        detail.push_str(&format!(
            "\nEdge's crash files are in {}.",
            wc::reports_dir(&shared.paths.data_dir).display()
        ));
        let p = forge_core::problems::NewProblem::new(
            forge_core::problems::Level::Warning,
            "window",
            "Forge's window crashed (Edge)",
        )
        .detail(detail)
        .context(serde_json::json!({
            "parts": c.parts,
            "edge_version": c.version,
            "whole_window": whole,
        }));
        shared.problem(p);
        // Only a crash from the last hour pops up: older ones (found after
        // an update or a restart) are on Problems.
        if Utc::now() - c.last < chrono::Duration::hours(1) {
            shared
                .notify(
                    "Forge's window crashed",
                    &format!(
                        "Edge, which draws it, crashed at {}. Your tasks kept running. Click here to open the window again.",
                        c.at.with_timezone(&chrono::Local).format("%-I:%M %P")
                    ),
                    "warning",
                )
                .await;
        }
    }
    Ok(())
}

/// Forget PC readings older than `[limits] keep_samples_days` (0: keep).
fn prune_samples(shared: &Shared) {
    let days = shared.env.config.limits.keep_samples_days;
    if days == 0 {
        return;
    }
    let before = Utc::now() - chrono::Duration::days(days as i64);
    match shared.store().and_then(|s| s.prune_samples(before)) {
        Ok(0) => {}
        Ok(n) => forge_core::log_out!("removed {n} PC readings older than {days} days"),
        Err(e) => shared.error("pruning PC readings", &e),
    }
}

/// Tell you once a model's trial has no tasks left to run.
pub(super) async fn trial_finished(shared: &Shared, batch: &str, model: &str) {
    let Ok(store) = shared.store() else { return };
    let Ok(all) = forge_core::models::trials(&store) else {
        return;
    };
    let Some(t) = all.get(batch) else { return };
    if t.waiting > 0 {
        return;
    }
    shared
        .notify(
            &format!("Tried {model}"),
            &format!(
                "{} of {} past tasks done. See how it compares on the Models page.",
                t.done, t.tasks
            ),
            "white_check_mark",
        )
        .await;
}

/// Start a new model's overnight trial when one is due (see `[models]`).
pub(super) async fn trials_if_due(shared: &Shared) -> Result<()> {
    if *shared.on_hold.locked() {
        return Ok(());
    }
    let queued = forge_core::models::queue_due_trials(&shared.paths.db, &shared.env.config).await?;
    if !queued.is_empty() {
        shared.wake.notify_one();
    }
    Ok(())
}

pub(super) async fn tidy_containers(shared: &Shared) -> Result<()> {
    let store = shared.store()?;
    let (cfg, _) = forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?;
    let running: Vec<i64> = shared.running.locked().keys().copied().collect();
    // An epic's container stays while the epic can still run steps.
    let live: Vec<i64> = store
        .list_epics()?
        .into_iter()
        .filter(|e| !matches!(e.stage.as_str(), "done" | "stopped" | "failed"))
        .map(|e| e.id)
        .collect();
    drop(store);
    for done in forge_core::sandbox::tidy(&cfg, &shared.paths.data_dir, &running, &live).await? {
        forge_core::log_out!("containers: {done}");
    }
    Ok(())
}

/// When the last morning report was written.
pub(crate) fn last_report(data_dir: &std::path::Path) -> Option<chrono::DateTime<Utc>> {
    std::fs::read_to_string(data_dir.join("reports").join(".last"))
        .ok()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s.trim()).ok())
        .map(|d| d.with_timezone(&Utc))
}

/// Write the morning report when `[report] cron` says so: a Markdown file
/// in `reports/`, and a notification with the headline.
pub(super) async fn write_report_if_due(
    shared: &Arc<Shared>,
    started: chrono::DateTime<Utc>,
) -> Result<()> {
    let cron = shared.env.config.report.cron.trim();
    if cron.is_empty() {
        return Ok(());
    }
    let dir = shared.paths.data_dir.join("reports");
    let last = last_report(&shared.paths.data_dir);
    let schedule = forge_core::schedule::parse_cron(cron)?;
    if forge_core::schedule::due_between(&schedule, last.unwrap_or(started), Utc::now()).is_none() {
        return Ok(());
    }
    let since = last.unwrap_or_else(|| Utc::now() - chrono::Duration::hours(24));
    let report = {
        let store = shared.store()?;
        forge_core::report::gather(&store, &shared.env.config, since)?
    };
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{}.md", chrono::Local::now().format("%Y-%m-%d")));
    std::fs::write(&file, report.markdown())?;
    std::fs::write(dir.join(".last"), Utc::now().to_rfc3339())?;
    shared
        .notify("Forge morning report", &report.headline(), "sunrise")
        .await;
    Ok(())
}

/// Back up the database, settings and memory when `[backup] cron` says so.
pub(super) fn backup_if_due(shared: &Arc<Shared>, started: chrono::DateTime<Utc>) -> Result<()> {
    let cfg = &shared.env.config.backup;
    if cfg.cron.trim().is_empty() {
        return Ok(());
    }
    let data = &shared.paths.data_dir;
    let last = forge_core::backup::last_made(cfg, data);
    let schedule = forge_core::schedule::parse_cron(&cfg.cron)?;
    if forge_core::schedule::due_between(&schedule, last.unwrap_or(started), Utc::now()).is_none() {
        return Ok(());
    }
    crate::gui_api::make_backup(shared)?;
    Ok(())
}

/// Remove worktree folders of tasks that finished more than
/// `keep_worktrees_days` ago, so they do not fill the disk. Branches stay.
pub(crate) async fn tidy_worktrees(shared: &Arc<Shared>) -> Result<usize> {
    let days = shared.env.config.limits.keep_worktrees_days;
    if days == 0 {
        return Ok(0);
    }
    let cutoff = Utc::now() - chrono::Duration::days(days as i64);
    let old: Vec<std::path::PathBuf> = {
        let store = shared.store()?;
        let mut old = Vec::new();
        for (id, path) in forge_core::workspace::task_worktrees(&shared.paths.data_dir) {
            let finished = match store.get_task(id)? {
                Some(t) => {
                    matches!(
                        t.status,
                        TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
                    ) && t.updated_at < cutoff
                }
                // The task was deleted.
                None => true,
            };
            if finished {
                old.push(path);
            }
        }
        old
    };
    let mut removed = 0;
    for path in old {
        match forge_core::workspace::remove_worktree(&path).await {
            Ok(()) => removed += 1,
            Err(e) => forge_core::log_err!("could not remove {}: {e:#}", path.display()),
        }
    }
    Ok(removed)
}

/// Have a local model tidy the memory when `[memory] tidy_cron` says so.
/// Its proposals wait for approval; you get a notification.
pub(super) async fn tidy_memory_if_due(
    shared: &Arc<Shared>,
    started: chrono::DateTime<Utc>,
) -> Result<()> {
    let cfg = &shared.env.config;
    if cfg.memory.tidy_cron.trim().is_empty() {
        return Ok(());
    }
    let Some(model) = cfg
        .memory
        .tidy_model
        .clone()
        .or_else(|| cfg.default_model.clone())
    else {
        return Ok(());
    };
    let memory = {
        let store = shared.store()?;
        shared.env.memory(&store)?
    };
    let cron = forge_core::schedule::parse_cron(&cfg.memory.tidy_cron)?;
    let since = memory.last_tidy().unwrap_or(started);
    let on_schedule = forge_core::schedule::due_between(&cron, since, Utc::now()).is_some();
    // Also after a burst of new facts, but not more than once an hour.
    let grown = cfg.memory.tidy_after_new > 0
        && memory.added_since_tidy() >= cfg.memory.tidy_after_new
        && Utc::now() - since > chrono::Duration::hours(1);
    if !on_schedule && !grown {
        return Ok(());
    }
    // Tidying uses a model too: only while no task runs and the PC has room.
    if !shared.running.locked().is_empty() || shared.stepping_aside.locked().is_some() {
        return Ok(());
    }
    if let Some(r) = shared.reading() {
        let need = forge_core::resources::Need::default();
        if forge_core::resources::may_start(&r, &cfg.limits, 0, &need).is_err() {
            return Ok(());
        }
    }
    let backend = Backend::connect_with(cfg.pick(None)?, Some(&shared.env.secrets))?;
    let notes = forge_core::memory::tidy(&memory, &backend, &model, &shared.env.secrets).await?;
    let waiting = memory
        .all()?
        .iter()
        .filter(|f| f.status == forge_core::memory::Status::Pending)
        .count();
    let clashes = memory.conflicts().len();
    let models: Vec<String> = shared
        .store()?
        .list_models(None)?
        .into_iter()
        .map(|m| m.name)
        .collect();
    let stale = memory.stale(&models)?.len();
    let mut look = vec![format!("{waiting} fact(s) wait for your approval")];
    if clashes > 0 {
        look.push(format!("{clashes} clash(es) to settle"));
    }
    if stale > 0 {
        look.push(format!("{stale} fact(s) may be out of date"));
    }
    shared
        .notify(
            if grown && !on_schedule {
                "Memory tidied after new facts"
            } else {
                "Memory tidied"
            },
            &format!(
                "{}\n{}. See Memory in the Forge window.",
                notes.join("\n"),
                look.join(", ")
            ),
            "brain",
        )
        .await;
    Ok(())
}

/// Forge's own checks for the schedules due now that have one: what each
/// saw, by schedule id. The looks run with the store unlocked.
async fn probe_due(shared: &Arc<Shared>) -> std::collections::HashMap<i64, Result<String>> {
    use forge_core::schedule_plan::{is_due, look, needs_probe};
    let mut todo = Vec::new();
    if let Ok(store) = shared.store() {
        let now = Utc::now();
        let min_gap =
            chrono::Duration::minutes(shared.env.config.limits.min_schedule_minutes as i64);
        for s in store.list_schedules().unwrap_or_default() {
            if !needs_probe(&s.plan, &s.state) || !is_due(&store, &s, now, min_gap).unwrap_or(false)
            {
                continue;
            }
            let folder = store
                .get_project(&s.template.project)
                .ok()
                .flatten()
                .and_then(|p| p.root)
                .map(std::path::PathBuf::from);
            if let Some(p) = s.plan.probe.clone() {
                todo.push((s.id, p, folder));
            }
        }
    }
    let mut out = std::collections::HashMap::new();
    if todo.is_empty() {
        return out;
    }
    let http = reqwest::Client::builder()
        .user_agent(concat!("Forge/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .unwrap_or_default();
    for (id, p, folder) in todo {
        let seen = look(&p, folder.as_deref(), &http, &shared.env.secrets).await;
        out.insert(id, seen);
    }
    out
}

pub(crate) async fn fire_due(shared: &Arc<Shared>) -> Result<Vec<i64>> {
    let mut notices = Vec::new();
    let mut created = Vec::new();
    let mut probes = probe_due(shared).await;
    {
        let store = shared.store()?;
        let now = Utc::now();
        let min_gap =
            chrono::Duration::minutes(shared.env.config.limits.min_schedule_minutes as i64);
        for mut s in store.list_schedules()? {
            // A run that ended: judge it and move the schedule on.
            match forge_core::schedule_plan::settle(&store, &mut s, now) {
                Ok(Some(n)) => notices.push(n),
                Ok(None) => {}
                Err(e) => shared.error(&format!("settling schedule '{}'", s.name), &e),
            }
            // Forge looked first: nothing changed, so no model run.
            if let Some(seen) = probes.remove(&s.id) {
                match forge_core::schedule_plan::settle_probe(&store, &mut s, now, seen) {
                    Ok(false) => continue,
                    Ok(true) => {}
                    Err(e) => shared.error(&format!("checking schedule '{}'", s.name), &e),
                }
            } else if forge_core::schedule_plan::needs_probe(&s.plan, &s.state) {
                // Became due since the looks ran: look on the next pass.
                continue;
            }
            let fired = match forge_core::schedule_plan::fire(
                &store,
                &mut s,
                now,
                min_gap,
                shared.env.config.default_profile.as_deref(),
                &shared.env.data_dir,
            ) {
                Ok(f) => f,
                Err(e) => {
                    shared.error(&format!("starting schedule '{}'", s.name), &e);
                    continue;
                }
            };
            let Some(f) = fired else { continue };
            if let Some(due) = f.missed {
                let msg = format!(
                    "Caught up: schedule '{}' missed {} run(s) between {} and {} (the PC was off or asleep). One task covers them.",
                    s.name,
                    due.missed(),
                    due.first.with_timezone(&chrono::Local).format("%a %d %b %H:%M"),
                    due.last.with_timezone(&chrono::Local).format("%a %d %b %H:%M"),
                );
                store.add_note(f.task.id, "forge", "message", &msg)?;
                shared.missed.locked().push(Missed {
                    schedule: s.name.clone(),
                    missed: due.missed(),
                    first: due.first,
                    last: due.last,
                    caught_up_as_task: f.task.id,
                });
            }
            created.push(f.task.id);
        }
    }
    for n in notices {
        let tag = if n.needs_you {
            "warning"
        } else {
            "white_check_mark"
        };
        shared.notify(&n.title, &n.body, tag).await;
    }
    if !created.is_empty() {
        shared.wake.notify_one();
    }
    Ok(created)
}
