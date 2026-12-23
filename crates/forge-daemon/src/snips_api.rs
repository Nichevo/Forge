//! Snip and ask: a picture of part of the screen (Ctrl+Alt+S with the tray
//! icon running, or pasted into Quick capture), kept under
//! `<data>/snips/` and attached to the task it starts.

use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::{Extension, Json};
use forge_core::marks::{self, find, Mark};
use forge_core::store::Device;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// The biggest picture taken, in bytes.
pub const MAX_BYTES: usize = 20 * 1024 * 1024;

/// What kind of picture the bytes are, by their first bytes.
pub fn picture_kind(b: &[u8]) -> Option<(&'static str, &'static str)> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("png", "image/png"))
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpg", "image/jpeg"))
    } else if b.starts_with(b"BM") && b.len() > 54 {
        Some(("bmp", "image/bmp"))
    } else if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else {
        None
    }
}

/// A BMP file from a device-independent bitmap as the Windows clipboard
/// holds it (`CF_DIB`): the 14-byte file header in front, pointing past
/// the info header and any colour table or bit masks.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn bmp_from_dib(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at =
        |i: usize| -> Option<u32> { Some(u32::from_le_bytes(dib.get(i..i + 4)?.try_into().ok()?)) };
    let header = u32_at(0)? as usize;
    if !(12..=124).contains(&header) || dib.len() < header {
        return None;
    }
    let (bits, compression, used) = if header == 12 {
        (u16::from_le_bytes(dib.get(10..12)?.try_into().ok()?), 0, 0)
    } else {
        (
            u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?),
            u32_at(16)?,
            u32_at(32)?,
        )
    };
    let entry = if header == 12 { 3 } else { 4 };
    let colours = if bits <= 8 {
        if used > 0 {
            used as usize
        } else {
            1usize << bits
        }
    } else {
        0
    };
    // BI_BITFIELDS (3) with the basic header: three masks follow it.
    let masks = if header == 40 && compression == 3 {
        12
    } else {
        0
    };
    let offset = 14 + header + colours * entry + masks;
    let total = 14 + dib.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(dib);
    Some(out)
}

fn dir(shared: &Shared) -> PathBuf {
    shared.paths.data_dir.join("snips")
}

/// `POST /api/snips`: a picture in, its name and path out. Only from the
/// main PC: the path is a file on this PC, attached to a task next.
pub async fn upload(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    body: Bytes,
) -> ApiResult {
    crate::api::require_local(&device)?;
    let (ext, _) = picture_kind(&body).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "That isn't a picture Forge can keep: send a PNG, JPEG, BMP or WebP.".into(),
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
    let mut name = format!("snip-{}", now.format("%Y%m%d-%H%M%S"));
    let mut n = 1;
    while find(&dir, &name).is_some() {
        n += 1;
        name = format!("snip-{}-{n}", now.format("%Y%m%d-%H%M%S"));
    }
    let path = dir.join(format!("{name}.{ext}"));
    std::fs::write(&path, &body).map_err(|e| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("could not save {}: {e}", path.display()),
        )
    })?;
    Ok(Json(json!({
        "name": name,
        "path": path.to_string_lossy(),
        "bytes": body.len(),
    })))
}

/// `GET /api/snips/:name`: the picture, for the preview.
pub async fn picture(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    let path = find(&dir(&shared), &name)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no snip {name}")))?;
    let bytes = std::fs::read(&path)
        .map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("{}: {e}", path.display())))?;
    let kind = picture_kind(&bytes).map(|(_, t)| t).unwrap_or("image/png");
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .body(Body::from(bytes))
        .expect("valid response"))
}

/// `GET /api/snips/:name/path`: where a snip is on this PC, for the window
/// opened by the tray after a snip, which only knows its name.
pub async fn path_of(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    crate::api::require_local(&device)?;
    let path = find(&dir(&shared), &name)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no snip {name}")))?;
    Ok(Json(json!({"name": name, "path": path.to_string_lossy()})))
}

#[derive(Deserialize)]
pub struct Marks {
    /// The picture's name as it was before the marks.
    #[serde(default)]
    of: String,
    marks: Vec<Mark>,
}

/// `POST /api/snips/:name/marks`: what you circled on a picture and wrote
/// for each. The picture itself, with the circles on it, was sent first.
pub async fn save_marks(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<Marks>,
) -> ApiResult {
    crate::api::require_local(&device)?;
    let path = find(&dir(&shared), &name)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no snip {name}")))?;
    let kept = marks::keep(&path, &b.of, b.marks)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"name": name, "marks": kept})))
}

/// The pictures among a task's attached files that Forge keeps, with their
/// marks, so the conversation can show them.
pub(crate) fn shown(shared: &Shared, files: &[Value]) -> Vec<Value> {
    let dir = dir(shared);
    files
        .iter()
        .filter_map(Value::as_str)
        .map(FsPath::new)
        .filter(|p| p.parent() == Some(dir.as_path()))
        .filter_map(|p| p.file_stem()?.to_str())
        .filter_map(|name| {
            let path = find(&dir, name)?;
            Some(json!({"name": name, "marks": marks::of(&path)}))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_known_by_their_first_bytes() {
        assert_eq!(picture_kind(b"\x89PNG\r\n\x1a\nrest").unwrap().0, "png");
        assert_eq!(picture_kind(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap().0, "jpg");
        assert!(picture_kind(b"hello").is_none());
    }

    #[test]
    fn a_clipboard_bitmap_becomes_a_bmp_file() {
        // A 1x1 32-bit picture: a 40-byte header, then 4 bytes of pixel.
        let mut dib = vec![0u8; 44];
        dib[0] = 40;
        dib[4] = 1;
        dib[8] = 1;
        dib[12] = 1;
        dib[14] = 32;
        let bmp = bmp_from_dib(&dib).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 58);
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(picture_kind(&bmp).unwrap().0, "bmp");
        // With bit masks after the header, the pixels start 12 bytes later.
        dib[16] = 3;
        let bmp = bmp_from_dib(&dib).unwrap();
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 66);
        assert!(bmp_from_dib(&[1, 2, 3]).is_none());
    }

    #[tokio::test]
    async fn a_marked_picture_is_kept_and_shown_with_its_notes() {
        let s = Arc::new(crate::moments_api::tests::shared("snips", ""));
        let device = |role: &str| {
            Extension(Device {
                id: 1,
                name: "a device".into(),
                role: role.into(),
                created_at: chrono::Utc::now(),
                last_seen_at: None,
                revoked: false,
            })
        };
        let png = || Bytes::from_static(b"\x89PNG\r\n\x1a\nrest");
        let Ok(Json(plain)) = upload(State(s.clone()), device("local"), png()).await else {
            panic!("not kept")
        };
        let Ok(Json(marked)) = upload(State(s.clone()), device("local"), png()).await else {
            panic!("not kept")
        };
        assert_ne!(plain["name"], marked["name"]);
        let name = marked["name"].as_str().unwrap().to_string();
        let marks = || {
            Json(Marks {
                of: plain["name"].as_str().unwrap().into(),
                marks: vec![Mark {
                    x: 0.1,
                    y: 0.1,
                    w: 0.2,
                    h: 0.2,
                    note: "This one?".into(),
                }],
            })
        };
        // Pictures and marks come from this PC's own window.
        let phone = save_marks(
            State(s.clone()),
            device("remote"),
            Path(name.clone()),
            marks(),
        );
        assert!(phone.await.is_err());
        let ours = save_marks(
            State(s.clone()),
            device("local"),
            Path(name.clone()),
            marks(),
        );
        assert!(ours.await.is_ok());

        let files = [
            plain["path"].clone(),
            marked["path"].clone(),
            json!("/x/y.png"),
        ];
        let seen = shown(&s, &files);
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert_eq!(seen[0]["marks"], json!([]));
        assert_eq!(seen[1]["marks"][0]["note"], "This one?");
        let path = std::path::PathBuf::from(marked["path"].as_str().unwrap());
        assert!(marks::without(&path).is_some());
    }
}
