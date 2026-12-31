//! A headless Chromium that Forge drives itself.
//!
//! Forge uses its own browser profile folder, signed in to nothing, so a
//! page the model opens can never reach your accounts. Chrome, Edge or
//! Chromium all work.

use crate::quiet::NoWindow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};

/// Find a Chromium-based browser: the configured path, else the usual
/// install locations, else `PATH`.
pub fn find_browser(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured.filter(|p| !p.trim().is_empty()) {
        let p = PathBuf::from(p);
        return p.exists().then_some(p);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Ok(base) = std::env::var(var) {
                let base = PathBuf::from(base);
                candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
                candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
                candidates.push(base.join(r"Chromium\Application\chrome.exe"));
            }
        }
    } else {
        candidates.push(PathBuf::from("/opt/pw-browsers/chromium"));
        candidates.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
    }
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }
    let names = [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "chrome",
        "msedge",
    ];
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for n in names {
            for ext in ["", ".exe"] {
                let p = dir.join(format!("{n}{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn base_args(profile_dir: &Path) -> Vec<String> {
    vec![
        "--headless=new".into(),
        "--disable-gpu".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-extensions".into(),
        "--disable-sync".into(),
        "--no-sandbox".into(),
        format!("--user-data-dir={}", profile_dir.display()),
    ]
}

/// How long one headless browser run may take. A page renders in a few
/// seconds; the bound is for a browser that hangs, and has room for a busy
/// PC (or a CI runner running hundreds of tests at once).
const BROWSER_RUN: Duration = Duration::from_secs(90);

async fn run(browser: &Path, args: Vec<String>, timeout: Duration) -> Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new(browser);
    cmd.no_window().args(args).kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .context("the browser took too long")?
        .with_context(|| format!("starting {}", browser.display()))?;
    if !out.status.success() && out.stdout.is_empty() {
        bail!(
            "the browser failed: {}",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .last()
                .unwrap_or("")
        );
    }
    Ok(out.stdout)
}

/// A `file:///` address for a local file, on Windows too.
pub fn file_url(path: &Path) -> String {
    format!(
        "file:///{}",
        path.to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    )
}

/// Load a page, run its JavaScript, and return the resulting HTML.
pub async fn render_html(browser: &Path, profile_dir: &Path, url: &str) -> Result<String> {
    std::fs::create_dir_all(profile_dir)?;
    let mut args = base_args(profile_dir);
    args.push("--virtual-time-budget=5000".into());
    args.push("--dump-dom".into());
    args.push(url.into());
    let out = run(browser, args, BROWSER_RUN).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Save a PNG screenshot of a page or local HTML file.
pub async fn screenshot(
    browser: &Path,
    profile_dir: &Path,
    url: &str,
    out_file: &Path,
    width: u32,
    height: u32,
) -> Result<()> {
    std::fs::create_dir_all(profile_dir)?;
    if let Some(dir) = out_file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut args = base_args(profile_dir);
    args.push("--hide-scrollbars".into());
    args.push(format!("--window-size={width},{height}"));
    args.push(format!("--screenshot={}", out_file.display()));
    args.push(url.into());
    run(browser, args, BROWSER_RUN).await?;
    if !out_file.exists() {
        bail!("the browser did not write a screenshot");
    }
    Ok(())
}

// ---------- browser actions: a page Forge clicks and types in ----------

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::Message;

/// Most steps one call may take, and how long a page may take to settle.
pub const MAX_STEPS: usize = 20;
const SETTLE: Duration = Duration::from_secs(15);
/// Text of the final page given back, in characters.
const TEXT_CHARS: usize = 12_000;

/// One thing to do on the page.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Click an element: a CSS selector, or the text on a button or link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub click: Option<String>,
    /// Type into a field (a CSS selector, a label, or a placeholder) ...
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub type_into: Option<String>,
    /// ... this text, replacing what is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Choose an option in a drop-down (a CSS selector or label) ...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub select: Option<String>,
    /// ... by its value or its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Press a key: Enter, Tab, Escape, ArrowDown...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press: Option<String>,
    /// Wait this many milliseconds (at most 10,000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<u64>,
}

impl Step {
    /// True if the step can change something: anything but waiting.
    pub fn acts(&self) -> bool {
        self.click.is_some()
            || self.type_into.is_some()
            || self.select.is_some()
            || self.press.is_some()
    }

    pub fn describe(&self) -> String {
        if let Some(c) = &self.click {
            format!("click \"{c}\"")
        } else if let Some(t) = &self.type_into {
            format!("type into \"{t}\"")
        } else if let Some(s) = &self.select {
            format!(
                "choose \"{}\" in \"{s}\"",
                self.value.as_deref().unwrap_or("")
            )
        } else if let Some(k) = &self.press {
            format!("press {k}")
        } else if let Some(ms) = self.wait {
            format!("wait {ms} ms")
        } else {
            "do nothing".into()
        }
    }
}

/// What the page looked like after the steps.
#[derive(Debug, Clone, Default)]
pub struct Browsed {
    pub url: String,
    pub title: String,
    pub text: String,
    /// What each step did, e.g. `click "Sign in": done`.
    pub log: Vec<String>,
    pub screenshot: Option<Vec<u8>>,
}

/// Open `url`, do each step in turn, and give back the page that results.
/// A step that fails stops the rest; the page as it was is still returned.
pub async fn browse(
    browser: &Path,
    profile_dir: &Path,
    url: &str,
    steps: &[Step],
    screenshot: bool,
) -> Result<Browsed> {
    if steps.len() > MAX_STEPS {
        bail!("at most {MAX_STEPS} steps in one go");
    }
    let (mut child, port) = launch(browser, profile_dir).await?;
    let result = drive(port, url, steps, screenshot).await;
    let _ = child.kill().await;
    result
}

/// Start the browser with DevTools on a free port.
async fn launch(browser: &Path, profile_dir: &Path) -> Result<(tokio::process::Child, u16)> {
    std::fs::create_dir_all(profile_dir)?;
    let mut args = base_args(profile_dir);
    args.push("--remote-debugging-port=0".into());
    args.push("--window-size=1280,900".into());
    args.push("about:blank".into());
    let mut child = tokio::process::Command::new(browser)
        .no_window()
        .args(args)
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("starting {}", browser.display()))?;
    let stderr = child.stderr.take().context("no output from the browser")?;
    // A cold start on a busy machine (or a CI runner) can take a while.
    let port = tokio::time::timeout(Duration::from_secs(60), async {
        let mut lines = BufReader::new(stderr).lines();
        while let Some(line) = lines.next_line().await? {
            if let Some(rest) = line.split("ws://127.0.0.1:").nth(1) {
                if let Some(port) = rest.split('/').next().and_then(|p| p.parse::<u16>().ok()) {
                    return Ok::<_, anyhow::Error>(port);
                }
            }
        }
        bail!("the browser closed before it was ready")
    })
    .await
    .context("the browser took too long to start")??;
    Ok((child, port))
}

async fn drive(port: u16, url: &str, steps: &[Step], screenshot: bool) -> Result<Browsed> {
    let mut page = connect(port).await?;
    page.call("Page.enable", json!({})).await?;
    page.call("Page.navigate", json!({"url": url})).await?;
    page.settle().await;
    drive_steps(page, url, steps, screenshot).await
}

/// Connect to the page the browser opened.
async fn connect(port: u16) -> Result<Cdp> {
    let targets: Value = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{port}/json/list"))
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .json()
        .await?;
    let ws_url = targets
        .as_array()
        .and_then(|t| t.iter().find(|t| t["type"] == "page"))
        .and_then(|t| t["webSocketDebuggerUrl"].as_str())
        .context("the browser has no page open")?
        .to_string();
    let (ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
        .await
        .context("connecting to the browser")?;
    Ok(Cdp {
        ws,
        next: 0,
        told: Vec::new(),
        listening: false,
    })
}

async fn drive_steps(
    mut page: Cdp,
    url: &str,
    steps: &[Step],
    screenshot: bool,
) -> Result<Browsed> {
    let mut log = Vec::new();
    for step in steps {
        let what = step.describe();
        match page.step(step).await {
            Ok(()) => log.push(format!("{what}: done")),
            Err(e) => {
                log.push(format!("{what}: {e:#}"));
                break;
            }
        }
        page.settle().await;
    }
    let info = page
        .eval(&format!(
            "JSON.stringify({{url: location.href, title: document.title, text: (document.body ? document.body.innerText : '').slice(0, {TEXT_CHARS})}})"
        ))
        .await?;
    let info: Value = serde_json::from_str(info.as_str().unwrap_or("{}")).unwrap_or_default();
    let shot = if screenshot {
        let r = page
            .call("Page.captureScreenshot", json!({"format": "png"}))
            .await?;
        use base64::Engine;
        r["data"]
            .as_str()
            .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
    } else {
        None
    };
    Ok(Browsed {
        url: info["url"].as_str().unwrap_or(url).to_string(),
        title: info["title"].as_str().unwrap_or("").to_string(),
        text: info["text"].as_str().unwrap_or("").to_string(),
        log,
        screenshot: shot,
    })
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A connection to one page through the Chrome DevTools Protocol.
struct Cdp {
    ws: Socket,
    next: u64,
    /// What the page reported between answers (errors, failed loads),
    /// kept while `listening`.
    told: Vec<Value>,
    listening: bool,
}

/// Most page reports kept from one look.
const MAX_TOLD: usize = 400;

/// Finds an element by CSS selector, else by its label, placeholder,
/// name, or the text on it. `want` is "click", "field" or "select".
const FIND_JS: &str = r#"
(function (q, want) {
  let el = null;
  try { el = document.querySelector(q); } catch (e) {}
  if (el) return el;
  const norm = (s) => (s || '').replace(/\s+/g, ' ').trim().toLowerCase();
  const needle = norm(q);
  const visible = (e) => !!(e.offsetWidth || e.offsetHeight || e.getClientRects().length);
  if (want === 'click') {
    const all = [...document.querySelectorAll('a, button, input[type=submit], input[type=button], [role=button], [role=link], summary, label')].filter(visible);
    return all.find((e) => norm(e.innerText || e.value) === needle) || all.find((e) => norm(e.innerText || e.value).includes(needle)) || null;
  }
  const fields = [...document.querySelectorAll(want === 'select' ? 'select' : 'input, textarea, [contenteditable=true]')].filter(visible);
  for (const f of fields) {
    const label = f.id && document.querySelector('label[for="' + CSS.escape(f.id) + '"]');
    const names = [f.placeholder, f.name, f.getAttribute('aria-label'), label && label.innerText, f.closest('label') && f.closest('label').innerText];
    if (names.some((n) => norm(n) === needle)) return f;
  }
  return fields.find((f) => [f.placeholder, f.name, f.getAttribute('aria-label')].some((n) => norm(n).includes(needle))) || null;
})
"#;

impl Cdp {
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        self.ws
            .send(Message::Text(
                json!({"id": id, "method": method, "params": params})
                    .to_string()
                    .into(),
            ))
            .await?;
        let wait = async {
            while let Some(msg) = self.ws.next().await {
                let Message::Text(text) = msg? else { continue };
                let v: Value = serde_json::from_str(&text).unwrap_or_default();
                if v["id"] == id {
                    if let Some(e) = v.get("error") {
                        bail!("{}", e["message"].as_str().unwrap_or("the browser refused"));
                    }
                    return Ok(v["result"].clone());
                }
                if self.listening && v.get("method").is_some() && self.told.len() < MAX_TOLD {
                    self.told.push(v);
                }
            }
            bail!("the browser closed")
        };
        tokio::time::timeout(SETTLE, wait)
            .await
            .with_context(|| format!("the browser did not answer {method}"))?
    }

    /// Run JavaScript on the page and return its value.
    async fn eval(&mut self, js: &str) -> Result<Value> {
        let r = self
            .call(
                "Runtime.evaluate",
                json!({"expression": js, "returnByValue": true, "awaitPromise": true}),
            )
            .await?;
        if let Some(e) = r.get("exceptionDetails") {
            bail!(
                "{}",
                e["exception"]["description"]
                    .as_str()
                    .or(e["text"].as_str())
                    .unwrap_or("the page's script failed")
            );
        }
        Ok(r["result"]["value"].clone())
    }

    /// Wait for the page to finish loading after a step, briefly.
    async fn settle(&mut self) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let started = std::time::Instant::now();
        while started.elapsed() < SETTLE {
            match self.eval("document.readyState").await {
                Ok(v) if v == "complete" => break,
                _ => tokio::time::sleep(Duration::from_millis(250)).await,
            }
        }
    }

    async fn step(&mut self, s: &Step) -> Result<()> {
        let q = |x: &str| serde_json::to_string(x).unwrap_or_default();
        if let Some(target) = &s.click {
            let r = self
                .eval(&format!(
                    "(() => {{ const e = {FIND_JS}({}, 'click'); if (!e) return 'missing'; e.scrollIntoView({{block: 'center'}}); e.click(); return 'ok'; }})()",
                    q(target)
                ))
                .await?;
            if r != "ok" {
                bail!("nothing on the page matches \"{target}\"");
            }
        } else if let Some(target) = &s.type_into {
            let text = s.text.as_deref().unwrap_or("");
            let r = self
                .eval(&format!(
                    "(() => {{ const e = {FIND_JS}({}, 'field'); if (!e) return 'missing'; e.focus();
                       if (e.isContentEditable) {{ e.innerText = {}; }} else {{
                         const proto = e.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
                         Object.getOwnPropertyDescriptor(proto, 'value').set.call(e, {}); }}
                       e.dispatchEvent(new Event('input', {{bubbles: true}})); e.dispatchEvent(new Event('change', {{bubbles: true}})); return 'ok'; }})()",
                    q(target),
                    q(text),
                    q(text)
                ))
                .await?;
            if r != "ok" {
                bail!("no field on the page matches \"{target}\"");
            }
        } else if let Some(target) = &s.select {
            let want = s.value.as_deref().unwrap_or("");
            let r = self
                .eval(&format!(
                    "(() => {{ const e = {FIND_JS}({}, 'select'); if (!e) return 'missing';
                       const w = {}.toLowerCase();
                       const o = [...e.options].find((o) => o.value.toLowerCase() === w || o.text.trim().toLowerCase() === w);
                       if (!o) return 'no option';
                       e.value = o.value; e.dispatchEvent(new Event('change', {{bubbles: true}})); return 'ok'; }})()",
                    q(target),
                    q(want)
                ))
                .await?;
            match r.as_str() {
                Some("ok") => {}
                Some("no option") => bail!("\"{target}\" has no option \"{want}\""),
                _ => bail!("no drop-down on the page matches \"{target}\""),
            }
        } else if let Some(key) = &s.press {
            let (code, text) = match key.as_str() {
                "Enter" => (13, "\r"),
                "Tab" => (9, ""),
                "Escape" => (27, ""),
                "Backspace" => (8, ""),
                "ArrowDown" => (40, ""),
                "ArrowUp" => (38, ""),
                "ArrowLeft" => (37, ""),
                "ArrowRight" => (39, ""),
                " " | "Space" => (32, " "),
                other => bail!("Forge can't press \"{other}\"; use Enter, Tab, Escape, Backspace, Space or an arrow key"),
            };
            for kind in ["keyDown", "keyUp"] {
                self.call(
                    "Input.dispatchKeyEvent",
                    json!({"type": kind, "key": key, "windowsVirtualKeyCode": code, "text": if kind == "keyDown" { text } else { "" }}),
                )
                .await?;
            }
        } else if let Some(ms) = s.wait {
            tokio::time::sleep(Duration::from_millis(ms.min(10_000))).await;
        } else {
            bail!("a step needs one of click, type, select, press or wait");
        }
        Ok(())
    }
}

// ---------- a page looked at as a check ----------

/// One way a page is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    /// Laid out as a phone lays it out (the viewport tag counts).
    pub phone: bool,
    /// For someone whose PC is set to dark.
    pub dark: bool,
}

/// What one look at a page showed.
#[derive(Debug, Clone, Default)]
pub struct Look {
    /// Why it did not open, if it did not.
    pub failed: Option<String>,
    /// What `probe` (JavaScript run on the page) gave back.
    pub probe: Value,
    pub shot: Option<Vec<u8>>,
    /// What the page reported while it loaded: DevTools events.
    pub told: Vec<Value>,
}

/// Open `url` once for each size and give back what each look showed. A
/// page that does not open is looked at once only.
pub async fn look(
    browser: &Path,
    profile_dir: &Path,
    url: &str,
    sizes: &[Size],
    probe: &str,
) -> Result<Vec<Look>> {
    let (mut child, port) = launch(browser, profile_dir).await?;
    let result = look_at(port, url, sizes, probe).await;
    let _ = child.kill().await;
    result
}

async fn look_at(port: u16, url: &str, sizes: &[Size], probe: &str) -> Result<Vec<Look>> {
    let mut page = connect(port).await?;
    for domain in ["Page", "Runtime", "Log", "Network"] {
        page.call(&format!("{domain}.enable"), json!({})).await?;
    }
    page.listening = true;
    let mut out = Vec::new();
    for s in sizes {
        page.told.clear();
        page.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": s.width, "height": s.height, "deviceScaleFactor": 1, "mobile": s.phone}),
        )
        .await?;
        let scheme = if s.dark { "dark" } else { "light" };
        page.call(
            "Emulation.setEmulatedMedia",
            json!({"features": [{"name": "prefers-color-scheme", "value": scheme}]}),
        )
        .await?;
        let went = page.call("Page.navigate", json!({"url": url})).await?;
        if let Some(why) = went["errorText"].as_str().filter(|w| !w.is_empty()) {
            out.push(Look {
                failed: Some(why.to_string()),
                ..Default::default()
            });
            break;
        }
        page.settle().await;
        // Scripts that draw the page after it has loaded.
        tokio::time::sleep(Duration::from_millis(700)).await;
        let probe = page.eval(probe).await?;
        let r = page
            .call(
                "Page.captureScreenshot",
                json!({"format": "jpeg", "quality": 70}),
            )
            .await?;
        use base64::Engine;
        let shot = r["data"]
            .as_str()
            .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok());
        out.push(Look {
            failed: None,
            probe,
            shot,
            told: std::mem::take(&mut page.told),
        });
    }
    Ok(out)
}

// ---------- a page driven by looking at it ----------

/// The size of the page a visual driver sees, in pixels.
pub const VISUAL_W: u32 = 1280;
pub const VISUAL_H: u32 = 800;

/// A browser page driven by screen position, for a model that looks at
/// screenshots and says where to click (MolmoWeb and the like).
pub struct Visual {
    child: tokio::process::Child,
    page: Cdp,
}

/// Modifier bit for DevTools key events.
fn modifier_bit(k: &str) -> Option<u32> {
    match k.to_ascii_lowercase().as_str() {
        "alt" => Some(1),
        "control" | "ctrl" => Some(2),
        "meta" | "cmd" | "command" => Some(4),
        "shift" => Some(8),
        _ => None,
    }
}

/// A key's DevTools name, Windows code and the text it types.
fn key_of(k: &str) -> Result<(String, u32, String)> {
    let named = match k.to_ascii_lowercase().as_str() {
        "enter" | "return" => Some(("Enter", 13, "\r")),
        "tab" => Some(("Tab", 9, "")),
        "escape" | "esc" => Some(("Escape", 27, "")),
        "backspace" => Some(("Backspace", 8, "")),
        "delete" => Some(("Delete", 46, "")),
        "space" | " " => Some((" ", 32, " ")),
        "arrowdown" | "down" => Some(("ArrowDown", 40, "")),
        "arrowup" | "up" => Some(("ArrowUp", 38, "")),
        "arrowleft" | "left" => Some(("ArrowLeft", 37, "")),
        "arrowright" | "right" => Some(("ArrowRight", 39, "")),
        "pagedown" => Some(("PageDown", 34, "")),
        "pageup" => Some(("PageUp", 33, "")),
        "home" => Some(("Home", 36, "")),
        "end" => Some(("End", 35, "")),
        _ => None,
    };
    if let Some((n, c, t)) = named {
        return Ok((n.to_string(), c, t.to_string()));
    }
    let mut chars = k.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => {
            let up = c.to_ascii_uppercase();
            let code = if up.is_ascii_alphanumeric() {
                up as u32
            } else {
                0
            };
            Ok((c.to_string(), code, c.to_string()))
        }
        _ => bail!("Forge can't press \"{k}\""),
    }
}

impl Visual {
    /// Open `url` in a fresh browser at the visual size.
    pub async fn open(browser: &Path, profile_dir: &Path, url: &str) -> Result<Self> {
        let (child, port) = launch(browser, profile_dir).await?;
        let mut page = connect(port).await?;
        page.call("Page.enable", json!({})).await?;
        page.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": VISUAL_W, "height": VISUAL_H, "deviceScaleFactor": 1, "mobile": false}),
        )
        .await?;
        let mut v = Self { child, page };
        v.goto(url).await?;
        Ok(v)
    }

    pub async fn goto(&mut self, url: &str) -> Result<()> {
        self.page.call("Page.navigate", json!({"url": url})).await?;
        self.page.settle().await;
        Ok(())
    }

    pub async fn back(&mut self) -> Result<()> {
        self.page.eval("history.back(); true").await?;
        self.page.settle().await;
        Ok(())
    }

    /// The page as a PNG.
    pub async fn screenshot(&mut self) -> Result<Vec<u8>> {
        let r = self
            .page
            .call("Page.captureScreenshot", json!({"format": "png"}))
            .await?;
        use base64::Engine;
        r["data"]
            .as_str()
            .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
            .context("the browser sent no screenshot")
    }

    /// Where the page is and its title.
    pub async fn place(&mut self) -> (String, String) {
        let v = self
            .page
            .eval("JSON.stringify({url: location.href, title: document.title})")
            .await
            .ok()
            .and_then(|v| {
                v.as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
            })
            .unwrap_or_default();
        (
            v["url"].as_str().unwrap_or("").to_string(),
            v["title"].as_str().unwrap_or("").to_string(),
        )
    }

    /// The page's text, for the final report.
    pub async fn text(&mut self) -> String {
        self.page
            .eval(&format!(
                "(document.body ? document.body.innerText : '').slice(0, {TEXT_CHARS})"
            ))
            .await
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default()
    }

    /// Click at (x, y) in page pixels: `left`, `right`, with `count` clicks.
    pub async fn click(&mut self, x: f64, y: f64, button: &str, count: u32) -> Result<()> {
        let x = x.clamp(0.0, VISUAL_W as f64 - 1.0);
        let y = y.clamp(0.0, VISUAL_H as f64 - 1.0);
        self.page
            .call(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseMoved", "x": x, "y": y}),
            )
            .await?;
        for n in 1..=count.max(1) {
            for kind in ["mousePressed", "mouseReleased"] {
                self.page
                    .call(
                        "Input.dispatchMouseEvent",
                        json!({"type": kind, "x": x, "y": y, "button": button, "clickCount": n}),
                    )
                    .await?;
            }
        }
        self.page.settle().await;
        Ok(())
    }

    /// Type text where the focus is.
    pub async fn type_text(&mut self, text: &str) -> Result<()> {
        self.page
            .call("Input.insertText", json!({"text": text}))
            .await?;
        Ok(())
    }

    /// Press keys together, e.g. ["Control", "a"] or ["Enter"].
    pub async fn keys(&mut self, keys: &[String]) -> Result<()> {
        let mods: u32 = keys.iter().filter_map(|k| modifier_bit(k)).sum();
        let plain: Vec<&String> = keys.iter().filter(|k| modifier_bit(k).is_none()).collect();
        if plain.is_empty() {
            bail!("press needs a key besides Control, Alt, Shift or Meta");
        }
        for k in plain {
            let (key, code, text) = key_of(k)?;
            // With Control, Alt or Meta held, a letter is a shortcut, not text.
            let text = if mods & 7 != 0 { String::new() } else { text };
            for kind in ["keyDown", "keyUp"] {
                self.page
                    .call(
                        "Input.dispatchKeyEvent",
                        json!({"type": kind, "key": key, "windowsVirtualKeyCode": code, "modifiers": mods,
                               "text": if kind == "keyDown" { text.as_str() } else { "" }}),
                    )
                    .await?;
            }
        }
        self.page.settle().await;
        Ok(())
    }

    /// Scroll the page: positive goes up, negative goes down.
    pub async fn scroll(&mut self, pixels: f64) -> Result<()> {
        let (x, y) = (VISUAL_W as f64 / 2.0, VISUAL_H as f64 / 2.0);
        self.page
            .call(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": -pixels}),
            )
            .await?;
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(())
    }

    /// Run JavaScript on the page and return its value.
    pub async fn eval(&mut self, js: &str) -> Result<Value> {
        self.page.eval(js).await
    }

    pub async fn close(mut self) {
        let _ = self.child.kill().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(v: Value) -> Step {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn steps_say_what_they_do() {
        assert!(step(json!({"click": "Sign in"})).acts());
        assert!(!step(json!({"wait": 500})).acts());
        assert_eq!(
            step(json!({"type": "Email", "text": "a@b.c"})).describe(),
            "type into \"Email\""
        );
        assert!(serde_json::from_value::<Step>(json!({"hover": "x"})).is_err());
    }

    #[tokio::test]
    async fn a_form_can_be_filled_in_and_sent() {
        let Some(browser) = find_browser(std::env::var("FORGE_TEST_BROWSER").ok().as_deref())
        else {
            return; // no browser on this machine
        };
        let dir = std::env::temp_dir().join(format!("forge-browse-{}", std::process::id()));
        let page = dir.join("form.html");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &page,
            r#"<form onsubmit="event.preventDefault(); document.getElementById('out').innerText = 'Hello ' + document.getElementById('n').value + ' in ' + document.querySelector('select').value;">
<label for="n">Your name</label><input id="n"><select name="city"><option value="akl">Auckland</option><option value="wlg">Wellington</option></select>
<button>Say hello</button></form><p id="out"></p>"#,
        )
        .unwrap();
        let url = file_url(&page);
        let steps = vec![
            step(json!({"type": "Your name", "text": "Kia ora"})),
            step(json!({"select": "city", "value": "Wellington"})),
            step(json!({"click": "Say hello"})),
        ];
        let got = browse(&browser, &dir.join("profile"), &url, &steps, true)
            .await
            .unwrap();
        assert!(got.text.contains("Hello Kia ora in wlg"), "{:?}", got);
        assert!(got.log.iter().all(|l| l.ends_with("done")), "{:?}", got.log);
        assert!(got.screenshot.is_some_and(|p| p.starts_with(b"\x89PNG")));
        let missing = browse(
            &browser,
            &dir.join("profile"),
            &url,
            &[step(json!({"click": "Nope"}))],
            false,
        )
        .await
        .unwrap();
        assert!(missing.log[0].contains("nothing on the page matches"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
