//! Click to change: a page you are building (a dev server on this PC) shown
//! in Forge's own browser. Click a part of it and say what to change; the
//! task gets that part's details (where it is in the page, its HTML, its
//! main styles, its text) and a picture with it outlined.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::browser::Visual;
use crate::tools::truncate_middle;

/// Only pages on this PC: Forge's browser is not for browsing the web here.
pub fn check_url(url: &str) -> Result<String> {
    let u = url.trim();
    let u = if u.chars().all(|c| c.is_ascii_digit()) && !u.is_empty() {
        format!("http://localhost:{u}/")
    } else if !u.contains("://") {
        format!("http://{u}")
    } else {
        u.to_string()
    };
    let parsed =
        reqwest::Url::parse(&u).map_err(|_| anyhow::anyhow!("{url} isn't a web address"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("only http and https pages can be previewed");
    }
    let host = parsed.host_str().unwrap_or_default();
    if !matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1") {
        bail!(
            "Preview shows pages served on this PC (localhost), such as a dev server; {host} isn't one"
        );
    }
    Ok(u)
}

/// What you clicked on.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Picked {
    /// A CSS selector that finds it again.
    pub selector: String,
    pub tag: String,
    /// Its visible text, short.
    pub text: String,
    /// Its HTML, short.
    pub html: String,
    /// The styles worth knowing: size, colour, font, spacing.
    pub styles: Value,
    /// Where it is on the page: x, y, width, height.
    pub rect: Value,
    /// The page's address and title when it was picked.
    pub url: String,
    pub title: String,
}

/// Finds the element at a point, with a selector made of ids, classes and
/// positions, and the styles a designer looks at first.
const PICK_JS: &str = r#"(function(x, y){
  const el = document.elementFromPoint(x, y);
  if (!el) return null;
  const sel = (e) => {
    const parts = [];
    while (e && e.nodeType === 1 && parts.length < 6) {
      if (e.id) { parts.unshift('#' + CSS.escape(e.id)); break; }
      let p = e.tagName.toLowerCase();
      const cls = [...e.classList].filter((c) => !/^(hover|active|focus)/.test(c)).slice(0, 2);
      if (cls.length) p += '.' + cls.map((c) => CSS.escape(c)).join('.');
      const sib = e.parentElement ? [...e.parentElement.children].filter((s) => s.tagName === e.tagName) : [];
      if (sib.length > 1) p += ':nth-of-type(' + (sib.indexOf(e) + 1) + ')';
      parts.unshift(p);
      e = e.parentElement;
    }
    return parts.join(' > ');
  };
  const cs = getComputedStyle(el);
  const keep = ['width','height','color','background-color','font-family','font-size','font-weight','line-height','margin','padding','border','border-radius','display','gap','text-align'];
  const styles = {};
  for (const k of keep) styles[k] = cs.getPropertyValue(k);
  const r = el.getBoundingClientRect();
  return JSON.stringify({
    selector: sel(el), tag: el.tagName.toLowerCase(),
    text: (el.innerText || '').trim().slice(0, 300),
    html: el.outerHTML.slice(0, 1500),
    styles, rect: {x: Math.round(r.x), y: Math.round(r.y), width: Math.round(r.width), height: Math.round(r.height)},
    url: location.href, title: document.title,
  });
})"#;

/// The element at (x, y) on the page.
pub async fn pick(v: &mut Visual, x: f64, y: f64) -> Result<Picked> {
    let got = v.eval(&format!("{PICK_JS}({x}, {y})")).await?;
    let Some(s) = got.as_str() else {
        bail!("there is nothing at that spot on the page");
    };
    Ok(serde_json::from_str(s)?)
}

/// A picture of the page with the picked part outlined in orange.
pub async fn outlined(v: &mut Visual, selector: &str) -> Result<Vec<u8>> {
    let q = serde_json::to_string(selector)?;
    let on = format!(
        "(function(){{const e=document.querySelector({q}); if(!e) return false; \
         e.dataset.forgeOutline=e.style.outline; e.style.outline='3px solid #ea6c00'; \
         e.style.outlineOffset='2px'; return true;}})()"
    );
    let off = format!(
        "(function(){{const e=document.querySelector({q}); if(!e) return; \
         e.style.outline=e.dataset.forgeOutline||''; e.style.outlineOffset=''; delete e.dataset.forgeOutline;}})()"
    );
    let _ = v.eval(&on).await;
    let shot = v.screenshot().await;
    let _ = v.eval(&off).await;
    shot
}

/// The ask a click-to-change task gets.
pub fn change_ask(p: &Picked, change: &str, folder: Option<&str>) -> String {
    let mut out = format!("{}\n\n", change.trim());
    out.push_str(&format!(
        "This is about one part of the page {} (\"{}\"), which I clicked on in Forge's preview:\n",
        p.url, p.title
    ));
    out.push_str(&format!(
        "- It is a <{}>, found with: {}\n",
        p.tag, p.selector
    ));
    if !p.text.is_empty() {
        out.push_str(&format!("- Its text: {}\n", truncate_middle(&p.text, 200)));
    }
    if let Some(r) = p.rect.as_object() {
        out.push_str(&format!(
            "- On screen at x {}, y {}, {} x {} pixels (page 1280 wide)\n",
            r.get("x").cloned().unwrap_or_default(),
            r.get("y").cloned().unwrap_or_default(),
            r.get("width").cloned().unwrap_or_default(),
            r.get("height").cloned().unwrap_or_default()
        ));
    }
    if let Some(st) = p.styles.as_object() {
        let list: Vec<String> = st
            .iter()
            .filter_map(|(k, v)| {
                v.as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!("{k}: {s}"))
            })
            .collect();
        if !list.is_empty() {
            out.push_str(&format!("- Its styles now: {}\n", list.join("; ")));
        }
    }
    out.push_str(&format!(
        "- Its HTML:\n```html\n{}\n```\n",
        truncate_middle(&p.html, 1_200)
    ));
    out.push_str("The attached picture shows the page with that part outlined in orange.\n\n");
    if let Some(f) = folder {
        out.push_str(&format!(
            "Find where this part is made in the code in {f} (search for its text, classes or id), change only what I asked, "
        ));
    } else {
        out.push_str("Find where this part is made in the code, change only what I asked, ");
    }
    out.push_str(&format!(
        "then look at {} again (screenshot_page) to check it looks right.",
        p.url
    ));
    out
}

/// Ports a dev server usually listens on.
pub const COMMON_PORTS: &[u16] = &[
    3000, 3001, 4173, 4200, 5000, 5173, 5174, 8000, 8008, 8050, 8080, 8501, 8888, 9000,
];

/// Which of these ports have something listening on this PC.
pub async fn listening(ports: &[u16]) -> Vec<u16> {
    let checks = ports.iter().map(|&p| async move {
        let ok = tokio::time::timeout(
            std::time::Duration::from_millis(250),
            tokio::net::TcpStream::connect(("127.0.0.1", p)),
        )
        .await
        .is_ok_and(|r| r.is_ok());
        ok.then_some(p)
    });
    futures_util::future::join_all(checks)
        .await
        .into_iter()
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_pages_on_this_pc() {
        assert_eq!(check_url("5173").unwrap(), "http://localhost:5173/");
        assert_eq!(
            check_url("localhost:3000/menu").unwrap(),
            "http://localhost:3000/menu"
        );
        assert!(check_url("http://127.0.0.1:8000").is_ok());
        assert!(check_url("https://example.com").is_err());
        assert!(check_url("file:///C:/x.html").is_err());
        assert!(check_url("http://localhost.evil.com").is_err());
    }

    #[test]
    fn the_ask_names_the_part() {
        let p = Picked {
            selector: "main > button.buy".into(),
            tag: "button".into(),
            text: "Buy now".into(),
            html: "<button class=\"buy\">Buy now</button>".into(),
            styles: json!({"font-size": "14px", "color": ""}),
            rect: json!({"x": 10, "y": 20, "width": 80, "height": 30}),
            url: "http://localhost:5173/".into(),
            title: "Shop".into(),
        };
        let a = change_ask(&p, "Make this bigger and green", Some("D:/shop"));
        assert!(a.starts_with("Make this bigger and green"));
        assert!(a.contains("main > button.buy"));
        assert!(a.contains("font-size: 14px"));
        assert!(!a.contains("color: ;"));
        assert!(a.contains("80 x 30"));
        assert!(a.contains("D:/shop"));
        assert!(a.contains("screenshot_page"));
    }
}
