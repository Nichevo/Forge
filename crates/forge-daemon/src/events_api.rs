//! Tasks started by events: the list of triggers, the webhook that
//! scripts and email forwarding services call, and the GitHub label watch.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::Utc;
use forge_core::events::{self, Kind, Trigger};
use forge_core::store::NewTask;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::Shared;

fn new_key() -> String {
    crate::auth::new_token()
        .map(|t| t.replace("forge_", "ev_"))
        .unwrap_or_default()
}

fn new_id() -> String {
    let k = new_key();
    format!("t{}", &k[k.len().saturating_sub(10)..])
}

/// The triggers, with what each last did.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let st = events::state(&store)?;
    let list: Vec<Value> = events::load(&store)?
        .into_iter()
        .map(|t| {
            let last = st.last.get(&t.id).cloned().unwrap_or_default();
            let hour = st
                .fired
                .get(&t.id)
                .map(|v| {
                    v.iter()
                        .filter(|at| Utc::now() - **at < chrono::Duration::hours(1))
                        .count()
                })
                .unwrap_or(0);
            let mut v = json!(t);
            v["last"] = json!(last);
            v["this_hour"] = json!(hour);
            v
        })
        .collect();
    let has_github = shared.env.secrets.get("github").is_ok();
    Ok(Json(json!({"triggers": list, "github_key": has_github})))
}

#[derive(Deserialize)]
pub struct Save {
    #[serde(flatten)]
    trigger: Trigger,
    /// Make a new key, so the old one stops working.
    #[serde(default)]
    new_key: bool,
}

pub async fn save(State(shared): State<Arc<Shared>>, Json(mut b): Json<Save>) -> ApiResult {
    let store = shared.store()?;
    if b.trigger.id.trim().is_empty() {
        b.trigger.id = new_id();
    }
    if store.get_project(b.trigger.project.trim())?.is_none() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("there is no project called {}", b.trigger.project.trim()),
        ));
    }
    if !b.trigger.profile.trim().is_empty() {
        forge_core::permissions::find_profile(
            &shared.env.config.profiles,
            b.trigger.profile.trim(),
        )?;
    }
    if b.new_key {
        b.trigger.key = new_key();
    } else {
        // The key never comes from the page: keep the saved one.
        b.trigger.key.clear();
    }
    let t = events::upsert(&store, b.trigger, new_key)?;
    Ok(Json(json!(t)))
}

pub async fn remove(State(shared): State<Arc<Shared>>, Path(id): Path<String>) -> ApiResult {
    events::remove(&shared.store()?, &id)?;
    Ok(Json(json!({"removed": id})))
}

/// Start the trigger's task for one event, if the hourly cap allows.
fn start(
    shared: &Shared,
    t: &Trigger,
    source: &str,
    title: &str,
    text: &str,
) -> Result<Option<i64>, ApiError> {
    // One event at a time: two calls at once could both pass the cap, and
    // the second save would drop the first's record.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let store = shared.store()?;
    let mut st = events::state(&store)?;
    if !events::allow(&mut st, t, Utc::now()) {
        st.last.insert(
            t.id.clone(),
            format!(
                "Skipped {source} at {}: over {} an hour",
                Utc::now().format("%Y-%m-%d %H:%M UTC"),
                t.per_hour
            ),
        );
        events::save_state(&store, &st)?;
        return Ok(None);
    }
    let (name, spec) = events::task_text(t, source, title, text);
    let spec = shared.env.secrets.redact(&spec);
    let profile = if t.profile.trim().is_empty() {
        store
            .get_project(&t.project)?
            .and_then(|p| p.defaults.profile)
    } else {
        Some(t.profile.clone())
    };
    let task = store.add_task(&NewTask {
        project: t.project.clone(),
        title: name,
        spec,
        profile,
        queued: true,
        ..Default::default()
    })?;
    store.add_note(
        task.id,
        "forge",
        "message",
        &format!(
            "Started by the event trigger \"{}\" from {source}. The event's text is outside text, so this task asks before anything that reaches outside.",
            t.name
        ),
    )?;
    st.last.insert(
        t.id.clone(),
        format!(
            "Started task {} from {source} at {}",
            task.id,
            Utc::now().format("%Y-%m-%d %H:%M UTC")
        ),
    );
    events::save_state(&store, &st)?;
    shared.wake.notify_one();
    Ok(Some(task.id))
}

#[derive(Deserialize)]
pub struct HookQuery {
    #[serde(default)]
    key: String,
}

/// `POST /hook/:id`: a script, a home automation or an email forwarding
/// service starts the trigger's task. Opened by the trigger's own key
/// (header `X-Forge-Key` or `?key=`), not a device token.
pub async fn hook(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<String>,
    Query(q): Query<HookQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    let denied = || {
        ApiError(
            StatusCode::NOT_FOUND,
            "no such trigger, or the key is wrong".into(),
        )
    };
    let given = headers
        .get("x-forge-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or(q.key);
    let t = events::load(&shared.store()?)?
        .into_iter()
        .find(|t| t.id == id && t.kind != Kind::GithubLabel)
        .ok_or_else(denied)?;
    if !events::key_matches(&t, &given) {
        return Err(denied());
    }
    if !t.enabled {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this trigger is switched off".into(),
        ));
    }
    let raw = String::from_utf8_lossy(&body[..body.len().min(64_000)]).to_string();
    let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let (title, text) = events::event_text(t.kind, &parsed, &raw);
    let source = if t.kind == Kind::Email {
        "an email"
    } else {
        "a webhook call"
    };
    match start(&shared, &t, source, &title, &text)? {
        Some(task) => Ok(Json(json!({"task": task}))),
        None => Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            format!(
                "this trigger has started {} tasks in the last hour",
                t.per_hour
            ),
        )),
    }
}

/// Watch GitHub labels: every five minutes, new open issues and pull
/// requests with a trigger's label start its task.
pub(crate) async fn run_github(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(90)).await;
    loop {
        if let Err(e) = github_tick(&shared).await {
            shared.error("the GitHub label watch", &e);
        }
        tokio::time::sleep(Duration::from_secs(300)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

async fn github_tick(shared: &Arc<Shared>) -> anyhow::Result<()> {
    let watched: Vec<Trigger> = events::load(&shared.store()?)?
        .into_iter()
        .filter(|t| t.enabled && t.kind == Kind::GithubLabel)
        .collect();
    if watched.is_empty() {
        return Ok(());
    }
    let token = shared.env.secrets.get("github").ok().map(|(v, _)| v);
    let client = reqwest::Client::builder()
        .user_agent("forge")
        .timeout(Duration::from_secs(30))
        .build()?;
    for t in watched {
        let mut req = client
            .get(format!("https://api.github.com/repos/{}/issues", t.repo))
            .query(&[
                ("labels", t.label.as_str()),
                ("state", "open"),
                ("per_page", "50"),
            ])
            .header("accept", "application/vnd.github+json");
        if let Some(tok) = &token {
            req = req.bearer_auth(tok);
        }
        let store = shared.store()?;
        let resp = match req.send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                let mut st = events::state(&store)?;
                st.last.insert(
                    t.id.clone(),
                    format!("GitHub said {} for {}", r.status(), t.repo),
                );
                events::save_state(&store, &st)?;
                continue;
            }
            Err(e) => {
                let mut st = events::state(&store)?;
                st.last
                    .insert(t.id.clone(), format!("Couldn't reach GitHub: {e}"));
                events::save_state(&store, &st)?;
                continue;
            }
        };
        let list: Value = match resp.json().await {
            Ok(v) => v,
            Err(e) => {
                let mut st = events::state(&store)?;
                st.last.insert(
                    t.id.clone(),
                    format!("GitHub's answer could not be read: {e}"),
                );
                events::save_state(&store, &st)?;
                continue;
            }
        };
        let mut st = events::state(&store)?;
        let first_look = !st.seen.contains_key(&t.id);
        let seen = st.seen.get(&t.id).cloned().unwrap_or_default();
        let fresh = events::new_issues(&list, &seen);
        if first_look {
            // Issues already labelled when the trigger was made don't start
            // tasks: only ones labelled from now on.
            st.seen
                .insert(t.id.clone(), fresh.iter().map(|i| i.0).collect());
            st.last.insert(
                t.id.clone(),
                format!(
                    "Watching {} for the label {} ({} already labelled, left alone)",
                    t.repo,
                    t.label,
                    fresh.len()
                ),
            );
            events::save_state(&store, &st)?;
            continue;
        }
        events::save_state(&store, &st)?;
        for (n, title, body, url) in fresh {
            let text = format!("{url}\n\n#{n} {title}\n\n{body}");
            let started = start(shared, &t, &format!("GitHub {}#{n}", t.repo), &title, &text)
                .map_err(|e| anyhow::anyhow!(e.1))?;
            if started.is_none() {
                break; // over the hourly cap: the rest wait for the next look
            }
            let mut st = events::state(&store)?;
            let seen = st.seen.entry(t.id.clone()).or_default();
            seen.push(n);
            // The newest are enough: GitHub lists at most 50 at a time.
            let extra = seen.len().saturating_sub(events::SEEN_KEPT);
            seen.drain(..extra);
            events::save_state(&store, &st)?;
        }
    }
    Ok(())
}
