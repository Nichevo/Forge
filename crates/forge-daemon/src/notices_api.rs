//! Notification history under the bell: every notification Forge sent,
//! with "Didn't need this" and "Unclear" so Forge learns which ones help.
//! After three "Didn't need this" on one sort, Forge offers to stop
//! popping that sort up (it stays in the history).

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::{Shared, QUIET_TOPICS_KEY};

const DISMISSED_KEY: &str = "notices_offer_dismissed";
/// "Didn't need this" on one sort this many times offers to quiet it.
pub(crate) const OFFER_AFTER: i64 = 3;

/// The sort of notification in plain words.
pub(crate) fn topic_words(topic: &str) -> String {
    match topic {
        "approval" => "Approvals",
        "reminder" => "Reminders you asked for",
        "task-waiting" => "Tasks waiting for you",
        "task-done" => "Tasks done",
        "task-important" => "Important results",
        "task-failed" => "Tasks that failed",
        "your-step" => "Steps for you",
        "epic-done" => "Epics done",
        "epic-stuck" => "Epics stuck",
        "epic-review" => "Epic plans to approve",
        "epic-milestone" => "Epic milestones",
        "epic-budget" => "Epic budgets",
        "bench" => "Bench rounds",
        "scout" => "Model scout",
        "model-trial" => "Model trials",
        "report" => "Morning report",
        "memory" => "Memory tidying",
        "update" => "Forge updates",
        other => other,
    }
    .to_string()
}

fn list_setting(shared: &Shared, key: &str) -> anyhow::Result<Vec<String>> {
    Ok(shared
        .store()?
        .get_setting(key)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn set_list(shared: &Shared, key: &str, list: &[String]) -> anyhow::Result<()> {
    shared.store()?.set_setting(key, &json!(list))
}

/// A sort you keep marking "Didn't need this", if Forge should offer to
/// quiet it: (topic, how many).
pub(crate) fn quiet_offer(shared: &Shared) -> anyhow::Result<Option<(String, i64)>> {
    let quiet = list_setting(shared, QUIET_TOPICS_KEY)?;
    let dismissed = list_setting(shared, DISMISSED_KEY)?;
    let since = chrono::Utc::now() - chrono::Duration::days(30);
    Ok(shared
        .store()?
        .notice_counts(since)?
        .into_iter()
        .filter(|(t, ..)| !quiet.contains(t) && !dismissed.contains(t))
        .find(|(_, _, _, not_needed, _)| *not_needed >= OFFER_AFTER)
        .map(|(t, _, _, n, _)| (t, n)))
}

#[derive(Deserialize)]
pub struct HistoryQuery {
    #[serde(default)]
    limit: Option<i64>,
}

pub async fn history(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult {
    let list = shared
        .store()?
        .recent_notices(q.limit.unwrap_or(100).clamp(1, 500))?;
    let quiet = list_setting(&shared, QUIET_TOPICS_KEY)?;
    let offer = quiet_offer(&shared)?;
    Ok(Json(json!({
        "notices": list.iter().map(|n| {
            let mut v = json!(n);
            v["topic_words"] = json!(topic_words(&n.topic));
            v
        }).collect::<Vec<_>>(),
        "quiet": quiet.iter().map(|t| json!({"topic": t, "words": topic_words(t)})).collect::<Vec<_>>(),
        "offer": offer.map(|(t, n)| json!({"topic": t, "words": topic_words(&t), "count": n})),
    })))
}

#[derive(Deserialize)]
pub struct FeedbackBody {
    /// `not_needed`, `unclear`, or null to take it back.
    pub feedback: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn feedback(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<FeedbackBody>,
) -> ApiResult {
    if let Some(f) = b.feedback.as_deref() {
        if !matches!(f, "not_needed" | "unclear") {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "feedback is not_needed or unclear".into(),
            ));
        }
    }
    shared
        .store()?
        .notice_feedback(id, b.feedback.as_deref(), b.note.as_deref())
        .map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("{e:#}")))?;
    let offer = quiet_offer(&shared)?;
    Ok(Json(json!({
        "ok": true,
        "offer": offer.map(|(t, n)| json!({"topic": t, "words": topic_words(&t), "count": n})),
    })))
}

#[derive(Deserialize)]
pub struct QuietBody {
    pub topic: String,
    /// true: stop popping it up; false: pop it up again.
    pub quiet: bool,
    /// Just say no to the offer, without quieting.
    #[serde(default)]
    pub dismiss: bool,
}

pub async fn quiet(State(shared): State<Arc<Shared>>, Json(b): Json<QuietBody>) -> ApiResult {
    if b.dismiss {
        let mut d = list_setting(&shared, DISMISSED_KEY)?;
        if !d.contains(&b.topic) {
            d.push(b.topic.clone());
        }
        set_list(&shared, DISMISSED_KEY, &d)?;
        return Ok(Json(json!({"dismissed": b.topic})));
    }
    let mut q = list_setting(&shared, QUIET_TOPICS_KEY)?;
    q.retain(|t| *t != b.topic);
    if b.quiet {
        q.push(b.topic.clone());
    }
    set_list(&shared, QUIET_TOPICS_KEY, &q)?;
    Ok(Json(json!({"quiet": q})))
}
