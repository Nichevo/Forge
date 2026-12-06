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
/// The window's script, kept in one file per area under `ui/js/` and
/// served as one `/app.js`, in this order. They share one scope, as if they
/// were one file: helpers first, the start-up calls last.
const SCRIPT: &str = concat!(
    include_str!("ui/js/00-core.js"),
    include_str!("ui/js/00-help.js"),
    include_str!("ui/js/01-noticed.js"),
    include_str!("ui/js/02-inbox.js"),
    include_str!("ui/js/03-schedules.js"),
    include_str!("ui/js/04-projects.js"),
    include_str!("ui/js/05-tasks.js"),
    include_str!("ui/js/06-review.js"),
    include_str!("ui/js/07-costs.js"),
    include_str!("ui/js/08-scores.js"),
    include_str!("ui/js/08b-lineup.js"),
    include_str!("ui/js/09-epics.js"),
    include_str!("ui/js/10-this-pc.js"),
    include_str!("ui/js/11-library.js"),
    include_str!("ui/js/12-settings.js"),
    include_str!("ui/js/13-code-view.js"),
    include_str!("ui/js/14-start.js"),
);
const STYLE: &str = include_str!("ui/style.css");
const ICON: &str = include_str!("ui/icon.svg");
const MANIFEST: &str = include_str!("ui/manifest.webmanifest");
/// Mermaid (MIT, see ui/vendor/mermaid.LICENSE) and the page that runs it
/// for diagrams in answers, in a sandboxed frame of its own.
const DIAGRAM: &str = include_str!("ui/diagram.html");
const DIAGRAM_JS: &str = include_str!("ui/diagram.js");
const MERMAID: &str = include_str!("ui/vendor/mermaid.min.js");
/// The diagram frame may use inline styles (Mermaid writes them) and may
/// only be framed by the window itself. It has no network.
const DIAGRAM_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src data:; font-src data:; frame-ancestors 'self'";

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

fn diagram_page(mime: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_SECURITY_POLICY, DIAGRAM_CSP),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
            // The same for a whole version of Forge.
            (header::CACHE_CONTROL, "max-age=86400"),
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
            "/diagram",
            get(|| async { diagram_page("text/html; charset=utf-8", DIAGRAM) }),
        )
        .route(
            "/diagram.js",
            get(|| async { diagram_page("text/javascript; charset=utf-8", DIAGRAM_JS) }),
        )
        .route(
            "/mermaid.min.js",
            get(|| async { diagram_page("text/javascript; charset=utf-8", MERMAID) }),
        )
        .route(
            "/manifest.webmanifest",
            get(|| async { page("application/manifest+json", MANIFEST) }),
        )
        // A mockup, by a short-lived ticket: sandboxed, with no network.
        .route("/frame/:ticket", get(crate::mockups_api::frame))
}

#[cfg(test)]
mod tests {
    /// Every script file under ui/js is served, in name order.
    #[test]
    fn every_script_file_is_served_in_order() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/js");
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".js"))
            .collect();
        names.sort();
        let listed: Vec<&str> = include_str!("ui.rs")
            .lines()
            .filter_map(|l| l.trim().strip_prefix("include_str!(\"ui/js/"))
            .filter_map(|l| l.strip_suffix("\"),"))
            .collect();
        assert_eq!(
            listed, names,
            "list every ui/js file in SCRIPT, in name order"
        );
    }
}
