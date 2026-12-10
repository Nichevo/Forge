//! Checking GitHub for a new Forge version.

use super::*;

/// Look for a new release a minute after starting, then once a day, and
/// tell the user once per new version. Nothing is installed automatically.
pub(crate) async fn check_updates(shared: Arc<Shared>) {
    let cfg = &shared.env.config.update;
    if !cfg.check || cfg.source().is_none() {
        return;
    }
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        let wait = match check_for_update(&shared).await {
            // Just published: look again once its downloads are built.
            Ok(forge_core::update::Found::StillBuilding) => Duration::from_secs(30 * 60),
            _ => Duration::from_secs(24 * 3600),
        };
        tokio::time::sleep(wait).await;
    }
}

/// Look for a new release now: remember what was found, and tell the user
/// once per new version.
pub(crate) async fn check_for_update(shared: &Shared) -> Result<forge_core::update::Found> {
    use forge_core::update::Found;
    let found = async {
        let release = shared.env.config.update.updater()?.latest().await?;
        Ok::<_, anyhow::Error>((release.found(), release))
    }
    .await;
    let at = chrono::Utc::now();
    let (found, release) = match found {
        Ok(f) => f,
        Err(e) => {
            *shared.update_checked.locked() = Some(UpdateCheck {
                at,
                error: Some(format!("{e:#}")),
                building: None,
            });
            return Err(e);
        }
    };
    *shared.update_checked.locked() = Some(UpdateCheck {
        at,
        error: None,
        building: (found == Found::StillBuilding).then(|| release.version.clone()),
    });
    if found != Found::Available {
        if found == Found::UpToDate {
            *shared.update.locked() = None;
        }
        return Ok(found);
    }
    let already_told = {
        let mut current = shared.update.locked();
        let told = current
            .as_ref()
            .is_some_and(|u| u.version == release.version);
        *current = Some(AvailableUpdate {
            version: release.version.clone(),
            page: release.page.clone(),
            notes: release.notes.clone(),
        });
        told
    };
    if !already_told {
        shared
            .notify(
                &format!("Forge {} is available", release.version),
                "Open Forge and choose Update now. It restarts itself and the window reconnects.",
                "arrow_up",
            )
            .await;
    }
    Ok(found)
}

/// Tasks working now: running and not waiting for your answer.
pub(crate) fn working(shared: &Shared) -> usize {
    shared
        .running
        .locked()
        .values()
        .filter(|(t, _)| !t.waiting)
        .count()
}

/// "Update when quiet": once no task is working and none of your shells is
/// open in the Terminal panel, start the update. Tasks waiting for your
/// answer are queued again and ask again afterwards.
pub(crate) async fn update_when_quiet(shared: Arc<Shared>) {
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let asked = *shared.update_when_quiet.locked();
        if asked.is_none() || working(&shared) > 0 || forge_core::live::open_shells() > 0 {
            continue;
        }
        if let Err(e) = crate::gui_api::spawn_update(&shared, true) {
            shared.error("update", &anyhow!("{}", e.1));
        }
    }
}
