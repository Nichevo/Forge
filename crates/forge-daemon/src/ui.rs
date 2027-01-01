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
    include_str!("ui/js/00-voice.js"),
    include_str!("ui/js/01-noticed.js"),
    include_str!("ui/js/02-inbox.js"),
    include_str!("ui/js/02a-home.js"),
    include_str!("ui/js/02b-ask-tools.js"),
    include_str!("ui/js/02c-mini.js"),
    include_str!("ui/js/02d-moments.js"),
    include_str!("ui/js/02e-pictures.js"),
    include_str!("ui/js/02f-pause-all.js"),
    include_str!("ui/js/02g-use.js"),
    include_str!("ui/js/03-schedules.js"),
    include_str!("ui/js/03b-reports.js"),
    include_str!("ui/js/04-projects.js"),
    include_str!("ui/js/04b-project-notes.js"),
    include_str!("ui/js/04c-guardrails.js"),
    include_str!("ui/js/05-tasks.js"),
    include_str!("ui/js/05b-pairs.js"),
    include_str!("ui/js/05c-tidy.js"),
    include_str!("ui/js/05d-answers.js"),
    include_str!("ui/js/05e-race.js"),
    include_str!("ui/js/05f-next-ask.js"),
    include_str!("ui/js/06-review.js"),
    include_str!("ui/js/07-costs.js"),
    include_str!("ui/js/08-scores.js"),
    include_str!("ui/js/08b-lineup.js"),
    include_str!("ui/js/09-epics.js"),
    include_str!("ui/js/10-this-pc.js"),
    include_str!("ui/js/10a-ai-use.js"),
    include_str!("ui/js/10b-winlog.js"),
    include_str!("ui/js/10c-slowdowns.js"),
    include_str!("ui/js/10d-pc-care.js"),
    include_str!("ui/js/10e-controls.js"),
    include_str!("ui/js/10f-trouble.js"),
    include_str!("ui/js/10g-task-manager.js"),
    include_str!("ui/js/11-library.js"),
    include_str!("ui/js/11b-research.js"),
    include_str!("ui/js/11c-oldchats.js"),
    include_str!("ui/js/12-settings.js"),
    include_str!("ui/js/12b-gpu-sharing.js"),
    include_str!("ui/js/12c-ai-tools.js"),
    include_str!("ui/js/13-code-view.js"),
    include_str!("ui/js/13b-terminal.js"),
    include_str!("ui/js/13c-tools.js"),
    include_str!("ui/js/13d-docker.js"),
    include_str!("ui/js/13e-runbooks.js"),
    include_str!("ui/js/13f-editor.js"),
    include_str!("ui/js/13g-editor-tools.js"),
    include_str!("ui/js/13h-editor-more.js"),
    include_str!("ui/js/13i-editor-debug.js"),
    include_str!("ui/js/13j-editor-look.js"),
    include_str!("ui/js/13k-programs.js"),
    include_str!("ui/js/13l-code-notes.js"),
    include_str!("ui/js/13m-preview.js"),
    include_str!("ui/js/14-start.js"),
);
const STYLE: &str = include_str!("ui/style.css");
/// xterm.js (MIT, see ui/vendor/xterm/xterm.LICENSE) and the page that
/// runs it, in a sandboxed frame, for the Terminal panel.
const TERMINAL: &str = include_str!("ui/terminal.html");
const TERMINAL_JS: &str = include_str!("ui/terminal-frame.js");
const TERMINAL_CSS: &str = include_str!("ui/terminal-frame.css");
const XTERM_JS: &str = include_str!("ui/vendor/xterm/xterm.js");
const XTERM_CSS: &str = include_str!("ui/vendor/xterm/xterm.css");
const XTERM_FIT: &str = include_str!("ui/vendor/xterm/addon-fit.js");
/// CodeMirror 6 and its languages and language-server client (MIT, see
/// ui/vendor/codemirror/LICENSES.txt), built by ui-vendor/codemirror, for
/// the Code page. Loaded only when that page opens.
const CODEMIRROR: &str = include_str!("ui/vendor/codemirror/codemirror.js");
const ICON: &str = include_str!("ui/icon.svg");
const MANIFEST: &str = include_str!("ui/manifest.webmanifest");
/// Mermaid (MIT, see ui/vendor/mermaid.LICENSE) and the page that runs it
/// for diagrams in answers, in a sandboxed frame of its own.
const DIAGRAM: &str = include_str!("ui/diagram.html");
const DIAGRAM_JS: &str = include_str!("ui/diagram.js");
const MERMAID: &str = include_str!("ui/vendor/mermaid.min.js");
/// KaTeX (MIT, see ui/vendor/katex/katex.LICENSE) for maths in answers,
/// loaded only when an answer has some.
const KATEX_JS: &str = include_str!("ui/vendor/katex/katex.min.js");
const KATEX_CSS: &str = include_str!("ui/vendor/katex/katex.min.css");
/// KaTeX's fonts (woff2 only), served at /katex/fonts/<name>.
const KATEX_FONTS: &[(&str, &[u8])] = &[
    (
        "KaTeX_AMS-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_AMS-Regular.woff2"),
    ),
    (
        "KaTeX_Caligraphic-Bold.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Caligraphic-Bold.woff2"),
    ),
    (
        "KaTeX_Caligraphic-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Caligraphic-Regular.woff2"),
    ),
    (
        "KaTeX_Fraktur-Bold.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Fraktur-Bold.woff2"),
    ),
    (
        "KaTeX_Fraktur-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Fraktur-Regular.woff2"),
    ),
    (
        "KaTeX_Main-Bold.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Main-Bold.woff2"),
    ),
    (
        "KaTeX_Main-BoldItalic.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Main-BoldItalic.woff2"),
    ),
    (
        "KaTeX_Main-Italic.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Main-Italic.woff2"),
    ),
    (
        "KaTeX_Main-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Main-Regular.woff2"),
    ),
    (
        "KaTeX_Math-BoldItalic.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Math-BoldItalic.woff2"),
    ),
    (
        "KaTeX_Math-Italic.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Math-Italic.woff2"),
    ),
    (
        "KaTeX_SansSerif-Bold.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_SansSerif-Bold.woff2"),
    ),
    (
        "KaTeX_SansSerif-Italic.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_SansSerif-Italic.woff2"),
    ),
    (
        "KaTeX_SansSerif-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_SansSerif-Regular.woff2"),
    ),
    (
        "KaTeX_Script-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Script-Regular.woff2"),
    ),
    (
        "KaTeX_Size1-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Size1-Regular.woff2"),
    ),
    (
        "KaTeX_Size2-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Size2-Regular.woff2"),
    ),
    (
        "KaTeX_Size3-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Size3-Regular.woff2"),
    ),
    (
        "KaTeX_Size4-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Size4-Regular.woff2"),
    ),
    (
        "KaTeX_Typewriter-Regular.woff2",
        include_bytes!("ui/vendor/katex/fonts/KaTeX_Typewriter-Regular.woff2"),
    ),
];

/// The diagram frame may use inline styles (Mermaid writes them) and may
/// only be framed by the window itself. It has no network.
const DIAGRAM_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src data:; font-src data:; frame-ancestors 'self'";

/// The terminal frame: xterm.js sets its own styles inline, and it has no
/// network.
const TERMINAL_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; frame-ancestors 'self'";

fn terminal_page(mime: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_SECURITY_POLICY, TERMINAL_CSP),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
            (header::CACHE_CONTROL, "no-cache"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        body,
    )
        .into_response()
}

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

/// The main page, with a fresh nonce each time it is served. The Code
/// page's editor (CodeMirror) adds its own `<style>` tags, which
/// `style-src 'self'` would refuse; the nonce lets those in and nothing
/// else, so a page script can't add styles of its own choosing.
fn index_page() -> Response {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return page("text/html; charset=utf-8", INDEX);
    }
    let nonce: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let csp = CSP.replace(
        "style-src 'self'",
        &format!("style-src 'self' 'nonce-{nonce}'"),
    );
    let body = INDEX.replacen(
        "<head>",
        &format!("<head>\n<meta name=\"csp-nonce\" content=\"{nonce}\">"),
        1,
    );
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
            (header::CONTENT_SECURITY_POLICY, csp),
            (header::X_FRAME_OPTIONS, "DENY".to_string()),
            (header::CACHE_CONTROL, "no-cache".to_string()),
            (header::REFERRER_POLICY, "no-referrer".to_string()),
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

async fn katex_font(axum::extract::Path(name): axum::extract::Path<String>) -> Response {
    match KATEX_FONTS.iter().find(|(n, _)| *n == name) {
        Some((_, bytes)) => (
            [
                (header::CONTENT_TYPE, "font/woff2"),
                (header::CACHE_CONTROL, "max-age=86400"),
            ],
            *bytes,
        )
            .into_response(),
        None => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}

pub fn router() -> Router<Arc<Shared>> {
    Router::new()
        .route("/", get(|| async { index_page() }))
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
            "/katex/katex.min.js",
            get(|| async { page("text/javascript; charset=utf-8", KATEX_JS) }),
        )
        .route(
            "/katex/katex.min.css",
            get(|| async { page("text/css; charset=utf-8", KATEX_CSS) }),
        )
        .route("/katex/fonts/:name", get(katex_font))
        .route(
            "/codemirror.js",
            get(|| async { page("text/javascript; charset=utf-8", CODEMIRROR) }),
        )
        .route(
            "/terminal-frame",
            get(|| async { terminal_page("text/html; charset=utf-8", TERMINAL) }),
        )
        .route(
            "/terminal-frame.js",
            get(|| async { terminal_page("text/javascript; charset=utf-8", TERMINAL_JS) }),
        )
        .route(
            "/terminal-frame.css",
            get(|| async { terminal_page("text/css; charset=utf-8", TERMINAL_CSS) }),
        )
        .route(
            "/xterm/xterm.js",
            get(|| async { terminal_page("text/javascript; charset=utf-8", XTERM_JS) }),
        )
        .route(
            "/xterm/xterm.css",
            get(|| async { terminal_page("text/css; charset=utf-8", XTERM_CSS) }),
        )
        .route(
            "/xterm/addon-fit.js",
            get(|| async { terminal_page("text/javascript; charset=utf-8", XTERM_FIT) }),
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
