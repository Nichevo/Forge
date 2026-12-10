//! Keeping the command history: every command the Terminal panel shows
//! (a task's, a tool's, a saved command's, what a shell ran first) goes
//! into the store when it starts and again when it ends, so This PC ›
//! History has it for 90 days after the panel lets it go.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use forge_core::live::{self, Info, Kind};
use forge_core::store::CommandRecord;

use crate::Shared;

/// A session's key: its start time and number (numbers start again
/// after a restart).
pub(crate) fn live_key(i: &Info) -> String {
    format!("{}#{}", i.started.timestamp_millis(), i.id)
}

/// The record for a session, with the end of its output.
pub(crate) fn record_of(i: &Info) -> CommandRecord {
    let tail = live::read(i.id, i.size.saturating_sub(3000))
        .map(|c| live::strip_codes(&c.data))
        .unwrap_or_default();
    CommandRecord {
        id: 0,
        live_key: live_key(i),
        started_at: i.started,
        ended_at: i.ended,
        kind: match i.kind {
            Kind::Task => "task",
            Kind::Background => "background",
            Kind::Shell => "shell",
        }
        .into(),
        task_id: i.task_id,
        epic_id: i.epic_id,
        command: i.command.clone(),
        source: i.source.clone(),
        place: i.place.clone(),
        contained: i.contained,
        exit_code: i.exit_code,
        last_line: i.last_line.clone(),
        tail,
    }
}

/// Write down what's new in the Terminal panel: sessions not seen yet,
/// and sessions that ended. True when anything was written.
pub(crate) fn note_sessions(
    shared: &Shared,
    seen: &mut HashSet<String>,
    ended: &mut HashSet<String>,
) -> bool {
    let Ok(store) = shared.store() else {
        return false;
    };
    let list = live::list();
    let mut wrote = false;
    for i in &list {
        if i.command.trim().is_empty() {
            continue;
        }
        let key = live_key(i);
        if ended.contains(&key) {
            continue;
        }
        let over = i.ended.is_some();
        if seen.contains(&key) && !over {
            continue;
        }
        if store.keep_command(&record_of(i)).is_ok() {
            wrote = true;
            seen.insert(key.clone());
            if over {
                ended.insert(key);
            }
        }
    }
    // Forget sessions the panel has let go.
    let now: HashSet<String> = list.iter().map(live_key).collect();
    seen.retain(|k| now.contains(k));
    ended.retain(|k| now.contains(k));
    wrote
}

pub(crate) async fn keep_command_history(shared: Arc<Shared>) {
    let mut seen = HashSet::new();
    let mut ended = HashSet::new();
    let mut ticks: u64 = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
        note_sessions(&shared, &mut seen, &mut ended);
        if ticks.is_multiple_of(1800) {
            if let Ok(s) = shared.store() {
                let _ = s.prune_command_history();
            }
        }
        ticks += 1;
    }
}
