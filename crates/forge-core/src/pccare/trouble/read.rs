//! What each check's JSON means: evidence in plain words, each with its
//! state and, where Forge can fix it, the fix's name and what it acts on.
//! Pure functions, so every rule is tested without Windows.

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use super::{Evidence, Link, State};
use crate::pccare::codes;

fn arr(v: &Value, k: &str) -> Vec<Value> {
    match &v[k] {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        one => vec![one.clone()],
    }
}
fn s(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(t) => t.trim().to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
fn n(v: &Value, k: &str) -> Option<f64> {
    v[k].as_f64()
        .or_else(|| v[k].as_str().and_then(|t| t.trim().parse().ok()))
}
fn b(v: &Value, k: &str) -> bool {
    v[k].as_bool().unwrap_or(false)
}
fn when(v: &Value, k: &str) -> Option<DateTime<Utc>> {
    v[k].as_str()
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|d| d.with_timezone(&Utc))
}
fn strs(v: &Value, k: &str) -> Vec<String> {
    arr(v, k)
        .iter()
        .filter_map(|x| x.as_str().map(|t| t.trim().to_string()))
        .filter(|t| !t.is_empty())
        .collect()
}
fn gb(bytes: f64) -> String {
    if bytes >= 1e12 {
        format!("{:.1} TB", bytes / 1e12)
    } else if bytes >= 1e9 {
        format!("{:.1} GB", bytes / 1e9)
    } else {
        format!("{:.0} MB", bytes / 1e6)
    }
}
fn open(label: &str, target: &str) -> Option<Link> {
    Some(Link {
        label: label.into(),
        href: target.into(),
    })
}

/// Read one check's JSON. `now` for anything dated.
pub fn read(check: &str, v: &Value, now: DateTime<Utc>) -> Vec<Evidence> {
    match check {
        "services" => services(v),
        "audio" => audio(v),
        "devices" => devices(v),
        "network" => network(v),
        "internet" => internet(v),
        "wifi" => wifi(v),
        "printers" => printers(v, now),
        "disk_space" => disk_space(v),
        "update" => update(v, now),
        "reboot" => reboot(v, now),
        "startup" => startup(v),
        "power" => power(v),
        "app_crashes" => app_crashes(v),
        "gpu_driver" => gpu_driver(v, now),
        "privacy" => privacy(v),
        "busy_now" => busy_now(v),
        _ => Vec::new(),
    }
}

/// How each service Forge looks at should start, and what it does.
const SERVICE_INFO: &[(&str, &str, &str)] = &[
    ("Audiosrv", "Automatic", "plays all sound"),
    (
        "AudioEndpointBuilder",
        "Automatic",
        "finds your speakers and microphones",
    ),
    ("Spooler", "Automatic", "sends work to printers"),
    ("wuauserv", "Manual", "is Windows Update"),
    ("BITS", "Manual", "downloads updates in the background"),
    ("CryptSvc", "Automatic", "checks updates' signatures"),
    ("bthserv", "Manual", "runs Bluetooth"),
    ("Dhcp", "Automatic", "gets the PC its network address"),
    ("Dnscache", "Automatic", "looks up web names"),
    ("WlanSvc", "Automatic", "runs Wi-Fi"),
];

/// A service's usual start type, for the fix that starts it.
pub fn usual_start(name: &str) -> Option<&'static str> {
    SERVICE_INFO
        .iter()
        .find(|(n, ..)| *n == name)
        .map(|(_, s, _)| *s)
}

fn services(v: &Value) -> Vec<Evidence> {
    let mut out = Vec::new();
    for x in arr(v, "services") {
        let name = s(&x, "name");
        let Some((_, usual, what)) = SERVICE_INFO.iter().find(|(n, ..)| *n == name) else {
            continue;
        };
        let title = Some(s(&x, "title"))
            .filter(|t| !t.is_empty())
            .unwrap_or(name.clone());
        let status = s(&x, "status");
        let start = s(&x, "start");
        let key = format!("service:{name}");
        let e = if status == "Missing" {
            let state = if name == "WlanSvc" || name == "bthserv" {
                State::Ok
            } else {
                State::Problem
            };
            Evidence::new(
                &key,
                state,
                format!("{title} isn't installed"),
                if state == State::Ok {
                    format!(
                        "Fine if this PC has no {}.",
                        if name == "WlanSvc" {
                            "Wi-Fi"
                        } else {
                            "Bluetooth"
                        }
                    )
                } else {
                    format!("This service {what}; Windows normally always has it.")
                },
            )
        } else if status == "Running" {
            Evidence::new(&key, State::Ok, format!("{title} is running"), "")
        } else if start == "Disabled" {
            Evidence::new(
                &key,
                State::Problem,
                format!("{title} is turned off (Disabled)"),
                format!(
                    "This service {what}. Something set it to Disabled; it normally starts {}.",
                    usual.to_lowercase()
                ),
            )
            .fix("start_service", &name)
        } else if *usual == "Manual" {
            Evidence::new(
                &key,
                State::Ok,
                format!("{title} waits until it's needed"),
                "Stopped is normal for it: Windows starts it when needed.",
            )
        } else {
            Evidence::new(
                &key,
                State::Problem,
                format!("{title} isn't running"),
                format!("This service {what}, and it should start with Windows."),
            )
            .fix("start_service", &name)
        };
        out.push(e);
    }
    out
}

fn audio(v: &Value) -> Vec<Evidence> {
    let eps: Vec<Value> = arr(v, "endpoints")
        .into_iter()
        .filter(|e| b(e, "present"))
        .collect();
    let working: Vec<&Value> = eps.iter().filter(|e| n(e, "code") == Some(0.0)).collect();
    let is_in = |e: &&Value| {
        let t = s(e, "name").to_lowercase();
        t.contains("microphone")
            || t.contains("mic ")
            || t.contains("line in")
            || t.contains("input")
    };
    let inputs: Vec<&&Value> = working.iter().filter(|e| is_in(e)).collect();
    let outputs = working.len() - inputs.len();
    let mut out = Vec::new();
    out.push(if outputs == 0 {
        Evidence::new("audio:out", State::Problem, "Windows sees no speakers or headphones",
            "Plug them in again (another port helps), turn on the monitor if sound goes through HDMI or DisplayPort, and check Device Manager below.")
            .link(open("Sound settings", "ms-settings:sound"))
    } else {
        Evidence::new("audio:out", State::Ok, format!("{outputs} speaker or headphone output{} working", if outputs == 1 { "" } else { "s" }),
            "If you still hear nothing, check the output Windows uses and the volume mixer: an app can be muted on its own.")
            .lines(working.iter().filter(|e| !is_in(e)).map(|e| s(e, "name")).collect())
            .link(open("Sound settings", "ms-settings:sound"))
    });
    out.push(if inputs.is_empty() {
        Evidence::new(
            "audio:in",
            State::Look,
            "Windows sees no microphone",
            "Fine if you don't use one. A headset's microphone shows once it's plugged in.",
        )
    } else {
        Evidence::new(
            "audio:in",
            State::Ok,
            format!(
                "{} microphone{} working",
                inputs.len(),
                if inputs.len() == 1 { "" } else { "s" }
            ),
            "",
        )
        .lines(inputs.iter().map(|e| s(e, "name")).collect())
    });
    out
}

/// Codes a device restart (off and on again) often clears.
const RESTARTABLE: &[u32] = &[10, 31, 43];

fn devices(v: &Value) -> Vec<Evidence> {
    let mut out = Vec::new();
    for d in arr(v, "devices") {
        let code = n(&d, "code").unwrap_or(0.0) as u32;
        if code == 0 || code == 45 || !b(&d, "present") {
            continue;
        }
        let class = s(&d, "class");
        let id = s(&d, "id");
        let name = Some(s(&d, "name"))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "A device".into());
        let ex = codes::device(code);
        let state = if code == 22 {
            State::Look
        } else {
            State::Problem
        };
        let mut e = Evidence::new(
            &format!("device:{class}:{id}"),
            state,
            format!("{name}: {}", ex.code),
            format!("{} {}", ex.meaning, ex.try_this),
        )
        .codes(vec![ex]);
        if RESTARTABLE.contains(&code) && !id.is_empty() {
            e = e.fix("restart_device", &id);
        }
        out.push(e);
    }
    let counts = &v["counts"];
    for (class, what) in [
        ("Bluetooth", "Bluetooth adapter"),
        ("Camera", "camera"),
        ("Net", "network adapter"),
    ] {
        if n(counts, class) == Some(0.0)
            && !(class == "Camera" && n(counts, "Image").unwrap_or(0.0) > 0.0)
        {
            out.push(Evidence::new(&format!("device:{class}:none"), State::Look, format!("Windows sees no {what}"),
                "If you have one, it may be unplugged, turned off in the BIOS or with a key, or missing its driver."));
        }
    }
    out
}

fn network(v: &Value) -> Vec<Evidence> {
    let adapters = arr(v, "adapters");
    let ip = arr(v, "ip");
    let mut out = Vec::new();
    let up: Vec<&Value> = adapters.iter().filter(|a| s(a, "status") == "Up").collect();
    for a in adapters.iter().filter(|a| s(a, "status") == "Disabled") {
        out.push(
            Evidence::new(
                &format!("network:off:{}", s(a, "name")),
                State::Look,
                format!("{} is turned off", s(a, "name")),
                format!(
                    "{} is disabled in Windows. Fine if you meant it.",
                    s(a, "desc")
                ),
            )
            .fix("enable_adapter", &s(a, "name")),
        );
    }
    if up.is_empty() {
        out.push(Evidence::new("network:link", State::Problem, "No network adapter is connected",
            "Check the cable at both ends (the port's lights should be on), or connect to Wi-Fi from the taskbar.")
            .link(open("Network settings", "ms-settings:network-status")));
        return out;
    }
    for a in &up {
        let speed = s(a, "speed");
        let slow = !b(a, "wifi") && (speed.starts_with("100 Mbps") || speed.starts_with("10 Mbps"));
        out.push(if slow {
            Evidence::new(&format!("network:speed:{}", s(a, "name")), State::Look, format!("{} links at only {speed}", s(a, "name")),
                "A wired link this slow usually means a worn cable, a loose plug or an old switch port: try another cable.")
        } else {
            Evidence::new(&format!("network:link:{}", s(a, "name")), State::Ok, format!("Connected by {} at {speed}", s(a, "name")), s(a, "desc"))
        });
    }
    for c in &ip {
        let name = s(c, "name");
        let v4 = strs(c, "ipv4");
        if v4.iter().any(|a| a.starts_with("169.254.")) || v4.is_empty() {
            out.push(Evidence::new(&format!("network:address:{name}"), State::Problem, format!("{name} got no address from the router"),
                "An address starting 169.254 means the router didn't answer when the PC asked for one. Restart the router, or let Forge ask again.")
                .fix("renew_ip", &name));
        } else if strs(c, "gateway").is_empty() {
            out.push(Evidence::new(&format!("network:gateway:{name}"), State::Problem, format!("{name} has no router (gateway)"),
                "Without one the PC can only reach the local network. Asking the router for a new address usually sorts it.")
                .fix("renew_ip", &name));
        } else if strs(c, "dns").is_empty() {
            out.push(Evidence::new(
                &format!("network:dns:{name}"),
                State::Look,
                format!("{name} has no DNS server"),
                "Web names won't look up without one.",
            ));
        } else {
            out.push(Evidence::new(
                &format!("network:address:{name}"),
                State::Ok,
                format!("{name} has address {}", v4.join(", ")),
                format!(
                    "Router {}, DNS {}",
                    strs(c, "gateway").join(", "),
                    strs(c, "dns").join(", ")
                ),
            ));
        }
    }
    out
}

fn internet(v: &Value) -> Vec<Evidence> {
    let gw = s(v, "gateway");
    let gw_ok = v["gateway_ok"].as_bool();
    let ping = b(v, "internet_ok");
    let dns = b(v, "dns_ok");
    let web = b(v, "web_ok");
    if gw.is_empty() {
        return vec![Evidence::new(
            "internet:router",
            State::Problem,
            "There's no router to reach",
            "See the network connection check above.",
        )];
    }
    if gw_ok == Some(false) && !ping && !web {
        return vec![Evidence::new(
            "internet:router",
            State::Problem,
            format!("The router ({gw}) doesn't answer"),
            "Restart the router (off for 30 seconds), check the cable or Wi-Fi, and try again.",
        )];
    }
    let mut out = Vec::new();
    if !ping && !web && !dns {
        out.push(Evidence::new("internet:online", State::Problem, "The router answers, but the internet doesn't",
            "The trouble is between the router and your internet provider: restart the modem and router, and check your provider's outage page from a phone."));
        return out;
    }
    out.push(if dns {
        Evidence::new("internet:dns", State::Ok, "Web names look up", "")
    } else {
        Evidence::new("internet:dns", State::Problem, "Web names don't look up (DNS)",
            format!("The internet answers, but looking up names failed: {}. Clearing Windows' DNS cache often helps; a VPN or a changed DNS setting can cause it too.", s(v, "dns_error")))
            .fix("flush_dns", "")
    });
    out.push(if web {
        Evidence::new("internet:web", State::Ok, "Web pages load", "Windows' own connection test page came back as it should.")
    } else if dns {
        Evidence::new("internet:web", State::Look, "Web pages may be blocked",
            format!("Names look up but Windows' test page didn't load ({}). A VPN, a proxy, antivirus web filtering or a hotel or café sign-in page can do this.", s(v, "web_error")))
    } else {
        Evidence::new("internet:web", State::Problem, "Web pages don't load", "Sort out the DNS problem first.")
    });
    out
}

/// The parts of Windows' Wi-Fi report Forge reads (English only).
fn wifi_field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim().eq_ignore_ascii_case(name)).then(|| v.trim())
    })
}

fn wifi(v: &Value) -> Vec<Evidence> {
    let text = s(v, "text");
    let drops = n(v, "drops").unwrap_or(0.0) as u32;
    let lower = text.to_lowercase();
    if lower.contains("is not running") || lower.contains("there is no wireless interface") {
        return vec![Evidence::new(
            "wifi:none",
            State::Ok,
            "No Wi-Fi in use",
            "This PC isn't on Wi-Fi (or has none).",
        )];
    }
    let Some(state) = wifi_field(&text, "State") else {
        return vec![Evidence::new(
            "wifi:unread",
            State::Unknown,
            "Couldn't read Windows' Wi-Fi report",
            "Forge reads the report in English only. Forge doesn't count this as fine.",
        )];
    };
    let mut out = Vec::new();
    let ssid = wifi_field(&text, "SSID").unwrap_or("");
    if !state.eq_ignore_ascii_case("connected") {
        out.push(
            Evidence::new(
                "wifi:state",
                State::Problem,
                format!("Wi-Fi is {state}"),
                "Connect from the taskbar's network button.",
            )
            .link(open("Wi-Fi settings", "ms-settings:network-wifi")),
        );
    } else {
        let signal: Option<u32> =
            wifi_field(&text, "Signal").and_then(|t| t.trim_end_matches('%').trim().parse().ok());
        let rate = wifi_field(&text, "Receive rate (Mbps)").unwrap_or("");
        let words = format!(
            "Network {ssid}{}",
            if rate.is_empty() {
                String::new()
            } else {
                format!(", receiving at {rate} Mbps")
            }
        );
        out.push(match signal {
            Some(p) if p < 40 => Evidence::new("wifi:signal", State::Problem, format!("Weak Wi-Fi signal ({p}%)"),
                format!("{words}. Move closer to the router, away from walls and metal, or use a cable or a mesh point.")).value(f64::from(p)),
            Some(p) if p < 60 => Evidence::new("wifi:signal", State::Look, format!("Fair Wi-Fi signal ({p}%)"),
                format!("{words}. Speed and steadiness drop below about 60%.")).value(f64::from(p)),
            Some(p) => Evidence::new("wifi:signal", State::Ok, format!("Good Wi-Fi signal ({p}%)"), words).value(f64::from(p)),
            None => Evidence::new("wifi:signal", State::Unknown, "Couldn't read the Wi-Fi signal", words),
        });
    }
    out.push(if drops >= 10 {
        Evidence::new("wifi:drops", State::Problem, format!("Wi-Fi dropped {drops} times in 7 days"),
            "Often a weak signal, the adapter's power saving, or a crowded channel. Updating the Wi-Fi driver helps, and so does the router on a less busy channel.")
    } else if drops > 0 {
        Evidence::new("wifi:drops", State::Look, format!("Wi-Fi dropped {drops} time{} in 7 days", if drops == 1 { "" } else { "s" }), "A few drops a week are common; many point at the signal or the driver.")
    } else {
        Evidence::new("wifi:drops", State::Ok, "No Wi-Fi drops in 7 days", "")
    });
    out
}

fn virtual_printer(name: &str) -> bool {
    let l = name.to_lowercase();
    ["pdf", "xps", "onenote", "fax", "send to"]
        .iter()
        .any(|w| l.contains(w))
}

fn printers(v: &Value, now: DateTime<Utc>) -> Vec<Evidence> {
    let printers = arr(v, "printers");
    let jobs = arr(v, "jobs");
    let real: Vec<&Value> = printers
        .iter()
        .filter(|p| !virtual_printer(&s(p, "name")))
        .collect();
    let mut out = Vec::new();
    if real.is_empty() {
        out.push(
            Evidence::new(
                "printer:none",
                State::Look,
                "No printer is set up",
                "Windows only has its built-in PDF or XPS printers. Add your printer in Settings.",
            )
            .link(open("Printers", "ms-settings:printers")),
        );
    }
    for p in &real {
        let name = s(p, "name");
        let err = n(p, "error").unwrap_or(0.0) as u32;
        let paper = match err {
            3 => Some((State::Look, "is low on paper")),
            4 => Some((State::Problem, "is out of paper")),
            5 => Some((State::Look, "is low on toner or ink")),
            6 => Some((State::Problem, "is out of toner or ink")),
            7 => Some((State::Problem, "has a door open")),
            8 => Some((State::Problem, "has a paper jam")),
            10 => Some((State::Look, "asks for a service")),
            11 => Some((State::Problem, "has a full output tray")),
            _ => None,
        };
        if b(p, "offline") {
            out.push(
                Evidence::new(
                    &format!("printer:offline:{name}"),
                    State::Problem,
                    format!("{name} is set to \"Use printer offline\""),
                    "Windows holds its jobs until this is turned off.",
                )
                .fix("printer_online", &name),
            );
        } else if n(p, "status") == Some(7.0) || err == 9 {
            out.push(Evidence::new(&format!("printer:reach:{name}"), State::Problem, format!("Windows can't reach {name}"),
                if b(p, "network") { "Check it's on and on the same network as the PC; restarting the printer and the router helps." } else { "Check it's on and its cable is plugged in." })
                .link(open("Printers", "ms-settings:printers")));
        } else if let Some((state, what)) = paper {
            out.push(Evidence::new(
                &format!("printer:state:{name}"),
                state,
                format!("{name} {what}"),
                "",
            ));
        } else {
            out.push(Evidence::new(
                &format!("printer:ok:{name}"),
                State::Ok,
                format!(
                    "{name} is ready{}",
                    if b(p, "default") {
                        " (your default)"
                    } else {
                        ""
                    }
                ),
                "",
            ));
        }
    }
    let stuck: Vec<&Value> = jobs
        .iter()
        .filter(|j| {
            let st = s(j, "status").to_lowercase();
            st.contains("error")
                || when(j, "submitted").is_some_and(|t| now - t > Duration::minutes(10))
        })
        .collect();
    if !stuck.is_empty() {
        out.push(Evidence::new("printer:stuck", State::Problem, format!("{} print job{} stuck in the queue", stuck.len(), if stuck.len() == 1 { " is" } else { "s are" }),
            "A job that won't print holds up everything behind it. Clearing the queue deletes the jobs waiting (you print them again).")
            .lines(stuck.iter().map(|j| s(j, "printer")).collect())
            .fix("clear_print_queue", ""));
    } else if !jobs.is_empty() {
        out.push(Evidence::new(
            "printer:queue",
            State::Ok,
            format!(
                "{} job{} waiting to print",
                jobs.len(),
                if jobs.len() == 1 { "" } else { "s" }
            ),
            "",
        ));
    }
    out
}

fn disk_space(v: &Value) -> Vec<Evidence> {
    let mut out = Vec::new();
    for d in arr(v, "drives") {
        let (Some(size), Some(free)) = (n(&d, "size"), n(&d, "free")) else {
            continue;
        };
        if size < 1e9 {
            continue;
        }
        let name = s(&d, "name");
        let pct = free * 100.0 / size;
        let title = format!("{name} has {} free of {} ({pct:.0}%)", gb(free), gb(size));
        let e = if pct < 5.0 || free < 5e9 {
            Evidence::new(&format!("disk:{name}"), State::Problem, title, "Windows slows down and updates fail when a drive is this full. Free some space (below), or move big folders to another drive.")
        } else if pct < 10.0 || free < 15e9 {
            Evidence::new(
                &format!("disk:{name}"),
                State::Look,
                title,
                "Getting full: updates and games need room to work.",
            )
        } else {
            Evidence::new(&format!("disk:{name}"), State::Ok, title, "")
        };
        out.push(
            e.value(free / 1e9)
                .link(open("Storage settings", "ms-settings:storagesense")),
        );
    }
    if let Some(t) = n(v, "temp") {
        out.push(if t > 1e9 {
            Evidence::new("disk:temp", State::Look, format!("Your temp files take {}", gb(t)), "Programs leave these behind. Forge can delete the ones older than two days (newer ones may be in use).")
                .fix("clear_temp", "")
        } else {
            Evidence::new("disk:temp", State::Ok, format!("Your temp files take {}", gb(t)), "")
        }.value(t));
    }
    if let Some(r) = n(v, "recycle") {
        out.push(
            if r > 1e9 {
                Evidence::new(
                    "disk:recycle",
                    State::Look,
                    format!("The Recycle Bin holds {}", gb(r)),
                    "Emptying it frees the space. What's in it is gone for good afterwards.",
                )
                .fix("empty_recycle_bin", "")
            } else {
                Evidence::new(
                    "disk:recycle",
                    State::Ok,
                    format!("The Recycle Bin holds {}", gb(r)),
                    "",
                )
            }
            .value(r),
        );
    }
    if let Some(dl) = n(v, "downloads").filter(|d| *d > 10e9) {
        out.push(Evidence::new("disk:downloads", State::Look, format!("Your Downloads folder holds {}", gb(dl)), "Old installers and archives often pile up there. Forge doesn't delete these: look through it yourself.").value(dl));
    }
    out
}

fn update(v: &Value, now: DateTime<Utc>) -> Vec<Evidence> {
    let hist = arr(v, "history");
    let mut out = Vec::new();
    // Newest first; an update that later went in counts as fine.
    let mut seen_ok: Vec<String> = Vec::new();
    let mut failed: Vec<(String, DateTime<Utc>, i64)> = Vec::new();
    let mut last_ok: Option<DateTime<Utc>> = None;
    let mut rows: Vec<&Value> = hist.iter().collect();
    rows.sort_by_key(|h| std::cmp::Reverse(when(h, "at")));
    for h in rows {
        let title = s(h, "title");
        let at = when(h, "at").unwrap_or(now);
        let result = n(h, "result").unwrap_or(0.0) as i64;
        if result == 2 || result == 3 {
            last_ok = last_ok.max(Some(at));
            seen_ok.push(title);
        } else if (result == 4 || result == 5)
            && now - at < Duration::days(30)
            && !seen_ok.contains(&title)
            && !failed.iter().any(|f| f.0 == title)
        {
            failed.push((title, at, n(h, "hresult").unwrap_or(0.0) as i64));
        }
    }
    for (title, at, hr) in &failed {
        let code = format!("0x{:08X}", *hr as u32);
        let ex = codes::explain_found(codes::Found {
            value: *hr as u32,
            device: false,
            stop: false,
        });
        let kb = title
            .split(|c: char| !c.is_alphanumeric())
            .find(|w| w.starts_with("KB"))
            .unwrap_or("");
        let words = match &ex {
            Some(e) => format!(
                "Failed {} with {code}: {} {}",
                at.format("%-d %b"),
                e.meaning,
                e.try_this
            ),
            None => format!("Failed {} with {code}.", at.format("%-d %b")),
        };
        out.push(
            Evidence::new(
                &format!("update:fail:{}", if kb.is_empty() { title } else { kb }),
                State::Problem,
                title.clone(),
                words,
            )
            .codes(ex.into_iter().collect())
            .link(open("Windows Update", "ms-settings:windowsupdate")),
        );
    }
    match last_ok {
        Some(t) if now - t > Duration::days(45) => out.push(
            Evidence::new(
                "update:last",
                State::Look,
                format!("No update has gone in for {} days", (now - t).num_days()),
                "Windows normally installs something every month.",
            )
            .link(open("Windows Update", "ms-settings:windowsupdate")),
        ),
        Some(t) if failed.is_empty() => out.push(Evidence::new(
            "update:last",
            State::Ok,
            "Updates are going in fine",
            format!("Last one {}.", t.format("%-d %b %Y")),
        )),
        None if hist.is_empty() => out.push(Evidence::new(
            "update:last",
            State::Unknown,
            "Windows Update has no history to read",
            "Forge doesn't count this as fine.",
        )),
        _ => {}
    }
    if !failed.is_empty() {
        out.push(
            Evidence::new(
                "update:help",
                State::Ok,
                "Windows' own update troubleshooter",
                "It resets Windows Update's parts, which clears most stuck updates.",
            )
            .link(open("Troubleshooters", "ms-settings:troubleshoot")),
        );
    }
    out
}

fn reboot(v: &Value, now: DateTime<Utc>) -> Vec<Evidence> {
    let pending = strs(v, "pending");
    let mut out = Vec::new();
    if !pending.is_empty() {
        out.push(Evidence::new("reboot:pending", State::Look, format!("Windows is waiting for a restart ({})", pending.join(", ")),
            "Updates and drivers finish only after one. Restart when it suits you: Forge never restarts the PC."));
    }
    if let Some(boot) = when(v, "boot") {
        let days = (now - boot).num_days();
        out.push(if days >= 14 {
            Evidence::new(
                "reboot:uptime",
                State::Look,
                format!("On for {days} days without a restart"),
                "A restart now and then clears memory leaks and stuck drivers.",
            )
        } else {
            Evidence::new(
                "reboot:uptime",
                State::Ok,
                format!(
                    "Last restarted {}",
                    if days == 0 {
                        "today".to_string()
                    } else {
                        format!("{days} day{} ago", if days == 1 { "" } else { "s" })
                    }
                ),
                "",
            )
        });
    }
    out
}

fn startup(v: &Value) -> Vec<Evidence> {
    let apps = strs(v, "apps");
    let e = if apps.len() > 15 {
        Evidence::new("startup:count", State::Look, format!("{} programs start with Windows", apps.len()), "Each one slows start-up and keeps running in the background. Turn off the ones you don't need straight away.")
    } else {
        Evidence::new(
            "startup:count",
            State::Ok,
            format!(
                "{} program{} start with Windows",
                apps.len(),
                if apps.len() == 1 { "" } else { "s" }
            ),
            "",
        )
    };
    vec![e
        .lines(apps.into_iter().take(30).collect())
        .link(open("Start-up apps", "ms-settings:startupapps"))]
}

fn power(v: &Value) -> Vec<Evidence> {
    let plan = s(v, "plan");
    let name = plan
        .rsplit_once('(')
        .map(|(_, n)| n.trim_end_matches(')').trim().to_string())
        .unwrap_or(plan.clone());
    vec![if name.to_lowercase().contains("saver") {
        Evidence::new("power:plan", State::Look, format!("Power plan: {name}"), "It holds the processor back to save power. Balanced or better runs at full speed when needed.")
            .link(open("Power settings", "ms-settings:powersleep"))
    } else {
        Evidence::new("power:plan", State::Ok, format!("Power plan: {name}"), "")
    }]
}

fn app_crashes(v: &Value) -> Vec<Evidence> {
    use std::collections::BTreeMap;
    let mut by: BTreeMap<String, (u32, u32, Vec<String>, Vec<String>)> = BTreeMap::new();
    for e in arr(v, "events") {
        let app = s(&e, "app");
        if app.is_empty() {
            continue;
        }
        let row = by.entry(app).or_default();
        if n(&e, "id") == Some(1002.0) {
            row.1 += 1;
        } else {
            row.0 += 1;
            let m = s(&e, "module");
            if !m.is_empty() && !row.2.contains(&m) {
                row.2.push(m);
            }
            let c = s(&e, "code");
            if !c.is_empty() && !row.3.contains(&c) {
                row.3.push(c);
            }
        }
    }
    if by.is_empty() {
        return vec![Evidence::new(
            "crash:none",
            State::Ok,
            "No program crashed or hung in 7 days",
            "",
        )];
    }
    let mut rows: Vec<_> = by.into_iter().collect();
    rows.sort_by_key(|(_, r)| std::cmp::Reverse(r.0 + r.1));
    rows.into_iter()
        .take(8)
        .map(|(app, (crashes, hangs, modules, codes_seen))| {
            let mut parts = Vec::new();
            if crashes > 0 {
                parts.push(format!(
                    "crashed {crashes} time{}",
                    if crashes == 1 { "" } else { "s" }
                ));
            }
            if hangs > 0 {
                parts.push(format!(
                    "stopped responding {hangs} time{}",
                    if hangs == 1 { "" } else { "s" }
                ));
            }
            let explained: Vec<codes::Explained> = codes_seen
                .iter()
                .filter_map(|c| u32::from_str_radix(c.trim_start_matches("0x"), 16).ok())
                .filter_map(|v| {
                    codes::explain_found(codes::Found {
                        value: v,
                        device: false,
                        stop: false,
                    })
                })
                .collect();
            let mut words = String::new();
            if let Some(m) = modules.first() {
                let own = app.eq_ignore_ascii_case(m);
                words.push_str(&if own {
                    "The fault was in the program itself. ".to_string()
                } else {
                    format!(
                        "The fault was in {m}{}. ",
                        if m.to_lowercase().ends_with(".dll") {
                            ", a part it loads"
                        } else {
                            ""
                        }
                    )
                });
            }
            if let Some(e) = explained.first() {
                words.push_str(&format!("{} ({}) {}", e.meaning, e.code, e.try_this));
            }
            let state = if crashes + hangs >= 3 {
                State::Problem
            } else {
                State::Look
            };
            Evidence::new(
                &format!("crash:{app}"),
                state,
                format!("{app} {} in 7 days", parts.join(" and ")),
                words.trim(),
            )
            .codes(explained)
        })
        .collect()
}

fn gpu_driver(v: &Value, now: DateTime<Utc>) -> Vec<Evidence> {
    let events = arr(v, "events");
    let mut out = Vec::new();
    let week = |e: &&&Value| when(e, "at").is_some_and(|t| now - t < Duration::days(7));
    let resets: Vec<&Value> = events
        .iter()
        .filter(|e| n(e, "id") != Some(1001.0))
        .collect();
    let blue: Vec<&Value> = events
        .iter()
        .filter(|e| n(e, "id") == Some(1001.0))
        .collect();
    let recent = resets.iter().filter(week).count();
    for c in arr(v, "video") {
        let code = n(&c, "code").unwrap_or(0.0) as u32;
        let name = s(&c, "name");
        if code != 0 {
            let ex = codes::device(code);
            out.push(
                Evidence::new(
                    &format!("gpu:device:{name}"),
                    State::Problem,
                    format!("{name}: {}", ex.code),
                    format!("{} {}", ex.meaning, ex.try_this),
                )
                .codes(vec![ex]),
            );
        } else {
            out.push(Evidence::new(
                &format!("gpu:device:{name}"),
                State::Ok,
                format!("{name} is working"),
                format!(
                    "Driver {}{}",
                    s(&c, "driver"),
                    if s(&c, "date").is_empty() {
                        String::new()
                    } else {
                        format!(" from {}", s(&c, "date"))
                    }
                ),
            ));
        }
    }
    out.push(if recent > 0 {
        Evidence::new("gpu:resets", State::Problem, format!("The graphics driver reset {recent} time{} this week", if recent == 1 { "" } else { "s" }),
            "A reset is when the screen goes black for a moment and comes back. Common causes: an unstable driver (a clean install helps), heat, an overclock, or the card's power cables.")
            .link(open("Graphics card", "#/hardware"))
    } else if !resets.is_empty() {
        Evidence::new("gpu:resets", State::Look, format!("The graphics driver reset {} time{} in 14 days, none this week", resets.len(), if resets.len() == 1 { "" } else { "s" }), "")
    } else {
        Evidence::new("gpu:resets", State::Ok, "No graphics driver resets in 14 days", "")
    });
    if !blue.is_empty() {
        let codes_seen: Vec<codes::Explained> = blue
            .iter()
            .flat_map(|e| codes::find(&s(e, "text").replace("bugcheck was:", "stop code ")))
            .filter(|f| f.stop || f.value < 0x1000)
            .filter_map(|f| codes::explain_found(codes::Found { stop: true, ..f }))
            .take(3)
            .collect();
        let words = codes_seen
            .first()
            .map(|e| {
                format!(
                    "Stop code {} ({}): {} {}",
                    e.code, e.name, e.meaning, e.try_this
                )
            })
            .unwrap_or_default();
        out.push(
            Evidence::new(
                "gpu:bluescreen",
                State::Problem,
                format!(
                    "{} blue screen{} in 14 days",
                    blue.len(),
                    if blue.len() == 1 { "" } else { "s" }
                ),
                words,
            )
            .codes(codes_seen),
        );
    }
    out
}

fn privacy(v: &Value) -> Vec<Evidence> {
    let mut out = Vec::new();
    for (k, what, page) in [
        ("microphone", "microphone", "ms-settings:privacy-microphone"),
        ("webcam", "camera", "ms-settings:privacy-webcam"),
    ] {
        let p = &v[k];
        let deny = |f: &str| s(p, f).eq_ignore_ascii_case("deny");
        let e = if deny("machine") {
            Evidence::new(
                &format!("privacy:{k}"),
                State::Problem,
                format!("The {what} is turned off for the whole PC"),
                format!(
                    "No app can use the {what}. Turn on \"{} access\" in Settings.",
                    if k == "webcam" {
                        "Camera"
                    } else {
                        "Microphone"
                    }
                ),
            )
        } else if deny("user") {
            Evidence::new(
                &format!("privacy:{k}"),
                State::Problem,
                format!("Apps may not use the {what}"),
                format!(
                    "Windows blocks every app from the {what} for you. Turn it on in Settings."
                ),
            )
        } else if deny("desktop") {
            Evidence::new(&format!("privacy:{k}"), State::Problem, format!("Desktop apps may not use the {what}"), format!("Programs like Discord, Zoom and games can't use the {what}. Turn on \"Let desktop apps access your {what}\"."))
        } else {
            Evidence::new(
                &format!("privacy:{k}"),
                State::Ok,
                format!("Apps may use the {what}"),
                "",
            )
        };
        out.push(e.link(open("Privacy settings", page)));
    }
    out
}

fn busy_now(v: &Value) -> Vec<Evidence> {
    let cpu = n(v, "cpu").unwrap_or(0.0);
    let ram = n(v, "ram_pct").unwrap_or(0.0);
    let top_cpu: Vec<String> = arr(v, "top_cpu")
        .iter()
        .filter(|p| n(p, "pct").unwrap_or(0.0) >= 1.0)
        .map(|p| format!("{} {:.0}%", s(p, "name"), n(p, "pct").unwrap_or(0.0)))
        .collect();
    let top_ram: Vec<String> = arr(v, "top_ram")
        .iter()
        .map(|p| format!("{} {}", s(p, "name"), gb(n(p, "mb").unwrap_or(0.0) * 1e6)))
        .collect();
    let mut out = Vec::new();
    out.push(
        if cpu >= 85.0 {
            Evidence::new(
                "busy:cpu",
                State::Problem,
                format!("The processor is flat out ({cpu:.0}%)"),
                format!("Busiest now: {}.", top_cpu.join(", ")),
            )
        } else if cpu >= 60.0 {
            Evidence::new(
                "busy:cpu",
                State::Look,
                format!("The processor is busy ({cpu:.0}%)"),
                format!("Busiest now: {}.", top_cpu.join(", ")),
            )
        } else {
            Evidence::new(
                "busy:cpu",
                State::Ok,
                format!("The processor is at {cpu:.0}%"),
                if top_cpu.is_empty() {
                    String::new()
                } else {
                    format!("Busiest now: {}.", top_cpu.join(", "))
                },
            )
        }
        .value(cpu)
        .link(open("Live use", "#/system")),
    );
    out.push(
        if ram >= 90.0 {
            Evidence::new(
                "busy:ram",
                State::Problem,
                format!("Memory is nearly full ({ram:.0}% used)"),
                format!(
                    "Using most: {}. Windows swaps to the drive now, which makes everything slow.",
                    top_ram.join(", ")
                ),
            )
        } else if ram >= 80.0 {
            Evidence::new(
                "busy:ram",
                State::Look,
                format!("Memory is getting full ({ram:.0}% used)"),
                format!("Using most: {}.", top_ram.join(", ")),
            )
        } else {
            Evidence::new(
                "busy:ram",
                State::Ok,
                format!("Memory is {ram:.0}% used"),
                format!("Using most: {}.", top_ram.join(", ")),
            )
        }
        .value(ram),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        "2026-12-31T12:00:00Z".parse().unwrap()
    }
    fn state(list: &[Evidence], key: &str) -> State {
        list.iter()
            .find(|e| e.key == key)
            .map(|e| e.state)
            .unwrap_or_else(|| panic!("no {key} in {list:?}"))
    }

    #[test]
    fn a_stopped_audio_service_is_the_cause_and_can_be_started() {
        let v = json!({"services": [
            {"name": "Audiosrv", "title": "Windows Audio", "status": "Stopped", "start": "Automatic"},
            {"name": "wuauserv", "title": "Windows Update", "status": "Stopped", "start": "Manual"},
            {"name": "WlanSvc", "status": "Missing"},
            {"name": "Spooler", "title": "Print Spooler", "status": "Stopped", "start": "Disabled"}]});
        let e = read("services", &v, now());
        assert_eq!(state(&e, "service:Audiosrv"), State::Problem);
        assert_eq!(e[0].repair.as_deref(), Some("start_service"));
        assert_eq!(e[0].target.as_deref(), Some("Audiosrv"));
        assert_eq!(state(&e, "service:wuauserv"), State::Ok);
        assert_eq!(state(&e, "service:WlanSvc"), State::Ok);
        assert!(e[3].title.contains("Disabled"));
    }

    #[test]
    fn devices_are_explained_by_their_code() {
        let v = json!({"devices": [
            {"name": "USB Audio", "class": "MEDIA", "code": 43, "present": true, "id": "USB\\VID_1&PID_2\\3"},
            {"name": "Old phone", "class": "WPD", "code": 45, "present": false, "id": "x"},
            {"name": "Unused port", "class": "Ports", "code": 22, "present": true, "id": "y"}],
            "counts": {"Bluetooth": 0, "Camera": 0, "Image": 1, "Net": 2}});
        let e = read("devices", &v, now());
        assert_eq!(e.len(), 3, "{e:?}");
        assert!(e[0].title.contains("Code 43"));
        assert_eq!(e[0].repair.as_deref(), Some("restart_device"));
        assert_eq!(e[1].state, State::Look);
        assert_eq!(e[2].key, "device:Bluetooth:none");
    }

    #[test]
    fn network_reads_169_254_as_no_address() {
        let v = json!({"adapters": [{"name": "Ethernet", "status": "Up", "speed": "1 Gbps", "wifi": false}],
            "ip": [{"name": "Ethernet", "ipv4": ["169.254.3.4"], "gateway": [], "dns": []}]});
        let e = read("network", &v, now());
        assert_eq!(state(&e, "network:address:Ethernet"), State::Problem);
        let none = read(
            "network",
            &json!({"adapters": [{"name": "Ethernet", "status": "Disconnected"}], "ip": []}),
            now(),
        );
        assert_eq!(state(&none, "network:link"), State::Problem);
    }

    #[test]
    fn internet_tells_router_from_provider_from_dns() {
        let r = read(
            "internet",
            &json!({"gateway": "192.168.1.1", "gateway_ok": false, "internet_ok": false, "dns_ok": false, "web_ok": false}),
            now(),
        );
        assert!(r[0].title.contains("router"));
        let isp = read(
            "internet",
            &json!({"gateway": "192.168.1.1", "gateway_ok": true, "internet_ok": false, "dns_ok": false, "web_ok": false}),
            now(),
        );
        assert_eq!(isp[0].key, "internet:online");
        let dns = read(
            "internet",
            &json!({"gateway": "192.168.1.1", "gateway_ok": true, "internet_ok": true, "dns_ok": false, "web_ok": false}),
            now(),
        );
        assert_eq!(state(&dns, "internet:dns"), State::Problem);
        assert_eq!(dns[0].repair.as_deref(), Some("flush_dns"));
        let ok = read(
            "internet",
            &json!({"gateway": "192.168.1.1", "gateway_ok": true, "internet_ok": true, "dns_ok": true, "web_ok": true}),
            now(),
        );
        assert!(ok.iter().all(|e| e.state == State::Ok));
    }

    #[test]
    fn wifi_report_in_another_language_is_unknown_not_fine() {
        let text = "\n    Name                   : Wi-Fi\n    State                  : connected\n    SSID                   : home\n    Signal                 : 34%\n    Receive rate (Mbps)    : 144\n";
        let e = read("wifi", &json!({"text": text, "drops": 12}), now());
        assert_eq!(state(&e, "wifi:signal"), State::Problem);
        assert_eq!(state(&e, "wifi:drops"), State::Problem);
        let other = read(
            "wifi",
            &json!({"text": "    Nom : Wi-Fi\n    État : connecté\n", "drops": 0}),
            now(),
        );
        assert_eq!(other[0].state, State::Unknown);
        let none = read(
            "wifi",
            &json!({"text": "There is no wireless interface on the system.", "drops": 0}),
            now(),
        );
        assert_eq!(none[0].state, State::Ok);
    }

    #[test]
    fn printers_offline_stuck_and_virtual() {
        let v = json!({"printers": [
            {"name": "Microsoft Print to PDF", "status": 3},
            {"name": "Brother HL", "offline": true, "status": 3, "network": true}],
            "jobs": [{"printer": "Brother HL", "status": "", "submitted": "2026-12-31T11:00:00Z"}]});
        let e = read("printers", &v, now());
        assert_eq!(state(&e, "printer:offline:Brother HL"), State::Problem);
        assert_eq!(state(&e, "printer:stuck"), State::Problem);
        assert!(!e.iter().any(|x| x.title.contains("PDF")));
        let none = read(
            "printers",
            &json!({"printers": [{"name": "Microsoft XPS Document Writer"}], "jobs": []}),
            now(),
        );
        assert_eq!(none[0].key, "printer:none");
    }

    #[test]
    fn a_full_drive_and_what_frees_it() {
        let v = json!({"drives": [{"name": "C:", "size": 500e9, "free": 4e9}, {"name": "D:", "size": 2000e9, "free": 900e9}], "temp": 3.2e9, "recycle": 0.2e9});
        let e = read("disk_space", &v, now());
        assert_eq!(state(&e, "disk:C:"), State::Problem);
        assert_eq!(state(&e, "disk:D:"), State::Ok);
        assert_eq!(state(&e, "disk:temp"), State::Look);
        assert_eq!(
            e.iter()
                .find(|x| x.key == "disk:temp")
                .unwrap()
                .repair
                .as_deref(),
            Some("clear_temp")
        );
        assert_eq!(state(&e, "disk:recycle"), State::Ok);
    }

    #[test]
    fn failed_updates_are_explained_and_later_success_clears_them() {
        let v = json!({"history": [
            {"title": "2026-12 Cumulative Update (KB5050001)", "at": "2026-12-20T00:00:00Z", "result": 4, "hresult": -2145124329},
            {"title": "Defender update (KB2267602)", "at": "2026-12-29T00:00:00Z", "result": 2, "hresult": 0},
            {"title": "Defender update (KB2267602)", "at": "2026-12-28T00:00:00Z", "result": 4, "hresult": -2147024891}]});
        let e = read("update", &v, now());
        assert_eq!(state(&e, "update:fail:KB5050001"), State::Problem);
        assert!(!e.iter().any(|x| x.key == "update:fail:KB2267602"));
        let f = e.iter().find(|x| x.key == "update:fail:KB5050001").unwrap();
        assert!(f.words.contains("0x80240017"), "{}", f.words);
    }

    #[test]
    fn crashes_name_the_program_and_the_code() {
        let v = json!({"events": [
            {"id": 1000, "app": "game.exe", "module": "nvwgf2umx.dll", "code": "c0000005"},
            {"id": 1000, "app": "game.exe", "module": "nvwgf2umx.dll", "code": "c0000005"},
            {"id": 1002, "app": "game.exe"},
            {"id": 1000, "app": "notepad.exe", "module": "notepad.exe", "code": "c0000409"}]});
        let e = read("app_crashes", &v, now());
        assert_eq!(e[0].key, "crash:game.exe");
        assert_eq!(e[0].state, State::Problem);
        assert!(e[0].words.contains("nvwgf2umx.dll") && e[0].words.contains("0xC0000005"));
        assert_eq!(e[1].state, State::Look);
        assert!(read("app_crashes", &json!({"events": []}), now())[0].state == State::Ok);
    }

    #[test]
    fn driver_resets_and_blue_screens() {
        let v = json!({"events": [
            {"id": 4101, "provider": "Display", "at": "2026-12-30T10:00:00Z"},
            {"id": 1001, "provider": "Microsoft-Windows-WER-SystemErrorReporting", "at": "2026-12-29T10:00:00Z", "text": "The computer has rebooted from a bugcheck. The bugcheck was: 0x00000116 (0xffff, 0x0)."}],
            "video": [{"name": "NVIDIA GeForce RTX 5090", "code": 0, "driver": "32.0.15.7216", "date": "2026-12-03"}]});
        let e = read("gpu_driver", &v, now());
        assert_eq!(state(&e, "gpu:resets"), State::Problem);
        let bs = e.iter().find(|x| x.key == "gpu:bluescreen").unwrap();
        assert!(bs.words.contains("VIDEO_TDR_FAILURE"), "{}", bs.words);
    }

    #[test]
    fn privacy_switches() {
        let v = json!({"microphone": {"user": "Allow", "machine": "Allow", "desktop": "Deny"}, "webcam": {"user": "", "machine": "", "desktop": ""}});
        let e = read("privacy", &v, now());
        assert_eq!(state(&e, "privacy:microphone"), State::Problem);
        assert_eq!(state(&e, "privacy:webcam"), State::Ok);
    }

    #[test]
    fn busy_now_names_who() {
        let v = json!({"cpu": 93.0, "ram_pct": 50.0, "top_cpu": [{"name": "ollama.exe", "pct": 70.0}], "top_ram": [{"name": "chrome.exe", "mb": 3000.0}]});
        let e = read("busy_now", &v, now());
        assert_eq!(e[0].state, State::Problem);
        assert!(e[0].words.contains("ollama.exe 70%"));
    }
}
