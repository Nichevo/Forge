//! The Home page's own settings: your usual asks, one press from the ask
//! box, and asks you typed more than once lately, offered as usuals.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use forge_core::store::Task;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::ApiResult;
use crate::Shared;

/// Settings key holding the usual asks, in the order you saved them.
pub const USUALS: &str = "home_usuals";
/// Most usuals kept.
const MAX_USUALS: usize = 12;
/// Longest usual kept, in characters.
const MAX_CHARS: usize = 400;
/// How far back to look for asks you typed more than once.
const REPEAT_DAYS: i64 = 60;
/// Most repeated asks offered.
const MAX_REPEATED: usize = 3;

fn usuals(store: &forge_core::Store) -> anyhow::Result<Vec<String>> {
    Ok(match store.get_setting(USUALS)? {
        Some(Value::Array(a)) => a
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    })
}

/// The same ask written a little differently still counts as the same.
fn same_key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', '?', '!'])
        .to_lowercase()
}

/// Asks you started yourself: not epic steps, splits, bench or playbook
/// work, schedules, or one of two minds' answers.
fn yours(t: &Task) -> bool {
    !["plan", "replan", "verify", "docs"].contains(&t.kind.as_str())
        && t.epic_id.is_none()
        && t.parent_id.is_none()
        && t.batch.is_none()
        && t.minds != 2
        && t.minds != 4
        && !t.spec.trim().is_empty()
}

/// Asks typed at least twice in the last 60 days that are not usuals
/// yet, most often first, each as you last wrote it.
pub fn repeated(
    tasks: &[Task],
    usuals: &[String],
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<Value> {
    let since = now - chrono::Duration::days(REPEAT_DAYS);
    let kept: Vec<String> = usuals.iter().map(|u| same_key(u)).collect();
    // Newest first, so the first text seen is the latest wording.
    let mut list: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.created_at >= since && yours(t))
        .collect();
    list.sort_by_key(|t| std::cmp::Reverse(t.created_at));
    let mut seen: HashMap<String, (String, usize, usize)> = HashMap::new();
    for (i, t) in list.iter().enumerate() {
        let text: String = t.spec.trim().chars().take(MAX_CHARS).collect();
        let key = same_key(&text);
        if key.is_empty() || kept.contains(&key) {
            continue;
        }
        seen.entry(key).or_insert((text, 0, i)).1 += 1;
    }
    let mut out: Vec<(String, usize, usize)> =
        seen.into_values().filter(|(_, n, _)| *n >= 2).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    out.into_iter()
        .take(MAX_REPEATED)
        .map(|(text, times, _)| json!({ "text": text, "times": times }))
        .collect()
}

pub async fn get(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let mine = usuals(&store)?;
    let again = repeated(&store.list_tasks(None)?, &mine, chrono::Utc::now());
    Ok(Json(json!({ "usuals": mine, "repeated": again })))
}

#[derive(Deserialize)]
pub struct Save {
    usuals: Vec<String>,
}

/// Save the usual asks: blank ones and repeats are dropped, each is cut
/// to 400 characters, and at most 12 are kept.
pub async fn save(State(shared): State<Arc<Shared>>, Json(b): Json<Save>) -> ApiResult {
    let mut keep: Vec<String> = Vec::new();
    for u in b.usuals {
        let text: String = u.trim().chars().take(MAX_CHARS).collect();
        if text.is_empty() || keep.iter().any(|k| same_key(k) == same_key(&text)) {
            continue;
        }
        keep.push(text);
        if keep.len() == MAX_USUALS {
            break;
        }
    }
    shared.store()?.set_setting(USUALS, &json!(keep))?;
    Ok(Json(json!({ "usuals": keep })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_key_ignores_spacing_case_and_end_marks() {
        assert_eq!(
            same_key("  Check  disk space? "),
            same_key("check disk space")
        );
    }
}
