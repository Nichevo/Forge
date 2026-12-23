//! The web page check: before a step that built or changed a page counts as
//! done, Forge opens the page itself, at a phone's and a desktop's width,
//! light and dark, and reads the errors its console shows.
//!
//! Only your own pages are opened: an HTML file in the task's folder, or a
//! page on this PC's own address (`localhost`) that the run opened itself.
//! It uses a throwaway browser profile, signed in to nothing.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::browser::{Look, Size};

/// Most pages looked at in one check.
const MAX_PAGES: usize = 3;
/// Most errors kept for one page.
const MAX_ERRORS: usize = 8;

const PHONE: u32 = 390;
const DESKTOP: u32 = 1280;

const SIZES: [(Size, &str); 4] = [
    (size(PHONE, 844, true, false), "phone"),
    (size(DESKTOP, 800, false, false), "desktop"),
    (size(PHONE, 844, true, true), "phone-dark"),
    (size(DESKTOP, 800, false, true), "desktop-dark"),
];

const fn size(width: u32, height: u32, phone: bool, dark: bool) -> Size {
    Size {
        width,
        height,
        phone,
        dark,
    }
}

/// Files that change what a page looks like or does.
const PAGE_FILES: &[&str] = &[
    "html", "htm", "css", "scss", "sass", "less", "js", "mjs", "ts", "jsx", "tsx", "vue", "svelte",
    "astro",
];

/// Run on the page at each size. Gives back what is on it, how far it runs
/// off the side, and text too close in colour to what is behind it.
const PROBE: &str = r#"
(() => {
  const root = document.documentElement, body = document.body;
  if (!body) return { text: 0, media: 0, wide: 0, layout: innerWidth, faint: [] };
  const shown = (e) => { const s = getComputedStyle(e); return s.visibility !== 'hidden' && s.display !== 'none' && Number(s.opacity) > 0.1 && e.getClientRects().length > 0; };
  const rgba = (c) => { const m = c.match(/^rgba?\(([^)]+)\)$/); if (!m) return null; const p = m[1].split(/[ ,\/]+/).filter(Boolean).map(Number); return p.length < 3 || p.some(isNaN) ? null : [p[0], p[1], p[2], p.length > 3 ? p[3] : 1]; };
  const light = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }; return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]); };
  const dark = matchMedia('(prefers-color-scheme: dark)').matches && /dark/.test(getComputedStyle(root).colorScheme);
  const behind = (e) => {
    for (; e; e = e.parentElement) {
      const s = getComputedStyle(e);
      if (s.backgroundImage !== 'none' || s.backdropFilter && s.backdropFilter !== 'none') return null;
      const c = rgba(s.backgroundColor);
      if (!c) return null;
      if (c[3] >= 0.99) return c;
      if (c[3] > 0.01) return null;
    }
    return dark ? [18, 18, 18, 1] : [255, 255, 255, 1];
  };
  const faint = [];
  const walk = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  for (let n = 0; n < 600 && walk.nextNode(); n++) {
    const t = walk.currentNode.nodeValue.trim(), e = walk.currentNode.parentElement;
    if (t.length < 3 || !e || ['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'OPTION'].includes(e.tagName) || e.closest('svg') || !shown(e)) continue;
    const s = getComputedStyle(e);
    if (s.webkitBackgroundClip === 'text' || s.position === 'absolute' || s.position === 'fixed') continue;
    const fg = rgba(s.color), bg = behind(e);
    if (!fg || !bg || fg[3] < 0.99) continue;
    const a = light(fg), b = light(bg), ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    if (ratio < 1.6 && faint.length < 4) faint.push(t.slice(0, 60));
  }
  return {
    text: body.innerText.trim().length,
    media: [...body.querySelectorAll('img, svg, canvas, video, iframe, input, button')].filter(shown).length,
    wide: Math.max(root.scrollWidth, getComputedStyle(body).overflowX === 'hidden' ? 0 : body.scrollWidth),
    clipped: getComputedStyle(root).overflowX === 'hidden',
    layout: innerWidth,
    viewport: !!document.querySelector('meta[name=viewport]'),
    faint,
  };
})()
"#;

/// A page to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// How it is named to you: a file in the folder, or its address.
    pub name: String,
    pub url: String,
}

/// What Forge saw of one page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub name: String,
    /// It did not open: why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// Broken: errors its own scripts threw, files of its own that are
    /// missing, or nothing on the page at all.
    #[serde(default)]
    pub broken: Vec<String>,
    /// Works, but looks wrong at some size.
    #[serde(default)]
    pub looks: Vec<String>,
    /// Pictures of it, in the run's walkthrough folder.
    #[serde(default)]
    pub shots: Vec<String>,
}

impl Page {
    pub fn fine(&self) -> bool {
        self.failed.is_none() && self.broken.is_empty() && self.looks.is_empty()
    }

    /// It does not open or does not work: the step is not done.
    pub fn stops(&self) -> bool {
        self.failed.is_some() || !self.broken.is_empty()
    }

    /// Everything wrong with it, one line each.
    pub fn faults(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(why) = &self.failed {
            out.push(format!("it did not open: {why}"));
        }
        out.extend(self.broken.iter().cloned());
        out.extend(self.looks.iter().cloned());
        out
    }
}

/// What the model is asked to fix, if anything.
pub fn ask(pages: &[Page]) -> Option<String> {
    let bad: Vec<&Page> = pages.iter().filter(|p| !p.fine()).collect();
    if bad.is_empty() {
        return None;
    }
    let mut out = String::from(
        "Forge opened the page you worked on at a phone's width (390) and a desktop's (1280), light and dark, and saw:\n",
    );
    for p in bad {
        for f in p.faults() {
            out.push_str(&format!("- {}: {f}\n", p.name));
        }
        if p.failed.as_deref().is_some_and(refused) {
            out.push_str(
                "  Nothing answers there. Start its server again with start_command (or run_command in the background) \
                 and leave it running when you finish.\n",
            );
        }
    }
    Some(out)
}

fn refused(why: &str) -> bool {
    why.contains("CONNECTION_REFUSED") || why.contains("EMPTY_RESPONSE")
}

/// Is this page on this PC's own address?
fn on_this_pc(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
    else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    // `user@host` would send it somewhere else than it looks.
    if host.contains('@') {
        return false;
    }
    let name = if host.starts_with("[::1]") {
        "[::1]"
    } else {
        host.split(':').next().unwrap_or("")
    };
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "[::1]"
}

/// The page a tool call opened, when it is one of yours on this PC.
pub fn opened(tool: &str, args: &Value) -> Option<String> {
    if !matches!(tool, "use_browser" | "web_fetch" | "use_specialist") {
        return None;
    }
    args.get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| on_this_pc(u))
        .map(str::to_string)
}

/// A page that only works through its own server or build: opened as a file
/// it would show errors that are not its fault.
fn needs_a_server(html: &str) -> bool {
    let h = html.to_ascii_lowercase();
    let module = h.contains("type=\"module\"") || h.contains("type='module'");
    let rooted = ["src=\"/", "src='/", "href=\"/", "href='/"]
        .iter()
        .any(|p| {
            h.match_indices(p)
                .any(|(i, _)| !h[i + p.len()..].starts_with('/'))
        });
    (module && (h.contains("src=") || h.contains("import ")))
        || rooted
        || h.contains("{{")
        || h.contains("{%")
        || h.contains("<?php")
}

/// The pages to look at after a run that changed `changed` (paths relative
/// to `folder`), and pages that could only be looked at through a server the
/// run never opened.
pub fn targets(
    folder: &Path,
    changed: &[PathBuf],
    visited: &[String],
) -> (Vec<Target>, Vec<String>) {
    let ext = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default()
    };
    if !changed
        .iter()
        .any(|p| PAGE_FILES.contains(&ext(p).as_str()))
    {
        return (Vec::new(), Vec::new());
    }
    let mut out: Vec<Target> = Vec::new();
    for u in visited.iter().rev() {
        if out.len() < MAX_PAGES && !out.iter().any(|t| t.url == *u) {
            out.push(Target {
                name: u.clone(),
                url: u.clone(),
            });
        }
    }
    let mut files: Vec<PathBuf> = changed
        .iter()
        .filter(|p| matches!(ext(p).as_str(), "html" | "htm"))
        .cloned()
        .collect();
    // A stylesheet or script changed, not the page: look at the page.
    if files.is_empty() && out.is_empty() {
        let near = changed
            .iter()
            .filter(|p| PAGE_FILES.contains(&ext(p).as_str()))
            .filter_map(|p| p.parent().map(|d| d.join("index.html")))
            .chain(std::iter::once(PathBuf::from("index.html")))
            .find(|p| folder.join(p).is_file());
        files.extend(near);
    }
    let mut unseen = Vec::new();
    for f in files {
        let name = f.to_string_lossy().replace('\\', "/");
        let html = std::fs::read_to_string(folder.join(&f)).unwrap_or_default();
        if needs_a_server(&html) {
            // Looked at through the server the run opened, if it did.
            if visited.is_empty() {
                unseen.push(name);
            }
        } else if html.contains('<') && out.len() < MAX_PAGES {
            out.push(Target {
                url: crate::browser::file_url(&folder.join(&f)),
                name,
            });
        }
    }
    (out, unseen)
}

/// Files under `folder` changed since `since`, newest first, as paths
/// relative to it. Folders of packages and build output are left out.
pub fn changed_files(folder: &Path, since: SystemTime) -> Vec<PathBuf> {
    const SKIP: &[&str] = &[
        "node_modules",
        "target",
        "dist",
        "build",
        "venv",
        "__pycache__",
        "coverage",
    ];
    /// Most files looked at, so a huge folder can't hold a run up.
    const MAX_FILES: usize = 60_000;
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut looked = 0usize;
    let mut stack = vec![(folder.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            looked += 1;
            if looked > MAX_FILES {
                break;
            }
            let name = e.file_name().to_string_lossy().to_string();
            // Links are not followed: they may lead out of the folder.
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                if depth < 8 && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                    stack.push((e.path(), depth + 1));
                }
            } else if meta.is_file() && meta.modified().is_ok_and(|m| m >= since) {
                if let (Ok(m), Ok(rel)) = (meta.modified(), e.path().strip_prefix(folder)) {
                    found.push((m, rel.to_path_buf()));
                }
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().map(|(_, p)| p).collect()
}

/// Look at each page. Pictures go to `shots` as `<prefix>page-<n>-<size>.jpg`.
pub async fn look(
    browser: &Path,
    profile: &Path,
    targets: &[Target],
    shots: &Path,
    prefix: &str,
) -> Vec<Page> {
    let sizes: Vec<Size> = SIZES.iter().map(|(s, _)| *s).collect();
    let mut out = Vec::new();
    for (n, t) in targets.iter().enumerate() {
        let mut page = Page {
            name: t.name.clone(),
            ..Default::default()
        };
        match crate::browser::look(browser, profile, &t.url, &sizes, PROBE).await {
            Ok(looks) => {
                read_looks(&mut page, &t.url, &looks);
                for (l, (_, name)) in looks.iter().zip(SIZES) {
                    let Some(jpg) = &l.shot else { continue };
                    let file = format!("{prefix}page-{}-{name}.jpg", n + 1);
                    if std::fs::create_dir_all(shots).is_ok()
                        && std::fs::write(shots.join(&file), jpg).is_ok()
                    {
                        page.shots.push(file);
                    }
                }
            }
            // The browser itself failed: that says nothing of the page.
            Err(e) => {
                crate::log_err!("could not look at {}: {e:#}", t.name);
                continue;
            }
        }
        out.push(page);
    }
    let _ = std::fs::remove_dir_all(profile);
    out
}

/// Turn what the browser saw into faults.
fn read_looks(page: &mut Page, url: &str, looks: &[Look]) {
    let add = |list: &mut Vec<String>, s: String| {
        if list.len() < MAX_ERRORS && !list.contains(&s) {
            list.push(s);
        }
    };
    let num = |v: &Value, k: &str| v[k].as_f64().unwrap_or(0.0);
    for (l, (size, _)) in looks.iter().zip(SIZES) {
        if let Some(why) = &l.failed {
            page.failed = Some(why.clone());
            return;
        }
        for e in &l.told {
            match report(e, url) {
                Some(Told::Closed(why)) => {
                    page.failed = Some(why);
                    return;
                }
                Some(Told::Broken(s)) => add(&mut page.broken, s),
                None => {}
            }
        }
        let p = &l.probe;
        if num(p, "text") == 0.0 && num(p, "media") == 0.0 {
            add(
                &mut page.broken,
                "the page is empty: no text, pictures or controls show".into(),
            );
        }
        let layout = num(p, "layout");
        if size.phone && !size.dark {
            if p["viewport"] == false {
                add(
                    &mut page.looks,
                    "it has no viewport tag, so a phone shows it zoomed out and tiny".into(),
                );
            } else if p["clipped"] != true && num(p, "wide") > f64::from(size.width) + 4.0 {
                add(
                    &mut page.looks,
                    format!(
                        "on a phone it runs off the side: {} pixels wide on a {}-pixel screen",
                        num(p, "wide"),
                        size.width
                    ),
                );
            }
        } else if !size.phone && !size.dark && p["clipped"] != true && num(p, "wide") > layout + 4.0
        {
            add(
                &mut page.looks,
                format!(
                    "on a desktop it scrolls sideways: {} pixels wide in a {}-pixel window",
                    num(p, "wide"),
                    size.width
                ),
            );
        }
        let faint: Vec<&str> = p["faint"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !faint.is_empty() && !page.looks.iter().any(|x| x.contains("can't be read")) {
            add(
                &mut page.looks,
                format!(
                    "in {} mode some text can't be read, its colour is too close to what is behind it: {}",
                    if size.dark { "dark" } else { "light" },
                    faint
                        .iter()
                        .map(|t| format!("\"{t}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
    }
}

enum Told {
    /// The page's own address answered with an error.
    Closed(String),
    Broken(String),
}

/// A fault in one thing the page reported, if it is one of its own. Things
/// other sites failed to send are not the page's fault: this PC may be
/// offline.
fn report(e: &Value, page_url: &str) -> Option<Told> {
    let p = &e["params"];
    let cut = |s: &str| {
        let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
        crate::tools::truncate_middle(&one, 240)
    };
    match e["method"].as_str()? {
        "Runtime.exceptionThrown" => {
            let d = &p["exceptionDetails"];
            let what = d["exception"]["description"]
                .as_str()
                .or(d["exception"]["value"].as_str())
                .or(d["text"].as_str())
                .unwrap_or("a script failed");
            let first = what.lines().next().unwrap_or(what);
            Some(Told::Broken(format!("script error: {}", cut(first))))
        }
        "Runtime.consoleAPICalled" if p["type"] == "error" => {
            let said: Vec<String> = p["args"]
                .as_array()?
                .iter()
                .filter_map(|a| {
                    a["value"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| a["description"].as_str().map(str::to_string))
                        .or_else(|| (!a["value"].is_null()).then(|| a["value"].to_string()))
                })
                .collect();
            let said = said.join(" ");
            (!said.trim().is_empty())
                .then(|| Told::Broken(format!("console error: {}", cut(&said))))
        }
        "Network.responseReceived" => {
            let r = &p["response"];
            let (url, status) = (r["url"].as_str()?, r["status"].as_u64()?);
            if status < 400 || url.contains("favicon") {
                return None;
            }
            if p["type"] == "Document" && same_page(url, page_url) {
                return Some(Told::Closed(format!("the server answered {status}")));
            }
            (on_this_pc(url)).then(|| Told::Broken(format!("{status} for {}", cut(url))))
        }
        // A picture, script or stylesheet of its own that is not there.
        "Log.entryAdded" => {
            let entry = &p["entry"];
            let url = entry["url"].as_str().unwrap_or("");
            (entry["level"] == "error"
                && url.starts_with("file:")
                && !url.contains("favicon")
                && entry["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("ERR_FILE_NOT_FOUND"))
            .then(|| {
                let name = url.rsplit('/').next().unwrap_or(url);
                Told::Broken(format!("a file it uses is missing: {}", cut(name)))
            })
        }
        _ => None,
    }
}

fn same_page(a: &str, b: &str) -> bool {
    let t = |u: &str| {
        u.split('#')
            .next()
            .unwrap_or(u)
            .trim_end_matches('/')
            .to_string()
    };
    t(a) == t(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge-pagecheck-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn only_this_pcs_own_pages_are_opened() {
        for u in [
            "http://localhost:3000/a",
            "http://127.0.0.1:5173",
            "http://[::1]:80/",
        ] {
            assert!(on_this_pc(u), "{u}");
        }
        for u in [
            "https://news.nz/",
            "http://localhost@evil.nz/",
            "http://localhost.evil.nz/",
            "file:///etc/passwd",
            "http://192.168.1.4/",
        ] {
            assert!(!on_this_pc(u), "{u}");
        }
        assert!(opened("use_browser", &json!({"url": "http://localhost:3000"})).is_some());
        assert!(opened("run_command", &json!({"url": "http://localhost:3000"})).is_none());
    }

    #[test]
    fn it_looks_at_the_page_a_change_belongs_to() {
        let d = folder("targets");
        std::fs::write(d.join("index.html"), "<h1>Hi</h1>").unwrap();
        std::fs::write(
            d.join("app.html"),
            "<script type=\"module\" src=\"/src/main.ts\"></script>",
        )
        .unwrap();
        let names = |changed: &[&str], visited: &[&str]| {
            let c: Vec<PathBuf> = changed.iter().map(PathBuf::from).collect();
            let v: Vec<String> = visited.iter().map(|s| s.to_string()).collect();
            let (t, unseen) = targets(&d, &c, &v);
            (t.into_iter().map(|t| t.name).collect::<Vec<_>>(), unseen)
        };
        // A Python change is no page change.
        assert_eq!(
            names(&["main.py"], &["http://localhost:1"]),
            (vec![], vec![])
        );
        assert_eq!(names(&["style.css"], &[]).0, vec!["index.html"]);
        assert_eq!(
            names(&["app.html"], &[]),
            (vec![], vec!["app.html".to_string()])
        );
        assert_eq!(
            names(&["app.html"], &["http://localhost:1"]),
            (vec!["http://localhost:1".to_string()], vec![])
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_server_that_is_gone_keeps_the_step_open() {
        let p = Page {
            name: "http://localhost:3000".into(),
            failed: Some("net::ERR_CONNECTION_REFUSED".into()),
            ..Default::default()
        };
        assert!(p.stops());
        assert!(ask(&[p]).unwrap().contains("leave it running"));
        assert!(ask(&[Page::default()]).is_none());
    }

    #[tokio::test]
    async fn a_real_page_is_looked_at_on_a_phone_and_in_the_dark() {
        let Some(browser) =
            crate::browser::find_browser(std::env::var("FORGE_TEST_BROWSER").ok().as_deref())
        else {
            return; // no browser on this machine
        };
        let d = folder("real");
        std::fs::write(
            d.join("bad.html"),
            r#"<!doctype html><meta name="viewport" content="width=device-width"><style>
.w{width:900px;background:#eee} @media (prefers-color-scheme: dark){body{background:#111;color:#151515}}</style>
<h1>Prices for the week</h1><div class="w">A wide table</div><img src="gone.png"><script>null.x</script>"#,
        )
        .unwrap();
        std::fs::write(
            d.join("good.html"),
            r#"<!doctype html><meta name="viewport" content="width=device-width"><h1>Kia ora</h1><p>All is well.</p>"#,
        )
        .unwrap();
        let t = |n: &str| Target {
            name: n.into(),
            url: crate::browser::file_url(&d.join(n)),
        };
        let gone = Target {
            name: "gone".into(),
            url: "http://127.0.0.1:9/".into(),
        };
        let pages = look(
            &browser,
            &d.join("profile"),
            &[t("bad.html"), t("good.html"), gone],
            &d.join("shots"),
            "7-",
        )
        .await;
        assert_eq!(pages.len(), 3);
        let bad = pages[0].faults().join("\n");
        assert!(bad.contains("script error: TypeError"), "{bad}");
        assert!(bad.contains("missing: gone.png"), "{bad}");
        assert!(bad.contains("runs off the side"), "{bad}");
        assert!(bad.contains("in dark mode"), "{bad}");
        assert!(pages[1].fine(), "{:?}", pages[1]);
        assert_eq!(pages[1].shots.len(), 4);
        assert!(d.join("shots").join(&pages[1].shots[0]).is_file());
        assert!(pages[2].failed.is_some(), "{:?}", pages[2]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
