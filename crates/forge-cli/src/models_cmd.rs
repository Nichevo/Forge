//! `forge models`: what each PC has installed, whether it fits the GPU, how
//! it has done, and downloading, removing and trying models.

use std::io::Write;

use anyhow::{bail, Result};
use clap::Subcommand;
use forge_core::models::{self, Fit};
use forge_core::{Backend, ForgeConfig};

#[derive(Subcommand)]
pub enum ModelsCmd {
    /// Every PC's models: size, fit, runs, what each is best at, and
    /// which could be removed
    Overview,
    /// Download a model onto a backend (Ollama), e.g. `forge models pull qwen3:30b`
    Pull { name: String },
    /// Remove a model from a backend (Ollama)
    Remove { name: String },
    /// Try a model now on a few of your past tasks (the service runs them)
    Try { name: String },
    /// Never let Forge pick this model (a name without a tag covers every
    /// size); with no name, list the models Forge avoids and why
    Avoid {
        name: Option<String>,
        /// Why, for the list
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Let Forge pick a model again, even one it avoids on its own
    Allow { name: String },
    /// How differently your models answer: near twins, best pairs for
    /// second opinions, and kinds of work no model does well
    Map {
        /// Only this kind of work: coding, reasoning, writing, research
        #[arg(long)]
        kind: Option<String>,
    },
}

fn gb(mb: u64) -> String {
    format!("{:.1} GB", mb as f64 / 1024.0)
}

pub async fn run(cfg: &ForgeConfig, wanted: Option<&str>, cmd: ModelsCmd) -> Result<()> {
    let db = crate::config::db_path()?;
    match cmd {
        ModelsCmd::Overview => {
            for b in models::overview(&db, cfg).await? {
                println!(
                    "\n{}{}  {}",
                    b.backend,
                    b.note
                        .as_deref()
                        .map(|n| format!(" ({n})"))
                        .unwrap_or_default(),
                    b.vram_mb
                        .map(|v| format!("{} VRAM", gb(v)))
                        .unwrap_or_default()
                );
                if let Some(p) = &b.problem {
                    println!("  not reachable: {p}");
                    continue;
                }
                println!(
                    "  {:<32} {:>8}  {:<7} {:>5}  {:<24} NOTE",
                    "MODEL", "SIZE", "FIT", "RUNS", "BEST AT"
                );
                for m in &b.models {
                    let fit = match m.fit {
                        Fit::Fits => "fits",
                        Fit::Tight => "tight",
                        Fit::Spills => "uses RAM",
                        Fit::TooBig => "too big",
                        Fit::Unknown => "?",
                    };
                    let note = m
                        .remove
                        .as_deref()
                        .map(|r| format!("could remove: {r}"))
                        .or(m
                            .trial
                            .as_ref()
                            .map(|t| format!("trial: {} of {} done", t.done, t.tasks)))
                        .unwrap_or_default();
                    println!(
                        "  {:<32} {:>8}  {:<7} {:>5}  {:<24} {}",
                        m.name,
                        m.size_mb.map(gb).unwrap_or_else(|| "-".into()),
                        fit,
                        m.runs,
                        m.leads.join(", "),
                        note
                    );
                }
                if b.reclaimable_mb > 0 {
                    println!(
                        "  Removing the suggested models frees {}.",
                        gb(b.reclaimable_mb)
                    );
                }
            }
            Ok(())
        }
        ModelsCmd::Pull { name } => {
            let backend = Backend::connect(cfg.pick(wanted)?)?;
            let mut last = String::new();
            backend
                .pull_model(&name, |status, done, total| {
                    let line = match (done, total) {
                        (Some(d), Some(t)) if t > 0 => {
                            format!(
                                "{status} {:.0}% of {}",
                                d as f64 * 100.0 / t as f64,
                                gb(t / 1_048_576)
                            )
                        }
                        _ => status.to_string(),
                    };
                    if line != last {
                        print!("\r{line:<60}");
                        let _ = std::io::stdout().flush();
                        last = line;
                    }
                })
                .await?;
            println!("\rDownloaded {name} onto {}.{:<30}", backend.name(), "");
            if let Ok(store) = forge_core::Store::open(&db) {
                let facts = backend.model_facts(&name).await.ok().flatten();
                let _ = store.upsert_model(backend.name(), &name, None, facts.as_ref());
            }
            Ok(())
        }
        ModelsCmd::Avoid { name: None, .. } => {
            let store = forge_core::Store::open(&db)?;
            let s = forge_core::reputation::load_avoid(&store)?;
            let list = forge_core::reputation::avoided(
                &s,
                &store.list_models(None)?,
                &store.scorecards(None)?,
            );
            if list.is_empty() {
                println!("Forge avoids no models.");
            }
            for a in list {
                println!("{:<32} {} ({})", a.model, a.reason, a.by);
            }
            for m in s.allow {
                println!("{m:<32} allowed by you");
            }
            Ok(())
        }
        ModelsCmd::Avoid {
            name: Some(name),
            reason,
        } => {
            let store = forge_core::Store::open(&db)?;
            let mut s = forge_core::reputation::load_avoid(&store)?;
            s.avoid.retain(|e| !e.model.eq_ignore_ascii_case(&name));
            s.allow.retain(|a| !a.eq_ignore_ascii_case(&name));
            s.avoid.push(forge_core::reputation::AvoidEntry {
                model: name.clone(),
                reason,
            });
            forge_core::reputation::save_avoid(&store, &s)?;
            println!("Forge won't pick {name}.");
            Ok(())
        }
        ModelsCmd::Map { kind } => {
            let store = forge_core::Store::open(&db)?;
            let backend = cfg.pick(wanted)?.name.clone();
            let models: Vec<(String, Option<u64>)> = store
                .list_models(Some(&backend))?
                .into_iter()
                .filter(|m| {
                    !m.capabilities.iter().any(|c| c == "embedding") && !m.name.contains("embed")
                })
                .map(|m| (m.name, m.size_mb))
                .collect();
            let map = forge_core::variety::build(&store, &models, kind.as_deref())?;
            println!(
                "Learned from {} probes and {} tasks two models did.",
                map.probes, map.task_items
            );
            let show = |p: &forge_core::variety::Pair| {
                format!(
                    "  {:<28} {:<28} {:>5}  ({} in common)",
                    p.a,
                    p.b,
                    p.distance.map(|d| format!("{d:.0}")).unwrap_or("-".into()),
                    p.items
                )
            };
            println!("\nNear twins (closer than {}):", map.twin_below);
            if map.twins.is_empty() {
                println!("  none measured");
            }
            for p in &map.twins {
                println!("{}", show(p));
            }
            println!("\nBest pairs for second opinions:");
            if map.best_pairs.is_empty() {
                println!("  needs scored answers from at least two good models");
            }
            for p in &map.best_pairs {
                println!("{}", show(p));
            }
            println!("\nKinds of work:");
            for g in &map.gaps {
                println!("  {:<10} {:<8} {}", g.skill, g.state, g.what_to_do);
            }
            if !map.waiting.is_empty() {
                println!(
                    "\nNot mapped yet: {} (probes run while the PC is idle, or press Map now on Models).",
                    map.waiting.join(", ")
                );
            }
            Ok(())
        }
        ModelsCmd::Allow { name } => {
            let store = forge_core::Store::open(&db)?;
            let mut s = forge_core::reputation::load_avoid(&store)?;
            s.avoid.retain(|e| !e.model.eq_ignore_ascii_case(&name));
            if !s.allow.iter().any(|a| a.eq_ignore_ascii_case(&name)) {
                s.allow.push(name.clone());
            }
            forge_core::reputation::save_avoid(&store, &s)?;
            println!("Forge may pick {name} again.");
            Ok(())
        }
        ModelsCmd::Remove { name } => {
            let backend = Backend::connect(cfg.pick(wanted)?)?;
            backend.delete_model(&name).await?;
            forge_core::Store::open(&db)?.forget_model(backend.name(), &name)?;
            println!("Removed {name} from {}.", backend.name());
            Ok(())
        }
        ModelsCmd::Try { name } => {
            let b = cfg.pick(wanted)?;
            let store = forge_core::Store::open(&db)?;
            let n = models::queue_trial(&store, cfg, &b.name, &name)?;
            if n == 0 {
                bail!(
                    "there are no finished tasks that are safe to repeat yet; finish a few first"
                );
            }
            println!(
                "Queued {n} past task(s) on {name}. The service runs them; see `forge models` afterwards."
            );
            Ok(())
        }
    }
}
