//! The model line-up (see `forge_core::lineup`): where each model stands,
//! your moves, turns for other models, and the promote and move-out cards.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::lineup::{self, Card, Group};
use forge_core::modelcards;
use forge_core::store::{Device, Store};
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

/// Installed chat models, by name, once each.
pub(crate) fn installed(store: &Store) -> anyhow::Result<Vec<forge_core::store::ModelRecord>> {
    let mut list = store.list_models(None)?;
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list.dedup_by(|a, b| a.name == b.name);
    Ok(list)
}

/// The line-up, the turns and the cards.
pub async fn page(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let models = installed(&store)?;
    let l = lineup::load(&store)?;
    Ok(Json(json!({
        "models": lineup::all(&store, &models)?,
        "turns": l.turns,
        "max_turn_share": lineup::MAX_TURN_SHARE,
        "skills": forge_core::reputation::SKILLS,
        "cards": fresh_cards(&store)?,
        "votes": modelcards::tally(&modelcards::load_votes(&store)?),
        "kinds": modelcards::KINDS,
        "promotions": promotions_view(&store, &l, &models)?,
    })))
}

/// Which model is picked first for each kind of work, with how it did at
/// its last bench check-up.
fn promotions_view(
    store: &Store,
    l: &lineup::Lineup,
    models: &[forge_core::store::ModelRecord],
) -> anyhow::Result<serde_json::Value> {
    let p = lineup::promotions(l);
    if p.is_empty() {
        return Ok(json!({}));
    }
    let verdicts = forge_core::verdict::all(store, models)?;
    let mut out = serde_json::Map::new();
    for (skill, (model, at)) in p {
        let v = verdicts.iter().find(|v| v.model == model);
        out.insert(
            skill,
            json!({"model": model, "since": at, "answer": v.map(|v| v.answer),
                   "why": v.map(|v| v.why.clone()), "last_round": v.and_then(|v| v.last_round),
                   "rounds": v.map(|v| v.rounds.clone())}),
        );
    }
    Ok(serde_json::Value::Object(out))
}

/// The cards, worked out at most once a minute: they read the bench, the
/// scorecards and the variety map.
type CardCache = Mutex<Option<(Instant, Vec<Card>)>>;
static CARDS: OnceLock<CardCache> = OnceLock::new();

fn fresh_cards(store: &Store) -> anyhow::Result<Vec<Card>> {
    let cell = CARDS.get_or_init(|| Mutex::new(None));
    if let Some((at, cards)) = cell.lock().ok().and_then(|c| c.clone()) {
        if at.elapsed() < Duration::from_secs(60) {
            return Ok(cards);
        }
    }
    let cards = lineup::cards(store, &installed(store)?)?;
    if let Ok(mut c) = cell.lock() {
        *c = Some((Instant::now(), cards.clone()));
    }
    Ok(cards)
}

/// After a move, the cards are worked out again.
pub(crate) fn forget_cards() {
    if let Some(cell) = CARDS.get() {
        if let Ok(mut c) = cell.lock() {
            *c = None;
        }
    }
}

/// For the Inbox.
pub(crate) fn to_decide(store: &Store) -> anyhow::Result<Vec<Card>> {
    fresh_cards(store)
}

#[derive(Deserialize)]
pub struct PlaceBody {
    pub model: String,
    /// Empty: back to where Forge would put it.
    #[serde(default)]
    pub group: Option<Group>,
    #[serde(default)]
    pub promoted_for: Vec<String>,
    #[serde(default)]
    pub note: String,
}

/// Move a model in the line-up.
pub async fn place(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<PlaceBody>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let replaced = lineup::replaces(&lineup::load(&store)?, &b.model, &b.promoted_for);
    match b.group {
        Some(g) => {
            lineup::place(&store, &b.model, g, b.promoted_for, &b.note).map_err(bad)?;
            // A model you place yourself is decided: its scout trial, if
            // it waits for Keep or Remove, ends as kept.
            let undecided = forge_core::scout::load(&store)?
                .trials
                .iter()
                .any(|t| t.model == b.model && t.undecided());
            if undecided {
                forge_core::scout::decide(&store, &b.model, true)?;
            }
        }
        None => {
            lineup::unplace(&store, &b.model).map_err(bad)?;
        }
    }
    forget_cards();
    let models = installed(&store)?;
    let st = lineup::all(&store, &models)?
        .into_iter()
        .find(|s| s.model == b.model);
    let replaced: Vec<serde_json::Value> = replaced
        .into_iter()
        .map(|(skill, model)| json!({"skill": skill, "model": model}))
        .collect();
    Ok(Json(json!({"standing": st, "replaced": replaced})))
}

#[derive(Deserialize)]
pub struct UnpromoteBody {
    pub model: String,
    /// Empty: every kind of work it is promoted for.
    #[serde(default)]
    pub skill: String,
}

/// Take back a promotion; the model stays In use.
pub async fn unpromote(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<UnpromoteBody>,
) -> ApiResult {
    require_local(&device)?;
    lineup::unpromote(&shared.store()?, &b.model, &b.skill).map_err(bad)?;
    forget_cards();
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct TurnBody {
    /// A kind of work and the share for it…
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub share: f64,
    /// …or a model, with how often to use it ("less", "normal", "more",
    /// "lots")…
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub usage: Option<String>,
    /// …or, from before 0.62, switched on (use more) or off (normal).
    #[serde(default)]
    pub on: bool,
}

/// How often a model is used, and extra turns for a kind of work.
pub async fn turn(State(shared): State<Arc<Shared>>, Json(b): Json<TurnBody>) -> ApiResult {
    let store = shared.store()?;
    let l = match (b.skill, b.model) {
        (Some(s), _) => lineup::set_turn(&store, &s, b.share).map_err(bad)?,
        (None, Some(m)) => match b.usage.as_deref() {
            Some(u) => {
                let u = lineup::Usage::parse(u)
                    .ok_or_else(|| bad(anyhow::anyhow!("use one of less, normal, more or lots")))?;
                lineup::set_usage(&store, &m, u).map_err(bad)?
            }
            None => lineup::set_takes_turns(&store, &m, b.on).map_err(bad)?,
        },
        (None, None) => return Err(bad(anyhow::anyhow!("give a kind of work or a model"))),
    };
    Ok(Json(json!({"turns": l.turns, "usage": l.usage})))
}

#[derive(Deserialize)]
pub struct SnoozeBody {
    pub key: String,
}

/// "Not now" on a card.
pub async fn snooze(State(shared): State<Arc<Shared>>, Json(b): Json<SnoozeBody>) -> ApiResult {
    lineup::snooze(&shared.store()?, &b.key)?;
    forget_cards();
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct CardQuery {
    pub model: String,
}

/// A model's card: what Forge worked out, with your words on top.
pub async fn model_card(
    State(shared): State<Arc<Shared>>,
    axum::extract::Query(q): axum::extract::Query<CardQuery>,
) -> ApiResult {
    let model = q.model;
    let store = shared.store()?;
    let Some(m) = installed(&store)?.into_iter().find(|m| m.name == model) else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("{model} is not installed; refresh Installed models and try again"),
        ));
    };
    let card = modelcards::card(&store, &m, &store.scorecards(None)?)?;
    Ok(Json(json!({"card": card, "kinds": modelcards::KINDS})))
}

#[derive(Deserialize)]
pub struct CardBody {
    pub model: String,
    pub edits: modelcards::Edits,
}

/// Save your words on a model's card.
pub async fn save_card(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<CardBody>,
) -> ApiResult {
    require_local(&device)?;
    modelcards::save_edits(&shared.store()?, &b.model, b.edits).map_err(bad)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct VoteBody {
    pub task_id: i64,
    pub a: String,
    pub b: String,
    /// a, b or same.
    pub better: String,
}

/// Which of two answers was better.
pub async fn vote(State(shared): State<Arc<Shared>>, Json(b): Json<VoteBody>) -> ApiResult {
    let store = shared.store()?;
    let v = modelcards::vote(&store, b.task_id, &b.a, &b.b, &b.better).map_err(bad)?;
    forget_cards();
    Ok(Json(json!({"vote": v})))
}
