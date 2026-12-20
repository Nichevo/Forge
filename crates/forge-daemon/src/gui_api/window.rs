//! What minimizing the Forge window does, and the mini view's choices.
//!
//! The tray icon carries it out: it sees the window minimize and, by your
//! choice, leaves it in the taskbar, hides it to the tray, or hides it and
//! puts the mini view (a few small graphs, what is running and a small ask
//! box) in a corner of the screen.

use super::*;
use serde::Serialize;
use std::sync::Mutex;

/// The graphs the mini view can show, in the order it shows them.
pub const MINI_GRAPHS: &[&str] = &["gpu", "vram", "power", "cpu", "ram", "net"];
const CORNERS: &[&str] = &["bottom-right", "bottom-left", "top-right", "top-left"];
const MODES: &[&str] = &["taskbar", "tray", "mini"];
const GRAPH_SIZES: &[&str] = &["small", "medium", "large"];
const WIDTHS: &[&str] = &["narrow", "normal", "wide"];
/// How far back the graphs go, in minutes.
const SPANS: &[u32] = &[5, 10, 30, 60];

/// Saved in the setting `window_minimize`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WindowPrefs {
    /// `taskbar` (as Windows does it), `tray` (hide it to the tray) or
    /// `mini` (hide it and show the mini view).
    pub mode: String,
    /// Graphs on the mini view, from [`MINI_GRAPHS`].
    pub graphs: Vec<String>,
    /// What is running, what waits for you and the latest results.
    pub summary: bool,
    /// The small ask box.
    pub ask: bool,
    /// Which corner of the screen.
    pub corner: String,
    /// Stay above other windows.
    pub on_top: bool,
    /// How tall each graph is: `small`, `medium` or `large`.
    pub graph_size: String,
    /// How wide the mini view is: `narrow`, `normal` or `wide`.
    pub width: String,
    /// How far back the graphs go, in minutes (5, 10, 30 or 60).
    pub minutes: u32,
    /// How many of the latest results it lists (0 to 5).
    pub results: u32,
}

impl Default for WindowPrefs {
    fn default() -> Self {
        Self {
            mode: "taskbar".into(),
            graphs: vec!["gpu".into(), "vram".into(), "cpu".into()],
            summary: true,
            ask: true,
            corner: "bottom-right".into(),
            on_top: true,
            graph_size: "medium".into(),
            width: "normal".into(),
            minutes: 10,
            results: 2,
        }
    }
}

impl WindowPrefs {
    pub fn load(store: &forge_core::store::Store) -> Self {
        store
            .get_setting("window_minimize")
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value::<Self>(v).ok())
            .map(Self::tidy)
            .unwrap_or_default()
    }

    /// Unknown words go back to the defaults; graphs keep their order.
    fn tidy(mut self) -> Self {
        let d = Self::default();
        if !MODES.contains(&self.mode.as_str()) {
            self.mode = d.mode;
        }
        if !CORNERS.contains(&self.corner.as_str()) {
            self.corner = d.corner;
        }
        if !GRAPH_SIZES.contains(&self.graph_size.as_str()) {
            self.graph_size = d.graph_size;
        }
        if !WIDTHS.contains(&self.width.as_str()) {
            self.width = d.width;
        }
        if !SPANS.contains(&self.minutes) {
            self.minutes = d.minutes;
        }
        self.results = self.results.min(5);
        self.graphs = MINI_GRAPHS
            .iter()
            .filter(|g| self.graphs.iter().any(|x| x == *g))
            .map(|g| (*g).to_string())
            .collect();
        self
    }

    /// The mini view's size in CSS pixels (the tray scales it for the
    /// screen), title bar included, so it fits what it shows.
    pub fn mini_size(&self) -> (u32, u32) {
        const TITLE_BAR: u32 = 34;
        const HEAD: u32 = 44;
        // What waits for you and what is running, then each result.
        const SUMMARY: u32 = 58;
        const RESULT: u32 = 46;
        const ASK: u32 = 56;
        let width = match self.width.as_str() {
            "narrow" => 290,
            "wide" => 440,
            _ => 340,
        };
        let graph = match self.graph_size.as_str() {
            "small" => 32,
            "large" => 76,
            _ => 46,
        };
        let mut h = TITLE_BAR + HEAD + 12;
        h += graph * self.graphs.len() as u32;
        if self.summary {
            h += SUMMARY + RESULT * self.results;
        }
        if self.ask {
            h += ASK;
        }
        (width, h.max(160))
    }

    /// What the tray icon needs to know.
    pub fn for_tray(&self) -> Value {
        let (w, h) = self.mini_size();
        json!({
            "mode": self.mode,
            "corner": self.corner,
            "on_top": self.on_top,
            "width": w,
            "height": h,
        })
    }
}

/// Open or close the mini view, asked from the window; the tray picks it
/// up on its next look (every few seconds).
static TRAY_ASK: Mutex<Option<&'static str>> = Mutex::new(None);

/// The window's ask for the tray, taken once.
pub fn take_tray_ask() -> Option<&'static str> {
    TRAY_ASK.locked().take()
}

pub async fn window_prefs(State(shared): State<Arc<Shared>>) -> ApiResult {
    let p = WindowPrefs::load(&shared.store()?);
    Ok(Json(json!({
        "prefs": p,
        "graphs": MINI_GRAPHS,
        "tray": shared.tray_running(),
    })))
}

pub async fn set_window_prefs(
    State(shared): State<Arc<Shared>>,
    Json(p): Json<WindowPrefs>,
) -> ApiResult {
    let p = p.tidy();
    shared.store()?.set_setting(
        "window_minimize",
        &serde_json::to_value(&p).map_err(anyhow::Error::from)?,
    )?;
    Ok(Json(json!({ "prefs": p })))
}

#[derive(Deserialize)]
pub struct MiniAsk {
    open: bool,
}

/// Show or close the mini view now.
pub async fn mini_now(State(shared): State<Arc<Shared>>, Json(b): Json<MiniAsk>) -> ApiResult {
    if !shared.tray_running() {
        return Err(anyhow::anyhow!(
            "The mini view needs the Forge icon in the taskbar tray. Open Forge from the Start menu to start it, then try again."
        )
        .into());
    }
    *TRAY_ASK.locked() = Some(if b.open { "open_mini" } else { "close_mini" });
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidy_drops_unknown_words_and_keeps_graph_order() {
        let p = WindowPrefs {
            mode: "float".into(),
            graphs: vec!["cpu".into(), "disk".into(), "gpu".into()],
            corner: "middle".into(),
            minutes: 7,
            results: 9,
            ..WindowPrefs::default()
        }
        .tidy();
        assert_eq!(p.mode, "taskbar");
        assert_eq!(p.corner, "bottom-right");
        assert_eq!(p.minutes, 10);
        assert_eq!(p.results, 5);
        assert_eq!(p.graphs, vec!["gpu".to_string(), "cpu".to_string()]);
    }

    #[test]
    fn mini_size_follows_what_it_shows() {
        let mut p = WindowPrefs::default();
        let (w, full) = p.mini_size();
        assert_eq!(w, 340);
        p.ask = false;
        p.summary = false;
        p.graphs.clear();
        let (_, bare) = p.mini_size();
        assert!(bare < full);
        assert!(bare >= 160);
        let big = WindowPrefs {
            graph_size: "large".into(),
            width: "wide".into(),
            ..WindowPrefs::default()
        };
        let (bw, bh) = big.mini_size();
        assert!(bw > w && bh > full, "{bw}x{bh}");
    }
}
