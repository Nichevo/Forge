//! The Forge window: a small web page served by the background service.
//! The desktop app opens it in its own window; a paired phone can open it
//! through `tailscale serve`. The page itself holds nothing private; every
//! call it makes needs a device token, like the CLI's.

use std::sync::Arc;

use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::Shared;

const INDEX: &str = include_str!("ui/index.html");
const SCRIPT: &str = include_str!("ui/app.js");
const STYLE: &str = include_str!("ui/style.css");
const ICON: &str = include_str!("ui/icon.svg");
const MANIFEST: &str = include_str!("ui/manifest.webmanifest");

const CSP: &str = "default-src 'self'; img-src 'self' blob: data:; style-src 'self'; script-src 'self'; connect-src 'self'; frame-ancestors 'none'";

fn page(mime: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::CACHE_CONTROL, "no-cache"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        body,
    )
        .into_response()
}

pub fn router() -> Router<Arc<Shared>> {
    Router::new()
        .route(
            "/",
            get(|| async { page("text/html; charset=utf-8", INDEX) }),
        )
        .route(
            "/app.js",
            get(|| async { page("text/javascript; charset=utf-8", SCRIPT) }),
        )
        .route(
            "/style.css",
            get(|| async { page("text/css; charset=utf-8", STYLE) }),
        )
        .route("/icon.svg", get(|| async { page("image/svg+xml", ICON) }))
        .route(
            "/manifest.webmanifest",
            get(|| async { page("application/manifest+json", MANIFEST) }),
        )
        // A mockup, by a short-lived ticket: sandboxed, with no network.
        .route("/frame/:ticket", get(crate::mockups_api::frame))
}
