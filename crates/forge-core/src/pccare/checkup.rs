//! The checkup: settings and states that hold the PC back, each with a
//! plain fix. Built from one look at the PC ([`Facts`]), the graphics
//! card ([`GpuHealth`] and its daily [`Tally`]), the drives, the Windows
//! event logs and the network.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;

use super::drives::Row;
use super::facts::Facts;
use super::gpu::{GpuHealth, Tally};
use super::network::{Holder, MANY_CONNECTIONS};
use super::{open, Finding, Fix, Level};
use crate::winlog::LogEvent;

/// A program crashing or failing to start over and over.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Loop {
    pub app: String,
    pub kind: String,
    pub count: u64,
    pub last: DateTime<Utc>,
    /// The .NET Desktop Runtime major version it asks for, when it says.
    pub dotnet: Option<u32>,
}

/// Crashes this many times in a week make a loop.
pub const LOOP_COUNT: u64 = 50;

/// The .NET version a "missing parts" message asks for.
pub fn dotnet_wanted(message: &str) -> Option<u32> {
    let l = message.to_lowercase();
    for key in [
        "windowsdesktop.app', version '",
        "windowsdesktop.app\", version \"",
        ".net desktop runtime ",
        ".net ",
    ] {
        if let Some(i) = l.find(key) {
            let rest = &l[i + key.len()..];
            let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(v) = n.parse::<u32>() {
                if (5..=20).contains(&v) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// Programs that crashed or couldn't start many times in the events given
/// (the last week, say).
pub fn loops(events: &[LogEvent]) -> Vec<Loop> {
    let mut by: std::collections::BTreeMap<(String, String), Loop> = Default::default();
    for e in events {
        if !matches!(
            e.kind.as_str(),
            "app_crash" | "app_hang" | "app_missing_parts" | "service_crash"
        ) || e.subject.is_empty()
        {
            continue;
        }
        let l = by
            .entry((e.subject.clone(), e.kind.clone()))
            .or_insert(Loop {
                app: e.subject.clone(),
                kind: e.kind.clone(),
                count: 0,
                last: e.at,
                dotnet: None,
            });
        l.count += e.count();
        l.last = l.last.max(e.at);
        if l.dotnet.is_none() {
            l.dotnet = dotnet_wanted(&e.message);
        }
    }
    let mut out: Vec<Loop> = by.into_values().filter(|l| l.count >= LOOP_COUNT).collect();
    out.sort_by_key(|l| std::cmp::Reverse(l.count));
    out
}

/// What the checkup works from.
#[derive(Default)]
pub struct Inputs<'a> {
    pub facts: Option<&'a Facts>,
    pub gpus: &'a [GpuHealth],
    pub tally: Option<&'a Tally>,
    pub drives: &'a [Row],
    pub drives_checked: bool,
    pub loops: &'a [Loop],
    pub holders: &'a [Holder],
    pub disk_free: &'a [(String, u64, u64)],
}

const PLAN_SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";
const PLAN_HIGH: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
const PLAN_ULTIMATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";
const PLAN_BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";

/// Speeds memory runs at when XMP or EXPO is off (JEDEC defaults).
const DEFAULT_SPEEDS: [u32; 9] = [2133, 2400, 2666, 2933, 3200, 4800, 5200, 5600, 6400];

/// Every finding, fine ones too.
pub fn findings(i: &Inputs, now: DateTime<Utc>) -> Vec<Finding> {
    let mut out = Vec::new();
    if let Some(f) = i.facts {
        displays(f, &mut out);
        power(f, &mut out);
        memory(f, &mut out);
        gaming(f, &mut out);
        windows(f, now, &mut out);
        startup(f, &mut out);
        driver_age(f, now, &mut out);
        devices(f, &mut out);
        couldnt(f, &mut out);
    }
    graphics(i.gpus, i.tally, now, &mut out);
    out.extend(super::drives::findings(i.drives, i.drives_checked));
    for l in i.loops {
        out.push(crash_loop(l));
    }
    for h in i
        .holders
        .iter()
        .filter(|h| h.connections >= MANY_CONNECTIONS)
    {
        out.push(
            Finding::new(&format!("conns:{}", h.name), "network", Level::Look,
                format!("{} holds {} network connections", h.name, h.connections),
                format!("Windows has about 16,000 ports for outgoing connections, and one program holding thousands ({} of them closed and not yet let go) can run them out: other programs then can't connect. Restarting {} lets them go; if it keeps growing, update it.", h.waiting, h.name))
                .with(Fix::Link { label: "See network".into(), href: "#/hardware".into() }),
        );
    }
    for (drive, free, total) in i.disk_free {
        if *total > 0 && free * 10 < *total {
            out.push(Finding::new(&format!("free:{drive}"), "drives", Level::Look,
                format!("{drive} is {}% full", 100 - free * 100 / total),
                "A nearly full drive slows down (SSDs need free space to stay fast) and Windows updates can fail. Storage Sense or Disk Clean-up frees space; Forge's Models page shows models you haven't used.")
                .with(open("Open Storage", "ms-settings:storagesense")));
        }
    }
    out
}

/// Devices Device Manager reports a problem with, in plain words. Not
/// plugged in (Code 45) is left out; turned off on purpose (22) is only
/// worth a look.
fn devices(f: &Facts, out: &mut Vec<Finding>) {
    let Some(list) = &f.devices else { return };
    let mut bad = 0;
    for d in list
        .iter()
        .filter(|d| d.present && d.code != 0 && d.code != 45)
    {
        let ex = super::codes::device(d.code);
        let name = if d.name.trim().is_empty() {
            "A device"
        } else {
            d.name.trim()
        };
        let level = if d.code == 22 {
            Level::Look
        } else {
            Level::Fix
        };
        if level == Level::Fix {
            bad += 1;
        }
        out.push(
            Finding::new(
                &format!("device:{}", d.id),
                "devices",
                level,
                format!("{name}: {} in Device Manager", ex.code),
                format!("{} {}", ex.meaning, ex.try_this),
            )
            .with(Fix::Link {
                label: "Look into it".into(),
                href: "#/trouble/devices".into(),
            }),
        );
    }
    if bad == 0 {
        out.push(Finding::new(
            "devices",
            "devices",
            Level::Ok,
            "No devices report a problem",
            "",
        ));
    }
}

/// The parts of the look that failed: Forge couldn't check them, which is
/// not the same as fine.
fn couldnt(f: &Facts, out: &mut Vec<Finding>) {
    const AREAS: &[(&str, &str, &str)] = &[
        ("displays", "display", "the screens' refresh rates"),
        ("power plan", "power", "the power plan"),
        ("memory", "memory", "the memory's speed"),
        ("TRIM", "drives", "whether TRIM is on"),
        ("event logs", "windows", "the event logs' size"),
        ("start-up apps", "apps", "the start-up apps"),
        ("Windows", "windows", "when Windows last started"),
        ("BIOS", "windows", "the BIOS version"),
        ("programs", "apps", "the installed programs"),
        ("Windows updates", "windows", "the Windows updates"),
        ("drives", "drives", "the drives' health"),
        ("graphics driver", "graphics", "the graphics driver"),
        ("devices", "devices", "Device Manager's problem list"),
    ];
    for part in &f.failed {
        let (name, why) = part.split_once(": ").unwrap_or((part.as_str(), ""));
        let (area, what) = AREAS
            .iter()
            .find(|(n, ..)| *n == name)
            .map(|(_, a, w)| (*a, *w))
            .unwrap_or(("windows", name));
        let admin = why.to_lowercase().contains("denied");
        out.push(Finding::new(
            &format!("unknown:{name}"),
            area,
            Level::Unknown,
            format!("Couldn't check {what}"),
            format!(
                "Windows said: {}. Forge doesn't count this as fine.{}",
                if why.is_empty() {
                    "no reason given"
                } else {
                    why
                },
                if admin {
                    " Reading it needs administrator rights, which the checkup doesn't use."
                } else {
                    ""
                }
            ),
        ));
    }
}

fn displays(f: &Facts, out: &mut Vec<Finding>) {
    let mut fine = Vec::new();
    for d in &f.displays {
        if d.max_hz > d.hz + 5 && d.hz > 0 {
            let which = if d.primary {
                "Your main screen".to_string()
            } else {
                format!("Your screen {}", d.name)
            };
            out.push(Finding::new(&format!("hz:{}", d.name), "display", if d.primary { Level::Fix } else { Level::Look },
                format!("{which} runs at {} Hz but can do {} Hz", d.hz, d.max_hz),
                "Games and the desktop look less smooth than they could. In Display › Advanced display, pick the highest refresh rate. If it isn't offered, use a DisplayPort cable or the cable that came with the screen.")
                .with(open("Open setting", "ms-settings:display-advanced")));
        } else if d.hz > 0 {
            fine.push(format!("{} Hz", d.hz));
        }
    }
    if !fine.is_empty() && !out.iter().any(|x| x.area == "display") {
        out.push(Finding::new(
            "hz",
            "display",
            Level::Ok,
            format!("Screens at their best refresh rate ({})", fine.join(", ")),
            "",
        ));
    }
}

fn power(f: &Facts, out: &mut Vec<Finding>) {
    let Some(p) = &f.power_plan else { return };
    let l = p.to_lowercase();
    let name = p
        .rsplit_once('(')
        .map(|(_, n)| n.trim_end_matches(')').trim().to_string())
        .unwrap_or_else(|| "Custom".into());
    if l.contains(PLAN_SAVER) {
        out.push(Finding::new("power", "power", Level::Fix, "Power plan: Power saver",
            "Power saver holds the CPU back to save energy. On a desktop, Balanced or High performance lets it run at full speed when needed.")
            .with(open("Open setting", "ms-settings:powersleep")));
    } else if l.contains(PLAN_BALANCED) {
        out.push(Finding::new("power", "power", Level::Ok, "Power plan: Balanced", "Fine for modern desktops: the CPU still boosts to full speed under load. High performance keeps clocks up all the time and uses more power."));
    } else if l.contains(PLAN_HIGH) || l.contains(PLAN_ULTIMATE) {
        out.push(Finding::new(
            "power",
            "power",
            Level::Ok,
            format!("Power plan: {name}"),
            "",
        ));
    } else {
        out.push(Finding::new(
            "power",
            "power",
            Level::Ok,
            format!("Power plan: {name}"),
            "A custom or vendor plan.",
        ));
    }
}

fn memory(f: &Facts, out: &mut Vec<Finding>) {
    let speeds: Vec<(u32, u32)> = f
        .ram
        .iter()
        .filter_map(|r| Some((r.speed?, r.configured?)))
        .filter(|(s, c)| *s > 0 && *c > 0)
        .collect();
    let Some(&(rated, runs)) = speeds.iter().min_by_key(|(_, c)| *c) else {
        return;
    };
    let total: f64 = f.ram.iter().filter_map(|r| r.gb).sum();
    let steps = Fix::Steps {
        label: "Show steps".into(),
        steps: vec![
            "Restart and open the BIOS (usually Delete or F2 as the PC starts).".into(),
            "Find XMP (Intel) or EXPO (AMD), often on the first page or under Overclocking or Ai Tweaker.".into(),
            "Turn on Profile 1, save and restart. If the PC won't start, it goes back by itself after a few tries.".into(),
        ],
    };
    if runs * 100 < rated * 95 {
        out.push(Finding::new("ram", "memory", Level::Fix,
            format!("RAM runs at {runs} MT/s, rated for {rated}"),
            "The modules can run faster than they do. Turning on XMP or EXPO in the BIOS sets their rated speed. Forge can't do this one for you.")
            .with(steps));
    } else if DEFAULT_SPEEDS.contains(&runs) && (4800..=5600).contains(&runs) {
        out.push(Finding::new("ram", "memory", Level::Look,
            format!("RAM runs at {runs} MT/s, the safe default for DDR5"),
            format!("Gaming kits are usually rated faster (6000 MT/s or more) but start at the default until XMP or EXPO is turned on in the BIOS. Windows can't see a kit's XMP speed, so check the box or the part number{}. If it says {runs}, all is well.",
                f.ram.iter().find_map(|r| r.part.clone().filter(|p| !p.is_empty())).map(|p| format!(" ({p})")).unwrap_or_default()))
            .with(steps));
    } else {
        out.push(Finding::new(
            "ram",
            "memory",
            Level::Ok,
            format!(
                "RAM at {runs} MT/s{}",
                if total > 0.0 {
                    format!(", {total:.0} GB")
                } else {
                    String::new()
                }
            ),
            "",
        ));
    }
}

fn gaming(f: &Facts, out: &mut Vec<Finding>) {
    match f.game_mode {
        Some(0) => out.push(Finding::new("game_mode", "gaming", Level::Fix, "Game Mode is off",
            "Game Mode stops Windows Update installing drivers and showing restart prompts while you play, and gives the game priority.")
            .with(open("Open setting", "ms-settings:gaming-gamemode"))),
        _ => out.push(Finding::new("game_mode", "gaming", Level::Ok, "Game Mode on", "")),
    }
    match f.hags {
        Some(1) => out.push(Finding::new("hags", "gaming", Level::Look, "Hardware GPU scheduling is off",
            "It lets the graphics card manage its own memory, which cuts a little delay and is needed for DLSS Frame Generation.")
            .with(open("Open setting", "ms-settings:display-advancedgraphics"))),
        Some(2) => out.push(Finding::new("hags", "gaming", Level::Ok, "Hardware GPU scheduling on", "")),
        _ => {}
    }
    match f.dvr_background {
        Some(1) => out.push(Finding::new("dvr", "gaming", Level::Look, "Windows records your games in the background",
            "Record what happened keeps the last minutes of every game, which costs some frames and disk writes all the time. Turn it off if you don't use it.")
            .with(open("Open setting", "ms-settings:gaming-gamedvr"))),
        _ => out.push(Finding::new("dvr", "gaming", Level::Ok, "Background game recording off", "")),
    }
    if f.memory_integrity == Some(1) {
        out.push(Finding::new("vbs", "gaming", Level::Ok, "Memory integrity on",
            "Core isolation keeps drivers from being tampered with. It can cost a few percent in some games; Forge leaves it to you, since it's a security setting."));
    }
}

fn windows(f: &Facts, now: DateTime<Utc>, out: &mut Vec<Finding>) {
    if let Some(boot) = f.boot {
        let days = (now - boot).num_days();
        if days >= 14 {
            out.push(Finding::new("uptime", "windows", Level::Look, format!("Windows has been running for {days} days"),
                "A restart finishes installing updates and drivers, and lets go of memory that programs leaked. Restart when it suits you."));
        }
    }
    if let Some(t) = &f.trim {
        if t.contains("= 1") {
            out.push(Finding::new("trim", "drives", Level::Fix, "TRIM is off for your SSDs",
                "Without TRIM, SSDs slow down as they fill and wear out sooner. Turning it on is one command; Windows asks you to OK it.")
                .with(Fix::Run { label: "Turn on".into(), command: "fsutil behavior set DisableDeleteNotify 0".into(), admin: true, what: "Turns TRIM back on for NTFS drives.".into() }));
        } else if t.contains("= 0") {
            out.push(Finding::new(
                "trim",
                "drives",
                Level::Ok,
                "SSDs get TRIM",
                "",
            ));
        }
    }
    for l in &f.logs {
        let (Some(max), Some(size)) = (l.max_bytes, l.file_bytes) else {
            continue;
        };
        if max < 100 * 1024 * 1024 && size * 100 >= max * 95 {
            out.push(Finding::new(&format!("log:{}", l.name), "windows", Level::Look,
                format!("Windows' {} log is full at {} MB", l.name, max / (1024 * 1024)),
                "Older events are being thrown away, so Windows events (and Forge) can only look back a short way. 100 MB keeps months of history.")
                .with(Fix::Run { label: "Make it 100 MB".into(), command: format!("wevtutil sl {} /ms:104857600", l.name), admin: true, what: format!("Lets the {} log grow to 100 MB.", l.name) }));
        }
    }
}

fn startup(f: &Facts, out: &mut Vec<Finding>) {
    let on: Vec<&str> = f
        .startup
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.name.as_str())
        .collect();
    if on.len() >= 15 {
        out.push(Finding::new("startup", "apps", Level::Look, format!("{} apps start with Windows", on.len()),
            "Each one slows the start and keeps running in the background. Turn off the ones you don't need straight away; they still work when you open them.")
            .with(open("Open Startup apps", "ms-settings:startupapps")));
    } else if !f.startup.is_empty() {
        out.push(Finding::new(
            "startup",
            "apps",
            Level::Ok,
            format!("{} start-up apps", on.len()),
            "",
        ));
    }
}

fn driver_age(f: &Facts, now: DateTime<Utc>, out: &mut Vec<Finding>) {
    let Some(v) = f.video.iter().find(|v| v.name.contains("NVIDIA")) else {
        return;
    };
    let Some(date) = v
        .driver_date
        .as_deref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
    else {
        return;
    };
    let days = (now.date_naive() - date).num_days();
    let ver = super::changes::nvidia_version(&v.driver).unwrap_or_else(|| v.driver.clone());
    if days > 180 {
        out.push(Finding::new("driver_age", "graphics", Level::Look, format!("NVIDIA driver {ver} is {} months old", days / 30),
            "New drivers bring speed-ups for new games and fixes. If this one is stable for you, there's no rush.")
            .with(open("Get the latest", "https://www.nvidia.com/en-us/drivers/")));
    } else {
        out.push(Finding::new(
            "driver_age",
            "graphics",
            Level::Ok,
            format!("NVIDIA driver {ver}, {days} days old"),
            "",
        ));
    }
}

fn graphics(gpus: &[GpuHealth], tally: Option<&Tally>, now: DateTime<Utc>, out: &mut Vec<Finding>) {
    let Some(g) = gpus.first() else { return };
    match g.rebar_on() {
        Some(false) => out.push(Finding::new("rebar", "graphics", Level::Look, "Resizable BAR is off",
            "It lets the CPU reach all of the graphics card's memory at once, worth a few frames in many games.")
            .with(Fix::Steps { label: "Show steps".into(), steps: vec![
                "Open the BIOS as the PC starts.".into(),
                "Turn on \"Above 4G Decoding\" and \"Re-Size BAR Support\" (often under PCI Subsystem or Advanced).".into(),
                "Windows must start in UEFI mode, not CSM/Legacy. Save and restart.".into()] })),
        Some(true) => out.push(Finding::new("rebar", "graphics", Level::Ok, "Resizable BAR on", "")),
        None => {}
    }
    let week = tally.map(|t| t.since((now - Duration::days(7)).date_naive()));
    if let (Some(w), Some(wmax)) = (g.pcie_width, g.pcie_width_max) {
        let narrow = week.as_ref().and_then(|d| d.busy_width).unwrap_or(w);
        if narrow < wmax && (g.busy() || week.as_ref().is_some_and(|d| d.busy > 0)) {
            out.push(Finding::new("pcie_width", "graphics", Level::Fix, format!("The graphics card runs on x{narrow} lanes, not x{wmax}"),
                "It has fewer PCIe lanes than it can use. It may be in the second slot, sharing lanes with an M.2 drive, or not fully seated.")
                .with(Fix::Steps { label: "Show steps".into(), steps: vec![
                    "Check the card is in the top full-length slot, pushed fully in with the latch closed.".into(),
                    "Look up the motherboard manual: some M.2 slots take lanes from the graphics slot.".into(),
                    "In the BIOS, set the PCIe slot to Auto or the highest generation.".into()] }));
        }
    }
    if let (Some(max_gen), Some(d)) = (g.pcie_gen_max, week.as_ref()) {
        if let Some(gen) = d.busy_gen {
            if gen < max_gen {
                out.push(Finding::new("pcie_gen", "graphics", Level::Look, format!("The graphics card ran at PCIe {gen}.0 while busy, not {max_gen}.0"),
                    "Under load it should run at its full speed. A riser cable, the BIOS slot setting or the slot itself can hold it back.")
                    .with(Fix::Steps { label: "Show steps".into(), steps: vec![
                        "In the BIOS, set the graphics slot's PCIe speed to Auto or Gen 5.".into(),
                        "If the card is on a riser cable, check it's rated for this PCIe generation.".into()] }));
            } else if d.busy > 0 {
                out.push(Finding::new(
                    "pcie",
                    "graphics",
                    Level::Ok,
                    format!(
                        "Graphics card on PCIe {gen}.0 x{}",
                        d.busy_width.or(g.pcie_width).unwrap_or(16)
                    ),
                    "",
                ));
            }
        }
    }
    if let Some(d) = &week {
        let brake = d.held.get("power_brake").copied().unwrap_or(0);
        if brake > 0 {
            out.push(Finding::new("power_brake", "graphics", Level::Fix, "The graphics card hit its power brake this week",
                "The power supply or cable told the card to slow right down. On a 5090 that most often means the 16-pin power cable isn't pushed fully home, or the power supply struggles with its spikes. Check the cable at both ends with the PC off.")
                .with(Fix::Link { label: "See graphics card".into(), href: "#/hardware".into() }));
        }
        let heat = d.share("heat");
        if heat >= 5.0 {
            out.push(Finding::new("gpu_heat", "graphics", Level::Fix, format!("The graphics card slowed for heat {heat:.0}% of its busy time this week"),
                "It got hot enough to hold back its clocks. Clean the dust out, check the case fans, and give it more airflow.")
                .with(Fix::Link { label: "See graphics card".into(), href: "#/hardware".into() }));
        } else if d.busy > 0 && brake == 0 {
            out.push(Finding::new("gpu_held", "graphics", Level::Ok, "Graphics card not held back by heat or power problems",
                format!("This week it reached its power limit {:.0}% of its busy time, which is normal at full load.", d.share("power"))));
        }
    }
}

fn crash_loop(l: &Loop) -> Finding {
    let verb = match l.kind.as_str() {
        "app_missing_parts" => "couldn't start",
        "app_hang" => "froze",
        "service_crash" => "service crashed",
        _ => "crashed",
    };
    let mut f = Finding::new(&format!("loop:{}", l.app), "apps", Level::Fix,
        format!("{} {verb} {} times this week", l.app, l.count),
        "A program that fails over and over wastes the CPU, fills the event logs and pushes out the history you need.");
    if let Some(v) = l.dotnet {
        f.words = format!("It needs the .NET {v} Desktop Runtime, which isn't installed. Forge can install it from Microsoft with winget; Windows may ask you to OK it. Or remove {} from start-up if you don't use it.", l.app);
        f.fix = Some(Fix::Run {
            label: format!("Install .NET {v}"),
            command: format!("winget install --id Microsoft.DotNet.DesktopRuntime.{v} -e --accept-source-agreements --accept-package-agreements"),
            admin: false,
            what: format!("Installs Microsoft's .NET {v} Desktop Runtime with winget."),
        });
    } else {
        f.fix = Some(Fix::Link {
            label: "See Windows events".into(),
            href: "#/events".into(),
        });
    }
    f
}

#[cfg(test)]
mod tests {
    use super::super::facts::{Display, Log, Ram, Startup, Video};
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 22, 9, 0, 0).unwrap()
    }

    fn keys(list: &[Finding], level: Level) -> Vec<String> {
        list.iter()
            .filter(|f| f.level == level)
            .map(|f| f.key.clone())
            .collect()
    }

    #[test]
    fn finds_what_holds_a_pc_back() {
        let f = Facts {
            displays: vec![Display {
                name: "Main".into(),
                width: 2560,
                height: 1440,
                hz: 60,
                max_hz: 165,
                primary: true,
            }],
            power_plan: Some(format!("Power Scheme GUID: {PLAN_SAVER}  (Power saver)")),
            ram: vec![Ram {
                speed: Some(6000),
                configured: Some(4800),
                gb: Some(32.0),
                part: None,
            }],
            game_mode: Some(0),
            hags: Some(2),
            dvr_background: Some(1),
            trim: Some("NTFS DisableDeleteNotify = 0  (Allowed)".into()),
            logs: vec![Log {
                name: "Application".into(),
                max_bytes: Some(20 * 1024 * 1024),
                file_bytes: Some(20 * 1024 * 1024),
            }],
            boot: Some(now() - Duration::days(23)),
            video: vec![Video {
                name: "NVIDIA GeForce RTX 5090".into(),
                driver: "32.0.15.7216".into(),
                driver_date: Some("2026-12-03".into()),
            }],
            startup: (0..16)
                .map(|i| Startup {
                    name: format!("App {i}"),
                    command: String::new(),
                    enabled: true,
                })
                .collect(),
            ..Default::default()
        };
        let list = findings(
            &Inputs {
                facts: Some(&f),
                ..Default::default()
            },
            now(),
        );
        assert_eq!(
            keys(&list, Level::Fix),
            ["hz:Main", "power", "ram", "game_mode"]
        );
        assert_eq!(
            keys(&list, Level::Look),
            ["dvr", "uptime", "log:Application", "startup"]
        );
        let hz = &list[0];
        assert_eq!(hz.title, "Your main screen runs at 60 Hz but can do 165 Hz");
        let log = list.iter().find(|x| x.key == "log:Application").unwrap();
        assert!(
            matches!(&log.fix, Some(Fix::Run { command, admin: true, .. }) if command == "wevtutil sl Application /ms:104857600")
        );
        assert!(keys(&list, Level::Ok).contains(&"driver_age".to_string()));
    }

    #[test]
    fn device_faults_and_parts_it_couldnt_read() {
        use super::super::facts::DeviceFault;
        let f = Facts {
            devices: Some(vec![
                DeviceFault {
                    name: "USB Audio".into(),
                    class: "MEDIA".into(),
                    code: 43,
                    present: true,
                    id: "USB\\1".into(),
                },
                DeviceFault {
                    name: "Phone".into(),
                    class: "WPD".into(),
                    code: 45,
                    present: false,
                    id: "x".into(),
                },
                DeviceFault {
                    name: "COM port".into(),
                    class: "Ports".into(),
                    code: 22,
                    present: true,
                    id: "y".into(),
                },
            ]),
            failed: vec!["TRIM: Access is denied.".into()],
            ..Default::default()
        };
        let list = findings(
            &Inputs {
                facts: Some(&f),
                ..Default::default()
            },
            now(),
        );
        assert_eq!(keys(&list, Level::Fix), ["device:USB\\1"]);
        assert!(keys(&list, Level::Look).contains(&"device:y".to_string()));
        let u = list.iter().find(|x| x.level == Level::Unknown).unwrap();
        assert_eq!(u.key, "unknown:TRIM");
        assert!(u.words.contains("doesn't count this as fine"));
        // Unknown is never in the fine list.
        let (todo, fine, _) = super::super::sorted(list, &[]);
        assert!(todo.iter().any(|x| x.level == Level::Unknown));
        assert!(fine.iter().all(|x| x.level == Level::Ok));
    }

    #[test]
    fn a_well_set_pc_is_all_fine() {
        let f = Facts {
            displays: vec![Display {
                name: "Main".into(),
                width: 2560,
                height: 1440,
                hz: 165,
                max_hz: 165,
                primary: true,
            }],
            power_plan: Some(format!("Power Scheme GUID: {PLAN_BALANCED}  (Balanced)")),
            ram: vec![Ram {
                speed: Some(6000),
                configured: Some(6000),
                gb: Some(48.0),
                part: None,
            }],
            game_mode: None,
            hags: Some(2),
            dvr_background: Some(0),
            ..Default::default()
        };
        let list = findings(
            &Inputs {
                facts: Some(&f),
                ..Default::default()
            },
            now(),
        );
        assert!(list.iter().all(|x| x.level == Level::Ok), "{list:#?}");
    }

    #[test]
    fn ddr5_at_its_default_speed_is_worth_a_look() {
        let f = Facts {
            ram: vec![Ram {
                speed: Some(4800),
                configured: Some(4800),
                gb: Some(32.0),
                part: Some("KIT-6000".into()),
            }],
            ..Default::default()
        };
        let list = findings(
            &Inputs {
                facts: Some(&f),
                ..Default::default()
            },
            now(),
        );
        assert_eq!(list[0].level, Level::Look);
        assert!(list[0].words.contains("KIT-6000"));
    }

    #[test]
    fn the_graphics_card_lanes_brake_and_bar() {
        let g = GpuHealth {
            util: Some(90),
            pcie_width: Some(8),
            pcie_width_max: Some(16),
            pcie_gen: Some(5),
            pcie_gen_max: Some(5),
            bar1_mb: Some(256),
            vram_mb: Some(32607),
            ..Default::default()
        };
        let mut t = Tally::default();
        let mut braked = g.clone();
        braked.held_by = vec!["power_brake".into()];
        t.add(now().date_naive(), &braked);
        t.add(now().date_naive(), &g);
        let list = findings(
            &Inputs {
                gpus: std::slice::from_ref(&g),
                tally: Some(&t),
                ..Default::default()
            },
            now(),
        );
        assert_eq!(keys(&list, Level::Fix), ["pcie_width", "power_brake"]);
        assert_eq!(keys(&list, Level::Look), ["rebar"]);
    }

    #[test]
    fn crash_loops_and_the_dotnet_they_want() {
        let msg = "Description: A .NET application failed.\nFramework: 'Microsoft.WindowsDesktop.App', version '8.0.0' (x64)\n.NET location: C:\\Program Files\\dotnet\\\nThe following frameworks were found: 11.0.0";
        assert_eq!(dotnet_wanted(msg), Some(8));
        let ev = |subject: &str, repeats: u32| LogEvent {
            log: "Application".into(),
            record: 1,
            at: now(),
            provider: ".NET Runtime".into(),
            id: 1023,
            level: 2,
            kind: "app_missing_parts".into(),
            subject: subject.into(),
            message: msg.into(),
            repeats,
        };
        let l = loops(&[ev("USBLCDNEW.exe", 12_615), ev("Once.exe", 0)]);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].count, 12_616);
        let list = findings(
            &Inputs {
                loops: &l,
                ..Default::default()
            },
            now(),
        );
        assert_eq!(
            list[0].title,
            "USBLCDNEW.exe couldn't start 12616 times this week"
        );
        assert!(
            matches!(&list[0].fix, Some(Fix::Run { command, .. }) if command.contains("Microsoft.DotNet.DesktopRuntime.8"))
        );
    }
}
