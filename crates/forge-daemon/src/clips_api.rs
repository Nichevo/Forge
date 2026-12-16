//! Show it with a clip: a screen recording or phone video sent from the
//! window, kept under `<data>/clips/uploads/` and attached to a task. The
//! frames and words are taken when the task runs (`forge_core::clips`).

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use forge_core::store::Device;
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// The biggest clip taken, in bytes.
pub const MAX_BYTES: usize = 500 * 1024 * 1024;

/// What kind of video the bytes are, by their first bytes, else by the
/// type the window sent.
pub fn video_kind(b: &[u8], content_type: &str) -> Option<&'static str> {
    if b.len() > 12 && &b[4..8] == b"ftyp" {
        // QuickTime files say "qt  " as their brand.
        return Some(if &b[8..12] == b"qt  " { "mov" } else { "mp4" });
    }
    if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(if content_type.contains("matroska") {
            "mkv"
        } else {
            "webm"
        });
    }
    if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"AVI " {
        return Some("avi");
    }
    if b.starts_with(&[0x30, 0x26, 0xB2, 0x75]) {
        return Some("wmv");
    }
    None
}

fn dir(shared: &Shared) -> PathBuf {
    shared.paths.data_dir.join("clips").join("uploads")
}

/// `POST /api/clips`: a video in, its path out (to attach to a task next).
/// Only from the main PC: the path is a file on this PC.
pub async fn upload(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    crate::api::require_local(&device)?;
    let ct = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let ext = video_kind(&body, ct).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "That isn't a video Forge can take frames from: send an MP4, MOV, WebM, MKV, AVI or WMV.".into(),
        )
    })?;
    let dir = dir(&shared);
    std::fs::create_dir_all(&dir).map_err(|e| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("could not make {}: {e}", dir.display()),
        )
    })?;
    let now = chrono::Local::now();
    let mut path = dir.join(format!("clip-{}.{ext}", now.format("%Y%m%d-%H%M%S")));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("clip-{}-{n}.{ext}", now.format("%Y%m%d-%H%M%S")));
    }
    std::fs::write(&path, &body).map_err(|e| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("could not save {}: {e}", path.display()),
        )
    })?;
    let ready = forge_core::clips::find_ffmpeg(&shared.paths.data_dir).is_some();
    Ok(Json(json!({
        "path": path.to_string_lossy(),
        "bytes": body.len(),
        "ffmpeg": ready,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_videos_by_their_first_bytes() {
        let mut mp4 = vec![0, 0, 0, 0x20];
        mp4.extend_from_slice(b"ftypisom\0\0\0\0");
        assert_eq!(video_kind(&mp4, ""), Some("mp4"));
        let mut mov = vec![0, 0, 0, 0x14];
        mov.extend_from_slice(b"ftypqt  \0\0\0\0");
        assert_eq!(video_kind(&mov, ""), Some("mov"));
        assert_eq!(
            video_kind(&[0x1A, 0x45, 0xDF, 0xA3, 1], "video/webm"),
            Some("webm")
        );
        assert_eq!(
            video_kind(&[0x1A, 0x45, 0xDF, 0xA3, 1], "video/x-matroska"),
            Some("mkv")
        );
        assert_eq!(video_kind(b"\x89PNG\r\n\x1a\n....", "video/mp4"), None);
    }
}
