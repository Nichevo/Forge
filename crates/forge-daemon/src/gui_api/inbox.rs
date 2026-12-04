//! What is waiting to be read in the Inbox.

use super::*;

/// Setting that remembers which finished tasks you have read, as task id →
/// the time it was read. A task that finishes again after that shows again.
pub(super) const INBOX_READ: &str = "inbox_read";
/// How far back the Inbox looks for results to read.
pub(super) const TO_READ_DAYS: i64 = 3;
/// At most this many results to read.
pub(super) const TO_READ_MAX: usize = 15;

pub(super) fn read_marks(
    store: &forge_core::Store,
) -> anyhow::Result<std::collections::HashMap<i64, chrono::DateTime<chrono::Utc>>> {
    Ok(match store.get_setting(INBOX_READ)? {
        Some(Value::Object(m)) => m
            .into_iter()
            .filter_map(|(k, v)| {
                let id = k.parse().ok()?;
                let at = v.as_str()?.parse().ok()?;
                Some((id, at))
            })
            .collect(),
        _ => Default::default(),
    })
}

/// Tasks that finished in the last few days and that you have not opened
/// or filed away since: the Inbox's "To read". Steps of a split task and
/// of an epic are left out; their parent or epic says how it went.
pub fn to_read(
    store: &forge_core::Store,
    tasks: &[forge_core::store::Task],
) -> anyhow::Result<Vec<Value>> {
    use forge_core::store::TaskStatus;
    let marks = read_marks(store)?;
    let since = chrono::Utc::now() - chrono::Duration::days(TO_READ_DAYS);
    let mut out: Vec<&forge_core::store::Task> = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Done | TaskStatus::Failed | TaskStatus::NeedsReview
            ) && t.parent_id.is_none()
                && t.epic_id.is_none()
                && t.updated_at > since
                && !matches!(marks.get(&t.id), Some(read) if *read >= t.updated_at)
        })
        .collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
    Ok(out
        .into_iter()
        .take(TO_READ_MAX)
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "project": t.project,
                "status": t.status,
                "updated_at": t.updated_at,
            })
        })
        .collect())
}

#[derive(Deserialize)]
pub struct InboxRead {
    pub ids: Vec<i64>,
}

/// Mark results as read: they leave the Inbox's "To read" until they finish
/// again. Marks older than the Inbox looks back are dropped.
pub async fn inbox_read(State(shared): State<Arc<Shared>>, Json(b): Json<InboxRead>) -> ApiResult {
    mark_read(&shared, &b.ids)?;
    Ok(Json(json!({ "read": b.ids })))
}

pub fn mark_read(shared: &Shared, ids: &[i64]) -> anyhow::Result<()> {
    let store = shared.store()?;
    let now = chrono::Utc::now();
    let keep_after = now - chrono::Duration::days(TO_READ_DAYS + 1);
    let mut marks = read_marks(&store)?;
    marks.retain(|_, at| *at > keep_after);
    for id in ids {
        marks.insert(*id, now);
    }
    let map: serde_json::Map<String, Value> = marks
        .into_iter()
        .map(|(id, at)| (id.to_string(), json!(at)))
        .collect();
    store.set_setting(INBOX_READ, &Value::Object(map))?;
    Ok(())
}
