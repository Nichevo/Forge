//! Settings > Reading files: how Forge reads scans, pictures and
//! recordings, setting up OCR and speech to text, and trying a file.

use forge_core::Locked;
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::reading::{self, Reader, ReadingSettings};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;
use forge_core::store::Device;

/// A setup running in the background, for the window to show.
#[derive(Debug, Clone, Default, Serialize)]
struct Setup {
    /// `ocr`, `speech` or `clips`.
    what: String,
    running: bool,
    /// What is downloading now.
    step: String,
    done_mb: u64,
    total_mb: u64,
    error: Option<String>,
}

fn setup_state() -> &'static Mutex<Setup> {
    static S: OnceLock<Mutex<Setup>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Setup::default()))
}

fn reader(shared: &Shared) -> anyhow::Result<Reader> {
    let store = shared.store()?;
    Reader::for_task(
        &store,
        &shared.env.config,
        &shared.env.secrets,
        &shared.env.data_dir,
        None,
    )
}

/// The settings, what is set up, and the vision models to choose from.
pub async fn settings(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let cfg = &shared.env.config;
    let s = reading::load(&store)?;
    let data = &shared.env.data_dir;
    let mut vision = Vec::new();
    for b in cfg.backends.iter().filter(|b| !b.cloud) {
        for m in store.list_models(Some(&b.name))? {
            if m.has_vision() {
                vision.push(json!({"backend": b.name, "name": m.name, "size_mb": m.size_mb}));
            }
        }
    }
    let auto =
        reading::best_vision_model(&store, cfg).map(|(b, m)| json!({"backend": b, "name": m}));
    let program = forge_core::transcribe::find_program(s.whisper_program.as_deref(), data);
    let models: Vec<_> = forge_core::transcribe::WHISPER_MODELS
        .iter()
        .map(|(n, mb)| {
            json!({"name": n, "mb": mb,
                   "ready": forge_core::transcribe::model_path(data, n).is_file()})
        })
        .collect();
    Ok(Json(json!({
        "settings": s,
        "ocr_ready": forge_core::ocr::models_ready(data),
        "tesseract": forge_core::tools::on_path("tesseract").is_some(),
        "vision_models": vision,
        "auto_vision": auto,
        "speech": {
            "program": program.map(|p| p.display().to_string()),
            "models": models,
            "windows": cfg!(windows),
        },
        "clips": {
            "ffmpeg": forge_core::clips::find_ffmpeg(data).map(|p| p.display().to_string()),
            "windows": cfg!(windows),
        },
        "setup": setup_state().locked().clone(),
    })))
}

pub async fn save_settings(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<ReadingSettings>,
) -> ApiResult {
    let store = shared.store()?;
    let saved = reading::save(&store, &s)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"settings": saved})))
}

#[derive(Deserialize)]
pub struct SetupBody {
    /// `ocr`, `speech` or `clips` (ffmpeg, for frames from clips).
    what: String,
}

/// Fetch the OCR models, or whisper.cpp and a Whisper model, in the
/// background. The window polls the settings for progress.
pub async fn setup(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<SetupBody>,
) -> ApiResult {
    require_local(&device)?;
    if !["ocr", "speech", "clips"].contains(&b.what.as_str()) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "set up 'ocr', 'speech' or 'clips'".into(),
        ));
    }
    {
        let mut st = setup_state().locked();
        if st.running {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "Forge is already setting up {}; wait for it to finish",
                    st.what
                ),
            ));
        }
        *st = Setup {
            what: b.what.clone(),
            running: true,
            step: "starting".into(),
            ..Default::default()
        };
    }
    let r = reader(&shared)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    let what = b.what.clone();
    tokio::spawn(async move {
        let progress = |step: &str, done: u64, total: u64| {
            let mut st = setup_state().locked();
            st.step = step.to_string();
            st.done_mb = done / 1_048_576;
            st.total_mb = total / 1_048_576;
        };
        let result = if what == "ocr" {
            progress("Forge's OCR models", 0, 0);
            forge_core::ocr::download_models(&r.http, &r.data_dir).await
        } else if what == "clips" {
            progress("ffmpeg", 0, 0);
            forge_core::clips::setup_ffmpeg(&r.http, &r.data_dir, progress)
                .await
                .map(|_| ())
        } else {
            forge_core::transcribe::setup(
                &r.http,
                &r.data_dir,
                &r.settings.whisper_model,
                r.settings.whisper_program.as_deref(),
                progress,
            )
            .await
        };
        let mut st = setup_state().locked();
        st.running = false;
        st.error = result.err().map(|e| format!("{e:#}"));
        st.step = if st.error.is_some() {
            "failed".into()
        } else {
            "ready".into()
        };
    });
    Ok(Json(json!({"started": b.what})))
}

#[derive(Deserialize)]
pub struct TryBody {
    path: String,
}

/// Read one file on this PC the way a task would, to check the settings.
pub async fn try_file(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<TryBody>,
) -> ApiResult {
    require_local(&device)?;
    let path = std::path::PathBuf::from(b.path.trim().trim_matches('"'));
    let r = reader(&shared)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    let got = r
        .read(&path)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({
        "reading": got.summary(),
        "text": reading::cut(&got.text, 6000),
    })))
}
