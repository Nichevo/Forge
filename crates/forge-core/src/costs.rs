//! What runs cost, so local models can be weighed against cloud ones.
//!
//! A run on this PC costs the electricity its GPU drew: the average power
//! sampled during the run, times the time the model spent working, times
//! your rate per kWh. A cloud run costs what its tokens were priced at.
//! Every run is also priced as if it had gone to the cloud models you
//! compare against, at their list prices, so you can see what running
//! locally saves.
//!
//! Only the GPU is counted: the rest of the PC draws power too, so the
//! local figure is a floor, not the whole bill.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::chat::ChatStats;
use crate::store::{Run, RunStatus, Store};

/// `[costs]` in `forge.toml`. The window's Settings page can change these;
/// what it saves wins over the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CostsConfig {
    /// What a kWh of electricity costs you, in `currency`.
    pub electricity_per_kwh: f64,
    /// Your currency's code, such as NZD.
    pub currency: String,
    /// How many of your currency one US dollar buys (cloud prices are in USD).
    pub per_usd: f64,
    /// Cloud models to price every run against.
    pub compare: Vec<String>,
    /// True when the currency and rates were guessed from your time zone
    /// because neither `forge.toml` nor Settings gives them.
    #[serde(skip_deserializing)]
    pub guessed: bool,
}

impl Default for CostsConfig {
    fn default() -> Self {
        Self {
            electricity_per_kwh: 0.30,
            currency: "USD".into(),
            per_usd: 1.0,
            compare: vec![
                "claude-opus-5-5".into(),
                "claude-sonnet-5-5".into(),
                "claude-haiku-5-5".into(),
                "gemini-3.5-flash".into(),
            ],
            guessed: false,
        }
    }
}

/// A rough starting point for places Forge knows: currency, how much of it
/// one US dollar buys, and a typical household price per kWh. Only used
/// until you set your own in Settings.
fn local_rates(zone: &str) -> Option<(&'static str, f64, f64)> {
    let euro = [
        "Europe/Paris",
        "Europe/Berlin",
        "Europe/Madrid",
        "Europe/Rome",
        "Europe/Amsterdam",
        "Europe/Brussels",
        "Europe/Vienna",
        "Europe/Dublin",
        "Europe/Lisbon",
        "Europe/Helsinki",
        "Europe/Athens",
        "Europe/Luxembourg",
    ];
    Some(match zone {
        "Pacific/Auckland" | "Pacific/Chatham" => ("NZD", 1.70, 0.33),
        z if z.starts_with("Australia/") => ("AUD", 1.53, 0.30),
        "Europe/London" => ("GBP", 0.79, 0.25),
        z if euro.contains(&z) => ("EUR", 0.92, 0.28),
        "America/Toronto" | "America/Vancouver" | "America/Edmonton" | "America/Winnipeg"
        | "America/Halifax" | "America/St_Johns" | "America/Regina" => ("CAD", 1.38, 0.17),
        _ => return None,
    })
}

impl CostsConfig {
    /// Left at the defaults, take your currency and a typical rate from your
    /// time zone, so costs are not shown in US dollars to someone in, say,
    /// New Zealand. Settings still win.
    pub fn guess_from_zone(&mut self, zone: chrono_tz::Tz) {
        let d = Self::default();
        let untouched = self.currency == d.currency
            && self.per_usd == d.per_usd
            && self.electricity_per_kwh == d.electricity_per_kwh;
        if !untouched {
            return;
        }
        if let Some((currency, per_usd, kwh)) = local_rates(zone.name()) {
            self.currency = currency.into();
            self.per_usd = per_usd;
            self.electricity_per_kwh = kwh;
            self.guessed = true;
        }
    }
}

/// The settings in use: the file's, with what the window saved on top.
pub fn effective(store: &Store, cfg: &CostsConfig) -> Result<CostsConfig> {
    let mut out = cfg.clone();
    if let Some(saved) = store.get_setting("costs")? {
        out.guessed = false;
        if let Some(v) = saved.get("electricity_per_kwh").and_then(|v| v.as_f64()) {
            out.electricity_per_kwh = v.max(0.0);
        }
        if let Some(v) = saved.get("currency").and_then(|v| v.as_str()) {
            if !v.trim().is_empty() {
                out.currency = v.trim().to_ascii_uppercase();
            }
        }
        if let Some(v) = saved.get("per_usd").and_then(|v| v.as_f64()) {
            if v > 0.0 {
                out.per_usd = v;
            }
        }
        if let Some(list) = saved.get("compare").and_then(|v| v.as_array()) {
            let list: Vec<String> = list
                .iter()
                .filter_map(|m| m.as_str())
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty())
                .take(8)
                .collect();
            if !list.is_empty() {
                out.compare = list;
            }
        }
    }
    Ok(out)
}

/// One run's tokens, time and cost.
#[derive(Debug, Clone, Serialize)]
pub struct RunCost {
    pub run_id: i64,
    pub task_id: i64,
    pub model: String,
    pub backend: Option<String>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Ran on a cloud model and was charged for.
    pub cloud: bool,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    /// Time the model spent reading and writing, in seconds.
    pub model_seconds: f64,
    pub tokens_per_second: Option<f64>,
    /// Average GPU power during the run, for runs on this PC.
    pub avg_power_w: Option<f64>,
    /// GPU energy for runs on this PC.
    pub energy_wh: Option<f64>,
    /// What it cost, in your currency: electricity, or the cloud bill.
    pub cost: Option<f64>,
    /// What the same tokens would cost on each compared cloud model.
    pub would_cost: BTreeMap<String, f64>,
}

/// One model's runs added up.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ModelCost {
    pub model: String,
    pub backend: Option<String>,
    pub cloud: bool,
    pub runs: usize,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub model_seconds: f64,
    pub energy_wh: f64,
    /// Runs whose energy was measured, out of `runs`.
    pub measured: usize,
    pub cost: f64,
    /// Cost per million tokens written, in your currency.
    pub cost_per_mtok: Option<f64>,
    pub tokens_per_second: Option<f64>,
    pub would_cost: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CostReport {
    pub since: DateTime<Utc>,
    pub settings: CostsConfig,
    pub models: Vec<ModelCost>,
    pub total: ModelCost,
    /// What the compared cloud models would have charged for everything,
    /// less what it did cost: what running locally saved.
    pub saved: BTreeMap<String, f64>,
    /// Compared models with no known price; they are left out.
    pub unpriced: Vec<String>,
    /// Each day in the period (in your time zone), oldest first, for charts.
    pub daily: Vec<DayCost>,
}

/// One day's runs added up.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DayCost {
    /// `YYYY-MM-DD` in your time zone.
    pub day: String,
    pub runs: usize,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub energy_wh: f64,
    pub cost: f64,
    pub would_cost: BTreeMap<String, f64>,
}

/// Add runs up by day, with a row for every day from `since` to today.
fn by_day(list: &[RunCost], since: DateTime<Utc>, zone: chrono_tz::Tz) -> Vec<DayCost> {
    let first = since.with_timezone(&zone).date_naive();
    let last = Utc::now().with_timezone(&zone).date_naive();
    let mut days: BTreeMap<chrono::NaiveDate, DayCost> = BTreeMap::new();
    let mut d = first;
    while d <= last {
        days.insert(
            d,
            DayCost {
                day: d.format("%Y-%m-%d").to_string(),
                ..Default::default()
            },
        );
        d = match d.succ_opt() {
            Some(n) => n,
            None => break,
        };
    }
    for r in list {
        let Some(at) = r.finished_at else { continue };
        let Some(day) = days.get_mut(&at.with_timezone(&zone).date_naive()) else {
            continue;
        };
        day.runs += 1;
        day.prompt_tokens += r.prompt_tokens;
        day.completion_tokens += r.completion_tokens;
        day.energy_wh += r.energy_wh.unwrap_or(0.0);
        day.cost += r.cost.unwrap_or(0.0);
        for (m, c) in &r.would_cost {
            *day.would_cost.entry(m.clone()).or_default() += c;
        }
    }
    days.into_values().collect()
}

/// Price `stats` on a cloud model, in your currency.
fn priced(
    cloud: &crate::cloud::CloudConfig,
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    per_usd: f64,
) -> Option<f64> {
    let stats = ChatStats {
        prompt_tokens,
        completion_tokens,
        ..Default::default()
    };
    cloud.cost(model, &stats).ok().map(|usd| usd * per_usd)
}

/// Every finished run since `since` (or for one task), with its cost.
pub fn runs(
    store: &Store,
    cfg: &crate::backend::ForgeConfig,
    since: DateTime<Utc>,
    task: Option<i64>,
) -> Result<Vec<RunCost>> {
    let list: Vec<Run> = store
        .list_runs(task)?
        .into_iter()
        .filter(|r| r.status != RunStatus::Running && !r.finished_at.is_none_or_before(since))
        .collect();
    priced_runs(store, cfg, list)
}

/// Every finished run of these tasks, with its cost.
pub fn runs_of_tasks(
    store: &Store,
    cfg: &crate::backend::ForgeConfig,
    tasks: &std::collections::BTreeSet<i64>,
) -> Result<Vec<RunCost>> {
    let list: Vec<Run> = store
        .list_runs(None)?
        .into_iter()
        .filter(|r| {
            r.status != RunStatus::Running && r.finished_at.is_some() && tasks.contains(&r.task_id)
        })
        .collect();
    priced_runs(store, cfg, list)
}

fn priced_runs(
    store: &Store,
    cfg: &crate::backend::ForgeConfig,
    list: Vec<Run>,
) -> Result<Vec<RunCost>> {
    let settings = effective(store, &cfg.costs)?;
    let ids: Vec<i64> = list.iter().map(|r| r.id).collect();
    let power = store.average_power_of(&ids)?;
    let spent = store.spend_of(&ids)?;
    let mut out = Vec::new();
    for r in list {
        let prompt_tokens = r.prompt_tokens.unwrap_or(0);
        let completion_tokens = r.completion_tokens.unwrap_or(0);
        let wall = r
            .finished_at
            .map(|f| (f - r.started_at).num_milliseconds().max(0) as f64 / 1000.0)
            .unwrap_or(0.0);
        // The model's own time where the backend reports it; else the run's.
        let model_seconds = r
            .total_ms
            .map(|ms| ms as f64 / 1000.0)
            .filter(|s| *s > 0.0)
            .unwrap_or(wall);
        let backend_cfg = r.backend.as_deref().and_then(|b| cfg.find(b));
        let cloud = backend_cfg.is_some_and(|b| b.cloud);
        let avg_power_w = power.get(&r.id).copied();
        let energy_wh = avg_power_w.map(|w| w * model_seconds / 3600.0);
        let cost = if cloud {
            spent.get(&r.id).map(|usd| usd * settings.per_usd)
        } else {
            energy_wh.map(|wh| wh / 1000.0 * settings.electricity_per_kwh)
        };
        let would_cost = settings
            .compare
            .iter()
            .filter_map(|m| {
                priced(
                    &cfg.cloud,
                    m,
                    prompt_tokens,
                    completion_tokens,
                    settings.per_usd,
                )
                .map(|c| (m.clone(), c))
            })
            .collect();
        out.push(RunCost {
            run_id: r.id,
            task_id: r.task_id,
            model: r.model,
            backend: r.backend,
            finished_at: r.finished_at,
            cloud,
            prompt_tokens,
            completion_tokens,
            model_seconds,
            tokens_per_second: r.tokens_per_second,
            avg_power_w,
            energy_wh,
            cost,
            would_cost,
        });
    }
    Ok(out)
}

trait BeforeSince {
    fn is_none_or_before(&self, since: DateTime<Utc>) -> bool;
}

impl BeforeSince for Option<DateTime<Utc>> {
    fn is_none_or_before(&self, since: DateTime<Utc>) -> bool {
        self.is_none_or(|t| t < since)
    }
}

fn add(into: &mut ModelCost, r: &RunCost) {
    into.runs += 1;
    into.prompt_tokens += r.prompt_tokens;
    into.completion_tokens += r.completion_tokens;
    into.model_seconds += r.model_seconds;
    if let Some(wh) = r.energy_wh {
        into.energy_wh += wh;
        into.measured += 1;
    }
    into.cost += r.cost.unwrap_or(0.0);
    for (m, c) in &r.would_cost {
        *into.would_cost.entry(m.clone()).or_insert(0.0) += c;
    }
}

fn finish(m: &mut ModelCost, speeds: &[(f64, f64)]) {
    m.cost_per_mtok =
        (m.completion_tokens > 0).then_some(m.cost / m.completion_tokens as f64 * 1_000_000.0);
    // Speed weighted by how many tokens each run wrote.
    let (tokens, weighted) = speeds
        .iter()
        .fold((0.0, 0.0), |(t, w), (n, s)| (t + n, w + n * s));
    m.tokens_per_second = (tokens > 0.0).then_some(weighted / tokens);
}

/// A model on a backend.
type ModelKey = (String, Option<String>);

/// Costs per model and in total since `since`.
pub fn report(
    store: &Store,
    cfg: &crate::backend::ForgeConfig,
    since: DateTime<Utc>,
) -> Result<CostReport> {
    let settings = effective(store, &cfg.costs)?;
    let list = runs(store, cfg, since, None)?;
    let mut by: HashMap<ModelKey, (ModelCost, Vec<(f64, f64)>)> = HashMap::new();
    let mut total = ModelCost {
        model: "All models".into(),
        ..Default::default()
    };
    let mut total_speeds = Vec::new();
    for r in &list {
        let (m, speeds) = by
            .entry((r.model.clone(), r.backend.clone()))
            .or_insert_with(|| {
                (
                    ModelCost {
                        model: r.model.clone(),
                        backend: r.backend.clone(),
                        cloud: r.cloud,
                        ..Default::default()
                    },
                    Vec::new(),
                )
            });
        add(m, r);
        add(&mut total, r);
        if let Some(s) = r.tokens_per_second {
            speeds.push((r.completion_tokens as f64, s));
            total_speeds.push((r.completion_tokens as f64, s));
        }
    }
    let mut models: Vec<ModelCost> = by
        .into_values()
        .map(|(mut m, speeds)| {
            finish(&mut m, &speeds);
            m
        })
        .collect();
    models.sort_by(|a, b| {
        b.completion_tokens
            .cmp(&a.completion_tokens)
            .then(a.model.cmp(&b.model))
    });
    finish(&mut total, &total_speeds);
    let saved = total
        .would_cost
        .iter()
        .map(|(m, c)| (m.clone(), c - total.cost))
        .collect();
    let unpriced = settings
        .compare
        .iter()
        .filter(|m| cfg.cloud.price(m).is_none())
        .cloned()
        .collect();
    let zone = crate::everyday::local_zone(cfg.timezone.as_deref());
    let daily = by_day(&list, since, zone);
    Ok(CostReport {
        since,
        settings,
        models,
        total,
        saved,
        unpriced,
        daily,
    })
}

/// What Forge did lately, for the forge_activity tool: the tasks asked for
/// in the last `days` days with how each went, and what the runs cost.
pub fn activity_text(
    store: &Store,
    cfg: &crate::backend::ForgeConfig,
    days: i64,
) -> Result<String> {
    let days = days.clamp(1, 90);
    let since = Utc::now() - chrono::Duration::days(days);
    let mut tasks: Vec<_> = store
        .list_tasks(None)?
        .into_iter()
        .filter(|t| t.created_at >= since && t.parent_id.is_none())
        .collect();
    tasks.sort_by_key(|t| t.id);
    let mut out = format!("Forge in the last {days} days: {} tasks.\n", tasks.len());
    for t in tasks.iter().take(80) {
        let from = match t.batch.as_deref() {
            Some(b) if b.starts_with("schedule:") => format!(" (schedule {})", &b[9..]),
            _ => String::new(),
        };
        out.push_str(&format!(
            "- #{} {}{} [{}{}]\n",
            t.id,
            t.title,
            from,
            t.status.as_str(),
            t.model
                .as_deref()
                .map(|m| format!(", {m}"))
                .unwrap_or_default()
        ));
    }
    if tasks.len() > 80 {
        out.push_str(&format!("…and {} more.\n", tasks.len() - 80));
    }
    let r = report(store, cfg, since)?;
    let cur = &r.settings.currency;
    out.push_str(&format!(
        "\nRuns: {} ({} on cloud models). Tokens written: {}. GPU energy measured: {:.2} kWh.\n\
         Cost: {:.2} {cur} in all (electricity on this PC at {} {cur}/kWh, plus any cloud bill).\n",
        r.total.runs,
        r.models
            .iter()
            .filter(|m| m.cloud)
            .map(|m| m.runs)
            .sum::<usize>(),
        r.total.completion_tokens,
        r.total.energy_wh / 1000.0,
        r.total.cost,
        r.settings.electricity_per_kwh,
    ));
    for (model, cost) in &r.total.would_cost {
        out.push_str(&format!(
            "The same tokens on {model} would have cost {cost:.2} {cur}.\n"
        ));
    }
    for m in r.models.iter().take(8) {
        out.push_str(&format!(
            "- {}{}: {} runs, {:.2} {cur}{}\n",
            m.model,
            m.backend
                .as_deref()
                .map(|b| format!(" on {b}"))
                .unwrap_or_default(),
            m.runs,
            m.cost,
            m.tokens_per_second
                .map(|t| format!(", {t:.0} tokens/s"))
                .unwrap_or_default()
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn activity_lists_recent_tasks_and_costs() {
        let store = Store::open_in_memory().unwrap();
        store
            .add_task(&crate::store::NewTask {
                project: "p".into(),
                title: "Sum the receipts".into(),
                ..Default::default()
            })
            .unwrap();
        let cfg = crate::backend::ForgeConfig::parse("").unwrap();
        let text = super::activity_text(&store, &cfg, 7).unwrap();
        assert!(text.contains("1 tasks"), "{text}");
        assert!(text.contains("Sum the receipts"), "{text}");
        assert!(text.contains("Cost:"), "{text}");
    }

    use super::*;
    use crate::monitor::{Sample, SystemSnapshot};
    use crate::store::NewTask;

    #[test]
    fn local_runs_cost_their_electricity_and_are_priced_as_cloud_runs() {
        let mut store = Store::open_in_memory().unwrap();
        let cfg = crate::backend::ForgeConfig::parse(
            "[costs]\nelectricity_per_kwh = 0.30\ncurrency = 'NZD'\nper_usd = 1.7\n",
        )
        .unwrap();
        let since = Utc::now() - chrono::Duration::hours(1);
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();
        let run = store.start_run(t.id, "local", "qwen3", None).unwrap();
        // Two samples averaging 400 W.
        let sample = |w: f64| Sample {
            taken_at: Utc::now(),
            gpu: Some(crate::monitor::GpuSnapshot {
                index: 0,
                name: "GPU".into(),
                vram_used_mb: 1,
                vram_total_mb: 2,
                util_percent: Some(90),
                temperature_c: Some(60),
                power_w: Some(w),
            }),
            system: SystemSnapshot {
                ram_used_mb: 1,
                ram_total_mb: 2,
                cpu_percent: 1.0,
            },
        };
        store
            .add_samples(Some(run), &[sample(300.0), sample(500.0)])
            .unwrap();
        let stats = ChatStats {
            prompt_tokens: 1_000_000,
            completion_tokens: 100_000,
            eval_ns: 400_000_000_000,
            total_ns: 450_000_000_000, // 450 s
            ..Default::default()
        };
        store
            .finish_run(run, RunStatus::Succeeded, "ok", None, Some(&stats))
            .unwrap();

        let r = &runs(&store, &cfg, since, None).unwrap()[0];
        assert!((r.model_seconds - 450.0).abs() < 1e-9);
        // 400 W for 450 s is 50 Wh, at NZ$0.30 per kWh NZ$0.015.
        assert!((r.energy_wh.unwrap() - 50.0).abs() < 1e-9);
        assert!((r.cost.unwrap() - 0.015).abs() < 1e-9);
        // Opus 5.5: $4 in + $2 out = $6, NZ$10.20.
        assert!((r.would_cost["claude-opus-5-5"] - 10.2).abs() < 1e-9);

        let rep = report(&store, &cfg, since).unwrap();
        assert_eq!(rep.models.len(), 1);
        assert_eq!(rep.total.completion_tokens, 100_000);
        assert!((rep.total.tokens_per_second.unwrap() - 250.0).abs() < 1e-9);
        assert!((rep.saved["claude-opus-5-5"] - (10.2 - 0.015)).abs() < 1e-9);
        // Every day of the period has a row; the run lands on one of them.
        assert!(!rep.daily.is_empty());
        assert_eq!(rep.daily.iter().map(|d| d.runs).sum::<usize>(), 1);
        let day = rep.daily.iter().find(|d| d.runs == 1).unwrap();
        assert_eq!(day.completion_tokens, 100_000);
        assert!((day.would_cost["claude-opus-5-5"] - 10.2).abs() < 1e-9);

        // The window's settings win over the file.
        store
            .set_setting("costs", &serde_json::json!({"electricity_per_kwh": 0.6}))
            .unwrap();
        let r = &runs(&store, &cfg, since, None).unwrap()[0];
        assert!((r.cost.unwrap() - 0.03).abs() < 1e-9);
    }

    #[test]
    fn costs_start_in_your_own_currency() {
        let mut c = CostsConfig::default();
        c.guess_from_zone(chrono_tz::Pacific::Auckland);
        assert_eq!(
            (c.currency.as_str(), c.per_usd, c.guessed),
            ("NZD", 1.70, true)
        );
        // Your own settings in forge.toml are kept.
        let mut mine = CostsConfig {
            currency: "USD".into(),
            electricity_per_kwh: 0.12,
            ..Default::default()
        };
        mine.guess_from_zone(chrono_tz::Pacific::Auckland);
        assert_eq!(mine.currency, "USD");
        // Somewhere Forge has no figures for stays in US dollars.
        let mut other = CostsConfig::default();
        other.guess_from_zone(chrono_tz::Asia::Tokyo);
        assert_eq!(other.currency, "USD");
        assert!(!other.guessed);
    }
}
