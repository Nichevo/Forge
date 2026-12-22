//! News for your topics: feeds and Brave search, rated by a small model.

use super::*;

/// A headline from a feed, a release page or a search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    pub link: String,
    pub when: Option<DateTime<Utc>>,
    /// Where it came from, in plain words.
    pub from: String,
    pub summary: String,
}

pub(super) fn tag<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let start = block.find(&open)?;
    let rest = &block[start + open.len()..];
    // `<title>` and not `<titles>`.
    if !rest.starts_with('>') && !rest.starts_with(' ') && !rest.starts_with('/') {
        return None;
    }
    let gt = rest.find('>')?;
    if rest[..gt].ends_with('/') {
        return Some(&rest[..gt]);
    }
    let body = &rest[gt + 1..];
    let close = format!("</{name}>");
    let end = body.find(&close)?;
    Some(&body[..end])
}

pub(super) fn text_of(s: &str) -> String {
    let s = s.trim();
    let s = s
        .strip_prefix("<![CDATA[")
        .and_then(|x| x.strip_suffix("]]>"))
        .unwrap_or(s);
    // Feeds often escape the HTML inside: unescape, then drop the tags.
    let unescaped = s.replace("&lt;", "<").replace("&gt;", ">");
    let no_tags = regex::Regex::new(r"<[^>]+>")
        .expect("regex")
        .replace_all(&unescaped, " ");
    let decoded = no_tags
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn parse_when(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    DateTime::parse_from_rfc3339(s)
        .or_else(|_| DateTime::parse_from_rfc2822(s))
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// Items in an RSS or Atom feed.
pub fn parse_feed(xml: &str, from: &str) -> Vec<Item> {
    let atom = xml.contains("<feed");
    let (open, close) = if atom {
        ("<entry", "</entry>")
    } else {
        ("<item", "</item>")
    };
    let href = regex::Regex::new(r#"<link[^>]*href="([^"]+)""#).expect("regex");
    let mut out = Vec::new();
    for chunk in xml.split(open).skip(1) {
        let block = chunk.split(close).next().unwrap_or_default();
        let block = format!("<x{block}");
        let Some(title) = tag(&block, "title").map(text_of).filter(|t| !t.is_empty()) else {
            continue;
        };
        let link = if atom {
            href.captures(&block)
                .map(|c| c[1].replace("&amp;", "&"))
                .unwrap_or_default()
        } else {
            tag(&block, "link").map(text_of).unwrap_or_default()
        };
        let when = ["updated", "published", "pubDate", "dc:date"]
            .iter()
            .find_map(|t| tag(&block, t).and_then(|v| parse_when(&text_of(v))));
        let summary = ["summary", "description", "content"]
            .iter()
            .find_map(|t| tag(&block, t).map(text_of))
            .unwrap_or_default();
        out.push(Item {
            title,
            link,
            when,
            from: from.to_string(),
            summary: summary.chars().take(300).collect(),
        });
    }
    out
}

/// How well a headline matches your topics, 0 to 1, by shared words.
pub fn topic_match(item: &Item, topics: &[String]) -> f64 {
    let text = format!("{} {}", item.title, item.summary).to_lowercase();
    let mut best: f64 = 0.0;
    for t in topics {
        let words: Vec<String> = t
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 1)
            .map(str::to_string)
            .collect();
        if words.is_empty() {
            continue;
        }
        let hit = words.iter().filter(|w| text.contains(w.as_str())).count();
        best = best.max(hit as f64 / words.len() as f64);
    }
    best
}

/// What the news part needs to reach the web and a local model.
pub struct NewsCtx<'a> {
    pub http: reqwest::Client,
    /// The Brave key, when you have one and turned search on.
    pub brave_key: Option<String>,
    pub brave_url: String,
    /// Where news searches are counted against the daily search limit.
    pub searches: Option<crate::web_searches::Ledger>,
    pub github_url: String,
    /// A local model to rank with, if any.
    pub model: Option<(&'a crate::backend::Backend, String)>,
    /// Titles of news you started or dropped before, to rank by.
    pub liked: Vec<String>,
    pub disliked: Vec<String>,
}

pub(super) async fn fetch_text(http: &reqwest::Client, url: &str) -> Result<String> {
    let resp = http
        .get(url)
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
        .with_context(|| format!("could not open {url}"))?;
    if !resp.status().is_success() {
        bail!("{url} returned {}", resp.status());
    }
    let bytes = resp.bytes().await?;
    Ok(String::from_utf8_lossy(&bytes[..bytes.len().min(2 << 20)]).into_owned())
}

#[derive(Deserialize)]
pub(super) struct BraveNews {
    #[serde(default)]
    results: Vec<BraveNewsItem>,
}

#[derive(Deserialize)]
pub(super) struct BraveNewsItem {
    title: String,
    url: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    page_age: Option<String>,
}

/// New releases of software you use, your feeds, and (only if on) a
/// search for your topics. A local model ranks them when there is one.
pub async fn from_news(
    s: &NewsSettings,
    ctx: &NewsCtx<'_>,
    now: DateTime<Utc>,
) -> (Vec<Candidate>, Checked) {
    let mut checked = Checked::new("news");
    let mut items: Vec<Item> = Vec::new();
    let mut problems = Vec::new();
    for repo in &s.releases {
        let url = format!(
            "{}/{repo}/releases.atom",
            ctx.github_url.trim_end_matches('/')
        );
        checked.looked_at.push(format!("new releases of {repo}"));
        match fetch_text(&ctx.http, &url).await {
            Ok(xml) => items.extend(
                parse_feed(&xml, &format!("{repo} releases"))
                    .into_iter()
                    .take(3)
                    .map(|mut i| {
                        i.title = format!("{repo} {}", i.title);
                        i
                    }),
            ),
            Err(e) => problems.push(format!("{e:#}")),
        }
    }
    for feed in &s.feeds {
        checked.looked_at.push(format!("feed {feed}"));
        match fetch_text(&ctx.http, feed).await {
            Ok(xml) => items.extend(parse_feed(&xml, feed).into_iter().take(30)),
            Err(e) => problems.push(format!("{e:#}")),
        }
    }
    let topics: Vec<String> = s.topics.iter().chain(&s.memory_topics).cloned().collect();
    if s.search {
        match &ctx.brave_key {
            None => {
                problems.push("web search is on, but no Brave key is set (secret 'brave')".into())
            }
            Some(key) => {
                for t in topics.iter().take(6) {
                    if ctx.searches.as_ref().is_some_and(|l| !l.paid_allowed()) {
                        problems.push(
                            "news search skipped: Forge reached its daily web search limit (Settings > Forge health > Web searches)".into(),
                        );
                        break;
                    }
                    if let Some(l) = &ctx.searches {
                        l.record(t, "news", "sent", "");
                    }
                    checked.looked_at.push(format!(
                        "web search for \u{201c}{t}\u{201d} (only these words were sent)"
                    ));
                    let resp = ctx
                        .http
                        .get(format!("{}/res/v1/news/search", ctx.brave_url))
                        .query(&[("q", t.as_str()), ("count", "8"), ("freshness", "pw")])
                        .header("X-Subscription-Token", key)
                        .header("Accept", "application/json")
                        .timeout(StdDuration::from_secs(20))
                        .send()
                        .await;
                    match resp {
                        Ok(r) if r.status().is_success() => {
                            if let Ok(b) = r.json::<BraveNews>().await {
                                items.extend(b.results.into_iter().map(|x| Item {
                                    title: text_of(&x.title),
                                    link: x.url,
                                    when: x.page_age.as_deref().and_then(parse_when),
                                    from: format!("search: {t}"),
                                    summary: text_of(&x.description),
                                }));
                            }
                        }
                        Ok(r) => problems.push(format!("Brave Search returned {}", r.status())),
                        Err(e) => problems.push(format!("could not reach Brave Search: {e}")),
                    }
                }
            }
        }
    }
    // Only fresh items, once each.
    let mut seen = HashSet::new();
    items.retain(|i| {
        i.when.is_none_or(|w| now - w < Duration::days(7))
            && seen.insert(i.link.clone())
            && !i.link.is_empty()
    });
    // Rank: releases of software you use always count; the rest by your
    // topics, then by a local model when there is one.
    let mut ranked: Vec<(f64, Item)> = items
        .into_iter()
        .map(|i| {
            let release = i.from.ends_with(" releases");
            let score = if release {
                0.55
            } else {
                0.25 + 0.4 * topic_match(&i, &topics)
            };
            (score, i)
        })
        .collect();
    if let Some((backend, model)) = &ctx.model {
        let rated =
            rate_with_model(backend, model, &ranked, &topics, &ctx.liked, &ctx.disliked).await;
        match rated {
            Ok(scores) => {
                for (i, r) in scores {
                    if let Some(x) = ranked.get_mut(i) {
                        x.0 = 0.3 * x.0 + 0.7 * r;
                    }
                }
                checked
                    .looked_at
                    .push(format!("ranked by {model} on this PC"));
            }
            Err(e) => problems.push(format!("ranking with {model}: {e:#}")),
        }
    }
    ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let out: Vec<Candidate> = ranked
        .into_iter()
        .filter(|(score, _)| *score >= 0.4)
        .take(6)
        .map(|(score, i)| {
            let release = i.from.ends_with(" releases");
            Candidate {
                key: format!("news:{}", short_key(&i.link)),
                source: "news".into(),
                kind: if release { "release".into() } else { "news".into() },
                title: i.title.clone(),
                detail: if i.summary.is_empty() { format!("From {}.", i.from) } else { format!("{} ({})", i.summary.chars().take(220).collect::<String>(), i.from) },
                fix: if release {
                    format!(
                        "Read the release notes at {} and tell me in a few lines what changed that matters for how I use it, and whether I should update now. Do not install anything.",
                        i.link
                    )
                } else {
                    String::new()
                },
                evidence: vec![{
                    let e = Evidence::new(format!("{}: {}", i.from, i.title)).link(i.link.clone());
                    match i.when {
                        Some(t) => e.at(t),
                        None => e,
                    }
                }],
                outcome: if release {
                    "Starts a task that reads the release notes and tells you in a few lines what changed that matters to you, and whether to update now. It installs nothing.".into()
                } else {
                    "Nothing to run. Open goes to the article.".into()
                },
                link: Some(i.link),
                weight: score.min(1.0) * 0.8,
                ..Default::default()
            }
        })
        .collect();
    if !problems.is_empty() {
        checked.note = Some(problems.join("; "));
    }
    checked.found = out.len();
    (out, checked)
}

/// Ask a local model how interesting each headline is, 0 to 10.
pub(super) async fn rate_with_model(
    backend: &crate::backend::Backend,
    model: &str,
    items: &[(f64, Item)],
    topics: &[String],
    liked: &[String],
    disliked: &[String],
) -> Result<Vec<(usize, f64)>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let list: Vec<String> = items
        .iter()
        .take(40)
        .enumerate()
        .map(|(n, (_, i))| format!("{n}. {}", i.title))
        .collect();
    let prompt = format!(
        "Rate how interesting each headline is for this person, 0 (not at all) to 10 (must read).\n\nTheir interests: {}\nThey liked news like: {}\nThey were not interested in: {}\n\nHeadlines:\n{}\n\nReply with JSON only: {{\"scores\": [[number, score], ...]}}",
        if topics.is_empty() { "not given".to_string() } else { topics.join(", ") },
        if liked.is_empty() { "nothing yet".to_string() } else { liked.join("; ") },
        if disliked.is_empty() { "nothing yet".to_string() } else { disliked.join("; ") },
        list.join("\n")
    );
    let reply = backend
        .chat(
            model,
            &[
                crate::chat::ChatMessage::system(
                    "You rank news headlines. Reply with JSON only.".to_string(),
                ),
                crate::chat::ChatMessage::user(prompt),
            ],
            &[],
            &crate::chat::ChatOptions {
                num_ctx: Some(8192),
                temperature: Some(0.1),
                ..Default::default()
            },
            |_| {},
        )
        .await?;
    let v = json_in(&reply.content)?;
    let mut out = Vec::new();
    for pair in v
        .get("scores")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(n), Some(s)) = (
            pair.get(0).and_then(Value::as_u64),
            pair.get(1).and_then(Value::as_f64),
        ) else {
            continue;
        };
        out.push((n as usize, (s / 10.0).clamp(0.0, 1.0)));
    }
    Ok(out)
}

/// The JSON object in a model's reply, even with words or a code fence
/// around it.
pub fn json_in(text: &str) -> Result<Value> {
    let start = text.find('{').context("the model's reply had no JSON")?;
    let end = text.rfind('}').context("the model's reply had no JSON")?;
    if end < start {
        bail!("the model's reply had no JSON");
    }
    serde_json::from_str(&text[start..=end]).context("the model's reply was not valid JSON")
}

/// Topics a local model picks from your memory, for news. The facts stay on
/// this PC; only these words may reach a search.
pub async fn topics_from_memory(
    backend: &crate::backend::Backend,
    model: &str,
    facts: &[String],
) -> Result<Vec<String>> {
    if facts.is_empty() {
        return Ok(Vec::new());
    }
    let prompt = format!(
        "From these notes about a person, list up to 8 short, general news topics they would want to hear about (2 to 4 words each, such as \"local LLMs\" or \"Rust language\"). Never include names, places, addresses or anything private.\n\nNotes:\n{}\n\nReply with JSON only: {{\"topics\": [\"...\"]}}",
        facts.iter().take(80).map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")
    );
    let reply = backend
        .chat(
            model,
            &[
                crate::chat::ChatMessage::system(
                    "You pick news topics. Reply with JSON only.".to_string(),
                ),
                crate::chat::ChatMessage::user(prompt),
            ],
            &[],
            &crate::chat::ChatOptions {
                num_ctx: Some(8192),
                temperature: Some(0.2),
                ..Default::default()
            },
            |_| {},
        )
        .await?;
    let v = json_in(&reply.content)?;
    Ok(v.get("topics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|t| t.trim().chars().take(40).collect::<String>())
        .filter(|t| !t.is_empty() && t.split_whitespace().count() <= 5)
        .take(8)
        .collect())
}
