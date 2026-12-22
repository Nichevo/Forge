//! What was busy when the PC slowed down.

use serde::{Deserialize, Serialize};

use crate::resources::{fmt_mb, Reading};

/// One thing that was busy.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Culprit {
    pub name: String,
    /// What it was doing, such as "35% of the CPU" or "at work with
    /// qwen3:8b".
    pub what: String,
    /// An app Forge can pause: its key under GPU sharing.
    #[serde(default)]
    pub key: Option<String>,
}

/// What was busy at the time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Blame {
    /// Forge's own work, in words, when it was part of it.
    pub forge: Option<String>,
    /// Apps Forge looks after (it can pause them) that were at work.
    pub apps: Vec<Culprit>,
    /// Other programs that were busy.
    pub others: Vec<Culprit>,
    /// Strain at the time, in words ("RAM was nearly full…").
    pub strain: Vec<String>,
    /// One line for the page and the notification.
    pub summary: String,
}

/// What Forge knows besides the reading.
#[derive(Debug, Clone, Default)]
pub struct Context {
    /// Forge's model work going on, in words ("task #12 \"Sum up the
    /// news\"" or "a score"), `None` when there was none.
    pub forge_work: Option<String>,
    /// VRAM Forge's loaded models hold.
    pub forge_vram_mb: u64,
    /// Apps Forge looks after that were at work: key, name, what.
    pub busy_apps: Vec<(String, String, String)>,
}

/// Programs that are part of Windows and always busy a little: never named.
const BACKGROUND: &[&str] = &["system", "idle", "system idle process", "dwm", "registry"];

/// Work out what was busy, for a slowdown of this kind in `app`.
pub fn blame(r: &Reading, kind: &str, app: Option<&str>, cx: &Context) -> Blame {
    let mut b = Blame {
        strain: super::strain(r)
            .into_iter()
            .filter(|s| s.kind != kind)
            .map(|s| s.words)
            .collect(),
        ..Default::default()
    };
    let forge_cpu = r.forge.cpu_percent + r.model_server.cpu_percent;
    let forge_ram = r.forge.ram_mb + r.model_server.ram_mb;
    let gpu_kind = matches!(kind, "stutter" | "freeze" | "vram" | "heat");
    b.forge = match (&cx.forge_work, kind) {
        (Some(w), _) if gpu_kind || forge_cpu >= 15.0 => Some(format!("{w} was running")),
        (_, "vram") if cx.forge_vram_mb >= 2048 => Some(format!(
            "Forge's models held {} of VRAM",
            fmt_mb(cx.forge_vram_mb)
        )),
        (_, "cpu") if forge_cpu >= 15.0 => Some(format!(
            "Forge and its model server used {forge_cpu:.0}% of the CPU"
        )),
        (_, "ram") if forge_ram >= 4096 => Some(format!(
            "Forge and its model server held {} of RAM",
            fmt_mb(forge_ram)
        )),
        _ => None,
    };
    b.apps = cx
        .busy_apps
        .iter()
        .map(|(key, name, what)| Culprit {
            name: name.clone(),
            what: what.clone(),
            key: Some(key.clone()),
        })
        .collect();
    let affected = app.map(|a| super::short(a).to_ascii_lowercase());
    let mut others: Vec<(f64, Culprit)> = Vec::new();
    for o in &r.others.top {
        let lower = o.name.to_ascii_lowercase();
        let lower = lower.trim_end_matches(".exe");
        if BACKGROUND.contains(&lower)
            || affected.as_deref() == Some(lower)
            || b.apps
                .iter()
                .any(|a| crate::ai_use::pause::same_app(&a.name, &o.name))
        {
            continue;
        }
        let mut what = Vec::new();
        let mut score = 0.0;
        if o.cpu_percent >= 10.0 {
            what.push(format!("{:.0}% of the CPU", o.cpu_percent));
            score += f64::from(o.cpu_percent) * if kind == "cpu" { 3.0 } else { 1.0 };
        }
        if let Some(v) = o.vram_mb.filter(|v| *v >= 1024) {
            what.push(format!("{} of VRAM", fmt_mb(v)));
            score += v as f64 / 100.0 * if gpu_kind { 3.0 } else { 1.0 };
        }
        if o.ram_mb >= 4096 {
            what.push(format!("{} of RAM", fmt_mb(o.ram_mb)));
            score += o.ram_mb as f64 / 200.0 * if kind == "ram" { 3.0 } else { 1.0 };
        }
        if o.disk_kb_s >= 50.0 * 1024.0 {
            what.push(format!("the disk at {:.0} MB/s", o.disk_kb_s / 1024.0));
            score += o.disk_kb_s / 1024.0 / 2.0;
        }
        if !what.is_empty() {
            others.push((
                score,
                Culprit {
                    name: super::short(&o.name).to_string(),
                    what: what.join(", "),
                    key: None,
                },
            ));
        }
    }
    others.sort_by(|a, b| b.0.total_cmp(&a.0));
    b.others = others.into_iter().take(3).map(|(_, c)| c).collect();
    b.summary = summary(&b);
    b
}

fn summary(b: &Blame) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(f) = &b.forge {
        parts.push(f.clone());
    }
    for a in &b.apps {
        parts.push(format!("{} ({})", a.name, a.what));
    }
    for o in &b.others {
        parts.push(format!("{} ({})", o.name, o.what));
    }
    let mut s = if parts.is_empty() {
        "Nothing else stood out as busy at the time.".to_string()
    } else {
        format!("Busy at the time: {}.", parts.join("; "))
    };
    if !b.strain.is_empty() {
        s.push_str(&format!(" Also, {}.", b.strain.join("; ")));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::OtherApp;

    fn app(name: &str, cpu: f32, vram: Option<u64>, ram: u64) -> OtherApp {
        OtherApp {
            name: name.into(),
            processes: 1,
            cpu_percent: cpu,
            ram_mb: ram,
            vram_mb: vram,
            disk_kb_s: 0.0,
        }
    }

    #[test]
    fn names_forge_its_apps_and_the_busiest_others_but_not_the_game() {
        let mut r = super::super::tests::reading();
        r.others.top = vec![
            app("game.exe", 30.0, Some(8000), 6000),
            app("chrome.exe", 25.0, Some(1500), 3000),
            app("dwm.exe", 12.0, Some(1200), 200),
            app("Newsdesk", 5.0, None, 300),
            app("idle-ish.exe", 2.0, None, 100),
        ];
        let cx = Context {
            forge_work: Some("task #12 \"Sum up the news\"".into()),
            forge_vram_mb: 9000,
            busy_apps: vec![(
                "newsdesk".into(),
                "Newsdesk".into(),
                "at work with qwen3:8b".into(),
            )],
        };
        let b = blame(&r, "stutter", Some("game.exe"), &cx);
        assert_eq!(
            b.forge.as_deref(),
            Some("task #12 \"Sum up the news\" was running")
        );
        assert_eq!(b.apps[0].key.as_deref(), Some("newsdesk"));
        assert_eq!(b.others.len(), 1);
        assert_eq!(b.others[0].name, "chrome");
        assert_eq!(b.others[0].what, "25% of the CPU, 1.5 GB of VRAM");
        assert!(
            b.summary.starts_with("Busy at the time: task #12"),
            "{}",
            b.summary
        );
    }

    #[test]
    fn forge_counts_for_strain_by_what_it_holds() {
        let mut r = super::super::tests::reading();
        r.model_server.ram_mb = 20_000;
        let cx = Context {
            forge_vram_mb: 20_000,
            ..Default::default()
        };
        assert!(blame(&r, "ram", None, &cx)
            .forge
            .unwrap()
            .contains("held 19.5 GB of RAM"));
        assert!(blame(&r, "vram", None, &cx).forge.is_some());
        assert!(blame(&r, "cpu", None, &cx).forge.is_none());
        let b = blame(&r, "stutter", Some("x.exe"), &Context::default());
        assert_eq!(b.summary, "Nothing else stood out as busy at the time.");
    }
}
