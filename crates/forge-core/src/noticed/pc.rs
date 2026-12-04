//! What Forge notices on the PC: app crashes from the event log and crash dumps.

use super::*;

/// A drive filling up, and models nobody has used for a month.
pub fn from_pc(
    store: &Store,
    data_dir: &Path,
    now: DateTime<Utc>,
) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("pc");
    let mut out = Vec::new();
    // Models with no run for 30 days.
    let runs = store.list_runs(None)?;
    let mut last_used: HashMap<String, DateTime<Utc>> = HashMap::new();
    for r in &runs {
        let e = last_used.entry(r.model.clone()).or_insert(r.started_at);
        if r.started_at > *e {
            *e = r.started_at;
        }
    }
    let month = now - Duration::days(30);
    let mut unused: Vec<(String, u64)> = store
        .list_models(None)?
        .into_iter()
        .filter(|m| m.first_seen < month && last_used.get(&m.name).is_none_or(|t| *t < month))
        .filter_map(|m| m.size_mb.map(|s| (m.name, s)))
        .collect();
    let model_line = |(name, mb): &(String, u64)| {
        let e = Evidence::new(format!(
            "{name}: {}, {}",
            crate::resources::fmt_mb(*mb),
            if last_used.contains_key(name) {
                "last ran"
            } else {
                "never ran in Forge"
            }
        ))
        .link("#/models");
        match last_used.get(name) {
            Some(t) => e.at(*t),
            None => e,
        }
    };
    unused.sort_by_key(|u| std::cmp::Reverse(u.1));
    checked
        .looked_at
        .push("models and when each last ran".into());
    let unused_mb: u64 = unused.iter().map(|u| u.1).sum();
    // Drives.
    let disks = sysinfo::Disks::new_with_refreshed_list();
    checked.looked_at.push("free space on each drive".into());
    for d in disks.list() {
        let total = d.total_space();
        if total < 10 << 30 {
            continue;
        }
        let used = total.saturating_sub(d.available_space());
        let pct = (used as f64 * 100.0 / total as f64).round() as u64;
        if pct < 90 {
            continue;
        }
        let name = d.mount_point().display().to_string();
        let holds_data = data_dir.starts_with(d.mount_point());
        let mut detail = format!(
            "{} GB free of {} GB.",
            d.available_space() >> 30,
            total >> 30
        );
        let mut evidence = vec![Evidence::new(format!(
            "{name}: {} GB used, {} GB free, {} GB in all",
            used >> 30,
            d.available_space() >> 30,
            total >> 30
        ))];
        if holds_data {
            evidence.push(Evidence::new("Forge's data and models are on this drive"));
            evidence.extend(unused.iter().take(5).map(model_line));
        }
        if holds_data && unused_mb > 0 {
            detail.push_str(&format!(
                " {} models unused for 30+ days take {}. Remove them from the Models page; it shows the list first.",
                unused.len(),
                crate::resources::fmt_mb(unused_mb)
            ));
        }
        out.push(Candidate {
            key: format!("pc:disk:{name}"),
            source: "pc".into(),
            kind: "disk".into(),
            title: format!("{name} is {pct}% full"),
            detail,
            link: Some(if holds_data { "#/models" } else { "#/system" }.into()),
            weight: if pct >= 95 { 0.85 } else { 0.6 },
            evidence,
            outcome: if holds_data && unused_mb > 0 {
                "Nothing to run. Show me opens the Models page, which lists what each unused model takes before you remove any. Forge deletes nothing by itself.".into()
            } else {
                "Nothing to run. Show me opens This PC with the drives. Forge deletes nothing by itself.".into()
            },
            ..Default::default()
        });
    }
    if !unused.is_empty() && unused_mb >= 4096 {
        let names: Vec<String> = unused.iter().take(5).map(|u| u.0.clone()).collect();
        out.push(Candidate {
            key: "pc:unused-models".into(),
            source: "pc".into(),
            kind: "unused-models".into(),
            title: format!(
                "{} models unused for 30+ days take {}",
                unused.len(),
                crate::resources::fmt_mb(unused_mb)
            ),
            detail: format!(
                "{}. Remove them from the Models page; it shows the list first.",
                names.join(", ")
            ),
            link: Some("#/models".into()),
            weight: 0.35,
            evidence: unused.iter().take(10).map(model_line).collect(),
            outcome: "Nothing to run. Show me opens the Models page, which lists these with their sizes; you choose what to remove there.".into(),
            ..Default::default()
        });
    }
    checked.found = out.len();
    Ok((out, checked))
}

/// One crash or hang of a program.
#[derive(Debug, Clone, PartialEq)]
pub struct AppEvent {
    pub app: String,
    pub hang: bool,
    /// The part that failed, for a crash (a DLL), when known.
    pub module: Option<String>,
    pub code: Option<String>,
}

/// Crashes and hangs in the text `wevtutil qe Application /f:text` prints
/// (events 1000 "Application Error" and 1002 "Application Hang").
pub fn parse_app_events(text: &str) -> Vec<AppEvent> {
    let mut out = Vec::new();
    for block in text.split("Event[").skip(1) {
        let field = |name: &str| {
            block.lines().find_map(|l| {
                let l = l.trim();
                l.strip_prefix(name).map(|v| v.trim().to_string())
            })
        };
        let id = field("Event ID:").unwrap_or_default();
        let desc_start = block
            .find("Description:")
            .map(|i| &block[i + 12..])
            .unwrap_or("");
        let desc_field = |name: &str| {
            desc_start.lines().find_map(|l| {
                let l = l.trim();
                l.strip_prefix(name)
                    .map(|v| v.trim().trim_end_matches(',').to_string())
            })
        };
        match id.as_str() {
            "1000" => {
                if let Some(app) = desc_field("Faulting application name:") {
                    let app = app.split(',').next().unwrap_or_default().trim().to_string();
                    let module = desc_field("Faulting module name:")
                        .map(|m| m.split(',').next().unwrap_or_default().trim().to_string());
                    out.push(AppEvent {
                        app,
                        hang: false,
                        module,
                        code: desc_field("Exception code:"),
                    });
                }
            }
            "1002" => {
                let line = desc_start
                    .lines()
                    .map(str::trim)
                    .find(|l| l.starts_with("The program "));
                if let Some(l) = line {
                    let app = l["The program ".len()..]
                        .split_whitespace()
                        .next()
                        .unwrap_or_default();
                    if !app.is_empty() {
                        out.push(AppEvent {
                            app: app.to_string(),
                            hang: true,
                            module: None,
                            code: None,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Crash and hang events from the last week, from the Windows event log.
#[cfg(windows)]
pub(super) fn app_events() -> Result<Vec<AppEvent>> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("wevtutil")
        .args([
            "qe",
            "Application",
            "/q:*[System[(EventID=1000 or EventID=1002) and TimeCreated[timediff(@SystemTime) <= 604800000]]]",
            "/f:text",
            "/c:300",
            "/rd:true",
        ])
        .creation_flags(0x0800_0000)
        .output()
        .context("could not read the Windows event log")?;
    Ok(parse_app_events(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(not(windows))]
pub(super) fn app_events() -> Result<Vec<AppEvent>> {
    Ok(Vec::new())
}

/// Crash dumps Windows kept in the last week, by program.
pub(super) fn crash_dumps(now: DateTime<Utc>) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("CrashDumps"))
    else {
        return out;
    };
    let Ok(read) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in read.flatten() {
        let Ok(m) = e.metadata() else { continue };
        let recent = m
            .modified()
            .map(|t| now - DateTime::<Utc>::from(t) < Duration::days(7))
            .unwrap_or(false);
        if !recent {
            continue;
        }
        // Dumps are named like app.exe.1234.dmp.
        let name = e.file_name().to_string_lossy().to_string();
        if let Some(i) = name.to_lowercase().find(".exe") {
            *out.entry(name[..i + 4].to_string()).or_insert(0) += 1;
        }
    }
    out
}
