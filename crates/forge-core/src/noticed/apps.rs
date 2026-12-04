//! Apps that keep the PC busy, noted while Forge watches.

use super::*;

/// Programs that kept the PC busy, a day at a time (written by the
/// service once a minute, see `note_busy`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BusyLog {
    /// Day (YYYY-MM-DD) → program → minutes it used a lot.
    pub days: BTreeMap<String, BTreeMap<String, BusyApp>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BusyApp {
    /// Minutes above a quarter of the CPU.
    pub cpu_minutes: u32,
    /// Minutes holding more than 8 GB of RAM.
    pub ram_minutes: u32,
    pub peak_ram_mb: u64,
}

/// A quarter of the whole CPU.
pub(super) const BUSY_CPU: f32 = 25.0;
/// 8 GB.
pub(super) const BUSY_RAM_MB: u64 = 8192;

pub(super) fn busy_path(data_dir: &Path) -> PathBuf {
    data_dir.join("noticed").join("busy.json")
}

/// Note which programs are busy now. Called once a minute; keeps a week.
pub fn note_busy(
    data_dir: &Path,
    reading: &crate::resources::Reading,
    today: NaiveDate,
) -> Result<()> {
    let busy: Vec<_> = reading
        .others
        .top
        .iter()
        .filter(|a| a.cpu_percent >= BUSY_CPU || a.ram_mb >= BUSY_RAM_MB)
        .collect();
    if busy.is_empty() {
        return Ok(());
    }
    let path = busy_path(data_dir);
    let mut log: BusyLog = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let day = log.days.entry(today.to_string()).or_default();
    for a in busy {
        let e = day.entry(a.name.clone()).or_default();
        if a.cpu_percent >= BUSY_CPU {
            e.cpu_minutes += 1;
        }
        if a.ram_mb >= BUSY_RAM_MB {
            e.ram_minutes += 1;
        }
        e.peak_ram_mb = e.peak_ram_mb.max(a.ram_mb);
    }
    let oldest = (today - Duration::days(7)).to_string();
    log.days.retain(|d, _| *d >= oldest);
    std::fs::create_dir_all(path.parent().expect("has a parent"))?;
    std::fs::write(&path, serde_json::to_vec(&log)?)?;
    Ok(())
}

/// Programs that crashed or hung, and programs that kept the CPU or RAM
/// busy for hours.
pub fn from_apps(data_dir: &Path, now: DateTime<Utc>) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("apps");
    let mut out = Vec::new();
    let events = match app_events() {
        Ok(e) => e,
        Err(e) => {
            checked.note = Some(format!("{e:#}"));
            Vec::new()
        }
    };
    if cfg!(windows) {
        checked
            .looked_at
            .push("Windows event log: crashes and hangs in the last week".into());
        checked
            .looked_at
            .push("crash dumps in the last week".into());
    }
    let mut crashes = crash_dumps(now);
    let mut hangs: HashMap<String, usize> = HashMap::new();
    let mut modules: HashMap<String, HashMap<String, usize>> = HashMap::new();
    let dumps = crashes.clone();
    let mut codes: HashMap<String, String> = HashMap::new();
    let mut from_log: HashMap<String, usize> = HashMap::new();
    for e in &events {
        if e.hang {
            *hangs.entry(e.app.clone()).or_insert(0) += 1;
        } else {
            *from_log.entry(e.app.clone()).or_insert(0) += 1;
            if let Some(m) = &e.module {
                *modules
                    .entry(e.app.clone())
                    .or_default()
                    .entry(m.clone())
                    .or_insert(0) += 1;
            }
            if let Some(c) = &e.code {
                codes.insert(e.app.clone(), c.clone());
            }
        }
    }
    // A crash is usually both logged and dumped; count the larger.
    for (app, n) in &from_log {
        let e = crashes.entry(app.clone()).or_insert(0);
        *e = (*e).max(*n);
    }
    for (app, n) in crashes {
        if n < 2 {
            continue;
        }
        let module = modules
            .get(&app)
            .and_then(|m| m.iter().max_by_key(|x| x.1))
            .map(|x| x.0.clone());
        let code = codes.get(&app).cloned();
        let mut what = Vec::new();
        if let Some(m) = &module {
            what.push(format!("failing part {m}"));
        }
        if let Some(c) = &code {
            what.push(format!("code {c}"));
        }
        let what = if what.is_empty() {
            String::new()
        } else {
            format!(" ({})", what.join(", "))
        };
        let mut evidence = Vec::new();
        if let Some(n) = from_log.get(&app) {
            evidence.push(Evidence::new(format!(
                "Windows event log: {n} \u{201c}Application Error\u{201d} events (ID 1000) in the last 7 days"
            )));
        }
        if let Some(n) = dumps.get(&app) {
            evidence.push(Evidence::new(format!(
                "{n} crash dump file(s) in %LOCALAPPDATA%\\CrashDumps from the last 7 days"
            )));
        }
        if let Some(m) = modules.get(&app) {
            let mut m: Vec<_> = m.iter().collect();
            m.sort_by_key(|x| std::cmp::Reverse(*x.1));
            for (part, k) in m.into_iter().take(3) {
                evidence.push(Evidence::new(format!("Failing part {part}: {k} time(s)")));
            }
        }
        if let Some(c) = &code {
            evidence.push(Evidence::new(format!("Last exception code {c}")));
        }
        out.push(Candidate {
            key: format!("apps:crash:{}", app.to_lowercase()),
            source: "apps".into(),
            kind: "app-crash".into(),
            title: format!("{app} crashed {n} times this week"),
            detail: format!("Windows logged the crashes{what}. A task can look up known causes and safe fixes; it changes nothing on the PC."),
            fix: format!(
                "{app} crashed {n} times on this Windows PC in the last week{what}. Search for known causes of this crash and list safe steps to fix it, most likely first (updates, drivers, settings, add-ons). Do not change anything on the PC; I will choose what to try."
            ),
            estimate: "About 5 min · reads the web".into(),
            weight: 0.5 + 0.05 * (n.min(6) as f64),
            evidence,
            outcome: format!("Starts a task that searches the web for known causes of {app} crashing this way and lists safe fixes, most likely first. It changes nothing on the PC; you pick what to try."),
            ..Default::default()
        });
    }
    for (app, n) in hangs {
        if n < 3 {
            continue;
        }
        out.push(Candidate {
            key: format!("apps:hang:{}", app.to_lowercase()),
            source: "apps".into(),
            kind: "app-hang".into(),
            title: format!("{app} stopped responding {n} times this week"),
            detail: "A task can look up why it freezes and what usually helps; it changes nothing on the PC.".into(),
            fix: format!(
                "{app} stopped responding {n} times on this Windows PC in the last week. Search for known causes of it freezing and list safe steps to fix it, most likely first. Do not change anything on the PC."
            ),
            estimate: "About 5 min · reads the web".into(),
            weight: 0.45,
            evidence: vec![Evidence::new(format!(
                "Windows event log: {n} \u{201c}Application Hang\u{201d} events (ID 1002) in the last 7 days"
            ))],
            outcome: format!("Starts a task that searches the web for why {app} freezes and lists what usually helps, most likely first. It changes nothing on the PC."),
            ..Default::default()
        });
    }
    // Programs that kept the PC busy.
    let log: BusyLog = std::fs::read(busy_path(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    checked
        .looked_at
        .push(format!("busy programs on {} day(s)", log.days.len()));
    let mut totals: BTreeMap<String, (u32, u32, u64, usize)> = BTreeMap::new();
    let mut per_day: BTreeMap<String, Vec<Evidence>> = BTreeMap::new();
    for (date, day) in &log.days {
        for (app, b) in day {
            let mut parts = Vec::new();
            if b.cpu_minutes > 0 {
                parts.push(format!("{} min above a quarter of the CPU", b.cpu_minutes));
            }
            if b.ram_minutes > 0 {
                parts.push(format!("{} min holding over 8 GB of RAM", b.ram_minutes));
            }
            parts.push(format!("peak {}", crate::resources::fmt_mb(b.peak_ram_mb)));
            per_day
                .entry(app.clone())
                .or_default()
                .push(Evidence::new(format!("{date}: {}", parts.join(", "))));
            let t = totals.entry(app.clone()).or_default();
            t.0 += b.cpu_minutes;
            t.1 += b.ram_minutes;
            t.2 = t.2.max(b.peak_ram_mb);
            if b.cpu_minutes >= 60 || b.ram_minutes >= 120 {
                t.3 += 1;
            }
        }
    }
    for (app, (cpu, ram, peak, days)) in totals {
        if days < 2 {
            continue;
        }
        let what = if cpu >= 60 {
            format!("used a quarter or more of the CPU for {} h", cpu / 60)
        } else {
            format!(
                "held {} of RAM for {} h",
                crate::resources::fmt_mb(peak),
                ram / 60
            )
        };
        out.push(Candidate {
            key: format!("apps:busy:{}", app.to_lowercase()),
            source: "apps".into(),
            kind: "app-busy".into(),
            title: format!("{app} {what} this week"),
            detail: format!("On {days} days. If it should be idle, a task can find out what it is doing and how to calm it down."),
            fix: format!(
                "On this Windows PC, {app} {what} over the last week, on {days} days. Find out what this program does in the background, whether that is normal, and safe settings that make it use less. Do not change anything on the PC."
            ),
            estimate: "About 5 min · reads the web".into(),
            weight: 0.4,
            evidence: per_day.remove(&app).unwrap_or_default(),
            outcome: format!("Starts a task that finds out what {app} does in the background, whether this much is normal, and which safe settings make it use less. It changes nothing on the PC."),
            ..Default::default()
        });
    }
    checked.found = out.len();
    Ok((out, checked))
}
