//! Web pages as readable text.

use regex::Regex;

/// The readable part of a web page as text, and its title. Menus, headers
/// and footers are left out where the page marks its main part.
pub fn html_to_text(html: &str) -> (String, String) {
    let title = Regex::new(r"(?is)<title[^>]*>(.*?)</title>")
        .expect("valid pattern")
        .captures(html)
        .map(|c| decode_entities(c[1].trim()))
        .map(|t| {
            // "pathlib — Object paths — Python 3.13 documentation": drop
            // the site's name at the end.
            let t = t.rsplit_once(" | ").map_or(t.as_str(), |(a, _)| a);
            let t = match t.matches(" — ").count() {
                0 => t,
                _ => t.rsplit_once(" — ").map_or(t, |(a, _)| a),
            };
            t.trim().to_string()
        })
        .unwrap_or_default();
    let mut body = html.to_string();
    for tag in [
        "script", "style", "nav", "header", "footer", "aside", "noscript", "form",
    ] {
        let re = Regex::new(&format!(r"(?is)<{tag}\b.*?</{tag}>")).expect("valid pattern");
        body = re.replace_all(&body, "").into_owned();
    }
    // The main part, where the page marks it. Sphinx marks it with
    // role="main" on a div, followed by its sidebar and footer.
    let lower = body.to_ascii_lowercase();
    for open in ["<main", "role=\"main\"", "<article"] {
        let Some(at) = lower.find(open) else {
            continue;
        };
        let start = if open.starts_with('<') {
            at
        } else {
            lower[..at].rfind('<').unwrap_or(at)
        };
        let end = [
            "</main>",
            "</article>",
            "class=\"sphinxsidebar",
            "class=\"footer",
            "class=\"related",
            "id=\"footer",
        ]
        .iter()
        .filter_map(|m| lower[at..].find(m).map(|i| at + i))
        .min()
        .map(|e| {
            if lower[e..].starts_with("</") {
                e
            } else {
                lower[..e].rfind('<').unwrap_or(e)
            }
        })
        .unwrap_or(body.len());
        if end > start {
            body = body[start..end].to_string();
            break;
        }
    }
    let text = html2text::from_read(body.as_bytes(), 100).unwrap_or_default();
    // Links are shown as [text][n] with a list at the end; keep the text.
    let text = Regex::new(r"(?m)^\[\d+\]: .*$")
        .expect("valid pattern")
        .replace_all(&text, "")
        .into_owned();
    let text = Regex::new(r"\[([^\[\]]*)\]\[\d+\]")
        .expect("valid pattern")
        .replace_all(&text, "$1")
        .replace('¶', "");
    (title, text)
}

pub fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#8212;", "—")
        .replace("&mdash;", "—")
}

/// An HTML body as plain text, wrapped at `width` columns.
pub fn plain(body: &[u8], width: usize) -> String {
    html2text::from_read(body, width).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_keep_their_words_and_drop_the_footnotes() {
        let (title, text) = html_to_text(
            "<html><head><title>Hi</title></head><body><p>Read <a href=\"https://example.com/x\">the guide</a> first.</p></body></html>",
        );
        assert_eq!(title, "Hi");
        assert!(text.contains("Read the guide first."), "{text}");
        assert!(!text.contains("example.com"), "{text}");
        assert!(plain(b"<p>one <b>two</b></p>", 80).contains("one"));
    }
}
