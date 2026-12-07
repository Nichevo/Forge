//! Specialists: models other models call for one thing they are good at
//! (see `modelcards`). A task calls them with `use_specialist`:
//!
//! - `general`: a question answered by that model.
//! - `vision`: a picture in the task's folder, looked at by that model.
//! - `browser`: a web page and a goal. The specialist looks at screenshots
//!   and says where to click and what to type, like a person (MolmoWeb
//!   works this way); Forge does it in its own browser and shows it the
//!   next screenshot, until it says it is done or runs out of steps.
//!
//! A browser specialist stays on the site it was given: a `visit_url` to
//! another site stops the run, so the task can ask again (and be checked
//! again) for that address.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

use crate::backend::{Backend, BackendKind};
use crate::browser::{Visual, VISUAL_H, VISUAL_W};
use crate::chat::{ChatMessage, ChatOptions};

/// Steps a browser specialist takes by default, and at most.
pub const BROWSER_STEPS: u32 = 15;
pub const MAX_BROWSER_STEPS: u32 = 30;
/// Longest wait for one answer.
const ANSWER: Duration = Duration::from_secs(240);

/// A specialist ready to call.
#[derive(Clone)]
pub struct Helper {
    pub kind: String,
    pub model: String,
    pub backend: Arc<Backend>,
}

/// The specialists a task can call: every model in the Specialist group
/// on a backend Forge can reach, except the task's own model.
pub fn helpers(
    store: &crate::store::Store,
    cfg: &crate::backend::ForgeConfig,
    secrets: &crate::secrets::Secrets,
    own_model: &str,
) -> Vec<Helper> {
    let Ok(list) = crate::modelcards::specialists(store) else {
        return Vec::new();
    };
    let installed = store.list_models(None).unwrap_or_default();
    let mut out: Vec<Helper> = Vec::new();
    for s in list {
        if s.model == own_model || out.iter().any(|h| h.kind == s.kind) {
            continue;
        }
        let Some(rec) = installed.iter().find(|m| m.name == s.model) else {
            continue;
        };
        let Some(bc) = cfg.find(&rec.backend) else {
            continue;
        };
        if let Ok(b) = Backend::connect_with(bc, Some(secrets)) {
            out.push(Helper {
                kind: s.kind,
                model: s.model,
                backend: Arc::new(b),
            });
        }
    }
    out
}

fn is_molmoweb(model: &str) -> bool {
    model.to_ascii_lowercase().contains("molmoweb")
}

/// How a specialist is asked: thinking off on vLLM and SGLang servers
/// (MolmoWeb needs it off; Ollama refuses it for models that can't think).
fn options(h: &Helper) -> ChatOptions {
    let molmo = is_molmoweb(&h.model);
    ChatOptions {
        num_ctx: Some(16_384),
        temperature: Some(if molmo { 0.7 } else { 0.2 }),
        top_p: molmo.then_some(0.8),
        think: (h.backend.config().kind == BackendKind::OpenAi).then_some(false),
        reuse_window: true,
        ..Default::default()
    }
}

async fn ask(h: &Helper, messages: Vec<ChatMessage>) -> Result<String> {
    let reply = tokio::time::timeout(
        ANSWER,
        h.backend
            .chat(&h.model, &messages, &[], &options(h), |_| {}),
    )
    .await
    .map_err(|_| anyhow!("the specialist {} took more than 4 minutes", h.model))?
    .with_context(|| format!("asking the specialist {}", h.model))?;
    Ok(crate::variety::strip_thinking(&reply.content)
        .trim()
        .to_string())
}

/// A question for a general specialist.
pub async fn ask_general(h: &Helper, question: &str) -> Result<String> {
    ask(h, vec![ChatMessage::user(question)]).await
}

/// A picture for a vision specialist.
pub async fn ask_picture(h: &Helper, picture: &Path, question: &str) -> Result<String> {
    if !picture.is_file() {
        bail!("{} does not exist", picture.display());
    }
    let q = if question.trim().is_empty() {
        "Describe this picture: what it shows, its layout and any text in it word for word."
    } else {
        question
    };
    let mut msg = ChatMessage::user(q);
    msg.images = vec![picture.to_string_lossy().into_owned()];
    ask(h, vec![msg]).await
}

/// One thing the browser specialist wants done.
#[derive(Debug, Clone, PartialEq)]
pub enum Move {
    Click {
        x: f64,
        y: f64,
        button: String,
        count: u32,
    },
    Keys(Vec<String>),
    Type(String),
    Scroll(f64),
    Visit(String),
    Back,
    Wait,
    Done(String),
}

impl Move {
    fn describe(&self) -> String {
        match self {
            Move::Click {
                x,
                y,
                button,
                count,
            } => {
                let what = match (button.as_str(), count) {
                    ("right", _) => "right-click",
                    (_, 2) => "double-click",
                    (_, 3) => "triple-click",
                    _ => "click",
                };
                format!("{what} at ({x:.0}, {y:.0})")
            }
            Move::Keys(k) => format!("press {}", k.join("+")),
            Move::Type(t) => format!("type \"{}\"", crate::tools::truncate_middle(t, 80)),
            Move::Scroll(p) if *p >= 0.0 => format!("scroll up {p:.0}px"),
            Move::Scroll(p) => format!("scroll down {:.0}px", -p),
            Move::Visit(u) => format!("go to {u}"),
            Move::Back => "go back".into(),
            Move::Wait => "wait".into(),
            Move::Done(_) => "finish".into(),
        }
    }
}

/// The first JSON object in `text` that starts at `from`.
pub(crate) fn json_at(text: &str, from: usize) -> Option<Value> {
    let rest = &text[from..];
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for (i, c) in rest.char_indices() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, '\\') => esc = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&rest[..=i]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

/// Read the specialist's reply: a `<tool_call>` with a `computer_use`
/// action (MolmoWeb's way), or the bare action as JSON. Positions are on a
/// 0 to 1000 grid over the screenshot.
pub fn parse_move(reply: &str) -> Result<Move> {
    let start = reply
        .find("<tool_call>")
        .map(|i| i + "<tool_call>".len())
        .and_then(|i| reply[i..].find('{').map(|j| i + j))
        .or_else(|| reply.find('{'))
        .ok_or_else(|| anyhow!("no action in the reply"))?;
    let v = json_at(reply, start).ok_or_else(|| anyhow!("the action is not valid JSON"))?;
    let a = if v.get("arguments").is_some() {
        v["arguments"].clone()
    } else {
        v
    };
    let a = match a {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
        other => other,
    };
    let action = a["action"].as_str().unwrap_or("").to_ascii_lowercase();
    let point = || -> Result<(f64, f64)> {
        let c = a["coordinate"]
            .as_array()
            .or_else(|| a["coordinates"].as_array())
            .ok_or_else(|| anyhow!("{action} needs a coordinate"))?;
        let n = |i: usize| {
            c.get(i)
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 1000.0)
        };
        Ok((
            n(0) / 1000.0 * VISUAL_W as f64,
            n(1) / 1000.0 * VISUAL_H as f64,
        ))
    };
    let click = |button: &str, count: u32| -> Result<Move> {
        let (x, y) = point()?;
        Ok(Move::Click {
            x,
            y,
            button: button.into(),
            count,
        })
    };
    let text = |k: &str| a[k].as_str().unwrap_or("").to_string();
    Ok(match action.as_str() {
        "left_click" | "click" => click("left", 1)?,
        "right_click" => click("right", 1)?,
        "double_click" => click("left", 2)?,
        "triple_click" => click("left", 3)?,
        "type" | "type_text" => Move::Type(text("text")),
        "key" | "keypress" | "press" => Move::Keys(match &a["keys"] {
            Value::Array(k) => k
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            _ => text("key")
                .split('+')
                .chain(text("keys").split('+'))
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
        }),
        "scroll" => {
            let px = a["pixels"].as_f64().unwrap_or(0.0);
            let px = match a["direction"].as_str() {
                Some("down") => -px.abs().max(400.0),
                Some("up") => px.abs().max(400.0),
                _ if px == 0.0 => -400.0,
                _ => px,
            };
            Move::Scroll(px)
        }
        "visit_url" | "goto" | "navigate" => Move::Visit(text("url")),
        "history_back" | "back" => Move::Back,
        "wait" => Move::Wait,
        "terminate" | "answer" | "done" | "stop" => Move::Done(
            [text("answer"), text("text"), text("status")]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_default(),
        ),
        "" => bail!("the reply has no action"),
        other => bail!("unknown action {other}"),
    })
}

/// For specialists other than MolmoWeb: the same actions, explained.
const BROWSER_PROMPT: &str = "You operate a web browser by looking at screenshots. Each turn you get the goal, \
the page's address, the actions so far and a screenshot. Reply with your next action only, as \
<tool_call>{\"name\": \"computer_use\", \"arguments\": {...}}</tool_call>. Positions are on a 0 to 1000 grid \
over the screenshot, left to right and top to bottom. Actions: {\"action\": \"left_click\", \"coordinate\": [x, y]}, \
right_click, double_click and triple_click the same way; {\"action\": \"type\", \"text\": \"...\"} types where the \
focus is (click the field first); {\"action\": \"key\", \"keys\": [\"Enter\"]} (keys together, like [\"Control\", \"a\"]); \
{\"action\": \"scroll\", \"pixels\": -500} (negative goes down); {\"action\": \"visit_url\", \"url\": \"...\"}; \
{\"action\": \"history_back\"}; {\"action\": \"wait\"}; and when the goal is done or cannot be done, \
{\"action\": \"terminate\", \"answer\": \"what you found or did, or why it cannot be done\"}.";

/// What a browser specialist did.
#[derive(Debug, Clone, Default)]
pub struct BrowserRun {
    pub answer: Option<String>,
    pub log: Vec<String>,
    pub url: String,
    pub title: String,
    pub text: String,
    pub screenshot: Option<Vec<u8>>,
    /// It wanted to leave the site for this address.
    pub wants: Option<String>,
}

fn host(url: &str) -> Option<String> {
    reqwest::Url::parse(url).ok().and_then(|u| {
        u.host_str()
            .map(|h| h.trim_start_matches("www.").to_string())
    })
}

/// Let the browser specialist work towards `goal` on `url`.
pub async fn drive_browser(
    h: &Helper,
    browser: &Path,
    profile_dir: &Path,
    url: &str,
    goal: &str,
    steps: u32,
) -> Result<BrowserRun> {
    let shots = profile_dir.join("specialist-shots");
    std::fs::create_dir_all(&shots)?;
    let shot_file = shots.join("now.png");
    let mut page = Visual::open(browser, profile_dir, url).await?;
    let result = run_loop(h, &mut page, &shot_file, url, goal, steps).await;
    let mut run = match result {
        Ok(r) => r,
        Err(e) => {
            page.close().await;
            return Err(e);
        }
    };
    let (u, t) = page.place().await;
    run.url = u;
    run.title = t;
    run.text = page.text().await;
    run.screenshot = page.screenshot().await.ok();
    page.close().await;
    let _ = std::fs::remove_file(&shot_file);
    Ok(run)
}

async fn run_loop(
    h: &Helper,
    page: &mut Visual,
    shot_file: &Path,
    start: &str,
    goal: &str,
    steps: u32,
) -> Result<BrowserRun> {
    let site = host(start);
    let mut run = BrowserRun::default();
    let mut bad = 0;
    for _ in 0..steps.clamp(1, MAX_BROWSER_STEPS) {
        let (now, title) = page.place().await;
        std::fs::write(shot_file, page.screenshot().await?)?;
        let done_so_far = if run.log.is_empty() {
            "None yet".to_string()
        } else {
            run.log
                .iter()
                .enumerate()
                .map(|(i, l)| format!("{}. {l}", i + 1))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let mut user = ChatMessage::user(format!(
            "Goal: {goal}\nPage: {now} ({title})\nActions so far:\n{done_so_far}\n\nWhat is the next action?"
        ));
        user.images = vec![shot_file.to_string_lossy().into_owned()];
        let system = if is_molmoweb(&h.model) {
            "molmoweb"
        } else {
            BROWSER_PROMPT
        };
        let reply = ask(h, vec![ChatMessage::system(system), user]).await?;
        let mv = match parse_move(&reply) {
            Ok(m) => m,
            Err(e) => {
                bad += 1;
                run.log.push(format!("unclear reply ({e})"));
                if bad >= 3 {
                    bail!(
                        "the specialist {} did not give a usable action three times; its last reply: {}",
                        h.model,
                        crate::tools::truncate_middle(&reply, 400)
                    );
                }
                continue;
            }
        };
        let what = mv.describe();
        let outcome = match &mv {
            Move::Done(answer) => {
                run.answer = Some(answer.clone());
                run.log.push(what);
                return Ok(run);
            }
            Move::Visit(u) => {
                if host(u).is_none() || host(u) != site {
                    run.wants = Some(u.clone());
                    run.log.push(format!("{what}: stopped, it is another site"));
                    return Ok(run);
                }
                page.goto(u).await
            }
            Move::Click {
                x,
                y,
                button,
                count,
            } => page.click(*x, *y, button, *count).await,
            Move::Keys(k) => page.keys(k).await,
            Move::Type(t) => page.type_text(t).await,
            Move::Scroll(p) => page.scroll(*p).await,
            Move::Back => page.back().await,
            Move::Wait => {
                tokio::time::sleep(Duration::from_secs(2)).await;
                Ok(())
            }
        };
        run.log.push(match outcome {
            Ok(()) => what,
            Err(e) => format!("{what}: {e:#}"),
        });
    }
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_molmoweb_actions() {
        let m = parse_move(
            "I should open the menu.\n<tool_call>{\"name\": \"computer_use\", \"arguments\": {\"action\": \"left_click\", \"coordinate\": [500, 250]}}</tool_call>",
        )
        .unwrap();
        assert_eq!(
            m,
            Move::Click {
                x: 640.0,
                y: 200.0,
                button: "left".into(),
                count: 1
            }
        );
        assert_eq!(
            parse_move(r#"{"action":"type","text":"hello {world}"}"#).unwrap(),
            Move::Type("hello {world}".into())
        );
        assert_eq!(
            parse_move(r#"<tool_call>{"name":"computer_use","arguments":{"action":"key","keys":["Control","a"]}}</tool_call>"#).unwrap(),
            Move::Keys(vec!["Control".into(), "a".into()])
        );
        assert_eq!(
            parse_move(r#"{"action":"scroll","pixels":-300}"#).unwrap(),
            Move::Scroll(-300.0)
        );
        assert_eq!(
            parse_move(r#"{"action":"terminate","answer":"The price is $12"}"#).unwrap(),
            Move::Done("The price is $12".into())
        );
        assert!(parse_move("I am not sure").is_err());
        assert!(parse_move(r#"{"action":"fly"}"#).is_err());
    }

    #[test]
    fn hosts_compare_without_www() {
        assert_eq!(
            host("https://www.example.com/a"),
            host("https://example.com/b")
        );
        assert_ne!(host("https://example.com/"), host("https://other.org/"));
    }
}
