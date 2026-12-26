//! Turns what Forge sees every few seconds (who is connected to Ollama,
//! which models it has loaded and when each was last asked, how busy the
//! GPU is) into runs: one app using one model for a stretch of time.
//!
//! Ollama sets a model's `expires_at` afresh each time it is asked, so a
//! model whose `expires_at` moved while an app was connected is the model
//! that app used. GPU work no app owns up to (inside WSL, say) becomes a
//! "GPU busy, not known" run.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};

use super::AiRun;

/// The pseudo-app for GPU work nobody owns up to.
pub const UNKNOWN_GPU: &str = "gpu";

/// A run ends this long after its app was last seen at work.
const QUIET_SECS: i64 = 60;
/// Unknown GPU work shorter than this is left out: a game's loading screen,
/// a video, a browser tab.
const UNKNOWN_MIN_SECS: i64 = 60;
/// GPU busy above this with no app at work counts as unknown AI work.
const UNKNOWN_BUSY: u32 = 40;

/// One look at the PC.
#[derive(Debug, Clone, Default)]
pub struct Tick {
    pub at: DateTime<Utc>,
    /// Apps connected to Ollama now (app key, client port). Forge's own
    /// connections are left out by the caller.
    pub conns: Vec<(String, u16)>,
    /// Models Ollama has loaded: name and `expires_at`.
    pub models: Vec<(String, Option<String>)>,
    /// Models Forge's running tasks and its own background calls use now.
    pub forge_models: Vec<String>,
    /// Apps that say (in their gpu-state.json) they are at work with a
    /// model: app key and model. A model one app claims is not credited to
    /// another app that happens to be connected too.
    pub claims: Vec<(String, String)>,
    pub gpu_util: Option<u32>,
    pub power_w: Option<f64>,
    /// The program holding the most VRAM that isn't Forge or Ollama, as a
    /// hint for unknown GPU work.
    pub gpu_hint: Option<String>,
}

#[derive(Debug, Clone)]
struct Open {
    run: AiRun,
    last_active: DateTime<Utc>,
    ports: BTreeSet<u16>,
}

#[derive(Debug, Default)]
pub struct Tracker {
    open: BTreeMap<String, Open>,
    expires: BTreeMap<String, Option<String>>,
    last_at: Option<DateTime<Utc>>,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take one look; returns the runs that ended.
    pub fn tick(&mut self, t: &Tick) -> Vec<AiRun> {
        let dt = self
            .last_at
            .map(|l| (t.at - l).num_milliseconds().clamp(0, 30_000) as f64 / 1000.0)
            .unwrap_or(0.0);
        self.last_at = Some(t.at);

        // Models asked since the last look (new, or expires_at moved).
        let asked: Vec<String> = t
            .models
            .iter()
            .filter(|(name, exp)| self.expires.get(name).is_none_or(|old| old != exp))
            .map(|(n, _)| n.clone())
            .collect();
        let first_look = self.expires.is_empty() && dt == 0.0;
        self.expires = t.models.iter().cloned().collect();
        let forge = |m: &String| t.forge_models.iter().any(|f| same_model(f, m));
        let not_forge: Vec<&String> = asked.iter().filter(|m| !forge(m)).collect();
        let loaded_not_forge: Vec<&String> = t
            .models
            .iter()
            .map(|(n, _)| n)
            .filter(|m| !forge(m))
            .collect();

        let mut apps: BTreeMap<&str, BTreeSet<u16>> = BTreeMap::new();
        for (app, port) in &t.conns {
            apps.entry(app.as_str()).or_default().insert(*port);
        }
        let busy = t.gpu_util.unwrap_or(0);
        let mut active: Vec<String> = apps.keys().map(|a| a.to_string()).collect();
        if active.is_empty()
            && t.forge_models.is_empty()
            && busy >= UNKNOWN_BUSY
            && not_forge.is_empty()
        {
            active.push(UNKNOWN_GPU.into());
        }

        // Power is shared by everyone at work, Forge included.
        let sharers = active.len() + usize::from(!t.forge_models.is_empty());
        let wh_each = match (t.power_w, sharers) {
            (Some(w), n) if n > 0 && busy > 5 => w * dt / 3600.0 / n as f64,
            _ => 0.0,
        };

        for app in &active {
            // Models another connected app says it is using are that app's.
            let others_claim = |m: &String| {
                t.claims
                    .iter()
                    .any(|(a, c)| a != app && active.contains(a) && same_model(c, m))
                    && !t.claims.iter().any(|(a, c)| a == app && same_model(c, m))
            };
            let not_forge: Vec<&String> = not_forge
                .iter()
                .copied()
                .filter(|m| !others_claim(m))
                .collect();
            let loaded_not_forge: Vec<&String> = loaded_not_forge
                .iter()
                .copied()
                .filter(|m| !others_claim(m))
                .collect();
            let model = if app == UNKNOWN_GPU {
                None
            } else if not_forge.len() == 1 || (!first_look && !not_forge.is_empty()) {
                Some(not_forge[0].clone())
            } else if loaded_not_forge.len() == 1 {
                Some(loaded_not_forge[0].clone())
            } else {
                None
            };
            let o = self.open.entry(app.clone()).or_insert_with(|| Open {
                run: AiRun {
                    app: app.clone(),
                    model: String::new(),
                    source: if app == UNKNOWN_GPU {
                        "GPU".into()
                    } else {
                        "Ollama".into()
                    },
                    started_at: t.at,
                    ended_at: t.at,
                    outcome: "running".into(),
                    what: if app == UNKNOWN_GPU {
                        t.gpu_hint
                            .as_ref()
                            .map(|h| format!("GPU busy; {h} held the most VRAM"))
                            .unwrap_or_else(|| "GPU busy, no app owned up to it".into())
                    } else {
                        String::new()
                    },
                    ..AiRun::default()
                },
                last_active: t.at,
                ports: BTreeSet::new(),
            });
            // A connection that sits idle (kept open for reuse, or an app
            // that only checks in now and then) is not work: only count it
            // when a model was asked, or the GPU is busy while a model of
            // someone other than Forge is loaded. With no such model loaded,
            // a busy GPU is some other program's doing.
            let working = app == UNKNOWN_GPU
                || !not_forge.is_empty()
                || (busy > 10 && !loaded_not_forge.is_empty());
            if working {
                o.last_active = t.at;
                o.run.ended_at = t.at;
                o.run.energy_wh += wh_each;
            }
            if let Some(p) = apps.get(app.as_str()) {
                o.ports.extend(p);
            }
            o.run.requests = o.ports.len() as i64;
            if let Some(m) = model.filter(|_| working) {
                if o.run.model.is_empty()
                    || (!not_forge.is_empty() && !o.run.model.split(", ").any(|x| x == m))
                {
                    o.run.model = if o.run.model.is_empty() {
                        m
                    } else {
                        format!("{}, {m}", o.run.model)
                    };
                }
            }
        }

        let quiet = Duration::seconds(QUIET_SECS);
        let ended: Vec<String> = self
            .open
            .iter()
            .filter(|(k, o)| {
                !active.contains(k) && t.at - o.last_active > quiet
                    || (k.as_str() == UNKNOWN_GPU && !active.contains(k))
            })
            .map(|(k, _)| k.clone())
            .collect();
        let mut out = Vec::new();
        for k in ended {
            if let Some(mut o) = self.open.remove(&k) {
                if k == UNKNOWN_GPU
                    && (o.run.ended_at - o.run.started_at).num_seconds() < UNKNOWN_MIN_SECS
                {
                    continue;
                }
                // Connections that never did any work are not a run.
                if k != UNKNOWN_GPU && o.run.ended_at == o.run.started_at && o.run.model.is_empty()
                {
                    continue;
                }
                o.run.outcome = "done".into();
                out.push(o.run);
            }
        }
        out
    }

    /// Runs going on now. An app that is connected but has done no work
    /// yet is left out, as it would be once it ends. A run's `ended_at` is
    /// the last time its app was seen at work, so one that is older than a
    /// few seconds means the app is connected but idle.
    pub fn open_runs(&self) -> Vec<AiRun> {
        self.open
            .values()
            .filter(|o| {
                if o.run.app == UNKNOWN_GPU {
                    (o.run.ended_at - o.run.started_at).num_seconds() >= 10
                } else {
                    o.run.ended_at > o.run.started_at || !o.run.model.is_empty()
                }
            })
            .map(|o| o.run.clone())
            .collect()
    }

    /// End every run, for shutting down.
    pub fn close_all(&mut self) -> Vec<AiRun> {
        std::mem::take(&mut self.open)
            .into_values()
            .filter(|o| o.run.ended_at > o.run.started_at)
            .map(|mut o| {
                o.run.outcome = "done".into();
                o.run
            })
            .collect()
    }
}

/// The same model, with or without Ollama's `:latest`.
pub fn same_model(a: &str, b: &str) -> bool {
    let bare = |s: &str| {
        s.trim()
            .strip_suffix(":latest")
            .unwrap_or(s.trim())
            .to_string()
    };
    bare(a) == bare(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_765_000_000 + s, 0).unwrap()
    }

    fn tick(
        s: i64,
        conns: &[(&str, u16)],
        models: &[(&str, &str)],
        forge: &[&str],
        util: u32,
    ) -> Tick {
        Tick {
            at: at(s),
            conns: conns.iter().map(|(a, p)| (a.to_string(), *p)).collect(),
            models: models
                .iter()
                .map(|(m, e)| (m.to_string(), Some(e.to_string())))
                .collect(),
            forge_models: forge.iter().map(|s| s.to_string()).collect(),
            claims: Vec::new(),
            gpu_util: Some(util),
            power_w: Some(400.0),
            gpu_hint: Some("vmmem".into()),
        }
    }

    #[test]
    fn a_model_another_app_claims_is_not_credited_to_a_bystander() {
        let mut t = Tracker::new();
        let both = [("app:Newsdesk", 5001), ("app:NewsletterHelper", 5002)];
        let claims = vec![("app:Newsdesk".to_string(), "qwen3.6:35b".to_string())];
        let mut first = tick(0, &both, &[("qwen3.6:35b", "a1")], &[], 0);
        first.claims = claims.clone();
        t.tick(&first);
        // Newsdesk asks its model while the helper sits connected.
        let mut look = tick(2, &both, &[("qwen3.6:35b", "a2")], &[], 90);
        look.claims = claims;
        t.tick(&look);
        let now = t.open_runs();
        assert_eq!(now.len(), 1, "{now:?}");
        assert_eq!(now[0].app, "app:Newsdesk");
        assert_eq!(now[0].model, "qwen3.6:35b");
    }

    #[test]
    fn forge_background_models_are_not_an_apps() {
        let mut t = Tracker::new();
        let conn = [("app:NewsletterHelper", 5002)];
        t.tick(&tick(0, &conn, &[("bge-m3:latest", "a1")], &["bge-m3"], 0));
        // Forge's own call names it without :latest.
        t.tick(&tick(2, &conn, &[("bge-m3:latest", "a2")], &["bge-m3"], 90));
        assert!(t.open_runs().is_empty(), "{:?}", t.open_runs());
    }

    #[test]
    fn an_app_using_ollama_becomes_a_run_with_its_model() {
        let mut t = Tracker::new();
        let models = [("gemma3:27b", "e1"), ("qwen3.8:27b", "f1")];
        assert!(t
            .tick(&tick(0, &[], &models, &["qwen3.8:27b"], 0))
            .is_empty());
        // Open WebUI asks gemma: its expires_at moves.
        t.tick(&tick(
            2,
            &[("docker:open-webui", 5001)],
            &[("gemma3:27b", "e2"), ("qwen3.8:27b", "f1")],
            &["qwen3.8:27b"],
            90,
        ));
        t.tick(&tick(
            4,
            &[("docker:open-webui", 5002)],
            &[("gemma3:27b", "e3"), ("qwen3.8:27b", "f2")],
            &["qwen3.8:27b"],
            90,
        ));
        let now = t.open_runs();
        assert_eq!(now.len(), 1);
        assert_eq!(now[0].model, "gemma3:27b");
        assert_eq!(now[0].requests, 2);
        // Half the power each, Forge being at work too: 400 W × 2 s / 2.
        assert!(
            (now[0].energy_wh - 2.0 * 400.0 * 2.0 / 3600.0 / 2.0).abs() < 1e-9,
            "{}",
            now[0].energy_wh
        );
        // Quiet for a minute and more: the run ends.
        assert!(t
            .tick(&tick(30, &[], &[("gemma3:27b", "e3")], &[], 0))
            .is_empty());
        let ended = t.tick(&tick(70, &[], &[("gemma3:27b", "e3")], &[], 0));
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].app, "docker:open-webui");
        assert_eq!(ended[0].started_at, at(2));
        assert_eq!(ended[0].ended_at, at(4));
        assert_eq!(ended[0].outcome, "done");
    }

    #[test]
    fn an_idle_connection_is_not_a_run() {
        let mut t = Tracker::new();
        t.tick(&tick(
            0,
            &[],
            &[("gemma3:27b", "e1"), ("phi4", "p1")],
            &[],
            0,
        ));
        for s in 1..5 {
            t.tick(&tick(
                s * 2,
                &[("proc:newsletter.exe", 6000)],
                &[("gemma3:27b", "e1"), ("phi4", "p1")],
                &[],
                0,
            ));
        }
        assert!(t.tick(&tick(100, &[], &[], &[], 0)).is_empty());
    }

    #[test]
    fn a_busy_gpu_with_no_model_loaded_is_not_the_apps_work() {
        let mut t = Tracker::new();
        t.tick(&tick(0, &[], &[], &[], 0));
        // An app that checks in every few minutes stays connected while
        // something else keeps the GPU busy; Ollama has nothing loaded.
        for s in 1..60 {
            t.tick(&tick(s * 2, &[("proc:newsletter.exe", 6000)], &[], &[], 30));
        }
        assert!(t.open_runs().is_empty(), "{:?}", t.open_runs());
        assert!(t.tick(&tick(300, &[], &[], &[], 0)).is_empty());
    }

    #[test]
    fn a_run_that_goes_quiet_keeps_its_last_work_time() {
        let mut t = Tracker::new();
        t.tick(&tick(0, &[], &[("gemma3:27b", "e1")], &[], 0));
        t.tick(&tick(
            2,
            &[("proc:app.exe", 6000)],
            &[("gemma3:27b", "e2")],
            &[],
            80,
        ));
        // Still connected, nothing asked, GPU quiet.
        for s in 2..40 {
            t.tick(&tick(
                s * 2,
                &[("proc:app.exe", 6000)],
                &[("gemma3:27b", "e2")],
                &[],
                0,
            ));
        }
        let now = t.open_runs();
        assert_eq!(now.len(), 1);
        assert_eq!(now[0].model, "gemma3:27b");
        assert_eq!(now[0].ended_at, at(2));
    }

    #[test]
    fn unknown_gpu_work_needs_a_minute() {
        let mut t = Tracker::new();
        for s in 0..20 {
            t.tick(&tick(s * 2, &[], &[], &[], 95));
        }
        assert!(
            t.tick(&tick(42, &[], &[], &[], 0)).is_empty(),
            "40 s is too short"
        );
        for s in 0..40 {
            t.tick(&tick(100 + s * 2, &[], &[], &[], 95));
        }
        let ended = t.tick(&tick(200, &[], &[], &[], 0));
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].app, UNKNOWN_GPU);
        assert!(ended[0].what.contains("vmmem"));
        // Forge at work is not unknown.
        let mut t = Tracker::new();
        for s in 0..60 {
            t.tick(&tick(s * 2, &[], &[], &["qwen3.8:27b"], 95));
        }
        assert!(t.tick(&tick(200, &[], &[], &[], 0)).is_empty());
    }
}
