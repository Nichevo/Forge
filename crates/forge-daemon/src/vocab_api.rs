//! Sharper words for an ask (see `forge_core::vocab`): Sharpen my ask under
//! the ask box, Teach me the terms, and the word lists you kept.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use forge_core::backend::Backend;
use forge_core::chat::{ChatMessage, ChatOptions};
use forge_core::vocab;
use serde::Deserialize;
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::Shared;

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

/// Ask a local model once, with no tools, and give back its reply.
async fn ask_once(
    shared: &Shared,
    prompt: String,
    wanted: Option<&str>,
) -> Result<(String, String), ApiError> {
    let cfg = shared
        .env
        .config
        .pick(None)
        .map_err(|e| bad(format!("{e:#}")))?;
    let backend =
        Backend::connect_with(cfg, Some(&shared.env.secrets)).map_err(|e| bad(format!("{e:#}")))?;
    let model = crate::quick_api::choose(shared, &backend, wanted)
        .await
        .ok_or_else(|| bad("no model to ask: install one on the Models page"))?;
    let messages = vec![ChatMessage::user(prompt)];
    let options = ChatOptions {
        num_ctx: Some(8192),
        temperature: Some(0.2),
        ..Default::default()
    };
    let reply = tokio::time::timeout(
        Duration::from_secs(180),
        backend.chat(&model, &messages, &[], &options, |_| {}),
    )
    .await
    .map_err(|_| bad(format!("{model} took more than 3 minutes")))?
    .map_err(|e| bad(format!("{model}: {e:#}")))?;
    Ok((reply.content, model))
}

/// Word lists kept for `project` (and those for every project).
fn word_lists(shared: &Shared, project: &str) -> Vec<forge_core::memory::Fact> {
    let Ok(store) = shared.store() else {
        return Vec::new();
    };
    let Ok(m) = shared.env.memory(&store) else {
        return Vec::new();
    };
    let m = m.for_project(project, false);
    m.all()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| {
            f.status == forge_core::memory::Status::Active
                && f.tags.iter().any(|t| t == vocab::WORDS_TAG)
                && (f.project.is_empty() || f.project == project)
        })
        .collect()
}

#[derive(Deserialize)]
pub struct SharpenBody {
    ask: String,
    #[serde(default)]
    project: String,
    #[serde(default)]
    model: Option<String>,
}

/// `POST /api/ask/sharpen`: the ask in the trade's own words, and the terms
/// it brought in.
pub async fn sharpen(State(shared): State<Arc<Shared>>, Json(b): Json<SharpenBody>) -> ApiResult {
    let ask = b.ask.trim();
    if ask.is_empty() {
        return Err(bad("type your ask first, then press Sharpen"));
    }
    if ask.chars().count() > 8_000 {
        return Err(bad(
            "that ask is long already; sharpen a shorter part of it",
        ));
    }
    let known: Vec<String> = word_lists(&shared, &b.project)
        .iter()
        .flat_map(|f| vocab::known_lines(&f.body))
        .collect();
    let (reply, model) = ask_once(
        &shared,
        vocab::sharpen_prompt(ask, &known),
        b.model.as_deref(),
    )
    .await?;
    let s = vocab::parse_sharpened(&reply, ask)
        .map_err(|e| bad(format!("{model}: {e:#}; try again")))?;
    Ok(Json(json!({
        "ask": s.ask,
        "terms": s.terms,
        "subject": s.subject,
        "unchanged": s.unchanged,
        "model": model,
        "known": known.len(),
    })))
}

#[derive(Deserialize)]
pub struct TermsBody {
    subject: String,
    #[serde(default)]
    ask: String,
    #[serde(default)]
    project: String,
    /// Keep them as a fact for the project.
    #[serde(default)]
    save: bool,
    /// Terms you already have from the window (Keep after looking).
    #[serde(default)]
    terms: Option<Vec<vocab::Term>>,
    #[serde(default)]
    model: Option<String>,
}

/// `POST /api/ask/terms`: the words professionals use for a subject, and,
/// with `save`, kept for the project so its tasks use them.
pub async fn terms(State(shared): State<Arc<Shared>>, Json(b): Json<TermsBody>) -> ApiResult {
    let subject = b.subject.trim();
    if subject.is_empty() {
        return Err(bad(
            "name the subject first, e.g. game lighting or survey statistics",
        ));
    }
    let (lesson, model) = match b.terms.filter(|t| !t.is_empty()) {
        Some(terms) => (
            vocab::Lesson {
                subject: subject.to_string(),
                terms,
            },
            String::new(),
        ),
        None => {
            let (reply, model) = ask_once(
                &shared,
                vocab::terms_prompt(subject, &b.ask),
                b.model.as_deref(),
            )
            .await?;
            (
                vocab::parse_lesson(&reply, subject).map_err(|e| bad(format!("{model}: {e:#}")))?,
                model,
            )
        }
    };
    let mut saved = serde_json::Value::Null;
    if b.save {
        let store = shared.store()?;
        let project = if b.project.trim() == "inbox" {
            String::new()
        } else {
            b.project.trim().to_string()
        };
        let m = shared
            .env
            .memory(&store)
            .map_err(|e| bad(format!("{e:#}")))?;
        // A list for the same subject is replaced, not added to.
        let tag = vocab::subject_tag(&lesson.subject);
        for old in word_lists(&shared, &project)
            .into_iter()
            .filter(|f| f.project == project && f.tags.contains(&tag))
        {
            let _ = m.set_status(&old.id, forge_core::memory::Status::Archived);
        }
        let fact = m
            .add(
                &forge_core::memory::NewFact {
                    body: vocab::fact_body(&lesson),
                    kind: "reference".into(),
                    source: "you".into(),
                    confidence: "high".into(),
                    tags: vec![vocab::WORDS_TAG.into(), tag],
                    pending: false,
                    privacy: None,
                    project,
                    ..Default::default()
                },
                &shared.env.secrets,
            )
            .map_err(|e| bad(format!("{e:#}")))?;
        saved = json!({"id": fact.id});
    }
    Ok(Json(json!({
        "subject": lesson.subject,
        "terms": lesson.terms,
        "model": model,
        "saved": saved,
    })))
}

#[derive(Deserialize)]
pub struct WordsQuery {
    #[serde(default)]
    project: String,
}

/// `GET /api/ask/words?project=`: the word lists kept for a project.
pub async fn words(State(shared): State<Arc<Shared>>, Query(q): Query<WordsQuery>) -> ApiResult {
    let lists: Vec<_> = word_lists(&shared, q.project.trim())
        .into_iter()
        .map(|f| {
            let subject = f
                .body
                .lines()
                .next()
                .and_then(|l| l.strip_prefix(vocab::WORDS_INTRO))
                .map(|l| l.split(" (").next().unwrap_or(l).trim().to_string())
                .unwrap_or_default();
            json!({"id": f.id, "subject": subject, "project": f.project,
                   "terms": vocab::known_lines(&f.body)})
        })
        .collect();
    Ok(Json(json!({"lists": lists})))
}
