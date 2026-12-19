//! GPU sharing, explained: what Forge checks before it steps aside or
//! pauses an app, each check as the reading against its limit, and what
//! a week of decisions says about the limits ("worth a look").
//!
//! The decisions themselves are made in `resources::Reading::step_aside_why`
//! (Forge's own tasks) and `pause::heavy_use` (apps). The checks here
//! mirror them so the window can show each part, and the tests keep the
//! two in step.

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use super::pause::{same_app, NearMiss, PauseRules, PauseSpan};
use crate::aside::Span;
use crate::resources::{fmt_mb, LimitsConfig, Reading};

/// One check, as the window shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Check {
    /// What is checked, in plain words.
    pub what: String,
    /// The reading now.
    pub now: String,
    /// The limit it is held against.
    pub limit: String,
    /// This check alone says yes.
    pub met: bool,
}

fn check(what: &str, now: String, limit: String, met: bool) -> Check {
    Check {
        what: what.into(),
        now,
        limit,
        met,
    }
}

fn util(r: &Reading) -> Option<u32> {
    r.gpus.iter().filter_map(|g| g.util_percent).max()
}

fn here(r: &Reading, limits: &LimitsConfig) -> bool {
    r.others
        .idle_secs
        .is_none_or(|s| s < limits.away_minutes.max(1) * 60)
}

fn vram_now(r: &Reading) -> String {
    match r.others.vram_mb {
        Some(v) => format!(
            "{}{}",
            if r.others.vram_estimated {
                "about "
            } else {
                ""
            },
            fmt_mb(v)
        ),
        None => "not known".into(),
    }
}

/// The checks behind Forge stepping aside for other programs.
/// `forge_on_gpu`: Forge itself is generating, so a busy GPU may be its
/// own. `app_work`: another app's model work Forge can name.
pub fn forge_checks(
    r: &Reading,
    limits: &LimitsConfig,
    forge_on_gpu: bool,
    app_work: Option<&str>,
) -> Vec<Check> {
    let o = &r.others;
    let u = util(r);
    let busy = !forge_on_gpu && u.is_some_and(|u| u > limits.max_other_gpu_percent);
    let cpu_busy = o.cpu_percent > limits.max_other_cpu_percent;
    let in_use = here(r, limits) || busy || cpu_busy;
    let nearly_full = r.gpus.iter().any(|g| {
        g.vram_total_mb > 0
            && g.vram_total_mb.saturating_sub(g.vram_used_mb) < limits.vram_reserve_mb
    });
    let away = if here(r, limits) {
        ""
    } else {
        " (you are away)"
    };
    vec![
        check(
            "A full-screen app (a game, a video, a presentation) while you use the PC",
            o.fullscreen
                .clone()
                .map_or("none".into(), |f| format!("{f}{away}")),
            "any".into(),
            o.fullscreen
                .as_deref()
                .is_some_and(|f| f == "a presentation" || in_use),
        ),
        check(
            "A program on your step-aside list",
            o.listed
                .first()
                .cloned()
                .unwrap_or_else(|| "none running".into()),
            "any".into(),
            !o.listed.is_empty() && in_use,
        ),
        check(
            "Another app's model work (an AI log, InvokeAI, Ollama)",
            app_work.unwrap_or("none").into(),
            "any".into(),
            app_work.is_some(),
        ),
        check(
            "Other programs' CPU use",
            format!("{:.0}%", o.cpu_percent),
            format!("over {:.0}%", limits.max_other_cpu_percent),
            cpu_busy,
        ),
        check(
            "GPU busy with something other than Forge",
            match (u, forge_on_gpu) {
                (Some(u), true) => format!("{u}%, but Forge is using it"),
                (Some(u), false) => format!("{u}%"),
                (None, _) => "not known".into(),
            },
            format!("over {}%", limits.max_other_gpu_percent),
            busy,
        ),
        check(
            "VRAM held by other programs, while the GPU is busy or nearly full",
            vram_now(r),
            format!("over {}", fmt_mb(limits.max_other_vram_mb)),
            o.vram_mb.is_some_and(|v| v > limits.max_other_vram_mb) && (busy || nearly_full),
        ),
    ]
}

/// The checks behind pausing apps (see `pause::heavy_use`). `model_work`:
/// a model is at work anywhere, so a busy GPU may be that.
pub fn app_checks(
    r: &Reading,
    limits: &LimitsConfig,
    rules: &PauseRules,
    model_work: bool,
    making_images: bool,
) -> Vec<Check> {
    let o = &r.others;
    let u = util(r);
    let busy = u.is_some_and(|u| u >= rules.min_gpu_percent);
    let vram = o.vram_mb.unwrap_or(0);
    let at = here(r, limits);
    let fs = o.fullscreen.as_deref().filter(|f| *f != "a presentation");
    vec![
        check(
            "A program on your step-aside list",
            o.listed
                .first()
                .cloned()
                .unwrap_or_else(|| "none running".into()),
            "any".into(),
            !o.listed.is_empty() && (at || busy),
        ),
        check(
            "InvokeAI making images",
            if making_images { "yes" } else { "no" }.into(),
            "yes".into(),
            making_images,
        ),
        check(
            "A full-screen app holding VRAM (a game, not a video)",
            match fs {
                Some(f) => format!("{f}, {}", vram_now(r)),
                None => "none".into(),
            },
            format!("{} or more", fmt_mb(rules.min_fullscreen_vram_mb)),
            fs.is_some() && vram >= rules.min_fullscreen_vram_mb && (at || busy),
        ),
        check(
            "A render: GPU busy and other programs holding VRAM, with no model at work",
            format!(
                "{}, {}{}",
                u.map_or("GPU not known".into(), |u| format!("GPU {u}%")),
                vram_now(r),
                if model_work {
                    ", a model is at work"
                } else {
                    ""
                }
            ),
            format!(
                "{}% and {}",
                rules.min_gpu_percent,
                fmt_mb(rules.min_other_vram_mb)
            ),
            !model_work && vram >= rules.min_other_vram_mb && busy,
        ),
    ]
}

/// Something in a week of decisions worth a look, with a change that
/// would help.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub title: String,
    pub detail: String,
    /// A one-press change: `{"rule": key, "value": n}` for a limit,
    /// `{"first": app}` for an app, `{"add": [name, folder]}` to add one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<serde_json::Value>,
    pub fix_label: Option<String>,
}

fn hours(secs: i64) -> String {
    if secs < 3600 {
        format!("{} min", (secs + 30) / 60)
    } else {
        format!("{:.1} h", secs as f64 / 3600.0)
    }
}

/// The GB figure in a step-aside reason ("…hold about 4.6 GB of VRAM…").
fn gb_in(why: &str) -> Option<f64> {
    let i = why.find(" GB")?;
    let num: String = why[..i]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    num.parse().ok()
}

/// The app named at the start of "X is at work…" / "X is making an image…".
fn who_of(why: &str) -> Option<String> {
    [" is at work", " is making an image"]
        .iter()
        .find_map(|m| why.find(m).map(|i| why[..i].trim().to_string()))
        .filter(|w| !w.is_empty())
}

/// Forge's own step-aside limits changed in the window, over `[limits]`
/// in forge.toml. Only the ones for non-firm reasons: games and your list
/// always count.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AsideTuning {
    pub max_other_vram_mb: Option<u64>,
    pub max_other_gpu_percent: Option<u32>,
    pub max_other_cpu_percent: Option<f32>,
    /// How long a busy GPU, VRAM or another app's model call must keep up
    /// before Forge steps aside (games and your list: at once).
    pub aside_after_secs: Option<u64>,
}

/// Settings key of [`AsideTuning`].
pub const TUNING_KEY: &str = "gpu_sharing_limits";

/// How long a non-firm reason keeps up before Forge steps aside, by default.
pub const ASIDE_AFTER_SECS: u64 = 20;

impl AsideTuning {
    pub fn load(store: &crate::store::Store) -> Self {
        store
            .get_setting(TUNING_KEY)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// `limits` with these changes on top.
    pub fn apply(&self, limits: &LimitsConfig) -> LimitsConfig {
        let mut l = limits.clone();
        if let Some(v) = self.max_other_vram_mb {
            l.max_other_vram_mb = v;
        }
        if let Some(v) = self.max_other_gpu_percent {
            l.max_other_gpu_percent = v;
        }
        if let Some(v) = self.max_other_cpu_percent {
            l.max_other_cpu_percent = v;
        }
        l
    }

    pub fn after_secs(&self) -> u64 {
        self.aside_after_secs
            .unwrap_or(ASIDE_AFTER_SECS)
            .clamp(4, 900)
    }
}

/// What the week says. `apps`: the apps Forge may pause, with who goes
/// first (true: Forge). `found`: apps on the PC that can be paused but
/// aren't added, with their folders.
pub fn findings(
    aside: &[Span],
    pauses: &[PauseSpan],
    misses: &[NearMiss],
    limits: &LimitsConfig,
    apps: &[(String, bool)],
    found: &[(String, String)],
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let week = now - Duration::days(7);
    let aside: Vec<&Span> = aside.iter().filter(|s| s.to >= week).collect();
    let mut out = Vec::new();

    for (name, folder) in found {
        out.push(Finding {
            title: format!("{name} can be paused, but Forge isn't looking after it"),
            detail: format!("It keeps a gpu-state.json in {folder}. Add it so Forge can pause it during games and renders, and so its pauses show here."),
            fix: Some(serde_json::json!({"add": [name, folder]})),
            fix_label: Some(format!("Add {name}")),
        });
    }

    // Stepping aside for a few GB that is likely the desktop and a browser.
    let low: Vec<&&Span> = aside
        .iter()
        .filter(|s| s.kind == "vram" && gb_in(&s.why).is_some_and(|g| g < 6.0))
        .collect();
    let low_secs: i64 = low.iter().map(|s| s.seconds()).sum();
    if low_secs >= 30 * 60 && limits.max_other_vram_mb < 6144 {
        let gbs: Vec<f64> = low.iter().filter_map(|s| gb_in(&s.why)).collect();
        let lo = gbs.iter().copied().fold(f64::MAX, f64::min);
        let hi = gbs.iter().copied().fold(0.0, f64::max);
        let held = if (hi - lo).abs() < 0.05 {
            format!("about {hi:.1} GB")
        } else {
            format!("{lo:.1} to {hi:.1} GB")
        };
        out.push(Finding {
            title: format!(
                "Forge stepped aside {} in the last 7 days for {held} held by other programs",
                hours(low_secs)
            ),
            detail: format!(
                "{} times. The desktop and a browser alone hold 2 to 3 GB, more with a video open, so this is likely everyday use rather than a game. The limit is {}; at 6 GB Forge would have kept working through these.",
                low.len(),
                fmt_mb(limits.max_other_vram_mb)
            ),
            fix: Some(serde_json::json!({"rule": "max_other_vram_mb", "value": 6144})),
            fix_label: Some("Raise the limit to 6 GB".into()),
        });
    }

    // Many short stretches: each pauses tasks and may unload a model.
    let short = aside
        .iter()
        .filter(|s| s.seconds() < 180 && s.kind != "full-screen" && s.kind != "listed")
        .count();
    let days = aside
        .iter()
        .map(|s| s.from)
        .min()
        .map_or(1, |f| (now - f).num_days().clamp(1, 7));
    if short as i64 >= 15 * days {
        out.push(Finding {
            title: format!(
                "Forge stepped aside {short} times in {days} days for less than 3 minutes"
            ),
            detail: "Not for games or your list: for a busy GPU, VRAM or another app's model call. Each one pauses Forge's tasks and may unload a model that then loads again. Waiting longer before stepping aside for these would skip most of them.".into(),
            fix: Some(serde_json::json!({"rule": "aside_after_secs", "value": 60})),
            fix_label: Some("Wait 1 minute before stepping aside".into()),
        });
    }

    // Forge waiting on another app's model work.
    let mut by_app: Vec<(String, i64, bool)> = Vec::new();
    for s in &aside {
        let who = s.program.clone().or_else(|| who_of(&s.why));
        let Some(who) = who.filter(|_| s.kind == "other" || s.kind == "gpu") else {
            continue;
        };
        match by_app.iter_mut().find(|(n, ..)| same_app(n, &who)) {
            Some(e) => {
                e.1 += s.seconds();
                e.2 |= s.work_waited;
            }
            None => by_app.push((who, s.seconds(), s.work_waited)),
        }
    }
    by_app.sort_by_key(|e| std::cmp::Reverse(e.1));
    for (who, secs, waited) in by_app.into_iter().filter(|e| e.1 >= 3600).take(3) {
        let managed = apps.iter().find(|(n, _)| same_app(n, &who));
        let waited = if waited {
            " Your tasks waited during some of it."
        } else {
            ""
        };
        match managed {
            Some((name, false)) => out.push(Finding {
                title: format!("Forge stood aside {} in the last 7 days for {who}'s model work", hours(secs)),
                detail: format!("{name} goes first now.{waited} If Forge's tasks matter more, let Forge go first: {name} finishes the step it is on and waits while Forge works, and still gets its turn."),
                fix: Some(serde_json::json!({"first": name})),
                fix_label: Some(format!("Let Forge go first over {name}")),
            }),
            Some((_, true)) => {}
            None => out.push(Finding {
                title: format!("Forge stood aside {} in the last 7 days for {who}'s model work", hours(secs)),
                detail: format!("{who} can't be asked to wait, because it doesn't keep a gpu-state.json, so Forge always steps aside for it.{waited} If that is too much, put it on the never-step-aside list on This PC."),
                fix: None,
                fix_label: None,
            }),
        }
    }

    // A pause that lasted a very long time in one go.
    if let Some(p) = pauses
        .iter()
        .filter(|p| p.to >= week && p.kind == "heavy")
        .max_by_key(|p| p.to - p.from)
        .filter(|p| (p.to - p.from).num_hours() >= 4)
    {
        out.push(Finding {
            title: format!(
                "{} {} paused for {} in one go",
                p.apps.join(", "),
                if p.apps.len() == 1 { "was" } else { "were" },
                hours((p.to - p.from).num_seconds())
            ),
            detail: format!("Because {}. If that was something left open, add it to the never-step-aside list on This PC.", p.why),
            fix: None,
            fix_label: None,
        });
    }

    let near = misses.iter().filter(|m| m.at >= week).count();
    if near >= 20 {
        out.push(Finding {
            title: format!("{near} bursts of heavy GPU use ended before Forge paused anything"),
            detail: "Each lasted less than the time heavy use must keep up. That is working as meant: apps weren't stopped for short spikes.".into(),
            fix: None,
            fix_label: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::GpuSnapshot;

    fn reading(util: u32, other_vram: u64, fullscreen: Option<&str>) -> Reading {
        Reading {
            at: Utc::now(),
            cpu_percent: 5.0,
            ram_used_mb: 30_000,
            ram_total_mb: 96_000,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: None,
            gpus: vec![GpuSnapshot {
                index: 0,
                name: "GPU".into(),
                vram_used_mb: other_vram,
                vram_total_mb: 32_000,
                util_percent: Some(util),
                temperature_c: None,
                power_w: None,
            }],
            forge: Default::default(),
            model_server: Default::default(),
            others: crate::resources::Others {
                vram_mb: Some(other_vram),
                vram_estimated: true,
                fullscreen: fullscreen.map(str::to_string),
                idle_secs: Some(5),
                ..Default::default()
            },
        }
    }

    /// The checks agree with the decisions they explain.
    #[test]
    fn checks_match_the_decisions() {
        let l = LimitsConfig::default();
        let p = PauseRules::default();
        let cases = [
            reading(95, 9_000, Some("a full-screen app")),
            reading(20, 3_000, Some("a full-screen app")),
            reading(90, 12_000, None),
            reading(99, 2_000, None),
            reading(10, 1_000, None),
            reading(70, 5_000, None),
        ];
        for r in &cases {
            for model in [false, true] {
                let cx = super::super::pause::Context {
                    model_work: model,
                    making_images: false,
                };
                let decided = super::super::pause::heavy_use(r, &l, &p, &cx).is_some();
                let shown = app_checks(r, &l, &p, model, false).iter().any(|c| c.met);
                assert_eq!(decided, shown, "apps, {:?} model {model}", r.others);
                let decided = r.step_aside_why(&l, model).is_some();
                let shown = forge_checks(r, &l, model, None).iter().any(|c| c.met);
                assert_eq!(decided, shown, "forge, {:?} model {model}", r.others);
            }
        }
    }

    fn span(from_min: i64, mins: i64, why: &str, kind: &str, program: Option<&str>) -> Span {
        let now = Utc::now();
        Span {
            from: now - Duration::minutes(from_min),
            to: now - Duration::minutes(from_min - mins),
            why: why.into(),
            kind: kind.into(),
            program: program.map(str::to_string),
            work_waited: false,
        }
    }

    #[test]
    fn findings_name_what_to_change() {
        let l = LimitsConfig {
            max_other_vram_mb: 4096,
            ..Default::default()
        };
        let mut aside = Vec::new();
        for i in 0..12 {
            aside.push(span(100 + i * 60, 5, "other programs hold about 4.7 GB of VRAM and are using the GPU ([limits] max_other_vram_mb is 4.0 GB)", "vram", None));
        }
        for i in 0..30 {
            aside.push(span(
                2000 + i * 20,
                4,
                "Newsletterhelper is at work with devstral:24b through Ollama",
                "other",
                None,
            ));
        }
        let apps = vec![("Newsletter helper".to_string(), false)];
        let found = vec![("Newsdesk".to_string(), "C:\\x\\Newsdesk".to_string())];
        let f = findings(&aside, &[], &[], &l, &apps, &found, Utc::now());
        let titles: Vec<&str> = f.iter().map(|f| f.title.as_str()).collect();
        assert!(
            titles[0].starts_with("Newsdesk can be paused"),
            "{titles:?}"
        );
        assert!(
            titles.iter().any(|t| t.contains("for about 4.7 GB held")),
            "{titles:?}"
        );
        let nl = f
            .iter()
            .find(|f| f.title.contains("Newsletterhelper's model work"))
            .unwrap();
        assert_eq!(
            nl.fix,
            Some(serde_json::json!({"first": "Newsletter helper"}))
        );
        // Set to Forge first already: nothing to suggest about it.
        let apps = vec![("Newsletter helper".to_string(), true)];
        let f = findings(&aside, &[], &[], &l, &apps, &[], Utc::now());
        assert!(!f.iter().any(|f| f.title.contains("Newsletterhelper")));
        assert_eq!(gb_in("hold about 22.7 GB of VRAM"), Some(22.7));
    }
}
