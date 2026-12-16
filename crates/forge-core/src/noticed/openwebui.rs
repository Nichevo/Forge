//! Open WebUI's built-in "authoring" tools, checked for Forge noticed.
//!
//! Open WebUI gives each model built-in tools that are on unless a model's
//! saved settings say otherwise (`meta.builtinTools[<group>]`; a missing
//! key means on). Two groups let a model in a chat change the server
//! itself: `tools` (create_tool: a saved tool runs its Python on the
//! server) and `models` (manage_model: change any model, these switches
//! too). Two more are worth knowing about: `skills` and `notes`.
//!
//! The check reads the models with an Open WebUI key (an admin's, saved
//! as the secret `openwebui`). Turn off writes `false` for each group a
//! model has not set, after saving a copy of every model's settings; it
//! never turns one on and never changes a switch you set yourself. Undo
//! turns back on what it turned off.
//!
//! The idea and the reading of Open WebUI's model rows follow Linda, an
//! Open WebUI app for Mac and iPhone (MIT licence).

use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{Candidate, Checked, Evidence};

/// The secret that holds an Open WebUI key.
pub const SECRET: &str = "openwebui";
/// Where Open WebUI usually listens on this PC.
pub const DEFAULT_URL: &str = "http://localhost:3000";
/// What Turn off changed, for Undo.
pub const UNDO_SETTING: &str = "openwebui_authoring_undo";
pub const KIND: &str = "openwebui-authoring";
pub const KEY: &str = "openwebui:authoring";

/// Each group: its key, the tools in it, what they let a model do, and
/// whether it is risky (changes the server) or one to watch.
pub const GROUPS: [(&str, &str, &str, bool); 4] = [
    (
        "tools",
        "create_tool",
        "save a new tool, which runs Python on the Open WebUI server",
        true,
    ),
    (
        "models",
        "manage_model",
        "change any model's settings, these switches too",
        true,
    ),
    (
        "skills",
        "create_skill",
        "write skills that later chats pick up",
        false,
    ),
    (
        "notes",
        "manage_note",
        "read and write your Notes on its own",
        false,
    ),
];

/// One model and the groups it leaves on because it never set them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelSwitches {
    pub id: String,
    pub name: String,
    /// Groups on by default (not set), in `GROUPS` order.
    pub on: Vec<String>,
    /// Groups you set on yourself; left alone.
    #[serde(default)]
    pub set_on: Vec<String>,
}

fn base(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    if u.is_empty() {
        DEFAULT_URL.into()
    } else {
        u.to_string()
    }
}

async fn get(http: &reqwest::Client, url: &str, key: &str) -> Result<Value> {
    let resp = http
        .get(url)
        .bearer_auth(key)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .with_context(|| format!("could not reach Open WebUI at {url}"))?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        bail!("Open WebUI refused the key (HTTP {status}); it needs an admin's API key, saved with forge secrets set {SECRET}");
    }
    if !status.is_success() {
        bail!("Open WebUI answered HTTP {status} for {url}");
    }
    resp.json()
        .await
        .context("Open WebUI's answer was not JSON")
}

async fn post(http: &reqwest::Client, url: &str, key: &str, body: &Value) -> Result<()> {
    let resp = http
        .post(url)
        .bearer_auth(key)
        .json(body)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .with_context(|| format!("could not reach Open WebUI at {url}"))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        bail!(
            "Open WebUI answered HTTP {status}: {}",
            crate::tools::truncate_middle(text.trim(), 300)
        );
    }
    Ok(())
}

/// A list from an answer that is either a list or holds one.
fn list_of(v: &Value) -> Vec<Value> {
    if let Some(a) = v.as_array() {
        return a.clone();
    }
    for k in ["data", "items", "models"] {
        if let Some(a) = v.get(k).and_then(Value::as_array) {
            return a.clone();
        }
    }
    Vec::new()
}

/// The models you can chat with (`/api/models`) and their saved rows
/// (`/api/v1/models/all`).
async fn models_and_rows(
    http: &reqwest::Client,
    url: &str,
    key: &str,
) -> Result<(Vec<(String, String)>, Vec<Value>)> {
    let b = base(url);
    let models: Vec<(String, String)> = list_of(&get(http, &format!("{b}/api/models"), key).await?)
        .iter()
        .filter_map(|m| {
            let id = m.get("id")?.as_str()?.to_string();
            // Arena and pipe helpers are not chat models with switches.
            if m.get("arena").and_then(Value::as_bool) == Some(true) {
                return None;
            }
            let name = m
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            Some((id, name))
        })
        .collect();
    let rows = list_of(&get(http, &format!("{b}/api/v1/models/all"), key).await?);
    Ok((models, rows))
}

/// Which groups each model leaves on by default, from its saved row.
pub fn switches(models: &[(String, String)], rows: &[Value]) -> Vec<ModelSwitches> {
    models
        .iter()
        .map(|(id, name)| {
            let row = rows
                .iter()
                .find(|r| r.get("id").and_then(Value::as_str) == Some(id));
            let flags = row.and_then(|r| r.pointer("/meta/builtinTools"));
            let mut on = Vec::new();
            let mut set_on = Vec::new();
            for (g, ..) in GROUPS {
                match flags.and_then(|f| f.get(g)).and_then(Value::as_bool) {
                    None => on.push(g.to_string()),
                    Some(true) => set_on.push(g.to_string()),
                    Some(false) => {}
                }
            }
            ModelSwitches {
                id: id.clone(),
                name: name.clone(),
                on,
                set_on,
            }
        })
        .collect()
}

/// Read every model's switches.
pub async fn read(http: &reqwest::Client, url: &str, key: &str) -> Result<Vec<ModelSwitches>> {
    let (models, rows) = models_and_rows(http, url, key).await?;
    Ok(switches(&models, &rows))
}

fn risky(g: &str) -> bool {
    GROUPS.iter().any(|(k, .., r)| *k == g && *r)
}

/// The finding, when some model leaves a risky group on by default.
pub fn candidate(list: &[ModelSwitches], url: &str) -> (Vec<Candidate>, Checked) {
    let mut checked = Checked::new("openwebui");
    checked.looked_at.push(format!(
        "{} models' built-in tools at {}",
        list.len(),
        base(url)
    ));
    let open: Vec<&ModelSwitches> = list
        .iter()
        .filter(|m| m.on.iter().any(|g| risky(g)))
        .collect();
    if open.is_empty() {
        return (Vec::new(), checked);
    }
    let mut evidence: Vec<Evidence> = GROUPS
        .iter()
        .filter_map(|(g, tool, what, risky)| {
            let n = list.iter().filter(|m| m.on.iter().any(|x| x == g)).count();
            (n > 0).then(|| {
                Evidence::new(format!(
                    "{tool}: {what}. {} on {n} model{}",
                    if *risky { "Risky," } else { "Worth knowing," },
                    if n == 1 { "" } else { "s" }
                ))
            })
        })
        .collect();
    let names: Vec<&str> = open.iter().map(|m| m.name.as_str()).collect();
    evidence.push(Evidence::new(format!(
        "On for: {}",
        crate::tools::truncate_middle(&names.join(", "), 300)
    )));
    let n = open.len();
    (
        vec![Candidate {
            key: KEY.into(),
            source: "openwebui".into(),
            kind: KIND.into(),
            title: format!(
                "Open WebUI lets {n} of your model{} write and run their own tools",
                if n == 1 { "" } else { "s" }
            ),
            detail: "Open WebUI's built-in authoring tools are on, as they are by default. With them a model in a chat can save a tool that runs Python on the Open WebUI server, or change any model's settings.".into(),
            fix: String::new(),
            project: None,
            link: None,
            estimate: String::new(),
            weight: 0.8,
            evidence,
            outcome: "Turn off saves a copy of each model's settings, then turns these four off on every model that hasn't set them. It never turns one on and leaves switches you set alone. Undo puts back what it changed.".into(),
        }],
        checked,
    )
}

/// One model's change: which groups were turned off.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Changed {
    pub id: String,
    pub groups: Vec<String>,
}

/// The body that sets `values` on a model, keeping the rest of its row,
/// or a new override row for a model that has none.
pub fn update_body(
    id: &str,
    name: &str,
    row: Option<&Value>,
    values: &[(String, bool)],
) -> (bool, Value) {
    let Some(row) = row else {
        let mut builtin = serde_json::Map::new();
        for (g, on) in values {
            builtin.insert(g.clone(), json!(on));
        }
        return (
            false,
            json!({
                "id": id, "base_model_id": id, "name": name,
                "meta": {"builtinTools": builtin}, "params": {},
                "commit_message": "Forge: built-in tool switches",
            }),
        );
    };
    let mut meta = row.get("meta").cloned().unwrap_or_else(|| json!({}));
    if !meta.is_object() {
        meta = json!({});
    }
    let mut builtin = meta
        .get("builtinTools")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (g, on) in values {
        builtin.insert(g.clone(), json!(on));
    }
    meta["builtinTools"] = Value::Object(builtin);
    // Fields the server keeps by itself when they are left out.
    if let Some(m) = meta.as_object_mut() {
        for k in [
            "profile_image_url",
            "background_image_url",
            "voice_avatar",
            "chat_variables_schema",
        ] {
            m.remove(k);
        }
    }
    let mut params = row.get("params").cloned().unwrap_or_else(|| json!({}));
    if let Some(p) = params.as_object_mut() {
        p.remove("model_controls");
    } else {
        params = json!({});
    }
    (
        true,
        json!({
            "id": id,
            "name": row.get("name").cloned().unwrap_or(json!(name)),
            "base_model_id": row.get("base_model_id").cloned().unwrap_or(Value::Null),
            "meta": meta, "params": params,
            "commit_message": "Forge: built-in tool switches",
        }),
    )
}

async fn set(
    http: &reqwest::Client,
    url: &str,
    key: &str,
    id: &str,
    name: &str,
    row: Option<&Value>,
    values: &[(String, bool)],
) -> Result<()> {
    let b = base(url);
    let (update, body) = update_body(id, name, row, values);
    let path = if update {
        "/api/v1/models/model/update"
    } else {
        "/api/v1/models/create"
    };
    post(http, &format!("{b}{path}"), key, &body).await
}

/// Turn off every group a model has not set, after saving a copy of all
/// the model rows under `<data>/openwebui/`.
pub async fn turn_off(
    http: &reqwest::Client,
    url: &str,
    key: &str,
    data_dir: &Path,
) -> Result<Vec<Changed>> {
    let (models, rows) = models_and_rows(http, url, key).await?;
    let dir = data_dir.join("openwebui");
    std::fs::create_dir_all(&dir)?;
    let copy = dir.join(format!(
        "model-rows-{}.json",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    ));
    std::fs::write(&copy, serde_json::to_vec_pretty(&rows)?)
        .with_context(|| format!("saving a copy of the model settings to {}", copy.display()))?;
    let mut changed = Vec::new();
    for m in switches(&models, &rows) {
        if m.on.is_empty() {
            continue;
        }
        let row = rows
            .iter()
            .find(|r| r.get("id").and_then(Value::as_str) == Some(m.id.as_str()));
        let values: Vec<(String, bool)> = m.on.iter().map(|g| (g.clone(), false)).collect();
        set(http, url, key, &m.id, &m.name, row, &values)
            .await
            .with_context(|| format!("turning off {} on {}", m.on.join(", "), m.name))?;
        changed.push(Changed {
            id: m.id,
            groups: m.on,
        });
    }
    Ok(changed)
}

/// Turn back on what Turn off turned off.
pub async fn undo(
    http: &reqwest::Client,
    url: &str,
    key: &str,
    changed: &[Changed],
) -> Result<usize> {
    let (models, rows) = models_and_rows(http, url, key).await?;
    let mut n = 0;
    for c in changed {
        let name = models
            .iter()
            .find(|(id, _)| id == &c.id)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| c.id.clone());
        let row = rows
            .iter()
            .find(|r| r.get("id").and_then(Value::as_str) == Some(c.id.as_str()));
        let values: Vec<(String, bool)> = c.groups.iter().map(|g| (g.clone(), true)).collect();
        set(http, url, key, &c.id, &name, row, &values).await?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> Vec<(String, String)> {
        vec![
            ("qwen".into(), "Qwen".into()),
            ("gemma".into(), "Gemma".into()),
            ("llama".into(), "Llama".into()),
        ]
    }

    #[test]
    fn a_missing_switch_is_on_and_one_you_set_is_left_alone() {
        let rows = vec![
            json!({"id": "gemma", "meta": {"builtinTools": {"tools": false, "models": false, "skills": false, "notes": false}}}),
            json!({"id": "llama", "meta": {"builtinTools": {"tools": true}}}),
        ];
        let s = switches(&models(), &rows);
        assert_eq!(s[0].on, vec!["tools", "models", "skills", "notes"]);
        assert!(s[1].on.is_empty());
        assert_eq!(s[2].on, vec!["models", "skills", "notes"]);
        assert_eq!(s[2].set_on, vec!["tools"]);
        let (found, checked) = candidate(&s, "");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, KIND);
        assert!(found[0].title.contains("2 of your models"));
        assert!(checked.looked_at[0].contains("http://localhost:3000"));
        // All off: nothing to show.
        let none = switches(&models()[1..2], &rows);
        assert!(candidate(&none, "").0.is_empty());
    }

    #[test]
    fn an_update_keeps_the_row_and_drops_what_the_server_keeps() {
        let row = json!({"id": "qwen", "name": "Qwen", "base_model_id": "qwen3",
            "meta": {"description": "d", "profile_image_url": "x", "builtinTools": {"notes": true}},
            "params": {"system": "s", "model_controls": {}}});
        let (update, body) = update_body("qwen", "Qwen", Some(&row), &[("tools".into(), false)]);
        assert!(update);
        assert_eq!(
            body["meta"]["builtinTools"],
            json!({"notes": true, "tools": false})
        );
        assert_eq!(body["meta"]["description"], "d");
        assert!(body["meta"].get("profile_image_url").is_none());
        assert_eq!(body["params"], json!({"system": "s"}));
        assert_eq!(body["base_model_id"], "qwen3");
        let (update, body) = update_body("llama", "Llama", None, &[("tools".into(), false)]);
        assert!(!update);
        assert_eq!(body["base_model_id"], "llama");
        assert_eq!(body["meta"]["builtinTools"]["tools"], false);
    }

    #[test]
    fn answers_as_a_list_or_inside_one_are_read() {
        assert_eq!(list_of(&json!([1, 2])).len(), 2);
        assert_eq!(list_of(&json!({"data": [1]})).len(), 1);
        assert!(list_of(&json!({"x": 1})).is_empty());
    }
}
