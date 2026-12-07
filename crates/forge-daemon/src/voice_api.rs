//! Speaking an ask: the window records a short WAV and Whisper on this PC
//! turns it into text, so nothing you say leaves the PC.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use forge_core::reading::Reader;
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// The longest recording taken, in bytes (about four minutes at 16 kHz).
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// Is speech to text ready, so the window can offer the microphone?
pub async fn ready(State(shared): State<Arc<Shared>>) -> ApiResult {
    let r = reader(&shared)?;
    let s = &r.settings;
    let program = forge_core::transcribe::find_program(s.whisper_program.as_deref(), &r.data_dir);
    let model = forge_core::transcribe::model_path(&r.data_dir, &s.whisper_model).is_file();
    Ok(Json(json!({
        "ready": s.speech && program.is_some() && model,
        "why": if !s.speech { "Speech to text is off in Settings › Reading files." }
               else if program.is_none() || !model { "Speech to text isn't set up yet: press Set up in Settings › Reading files (it downloads whisper.cpp and a model once)." }
               else { "" },
    })))
}

fn reader(shared: &Shared) -> Result<Reader, ApiError> {
    let store = shared.store()?;
    Reader::for_task(
        &store,
        &shared.env.config,
        &shared.env.secrets,
        &shared.env.data_dir,
        None,
    )
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))
}

/// `POST /api/voice`: a WAV recording in, its words out.
pub async fn transcribe(State(shared): State<Arc<Shared>>, body: Bytes) -> ApiResult {
    if body.len() < 44 || &body[..4] != b"RIFF" {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "send a WAV recording".into(),
        ));
    }
    let r = reader(&shared)?;
    let got = forge_core::transcribe::transcribe(&r, "voice.wav", &body)
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    Ok(Json(
        json!({"text": forge_core::transcribe::spoken_text(&got.text)}),
    ))
}
