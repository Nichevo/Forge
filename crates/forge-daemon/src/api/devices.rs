//! Paired devices and notices sent to Forge.

use super::*;

pub(super) async fn list_devices(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    Ok(Json(json!(shared.store()?.list_devices()?)))
}

#[derive(Deserialize)]
pub(super) struct Pair {
    name: String,
    /// Where the device will open Forge, such as this PC's Tailscale name.
    /// With it, the answer carries a link and a QR code to scan.
    #[serde(default)]
    address: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct NoticeIn {
    #[serde(default)]
    title: Option<String>,
    body: String,
    /// done, failed or info (the default).
    #[serde(default)]
    kind: Option<String>,
}

/// Send yourself a notification, as `forge notify` does: in the tray, the
/// window and through ntfy, like Forge's own.
pub(super) async fn send_notice(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<NoticeIn>,
) -> ApiResult {
    let body: String = b.body.trim().chars().take(2000).collect();
    if body.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "say what the notification is about".into(),
        ));
    }
    let title: String = b
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Forge")
        .chars()
        .take(120)
        .collect();
    let tags = match b.kind.as_deref() {
        Some("done") => "white_check_mark",
        Some("failed") => "x",
        _ => "bell",
    };
    shared.notify(&title, &body, tags).await;
    Ok(Json(json!({"sent": true})))
}

/// The address a phone or iPad can reach this PC at through Tailscale.
pub(super) async fn device_address(Extension(device): Extension<Device>) -> ApiResult {
    require_local(&device)?;
    Ok(Json(crate::pairing::tailscale().await))
}

/// Pair a new device. The token is shown once.
pub(super) async fn pair_device(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Pair>,
) -> ApiResult {
    require_local(&device)?;
    let name = b.name.trim();
    if name.is_empty() || name == crate::auth::LOCAL_DEVICE {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "choose a name for the device, like 'phone'".into(),
        ));
    }
    let token = new_token()?;
    shared
        .store()?
        .add_device(name, &hash_token(&token), "remote")?;
    let address = b
        .address
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());
    let (link, qr) = match address {
        Some(a) => {
            let link = crate::pairing::link(a, &token);
            let qr = crate::pairing::qr_svg(&link)?;
            (Some(link), Some(qr))
        }
        None => (None, None),
    };
    Ok(Json(
        json!({"name": name, "token": token, "link": link, "qr": qr}),
    ))
}

pub(super) async fn revoke_device(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.revoke_device(&name)?;
    Ok(Json(json!({"revoked": name})))
}
