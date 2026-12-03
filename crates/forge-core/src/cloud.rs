//! Paid cloud models: what they cost, the spend caps, and handing a task
//! that keeps failing on this PC to a stronger model in the cloud.
//!
//! Every turn on a backend marked `cloud = true` is priced and recorded.
//! No cloud run starts, and a running one stops, once this month's spend or
//! the task's own spend reaches its cap. A model with no known price is
//! never used, since its cost could not be capped.

use anyhow::{bail, Result};
use chrono::{DateTime, Datelike, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::chat::ChatStats;
use crate::store::{Store, Task};

/// `[cloud]` in `forge.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CloudConfig {
    /// The cloud backend tasks are handed to. Unset: never escalate.
    pub backend: Option<String>,
    /// The model there. Defaults to `claude-opus-5-5` on a Claude backend.
    pub model: Option<String>,
    /// Hand a task to the cloud after this many hand-backs on this PC.
    /// 0 turns automatic escalation off; `forge escalate` still works.
    pub escalate_after_handbacks: i64,
    /// Most spent on cloud models in a calendar month, in US dollars.
    pub monthly_usd: f64,
    /// Most one task may spend.
    pub task_usd: f64,
    /// Prices for models not in Forge's own list, per million tokens.
    pub prices: Vec<Price>,
}

impl Default for CloudConfig {
    fn default() -> Self {
        Self {
            backend: None,
            model: None,
            escalate_after_handbacks: 2,
            monthly_usd: 20.0,
            task_usd: 2.0,
            prices: Vec::new(),
        }
    }
}

/// What a model costs per million tokens, in US dollars.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub model: String,
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
}

/// Claude's list prices (Anthropic's API, standard speed).
const KNOWN: &[(&str, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 40.0),
    ("claude-fable-5-1", 10.0, 50.0),
    ("claude-fable-5", 10.0, 50.0),
    ("claude-opus-5-5", 4.0, 20.0),
    ("claude-opus-5", 5.0, 25.0),
    ("claude-opus-4-8", 5.0, 25.0),
    ("claude-opus-4-7", 5.0, 25.0),
    ("claude-opus-4-6", 5.0, 25.0),
    ("claude-sonnet-5-5", 2.0, 10.0),
    ("claude-sonnet-5", 2.0, 10.0),
    ("claude-sonnet-4-6", 3.0, 15.0),
    ("claude-haiku-5-5", 0.10, 0.50),
    ("claude-haiku-4-5", 1.0, 5.0),
    // Gemini's paid-tier list prices (text, prompts up to 200k tokens),
    // checked 30 November 2026.
    ("gemini-4-argon", 4.0, 20.0),
    ("gemini-3.5-flash", 1.50, 9.0),
    ("gemini-3.1-pro-preview", 2.0, 12.0),
    ("gemini-3.1-flash-lite", 0.25, 1.50),
    ("gemini-3-flash-preview", 0.50, 3.0),
];

pub const DEFAULT_CLAUDE_MODEL: &str = "claude-opus-5-5";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash";

/// True for a backend on Google's Gemini API.
pub fn is_gemini(b: &crate::backend::BackendConfig) -> bool {
    b.url.contains("generativelanguage.googleapis.com")
}

/// The model to use on a cloud backend when none is named.
pub fn default_model_for(b: &crate::backend::BackendConfig) -> Option<&'static str> {
    if b.kind == crate::backend::BackendKind::Anthropic {
        Some(DEFAULT_CLAUDE_MODEL)
    } else if is_gemini(b) {
        Some(DEFAULT_GEMINI_MODEL)
    } else {
        None
    }
}

impl CloudConfig {
    /// The price of `model`: yours from `[cloud] prices` first, then Forge's list.
    pub fn price(&self, model: &str) -> Option<Price> {
        if let Some(p) = self.prices.iter().find(|p| p.model == model) {
            return Some(p.clone());
        }
        KNOWN
            .iter()
            .find(|(m, _, _)| *m == model)
            .map(|(m, i, o)| Price {
                model: m.to_string(),
                input_per_mtok: *i,
                output_per_mtok: *o,
            })
    }

    /// What one turn cost, or an error if the model's price is unknown.
    pub fn cost(&self, model: &str, stats: &ChatStats) -> Result<f64> {
        let Some(p) = self.price(model) else {
            bail!(
                "Forge does not know what {model} costs, so it cannot keep to the spend cap; add it under [cloud] prices"
            );
        };
        Ok((stats.prompt_tokens as f64 * p.input_per_mtok
            + stats.completion_tokens as f64 * p.output_per_mtok)
            / 1_000_000.0)
    }
}

/// The start of this calendar month (UTC).
pub fn month_start(now: DateTime<Utc>) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .single()
        .unwrap_or(now)
}

/// May this task spend more on cloud models? `Err` says why not.
pub fn may_spend(
    store: &Store,
    cfg: &CloudConfig,
    task_id: i64,
    model: &str,
) -> Result<(), String> {
    if cfg.price(model).is_none() {
        return Err(format!(
            "Forge does not know what {model} costs, so it will not use it; add it under [cloud] prices"
        ));
    }
    let month = store
        .spend_since(month_start(Utc::now()))
        .map_err(|e| format!("{e:#}"))?;
    if month >= cfg.monthly_usd {
        return Err(format!(
            "this month's cloud spend (${month:.2}) has reached the cap of ${:.2} ([cloud] monthly_usd)",
            cfg.monthly_usd
        ));
    }
    let task = store
        .spend_for_task(task_id)
        .map_err(|e| format!("{e:#}"))?;
    if task >= cfg.task_usd {
        return Err(format!(
            "this task has spent ${task:.2} on cloud models, its cap of ${:.2} ([cloud] task_usd)",
            cfg.task_usd
        ));
    }
    Ok(())
}

/// Where to send a task that keeps being handed back: the cloud backend
/// and model, if escalation is set up, the task is not already there and
/// the caps allow it.
pub fn escalation(
    cfg: &crate::backend::ForgeConfig,
    store: &Store,
    task: &Task,
) -> Result<(String, String), String> {
    escalation_to(cfg, store, task, None)
}

/// Like [`escalation`], to a cloud backend you pick (`to`), e.g. Gemini
/// instead of Claude. The `[cloud] model` applies only to `[cloud] backend`;
/// another backend uses its own default model.
pub fn escalation_to(
    cfg: &crate::backend::ForgeConfig,
    store: &Store,
    task: &Task,
    to: Option<&str>,
) -> Result<(String, String), String> {
    let cloud = &cfg.cloud;
    if crate::variety::lock_for(store, task).is_ok_and(|l| l.local_only) {
        return Err(
            "its epic is set to local models only; change that on the epic's Setup card to allow the cloud"
                .into(),
        );
    }
    let Some(name) = to.or(cloud.backend.as_deref()) else {
        return Err("no cloud backend is set under [cloud] backend".into());
    };
    let is_main = cloud.backend.as_deref() == Some(name);
    let Some(b) = cfg.find(name) else {
        return Err(format!(
            "[cloud] backend '{name}' is not one of the backends"
        ));
    };
    if !b.cloud {
        return Err(format!("backend '{name}' is not marked cloud = true"));
    }
    if task.backend.as_deref() == Some(name) {
        return Err("the task is already on the cloud backend".into());
    }
    let model = match (
        cloud.model.as_ref().filter(|_| is_main),
        default_model_for(b),
    ) {
        (Some(m), _) => m.clone(),
        (None, Some(m)) => m.to_string(),
        (None, None) => return Err("set the cloud model under [cloud] model".into()),
    };
    may_spend(store, cloud, task.id, &model)?;
    Ok((name.to_string(), model))
}

/// Cloud spend for the window and the morning report.
#[derive(Debug, Clone, Serialize)]
pub struct SpendSummary {
    pub today_usd: f64,
    pub month_usd: f64,
    pub monthly_cap_usd: f64,
    pub task_cap_usd: f64,
}

pub fn summary(store: &Store, cfg: &CloudConfig) -> Result<SpendSummary> {
    let now = Utc::now();
    let today = Utc
        .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
        .single()
        .unwrap_or(now);
    Ok(SpendSummary {
        today_usd: store.spend_since(today)?,
        month_usd: store.spend_since(month_start(now))?,
        monthly_cap_usd: cfg.monthly_usd,
        task_cap_usd: cfg.task_usd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewTask;

    #[test]
    fn turns_are_priced_and_unknown_models_refused() {
        let cfg = CloudConfig::default();
        let stats = ChatStats {
            prompt_tokens: 1_000_000,
            completion_tokens: 100_000,
            ..Default::default()
        };
        assert!((cfg.cost("claude-opus-5-5", &stats).unwrap() - 6.0).abs() < 1e-9);
        assert!(cfg.cost("mystery-model", &stats).is_err());
        let mut mine = cfg.clone();
        mine.prices.push(Price {
            model: "gemini-x".into(),
            input_per_mtok: 1.0,
            output_per_mtok: 2.0,
        });
        assert!((mine.cost("gemini-x", &stats).unwrap() - 1.2).abs() < 1e-9);
    }

    #[test]
    fn spending_stops_at_the_caps() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();
        let cfg = CloudConfig {
            monthly_usd: 5.0,
            task_usd: 1.0,
            ..Default::default()
        };
        assert!(may_spend(&store, &cfg, t.id, "claude-opus-5-5").is_ok());
        store
            .add_spend(Some(t.id), None, "claude", "claude-opus-5-5", 100, 10, 1.5)
            .unwrap();
        let e = may_spend(&store, &cfg, t.id, "claude-opus-5-5").unwrap_err();
        assert!(e.contains("task_usd"), "{e}");
        store
            .add_spend(None, None, "claude", "claude-opus-5-5", 100, 10, 4.0)
            .unwrap();
        let other = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "u".into(),
                ..Default::default()
            })
            .unwrap();
        let e = may_spend(&store, &cfg, other.id, "claude-opus-5-5").unwrap_err();
        assert!(e.contains("monthly_usd"), "{e}");
        assert!((summary(&store, &cfg).unwrap().month_usd - 5.5).abs() < 1e-9);
    }

    #[test]
    fn escalation_needs_a_cloud_backend() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();
        let none = crate::backend::ForgeConfig::parse("").unwrap();
        assert!(escalation(&none, &store, &t).is_err());
        let cfg = crate::backend::ForgeConfig::parse(
            "[[backends]]\nname='local'\nkind='ollama'\nurl='http://127.0.0.1:11434'\n\
             [[backends]]\nname='claude'\nkind='anthropic'\ncloud=true\napi_key='secret:anthropic'\n\
             [[backends]]\nname='gemini'\nkind='openai'\ncloud=true\napi_key='secret:gemini'\n\
             url='https://generativelanguage.googleapis.com/v1beta/openai'\n\
             [cloud]\nbackend='claude'\nmodel='claude-sonnet-5-5'\n",
        )
        .unwrap();
        assert_eq!(
            escalation(&cfg, &store, &t).unwrap(),
            ("claude".to_string(), "claude-sonnet-5-5".to_string())
        );
        // Gemini instead: its own default model, which Forge has a price for.
        assert_eq!(
            escalation_to(&cfg, &store, &t, Some("gemini")).unwrap(),
            ("gemini".to_string(), DEFAULT_GEMINI_MODEL.to_string())
        );
        assert!(cfg.cloud.price(DEFAULT_GEMINI_MODEL).is_some());
        assert!(escalation_to(&cfg, &store, &t, Some("local")).is_err());
    }
}
