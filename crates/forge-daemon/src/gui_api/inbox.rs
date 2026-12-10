//! What is waiting to be read in the Inbox.

use super::*;
use serde::Serialize;

/// Setting that remembers which finished tasks you have read, as task id →
/// the time it was read. A task that finishes again after that shows again.
pub(super) const INBOX_READ: &str = "inbox_read";
/// How far back the Inbox looks for results to read.
pub(crate) const TO_READ_DAYS: i64 = 3;
/// At most this many results to read.
pub(super) const TO_READ_MAX: usize = 15;

pub(crate) fn read_marks(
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

/// Setting for important results: tasks you starred (`on`) or unstarred
/// (`off`), and schedules and projects whose results are important.
pub(crate) const INBOX_IMPORTANT: &str = "inbox_important";
/// Most starred or unstarred task ids kept.
const IMPORTANT_KEPT: usize = 500;

/// Which results are important.
#[derive(Default, Serialize, Deserialize)]
pub struct Important {
    #[serde(default)]
    pub on: Vec<i64>,
    #[serde(default)]
    pub off: Vec<i64>,
    #[serde(default)]
    pub schedules: Vec<String>,
    #[serde(default)]
    pub projects: Vec<String>,
    /// When each schedule or project (`schedule:NAME`, `project:NAME`) was
    /// made important: only its results from then on stay in To read.
    #[serde(default)]
    pub since: std::collections::BTreeMap<String, chrono::DateTime<chrono::Utc>>,
}

/// How long a result that is important because of its schedule or project
/// stays in To read unread. A result you starred yourself stays until you
/// read it.
pub(super) const IMPORTANT_DAYS: i64 = 30;

impl Important {
    pub fn read(store: &forge_core::Store) -> anyhow::Result<Self> {
        Ok(store
            .get_setting(INBOX_IMPORTANT)?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    }
    pub fn save(&self, store: &forge_core::Store) -> anyhow::Result<()> {
        store.set_setting(INBOX_IMPORTANT, &serde_json::to_value(self)?)
    }
    /// A star you gave or took away wins over the schedule and project.
    pub fn is(&self, t: &forge_core::store::Task) -> bool {
        if self.on.contains(&t.id) {
            return true;
        }
        if self.off.contains(&t.id) {
            return false;
        }
        let schedule = t.batch.as_deref().and_then(|b| b.strip_prefix("schedule:"));
        schedule.is_some_and(|s| self.schedules.iter().any(|x| x == s))
            || self.projects.contains(&t.project)
    }
    /// Whether an unread result stays in To read past the usual few
    /// days: one you starred, or one from an important schedule or project
    /// that finished after it was made important, within 30 days. Making
    /// a project important doesn't bring back every old result in it.
    pub fn keeps(&self, t: &forge_core::store::Task, now: chrono::DateTime<chrono::Utc>) -> bool {
        if self.on.contains(&t.id) {
            return true;
        }
        if self.off.contains(&t.id) || t.updated_at < now - chrono::Duration::days(IMPORTANT_DAYS) {
            return false;
        }
        let from = |key: String| self.since.get(&key).is_some_and(|at| t.updated_at >= *at);
        let schedule = t.batch.as_deref().and_then(|b| b.strip_prefix("schedule:"));
        schedule
            .is_some_and(|s| self.schedules.iter().any(|x| x == s) && from(format!("schedule:{s}")))
            || (self.projects.contains(&t.project) && from(format!("project:{}", t.project)))
    }
    /// Star a task or take its star away.
    pub fn set(&mut self, id: i64, on: bool) {
        self.on.retain(|x| *x != id);
        self.off.retain(|x| *x != id);
        let list = if on { &mut self.on } else { &mut self.off };
        list.push(id);
        if list.len() > IMPORTANT_KEPT {
            list.drain(..list.len() - IMPORTANT_KEPT);
        }
    }
    /// Make a schedule's (`kind` "schedule") or a project's ("project")
    /// results important from now on, or not.
    pub fn set_name(&mut self, kind: &str, name: &str, on: bool) {
        let list = if kind == "schedule" {
            &mut self.schedules
        } else {
            &mut self.projects
        };
        let was = list.iter().any(|x| x == name);
        list.retain(|x| x != name);
        let key = format!("{kind}:{name}");
        if on {
            list.push(name.to_string());
            if !was || !self.since.contains_key(&key) {
                self.since.insert(key, chrono::Utc::now());
            }
        } else {
            self.since.remove(&key);
        }
    }
}

/// Where a result came from, for the To read filter: a schedule, Forge's
/// own background work (bench, trials, look-back replays), or you.
pub fn source(t: &forge_core::store::Task) -> &'static str {
    const OWN: [&str; 9] = [
        "bench", "replay", "trial", "tuning", "scout", "holdout", "lookback", "practice", "variety",
    ];
    match t.batch.as_deref() {
        Some(b) if b.starts_with("schedule:") => "schedule",
        Some(b) if OWN.iter().any(|o| b.starts_with(o)) => "forge",
        _ => "mine",
    }
}

/// Tasks that finished in the last few days and that you have not opened
/// or filed away since: the Inbox's "To read". Steps of a split task and
/// of an epic are left out; their parent or epic says how it went.
/// Important results come first and stay, however old and however many,
/// until you read or file them away.
pub fn to_read(
    store: &forge_core::Store,
    tasks: &[forge_core::store::Task],
) -> anyhow::Result<Vec<Value>> {
    use forge_core::store::TaskStatus;
    let marks = read_marks(store)?;
    let important = Important::read(store)?;
    let now = chrono::Utc::now();
    let since = now - chrono::Duration::days(TO_READ_DAYS);
    // Issues of schedules shown as Reports are read in Reports.
    let reports = forge_core::reports::report_names(store)?;
    let unread: Vec<(&forge_core::store::Task, bool)> = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Done | TaskStatus::Failed | TaskStatus::NeedsReview
            ) && t.parent_id.is_none()
                && t.epic_id.is_none()
                && !matches!(marks.get(&t.id), Some(read) if *read >= t.updated_at)
                && (!crate::reports_api::is_issue(t, &reports) || important.is(t))
        })
        .filter(|t| t.updated_at > since || important.keeps(t, now))
        .map(|t| (t, important.is(t)))
        .collect();
    let (mut stars, mut rest): (Vec<_>, Vec<_>) = unread.into_iter().partition(|(_, s)| *s);
    stars.sort_by_key(|(t, _)| std::cmp::Reverse(t.updated_at));
    rest.sort_by_key(|(t, _)| std::cmp::Reverse(t.updated_at));
    rest.truncate(TO_READ_MAX);
    Ok(stars
        .into_iter()
        .chain(rest)
        .map(|(t, star)| {
            json!({
                "id": t.id,
                "title": t.title,
                "project": t.project,
                "status": t.status,
                "updated_at": t.updated_at,
                "important": star,
                "source": source(t),
            })
        })
        .collect())
}

#[derive(Deserialize)]
pub struct ImportantBody {
    pub on: bool,
}

/// Star a task's result as important, or take the star away. It can be
/// starred before it runs.
pub async fn task_important(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<ImportantBody>,
) -> ApiResult {
    let store = shared.store()?;
    let mut imp = Important::read(&store)?;
    imp.set(id, b.on);
    imp.save(&store)?;
    Ok(Json(json!({ "id": id, "important": b.on })))
}

#[derive(Deserialize)]
pub struct ImportantNames {
    #[serde(default)]
    pub schedule: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    pub on: bool,
}

/// Which schedules and projects have important results, and set one.
pub async fn important_settings(State(shared): State<Arc<Shared>>) -> ApiResult {
    let imp = Important::read(&shared.store()?)?;
    Ok(Json(
        json!({ "schedules": imp.schedules, "projects": imp.projects }),
    ))
}
pub async fn save_important(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<ImportantNames>,
) -> ApiResult {
    let store = shared.store()?;
    let mut imp = Important::read(&store)?;
    if let Some(s) = &b.schedule {
        imp.set_name("schedule", s, b.on);
    }
    if let Some(p) = &b.project {
        imp.set_name("project", p, b.on);
    }
    imp.save(&store)?;
    Ok(Json(
        json!({ "schedules": imp.schedules, "projects": imp.projects }),
    ))
}

/// How far back the Inbox's "Done" group looks.
pub(super) const EARLIER_DAYS: i64 = 14;
/// At most this many rows in "Done".
pub(super) const EARLIER_MAX: usize = 40;

/// Work that has ended, newest first, for the Inbox's folded "Done" group:
/// so a project's or an epic's earlier tasks stay in view after you have
/// read them, or when they never went to "To read" at all (an epic's
/// steps). Steps a task was split into are left out; their parent says how
/// it went. Each row says which epic it belongs to.
pub fn earlier(
    store: &forge_core::Store,
    tasks: &[forge_core::store::Task],
) -> anyhow::Result<Vec<Value>> {
    use forge_core::store::TaskStatus;
    let since = chrono::Utc::now() - chrono::Duration::days(EARLIER_DAYS);
    let mut out: Vec<&forge_core::store::Task> = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Done
                    | TaskStatus::Failed
                    | TaskStatus::NeedsReview
                    | TaskStatus::Cancelled
            ) && t.parent_id.is_none()
                && t.updated_at > since
        })
        .collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
    let mut goals = std::collections::HashMap::new();
    let mut rows = Vec::new();
    for t in out.into_iter().take(EARLIER_MAX) {
        let epic = match t.epic_id {
            Some(e) => {
                let goal = goals
                    .entry(e)
                    .or_insert_with(|| store.get_epic(e).ok().flatten().map(|x| x.goal))
                    .clone();
                Some(json!({ "id": e, "goal": goal }))
            }
            None => None,
        };
        rows.push(json!({
            "id": t.id,
            "title": t.title,
            "project": t.project,
            "status": t.status,
            "updated_at": t.updated_at,
            "epic": epic,
        }));
    }
    Ok(rows)
}

#[derive(Deserialize)]
pub struct InboxRead {
    pub ids: Vec<i64>,
    /// Put them back in "To read" instead.
    #[serde(default)]
    pub unread: bool,
}

/// Mark results as read: they leave the Inbox's "To read" until they finish
/// again. Marks older than the Inbox looks back are dropped.
pub async fn inbox_read(State(shared): State<Arc<Shared>>, Json(b): Json<InboxRead>) -> ApiResult {
    if b.unread {
        mark_unread(&shared, &b.ids)?;
        return Ok(Json(json!({ "unread": b.ids })));
    }
    mark_read(&shared, &b.ids)?;
    Ok(Json(json!({ "read": b.ids })))
}

/// Put results back in "To read", as if they had not been opened.
pub fn mark_unread(shared: &Shared, ids: &[i64]) -> anyhow::Result<()> {
    let store = shared.store()?;
    let mut marks = read_marks(&store)?;
    for id in ids {
        marks.remove(id);
    }
    let map: serde_json::Map<String, Value> = marks
        .into_iter()
        .map(|(id, at)| (id.to_string(), json!(at)))
        .collect();
    store.set_setting(INBOX_READ, &Value::Object(map))?;
    Ok(())
}

pub fn mark_read(shared: &Shared, ids: &[i64]) -> anyhow::Result<()> {
    let store = shared.store()?;
    let now = chrono::Utc::now();
    // Marks are kept as long as a result can still show unread: a few
    // days, 30 for important ones, and always for ones you starred (or a
    // starred result read a week ago would come back).
    let keep_after = now - chrono::Duration::days(IMPORTANT_DAYS + 1);
    let starred = Important::read(&store)?.on;
    let mut marks = read_marks(&store)?;
    marks.retain(|id, at| *at > keep_after || starred.contains(id));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_important_project_keeps_only_results_from_then_on() {
        let store = forge_core::Store::open_in_memory().unwrap();
        let t = store
            .add_task(&forge_core::store::NewTask {
                project: "news".into(),
                title: "Morning news".into(),
                ..Default::default()
            })
            .unwrap();
        let now = chrono::Utc::now();
        let mut imp = Important::default();
        imp.set_name("project", "news", true);
        let mut before = t.clone();
        before.updated_at = now - chrono::Duration::days(5);
        assert!(imp.is(&before), "starred by its project");
        assert!(
            !imp.keeps(&before, now),
            "an old result doesn't come back when its project is made important"
        );
        let mut after = t.clone();
        after.updated_at = now + chrono::Duration::seconds(1);
        assert!(imp.keeps(&after, now));
        let mut stale = after.clone();
        stale.updated_at = now - chrono::Duration::days(IMPORTANT_DAYS + 1);
        imp.since
            .insert("project:news".into(), now - chrono::Duration::days(60));
        assert!(!imp.keeps(&stale, now), "past 30 days it goes");
        imp.set(t.id, true);
        assert!(imp.keeps(&stale, now), "a star of your own stays");
        imp.set_name("project", "news", false);
        assert!(!imp.since.contains_key("project:news"));
    }
}
