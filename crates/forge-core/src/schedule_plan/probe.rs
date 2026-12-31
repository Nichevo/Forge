//! Forge's own check before a schedule's run: read a web page, run a
//! command or look at a file, and start the model only when what it saw
//! changed. A watch that checks a page every hour then costs a model run
//! only on the hour the page changes, not 24 times a day.
//!
//! Only you set a check, from the Schedules page: a schedule a model makes
//! can't, so no command runs that you did not type.

use std::path::Path;

use sha2::{Digest, Sha256};

use super::*;

/// What Forge looks at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeKind {
    /// A web page's text (or a JSON API's reply).
    #[default]
    Url,
    /// What a command prints, run in the project's folder on this PC.
    Command,
    /// A file's contents, or a folder's file names, sizes and times.
    File,
}

/// A schedule's own check.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Probe {
    #[serde(default)]
    pub kind: ProbeKind,
    /// The address, command or path.
    pub target: String,
    /// Only the parts matching this pattern (a regular expression) count,
    /// such as a price or a version number, so a changed advert or clock
    /// on the page does not wake the model.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pattern: String,
}

/// Most of the text kept for comparing and showing.
const KEEP_CHARS: usize = 4_000;
/// Longest a check may take.
pub const PROBE_SECONDS: u64 = 60;

impl Probe {
    /// Checked when it is saved: a target, and a pattern that compiles.
    pub fn check(&self) -> Result<()> {
        if self.target.trim().is_empty() {
            anyhow::bail!("Forge's own check needs an address, command or path to look at");
        }
        if self.kind == ProbeKind::Url
            && !(self.target.starts_with("http://") || self.target.starts_with("https://"))
        {
            anyhow::bail!("the check's address must start with http:// or https://");
        }
        if !self.pattern.trim().is_empty() {
            regex::Regex::new(self.pattern.trim())
                .map_err(|e| anyhow::anyhow!("the check's pattern is not a valid pattern: {e}"))?;
        }
        Ok(())
    }

    /// In a few words, for the page and the run's brief.
    pub fn words(&self) -> String {
        let what = match self.kind {
            ProbeKind::Url => format!("the page {}", self.target.trim()),
            ProbeKind::Command => format!("the output of `{}`", self.target.trim()),
            ProbeKind::File => self.target.trim().to_string(),
        };
        if self.pattern.trim().is_empty() {
            what
        } else {
            format!("{what} (only text matching `{}`)", self.pattern.trim())
        }
    }

    /// Keep only what the pattern matches, one match a line.
    pub fn focus(&self, text: &str) -> String {
        let text = text.replace("\r\n", "\n");
        let p = self.pattern.trim();
        if p.is_empty() {
            return text.trim().to_string();
        }
        match regex::Regex::new(p) {
            Ok(re) => re
                .find_iter(&text)
                .map(|m| m.as_str().trim().to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            Err(_) => text.trim().to_string(),
        }
    }
}

/// Forge's own check from the window's schedule form: `probe` is
/// `{kind, target, pattern}`, or null / an empty target for none. Never
/// read from a model's create_schedule call.
pub fn probe_from_args(a: &Value) -> Result<Option<Probe>> {
    let Some(v) = a.get("probe").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let p: Probe = serde_json::from_value(v.clone())
        .map_err(|e| anyhow::anyhow!("Forge's own check is not readable: {e}"))?;
    if p.target.trim().is_empty() {
        return Ok(None);
    }
    p.check()?;
    Ok(Some(Probe {
        target: p.target.trim().to_string(),
        pattern: p.pattern.trim().to_string(),
        ..p
    }))
}

/// Whether a schedule's next run checks first: a probe is set, and the run
/// is a timetable run or a watch's check (not the full task after it).
pub fn needs_probe(plan: &Plan, state: &State) -> bool {
    plan.probe
        .as_ref()
        .is_some_and(|p| !p.target.trim().is_empty())
        && match plan.kind {
            Kind::Timetable => true,
            Kind::Watch => !state.then_stage,
            _ => false,
        }
}

/// Whether [`fire`] would start a run now, without changing anything.
pub fn is_due(
    store: &crate::store::Store,
    s: &crate::store::Schedule,
    now: DateTime<Utc>,
    min_gap: Duration,
) -> Result<bool> {
    use crate::store::TaskStatus;
    if !s.enabled && !s.state.paused_until.is_some_and(|t| now >= t) {
        return Ok(false);
    }
    if s.state.finished.is_some() {
        return Ok(false);
    }
    let batch = format!("schedule:{}", s.name);
    if store.tasks_in_batch(&batch)?.into_iter().any(|t| {
        matches!(
            t.status,
            TaskStatus::Queued
                | TaskStatus::Running
                | TaskStatus::Checking
                | TaskStatus::HandedBack
        )
    }) {
        return Ok(false);
    }
    let since = s.last_fired_at.unwrap_or(s.created_at);
    let cron_due = match (s.plan.kind.uses_cron(), s.cron_schedule()) {
        (true, Some(c)) => {
            if s.last_fired_at.is_some_and(|l| now - l < min_gap) && s.state.next_at.is_none() {
                None
            } else {
                crate::schedule::due_between(&c, since, now)
            }
        }
        _ => None,
    };
    Ok(due_now(&s.plan, &s.state, cron_due.is_some(), now))
}

/// Look: the text the probe sees now, focused by its pattern.
pub async fn look(
    probe: &Probe,
    folder: Option<&Path>,
    http: &reqwest::Client,
    secrets: &crate::secrets::Secrets,
) -> Result<String> {
    let raw = match probe.kind {
        ProbeKind::Url => {
            let resp = http
                .get(probe.target.trim())
                .timeout(std::time::Duration::from_secs(PROBE_SECONDS))
                .send()
                .await?;
            let status = resp.status();
            if !status.is_success() {
                anyhow::bail!("{} answered {status}", probe.target.trim());
            }
            let html = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|t| t.contains("html"));
            let bytes = resp.bytes().await?;
            let body = String::from_utf8_lossy(&bytes[..bytes.len().min(2_000_000)]).to_string();
            if html {
                crate::docs::html_to_text(&body).1
            } else {
                body
            }
        }
        ProbeKind::Command => {
            let dir = folder.ok_or_else(|| {
                anyhow::anyhow!("the schedule's project has no folder to run the check in; set one in the project's settings")
            })?;
            crate::tools::run_probe_command(dir, probe.target.trim(), secrets).await?
        }
        ProbeKind::File => {
            let p = Path::new(probe.target.trim());
            let p = if p.is_absolute() {
                p.to_path_buf()
            } else {
                folder
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "give the full path, or set a folder for the schedule's project"
                        )
                    })?
                    .join(p)
            };
            file_text(&p)?
        }
    };
    Ok(probe.focus(&secrets.redact(&raw)))
}

/// A file's text, or a folder's listing: names, sizes and change times.
fn file_text(p: &Path) -> Result<String> {
    if p.is_dir() {
        let mut rows = Vec::new();
        for e in std::fs::read_dir(p)?.flatten() {
            let m = e.metadata()?;
            let when = m
                .modified()
                .ok()
                .map(|t| {
                    DateTime::<Utc>::from(t)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default();
            rows.push(format!(
                "{}\t{}\t{when}",
                e.file_name().to_string_lossy(),
                m.len()
            ));
        }
        rows.sort();
        return Ok(rows.join("\n"));
    }
    let bytes = std::fs::read(p).map_err(|e| anyhow::anyhow!("reading {}: {e}", p.display()))?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

fn fingerprint(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    h.finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..16]
        .to_string()
}

/// What changed, in a few lines: those gone and those new.
pub fn change_words(before: &str, now: &str) -> String {
    let old: std::collections::HashSet<&str> = before.lines().map(str::trim).collect();
    let new: std::collections::HashSet<&str> = now.lines().map(str::trim).collect();
    let gone: Vec<&str> = before
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !new.contains(l))
        .take(15)
        .collect();
    let added: Vec<&str> = now
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !old.contains(l))
        .take(15)
        .collect();
    let mut out = String::new();
    if !gone.is_empty() {
        out.push_str("Gone:\n");
        for l in gone {
            out.push_str(&format!("- {}\n", crate::tools::truncate_middle(l, 300)));
        }
    }
    if !added.is_empty() {
        out.push_str("New:\n");
        for l in added {
            out.push_str(&format!("+ {}\n", crate::tools::truncate_middle(l, 300)));
        }
    }
    if out.is_empty() {
        out = "The same lines, in a different order or spacing.".into();
    }
    out
}

/// Record what the probe saw and say whether the model should run.
/// Unchanged: a skipped run is recorded ("no change") and nothing starts.
/// Changed, the first look, or a check that failed: the run starts, its
/// brief saying what changed (or why Forge could not tell).
pub fn settle_probe(
    store: &crate::store::Store,
    s: &mut crate::store::Schedule,
    now: DateTime<Utc>,
    seen: Result<String>,
) -> Result<bool> {
    let words = s.plan.probe.as_ref().map(Probe::words).unwrap_or_default();
    s.state.probe_checks += 1;
    s.state.probe_at = Some(now);
    let mut failed_again = false;
    let looked = seen.is_ok();
    let fire = match seen {
        Err(e) => {
            // The first failure runs the model, which can say what is
            // wrong. While it keeps failing, it doesn't run again each
            // time: a page that is down for a day would otherwise cost a
            // model run on every look.
            let again = !s.state.probe_error.is_empty();
            s.state.probe_error = format!("{e:#}");
            if again {
                s.state.probe_change.clear();
                failed_again = true;
                false
            } else {
                s.state.probe_change = format!(
                    "Forge's own check of {words} failed ({}), so it could not tell whether anything changed.",
                    s.state.probe_error
                );
                true
            }
        }
        Ok(text) => {
            s.state.probe_error.clear();
            let text: String = text.chars().take(KEEP_CHARS * 4).collect();
            let hash = fingerprint(&text);
            let first = s.state.probe_hash.is_empty();
            if !first && hash == s.state.probe_hash {
                s.state.probe_skipped += 1;
                s.state.probe_change.clear();
                false
            } else {
                s.state.probe_change = if first {
                    format!("Forge's own check of {words} looked for the first time; from now on the model only runs when it changes. What it sees now:\n{}",
                        crate::tools::truncate_middle(&text, 1_500))
                } else {
                    s.state.probe_changed_at = Some(now);
                    format!(
                        "Forge's own check of {words} saw a change since {}:\n{}",
                        s.state
                            .probe_seen_at
                            .map(|t| t.with_timezone(&Local).format("%a %d %b %H:%M").to_string())
                            .unwrap_or_else(|| "the last look".into()),
                        change_words(&s.state.probe_value, &text)
                    )
                };
                s.state.probe_hash = hash;
                s.state.probe_value = text.chars().take(KEEP_CHARS).collect();
                true
            }
        }
    };
    // "Changed since" counts from the last look that worked.
    if looked {
        s.state.probe_seen_at = Some(now);
    }
    if !fire {
        let note = if failed_again {
            format!(
                "Forge's own check of {words} failed again ({}), so no model run until it works.",
                s.state.probe_error
            )
        } else {
            format!("No change in {words}, so no model run.")
        };
        store.add_schedule_run(s.id, None, s.state.runs, "check", Outcome::Skipped, &note)?;
        store.set_schedule_fired(s.id, now)?;
        if s.plan.kind == Kind::Watch {
            s.state.next_at = None;
        }
    }
    store.set_schedule_state(s.id, &s.state)?;
    Ok(fire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_keeps_only_what_counts() {
        let p = Probe {
            kind: ProbeKind::Url,
            target: "https://example.com".into(),
            pattern: r"\$\d+(\.\d\d)?".into(),
        };
        p.check().unwrap();
        assert_eq!(
            p.focus("Ad of the day\nPrice: $129.00 today\nClock 10:31"),
            "$129.00"
        );
        assert_eq!(
            p.focus("Another ad\nPrice: $129.00 today\nClock 10:32"),
            "$129.00"
        );
        let bad = Probe {
            pattern: "(".into(),
            ..p.clone()
        };
        assert!(bad.check().is_err());
        let no_scheme = Probe {
            target: "example.com".into(),
            ..p
        };
        assert!(no_scheme.check().is_err());
    }

    #[test]
    fn change_words_lists_gone_and_new_lines() {
        let w = change_words("v1.2\nstable", "v1.3\nstable");
        assert!(w.contains("- v1.2"));
        assert!(w.contains("+ v1.3"));
        assert!(!w.contains("stable"));
    }

    #[test]
    fn only_timetables_and_watch_checks_probe_first() {
        let mut plan = Plan {
            kind: Kind::Watch,
            probe: Some(Probe {
                kind: ProbeKind::File,
                target: "notes.txt".into(),
                pattern: String::new(),
            }),
            ..Default::default()
        };
        let mut st = State::default();
        assert!(needs_probe(&plan, &st));
        st.then_stage = true;
        assert!(
            !needs_probe(&plan, &st),
            "the full task after it is true runs"
        );
        plan.kind = Kind::Retry;
        assert!(!needs_probe(&plan, &State::default()));
        plan.kind = Kind::Timetable;
        assert!(needs_probe(&plan, &State::default()));
    }

    #[test]
    fn the_model_runs_only_when_the_page_changes() {
        let store = crate::store::Store::open_in_memory().unwrap();
        let now: DateTime<Utc> = "2026-12-08T10:00:00Z".parse().unwrap();
        let plan = Plan {
            kind: Kind::Watch,
            done_when: "the price drops".into(),
            probe: Some(Probe {
                kind: ProbeKind::Url,
                target: "https://example.com/item".into(),
                pattern: String::new(),
            }),
            ..Default::default()
        };
        store
            .add_schedule_with(
                "price",
                "0 * * * *",
                &crate::store::TaskTemplate {
                    project: "default".into(),
                    title: "Price".into(),
                    spec: "Tell me".into(),
                    ..Default::default()
                },
                &plan,
            )
            .unwrap();
        let mut s = store.get_schedule("price").unwrap().unwrap();
        assert!(
            settle_probe(&store, &mut s, now, Ok("$129".into())).unwrap(),
            "first look runs"
        );
        assert!(s.state.probe_change.contains("first time"));
        assert!(
            !settle_probe(&store, &mut s, now, Ok("$129".into())).unwrap(),
            "same: no run"
        );
        assert_eq!(s.state.probe_skipped, 1);
        assert!(
            settle_probe(&store, &mut s, now, Ok("$99".into())).unwrap(),
            "changed: runs"
        );
        assert!(s.state.probe_change.contains("+ $99"));
        assert!(settle_probe(&store, &mut s, now, Err(anyhow::anyhow!("timed out"))).unwrap());
        assert!(s.state.probe_change.contains("could not tell"));
        assert!(
            !settle_probe(&store, &mut s, now, Err(anyhow::anyhow!("timed out"))).unwrap(),
            "failing again: no run"
        );
        assert!(
            !settle_probe(&store, &mut s, now, Ok("$99".into())).unwrap(),
            "working again and unchanged since the last good look: no run"
        );
        assert!(s.state.probe_error.is_empty());
        let runs = store.schedule_runs(s.id, 10).unwrap();
        assert!(runs
            .iter()
            .any(|r| r.outcome == "skipped" && r.note.contains("No change")));
    }
}
