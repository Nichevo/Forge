//! The loop that keeps Ollama on the graphics card (see
//! `forge_core::ollama_card`): it marks each run with where it ran, and
//! when Ollama has started without the card on a PC that has one, it
//! restarts Ollama once and tells you, and tells you again if that
//! didn't help. It never acts while Ollama's installer runs: the
//! installer starts Ollama itself when it is done.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use forge_core::backend::BackendKind;
use forge_core::ollama_card::{self, Act, Compute};
use forge_core::problems::{Level, NewProblem};

use crate::Shared;

/// How often Forge looks.
const EVERY: Duration = Duration::from_secs(60);

/// What the loop remembers between looks.
#[derive(Default)]
struct Seen {
    /// The server start already dealt with.
    handled: Option<DateTime<Utc>>,
    /// When Forge last restarted Ollama for this.
    restarted: Option<DateTime<Utc>>,
}

/// The local Ollama backends: the runs Forge can mark.
fn local_ollama(shared: &Shared) -> Vec<String> {
    shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.is_local() && b.kind == BackendKind::Ollama)
        .map(|b| b.name.clone())
        .collect()
}

/// A graphics card this PC has, as Forge's own readings see it.
fn has_card(shared: &Shared) -> bool {
    shared
        .reading()
        .is_some_and(|r| r.gpus.iter().any(|g| g.vram_total_mb >= 2048))
}

pub async fn watch(shared: Arc<Shared>) {
    // Let the first readings of the PC come in.
    tokio::time::sleep(Duration::from_secs(30)).await;
    let mut seen = Seen::default();
    loop {
        if let Err(e) = look(&shared, &mut seen).await {
            shared.error("ollama card", &e);
        }
        tokio::time::sleep(EVERY).await;
    }
}

async fn look(shared: &Arc<Shared>, seen: &mut Seen) -> anyhow::Result<()> {
    let Some(log) =
        forge_core::ai_use::probe::ollama_log_path(shared.env.config.ai_use.ollama_log.as_deref())
    else {
        return Ok(());
    };
    let starts = tokio::task::spawn_blocking(move || ollama_card::read_starts(&log)).await?;
    let Some(latest) = starts.last().cloned() else {
        return Ok(());
    };
    // Mark the runs: on the card or on the CPU, by when they started.
    let backends = local_ollama(shared);
    if !backends.is_empty() {
        let store = shared.store()?;
        for s in ollama_card::stretches(&starts) {
            if let Some(p) = s.compute.placement() {
                store.mark_run_placement(&backends, s.from, s.to, p)?;
            }
        }
    }
    if seen.handled == Some(latest.at) || latest.compute == Compute::Unknown {
        return Ok(());
    }
    let card = has_card(shared);
    match ollama_card::decide(&latest, card, seen.restarted) {
        Act::Nothing => {
            seen.handled = Some(latest.at);
        }
        Act::Restart => {
            let names = tokio::task::spawn_blocking(forge_core::bringback::process_names).await?;
            if let Some(setup) = ollama_card::installer_running(&names, "ollama") {
                forge_core::log_out!(
                    "Ollama runs without the graphics card, but its installer ({setup}) is still at work; Forge waits for it"
                );
                return Ok(());
            }
            seen.handled = Some(latest.at);
            seen.restarted = Some(Utc::now());
            let data = shared.paths.data_dir.clone();
            let done = tokio::task::spawn_blocking(move || ollama_card::restart(&data)).await?;
            let (title, body) = match &done {
                Ok(()) => (
                    "Forge restarted Ollama",
                    "Ollama had started without your graphics card, so every model ran on the CPU (many times slower). Forge started it again so it finds the card."
                        .to_string(),
                ),
                Err(e) => (
                    "Ollama is running without your graphics card",
                    format!(
                        "Every model runs on the CPU, many times slower. Forge couldn't restart it ({e:#}). Quit Ollama from its tray icon and start it again."
                    ),
                ),
            };
            forge_core::log_out!("{title}: {body}");
            shared.problem(
                NewProblem::new(Level::Warning, "ollama", body.clone()).context(shared.pc_now()),
            );
            shared.notify(title, &body, "warning").await;
        }
        Act::Tell => {
            seen.handled = Some(latest.at);
            let body = "Forge restarted Ollama, and it still can't see your graphics card, so models run on the CPU. Restart Windows; if that doesn't help, update the graphics driver.";
            forge_core::log_out!("Ollama still has no graphics card: {body}");
            shared
                .problem(NewProblem::new(Level::Warning, "ollama", body).context(shared.pc_now()));
            shared
                .notify("Ollama still can't see your graphics card", body, "warning")
                .await;
        }
    }
    Ok(())
}
