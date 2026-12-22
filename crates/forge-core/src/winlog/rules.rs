//! What each Windows event means, in plain words: which kind it is, how
//! much it matters, and what to do about it. Events with no rule here are
//! grouped by where they came from and shown as "Not explained yet".

use serde::Serialize;

/// How much a kind of event matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Do something soon: data or the PC is at risk.
    Act,
    /// Worth a look, especially when it keeps happening.
    Look,
    /// Good to know; nothing to do.
    Fyi,
    /// Windows logs these all the time and they are harmless. Hidden.
    Routine,
}

/// The parts of the PC an event is about, in the order the page shows
/// them.
pub const AREAS: &[(&str, &str)] = &[
    ("restarts", "Crashes and restarts"),
    ("graphics", "Graphics card"),
    ("disks", "Disks and files"),
    ("hardware", "Hardware and heat"),
    ("apps", "Programs"),
    ("services", "Windows services"),
    ("updates", "Updates"),
    ("security", "Security"),
    ("network", "Network and clock"),
    ("startup", "Start-up and sleep"),
    ("other", "Not explained yet"),
];

/// What Forge says about one kind of event.
#[derive(Debug, Clone, Serialize)]
pub struct KindInfo {
    pub area: &'static str,
    pub severity: Severity,
    /// A short name. `{}` is the program, service or device, when the
    /// kind is about one.
    pub title: &'static str,
    /// What it means, in plain words.
    pub meaning: &'static str,
    /// What to do, or why nothing needs doing.
    pub todo: &'static str,
}

/// One event matched to a kind, with the program, service or device it is
/// about (empty when the kind isn't about one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub kind: String,
    pub subject: String,
}

fn m(kind: &str, subject: impl Into<String>) -> Option<Match> {
    Some(Match {
        kind: kind.to_string(),
        subject: subject.into(),
    })
}

/// The first word ending in `.exe` in a message: the program a crash or
/// a restart names.
pub fn program_in(message: &str) -> String {
    message
        .split([' ', ',', ':', '\n', '\t', '(', ')', '\\', '/'])
        .find(|w| w.to_ascii_lowercase().ends_with(".exe"))
        .unwrap_or("")
        .to_string()
}

/// The service a Service Control Manager message names: "The Foo service
/// terminated unexpectedly", "waiting for the Foo service to connect".
pub fn service_in(message: &str) -> String {
    // ASCII only, so every place found in `lower` is the same place in
    // `message` (full lower-casing changes the length of some letters).
    let lower = message.to_ascii_lowercase();
    let end = [
        " service terminated",
        " service failed",
        " service hung",
        " service did not",
        " service depends",
        " service to connect",
        " service is marked",
        " service entered",
        " service was unable",
    ]
    .iter()
    .filter_map(|v| lower.find(v))
    .min()
    .or_else(|| lower.find(" service"));
    let Some(end) = end else {
        return String::new();
    };
    let head = &message[..end];
    let lhead = &lower[..end];
    let start = ["for the ", "the "]
        .iter()
        .filter_map(|p| lhead.find(p).map(|i| i + p.len()))
        .max()
        .unwrap_or(0);
    head[start..].trim().chars().take(80).collect()
}

/// Who asked for a restart or shutdown (User32 1074), in plain words.
pub fn restart_by(message: &str) -> String {
    let p = program_in(message).to_lowercase();
    if p.contains("mousocoreworker")
        || p.contains("trustedinstaller")
        || p.contains("wuauclt")
        || p.contains("usoclient")
        || p.contains("musnotification")
    {
        "Windows Update".into()
    } else if p.contains("explorer")
        || p.contains("startmenuexperiencehost")
        || p.contains("winlogon")
        || p.contains("logonui")
        || p.contains("searchhost")
    {
        "You, from the Start menu".into()
    } else if p.contains("shutdown.exe") {
        "A shutdown command".into()
    } else if p.is_empty() {
        "Unknown".into()
    } else {
        program_in(message)
    }
}

/// The milliseconds in a "Boot Duration : 45123ms" line (Diagnostics-
/// Performance 100), as seconds.
pub fn boot_seconds(message: &str) -> Option<f64> {
    let i = message.find("Boot Duration")?;
    let rest = &message[i..];
    let digits: String = rest
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<f64>().ok().map(|ms| ms / 1000.0)
}

/// Which kind an event is. `None` for an information event with no rule
/// (those aren't kept); an unknown warning or error becomes `other:…`.
pub fn classify(log: &str, provider: &str, id: u32, level: u8, message: &str) -> Option<Match> {
    let p = provider.to_ascii_lowercase();
    let p = p.as_str();
    let found = match (p, id) {
        // ---- crashes and restarts
        ("microsoft-windows-kernel-power", 41) => m("unexpected_restart", ""),
        ("eventlog", 6008) => m("unexpected_restart_note", ""),
        ("bugcheck", 1001) | ("microsoft-windows-wer-systemerrorreporting", 1001) => {
            m("blue_screen", "")
        }
        ("user32", 1074) => m("restart_asked", restart_by(message)),
        ("microsoft-windows-kernel-general", 12) | ("eventlog", 6005) => m("pc_started", ""),
        ("microsoft-windows-kernel-general", 13) | ("eventlog", 6006) => m("pc_stopped", ""),
        // ---- graphics
        ("nvlddmkm", 153) | ("nvlddmkm", 13) | ("nvlddmkm", 14) => m("gpu_driver_error", ""),
        ("display", 4101) => m("gpu_reset", ""),
        ("nvlddmkm", _) | ("amdkmdag", _) | ("amdwddmg", _) | ("igfx", _) if level <= 3 => {
            m("gpu_driver_error", "")
        }
        ("microsoft-windows-dxgkrnl", _) if level <= 2 => m("gpu_reset", ""),
        // ---- disks and files
        ("disk", 7) => m("disk_bad_block", ""),
        ("disk", 11) | ("disk", 15) => m("disk_controller", ""),
        ("disk", 51) => m("disk_paging", ""),
        ("disk", 153) => m("disk_retried", ""),
        ("disk", 157) => m("disk_removed", ""),
        ("ntfs", 55)
        | ("ntfs", 98)
        | ("ntfs", 137)
        | ("microsoft-windows-ntfs", 55)
        | ("microsoft-windows-ntfs", 98)
        | ("microsoft-windows-ntfs", 137) => m("file_system", ""),
        ("stornvme", 129) | ("storahci", 129) | ("iastora", 129) | ("storport", 129) => {
            m("disk_reset", "")
        }
        ("microsoft-windows-storagespaces-driver", _) if level <= 2 => m("disk_controller", ""),
        ("volsnap", 25) | ("volsnap", 36) | ("volsnap", 33) => m("restore_points_lost", ""),
        ("volmgr", 161) | ("volmgr", 46) => m("crash_dump_failed", ""),
        ("application popup", 26) if message.to_lowercase().contains("delayed write") => {
            m("disk_write_failed", "")
        }
        // ---- hardware and heat
        ("microsoft-windows-whea-logger", 1) | ("microsoft-windows-whea-logger", 18) => {
            m("hardware_fatal", "")
        }
        ("microsoft-windows-whea-logger", _) => m("hardware_corrected", ""),
        ("microsoft-windows-kernel-processor-power", 37) => m("cpu_throttled", ""),
        ("microsoft-windows-resource-exhaustion-detector", 2004) => m("low_memory", ""),
        ("microsoft-windows-kernel-pnp", 219) => m("driver_not_loaded", ""),
        // ---- programs
        ("application error", 1000) => m("app_crash", program_in(message)),
        ("application hang", 1002) => m("app_hang", program_in(message)),
        (".net runtime", _) if level <= 2 => {
            let l = message.to_lowercase();
            if l.contains("you must install")
                || l.contains("failed to start")
                || l.contains("to run this application")
                || l.contains("framework: ")
            {
                m("app_missing_parts", program_in(message))
            } else {
                m("app_crash", program_in(message))
            }
        }
        ("sidebyside", 33) | ("sidebyside", 35) | ("sidebyside", 59) => {
            m("app_missing_parts", program_in(message))
        }
        // ---- services
        ("service control manager", 7031) | ("service control manager", 7034) => {
            m("service_crash", service_in(message))
        }
        ("service control manager", 7000)
        | ("service control manager", 7009)
        | ("service control manager", 7011)
        | ("service control manager", 7022)
        | ("service control manager", 7023)
        | ("service control manager", 7024)
        | ("service control manager", 7043) => m("service_failed", service_in(message)),
        // ---- updates
        ("microsoft-windows-windowsupdateclient", 20)
        | ("microsoft-windows-windowsupdateclient", 31)
        | ("microsoft-windows-windowsupdateclient", 25) => m("update_failed", ""),
        ("microsoft-windows-windowsupdateclient", 19) => m("update_installed", ""),
        ("microsoft-windows-servicing", _) if level <= 2 => m("update_failed", ""),
        ("microsoft-windows-winreagent", _) if level <= 2 => m("recovery_update_failed", ""),
        // ---- security
        ("microsoft-windows-windows defender", 1006)
        | ("microsoft-windows-windows defender", 1015)
        | ("microsoft-windows-windows defender", 1116)
        | ("microsoft-windows-windows defender", 1117) => m("threat_found", ""),
        ("microsoft-windows-windows defender", 1008)
        | ("microsoft-windows-windows defender", 1118)
        | ("microsoft-windows-windows defender", 1119) => m("threat_not_removed", ""),
        ("microsoft-windows-windows defender", 5001)
        | ("microsoft-windows-windows defender", 5008)
        | ("microsoft-windows-windows defender", 5010)
        | ("microsoft-windows-windows defender", 5012) => m("protection_off", ""),
        ("microsoft-windows-windows defender", 1002)
        | ("microsoft-windows-windows defender", 1005) => m("scan_stopped", ""),
        ("microsoft-windows-windows defender", 2001)
        | ("microsoft-windows-windows defender", 2003)
        | ("microsoft-windows-windows defender", 2004) => m("defender_update_failed", ""),
        ("microsoft-windows-security-auditing", 4625) => m("sign_in_failed", ""),
        ("microsoft-windows-security-auditing", 4740) => m("account_locked", ""),
        ("microsoft-windows-eventlog", 1102) | ("eventlog", 104) => m("log_cleared", ""),
        ("microsoft-windows-codeintegrity", _) if level <= 2 => m("blocked_driver", ""),
        // ---- network and clock
        ("microsoft-windows-dns-client", 1014) => m("dns_slow", ""),
        ("tcpip", 4199) => m("ip_conflict", ""),
        ("tcpip", 4227) | ("tcpip", 4231) | ("tcpip", 4266) => m("ports_exhausted", ""),
        ("microsoft-windows-time-service", 129)
        | ("microsoft-windows-time-service", 134)
        | ("microsoft-windows-time-service", 36) => m("clock_sync", ""),
        ("e1rexpress", 27)
        | ("e2fnexpress", 27)
        | ("rt640x64", 27)
        | ("e1dexpress", 27)
        | ("netwtw10", _)
        | ("netwtw14", _)
        | ("netwtw08", _)
            if level <= 3 =>
        {
            m("network_dropped", "")
        }
        ("microsoft-windows-wlan-autoconfig", 8002) => m("network_dropped", ""),
        // ---- start-up and sleep
        ("microsoft-windows-diagnostics-performance", 100) => m("boot_time", ""),
        ("microsoft-windows-diagnostics-performance", 101..=110) => {
            m("slow_startup_by", program_in(message))
        }
        ("microsoft-windows-diagnostics-performance", 200..=210) => m("slow_shutdown", ""),
        ("microsoft-windows-kernel-power", 42) => m("went_to_sleep", ""),
        ("microsoft-windows-kernel-power", 107) => m("woke_up", ""),
        ("microsoft-windows-power-troubleshooter", 1) => m("woke_up", ""),
        ("microsoft-windows-kernel-power", 125) | ("microsoft-windows-kernel-power", 137) => {
            m("routine", "")
        }
        // ---- what Windows logs all the time and is harmless
        ("microsoft-windows-distributedcom", 10016)
        | ("microsoft-windows-distributedcom", 10010)
        | ("microsoft-windows-distributedcom", 10005)
        | ("distributedcom", 10016)
        | ("distributedcom", 10010) => m("routine_dcom", ""),
        ("microsoft-windows-kernel-eventtracing", _)
        | ("perflib", _)
        | ("microsoft-windows-perflib", _)
        | ("microsoft-windows-security-spp", _)
        | ("microsoft-windows-user profiles service", 1530)
        | ("microsoft-windows-user profile service", 1530)
        | ("schannel", _)
        | ("esent", _)
        | ("microsoft-windows-devicesetupmanager", _)
        | ("lsasrv", 6155)
        | ("microsoft-windows-lsa", 6155)
        | ("microsoft-windows-winlogon", 6000)
        | ("microsoft-windows-winlogon", 6003)
        | ("winlogon", 6000)
        | ("microsoft-windows-wmi", 10)
        | ("vss", 8193)
        | ("vss", 13)
        | ("microsoft-windows-search", _)
        | ("microsoft-windows-defrag", _)
        | ("microsoft-windows-restartmanager", _)
        | ("microsoft-windows-bits-client", _)
        | ("microsoft-windows-hyper-v-vmms", 15160)
        | ("edgeupdate", _)
        | ("gupdate", _)
        | ("microsoftedgeupdate", _)
        | ("microsoft-windows-appmodel-runtime", _)
        | ("microsoft-windows-apps", _)
        | ("microsoft-windows-time-service", 158)
        | ("microsoft-windows-gpupdate", _)
            if level >= 2 =>
        {
            m("routine", "")
        }
        _ => None,
    };
    if found.is_some() {
        return found;
    }
    if level == 0 || level >= 4 {
        return None;
    }
    let _ = log;
    m(&format!("other:{provider}:{id}"), "")
}

/// What Forge says about a kind (see `classify`).
pub fn info(kind: &str) -> KindInfo {
    use Severity::*;
    let k = |area, severity, title, meaning, todo| KindInfo {
        area,
        severity,
        title,
        meaning,
        todo,
    };
    match kind {
        "unexpected_restart" => k("restarts", Act, "The PC restarted without shutting down cleanly",
            "Windows came back up after the PC stopped without a proper shutdown: it froze, lost power, was held off at the button, or crashed so hard nothing was written.",
            "If you didn't hold the power button or lose power, look at what was running then (a game, a model, a render). Repeats point at power (PSU), heat, a GPU overclock or a driver. Forge shows a blue screen next to it when there was one."),
        "unexpected_restart_note" => k("restarts", Routine, "Windows noted the last shutdown was unexpected",
            "The event log's own note that follows an unclean restart. It is the same thing as \"restarted without shutting down cleanly\", so it isn't counted twice.",
            "Nothing extra to do."),
        "blue_screen" => k("restarts", Act, "Windows stopped with a blue screen",
            "Windows hit an error it couldn't recover from and restarted. The message has the stop code and often the driver that caused it.",
            "Note the stop code. Repeats with the same driver mean updating or rolling back that driver; different codes each time point at RAM, heat or power. Ask Forge about it to look up the code."),
        "restart_asked" => k("restarts", Fyi, "Restarted or shut down by {}",
            "Someone or something asked Windows to restart or shut down. Restarts by Windows Update happen outside your active hours.",
            "Nothing to do. If Windows Update restarts at bad times, set your active hours in Settings › Windows Update › Advanced options."),
        "pc_started" => k("startup", Routine, "Windows started", "A normal start.", "Nothing to do."),
        "pc_stopped" => k("startup", Routine, "Windows shut down", "A normal shutdown.", "Nothing to do."),
        "gpu_driver_error" => k("graphics", Look, "The graphics driver reported an error",
            "The NVIDIA (or other GPU) driver logged an error. Event 153 or 13/14 usually means the GPU stopped responding for a moment, often during heavy model, game or render work.",
            "One now and then is common. Several in a day: update or clean-install the GPU driver, remove any GPU overclock or undervolt, check temperatures, and make sure the power cables are firmly in. Forge's AI use page shows what was running then."),
        "gpu_reset" => k("graphics", Look, "The display driver stopped responding and was restarted",
            "Windows saw the graphics driver hang and restarted it (a TDR). Programs using the GPU then can crash or lose their work.",
            "Same as driver errors: driver update, no overclock, check heat and power. If it happens under model loads only, a smaller model or less GPU memory use helps."),
        "disk_bad_block" => k("disks", Act, "A disk has bad blocks",
            "Windows couldn't read part of a disk. Bad blocks often mean the disk is starting to fail.",
            "Back up what matters on that disk now. Then check its health (CrystalDiskInfo, or the maker's tool) and plan to replace it if the count grows."),
        "disk_controller" => k("disks", Act, "A disk or its controller reported an error",
            "Windows lost contact with a disk or its controller for a moment.",
            "Back up, then check the cable (SATA) or reseat the drive (NVMe), and its health in CrystalDiskInfo. USB drives do this when unplugged or short of power."),
        "disk_paging" => k("disks", Act, "Windows couldn't read or write memory paged to disk",
            "A read or write for the page file failed. This often comes with a failing disk or a loose connection.",
            "Back up and check the disk's health. If it keeps happening, move the page file to another drive."),
        "disk_retried" => k("disks", Look, "A disk was slow to answer and Windows tried again",
            "A read or write took too long and had to be retried. A few under very heavy load are normal; many point at a tired disk, cable or controller driver.",
            "Check the disk's health. Update the storage (chipset or NVMe) driver if it keeps happening."),
        "disk_reset" => k("disks", Look, "A disk was reset after it stopped answering",
            "The storage driver had to reset a disk that stopped responding. Programs may freeze for a few seconds when this happens.",
            "Update the NVMe or chipset driver and the drive's firmware. Check the drive's health and temperature; NVMe drives slow down and stall when hot."),
        "disk_removed" => k("disks", Fyi, "A disk disappeared",
            "A disk was removed while in use. Normal for USB drives you unplug.",
            "Nothing to do for a USB drive. For a built-in disk, check its cable and power."),
        "file_system" => k("disks", Act, "A drive's file system has problems",
            "NTFS found damaged structures on a drive. Files on it may be damaged or go missing.",
            "Back up the drive, then run chkdsk on it (Properties › Tools › Check) and restart when it asks."),
        "restore_points_lost" => k("disks", Look, "Restore points or shadow copies were deleted",
            "Windows dropped its saved copies (used by System Restore and Previous versions), usually because the space for them ran out.",
            "If you rely on System Restore, give it more space: System Properties › System Protection › Configure."),
        "crash_dump_failed" => k("disks", Look, "Windows couldn't save a crash dump",
            "After a crash Windows couldn't write its crash details, often because the page file is too small or on another drive.",
            "Keep a page file on C: (System managed size). Without dumps, blue screens are harder to explain."),
        "disk_write_failed" => k("disks", Act, "Windows couldn't finish writing a file",
            "Data waiting to be written to a disk was lost (a delayed write failed). The file may be damaged.",
            "Check the disk's connection and health, then run chkdsk on it."),
        "hardware_fatal" => k("hardware", Act, "The hardware reported a serious error",
            "The CPU, memory or a PCIe device reported an error that couldn't be corrected. This often comes just before a freeze or blue screen.",
            "Remove any CPU, RAM (XMP/EXPO) or GPU overclock, test the RAM (Windows Memory Diagnostic or MemTest86) and check temperatures."),
        "hardware_corrected" => k("hardware", Look, "The hardware corrected an error by itself",
            "The CPU, memory or a PCIe link (often the GPU or an NVMe slot) hit an error and fixed it. A few are harmless; a steady stream means a link is marginal.",
            "If it is many a day, update the BIOS and chipset driver, and try turning off PCIe power saving (Power Options › PCI Express › Link State Power Management: Off)."),
        "cpu_throttled" => k("hardware", Look, "The CPU was slowed down by the firmware",
            "The processor ran slower than it should, usually because it got too hot or the power limit was hit.",
            "Check the CPU cooler and case airflow, and clean the dust out. Long model runs on the CPU make this more likely."),
        "low_memory" => k("hardware", Look, "Windows ran low on memory",
            "RAM and the page file were nearly full. Windows may have closed a program to free memory; the message names the biggest users.",
            "Look at which programs were using the most (the message lists them). Big models loaded in RAM, Docker or WSL are common causes; a larger page file gives breathing room."),
        "driver_not_loaded" => k("hardware", Fyi, "A driver didn't load at start-up",
            "A device's driver didn't load when Windows started. Usually a leftover device or a driver that loads later anyway.",
            "Nothing to do unless a device stopped working; if so, reinstall its driver."),
        "app_crash" => k("apps", Look, "{} crashed",
            "The program stopped with an error and Windows closed it.",
            "Once is fine. If it keeps crashing, update or reinstall it; the faulting module in the details shows which part failed (a DLL from a plugin or driver is a common cause)."),
        "app_hang" => k("apps", Look, "{} stopped responding",
            "The program froze and was closed (by you or Windows).",
            "If it keeps freezing, update it, and check whether something else was busy at the same time (disk, GPU or memory)."),
        "app_missing_parts" => k("apps", Look, "{} couldn't start: missing parts",
            "Windows couldn't find something the program needs to start, usually a .NET or Visual C++ runtime. The details name the version it wants and the ones installed. A program that tries again and again can fill the log on its own.",
            "Install the runtime the details ask for (for .NET, the matching \".NET Desktop Runtime\" from Microsoft, x64), or remove the program from start-up if you no longer use it."),
        "service_crash" => k("services", Look, "The {} service crashed",
            "A Windows background service stopped unexpectedly. Windows usually starts it again.",
            "Once is fine. If it repeats, update the program the service belongs to, or turn the service off if you don't use it."),
        "service_failed" => k("services", Look, "The {} service didn't start",
            "A background service failed to start or took too long. Some services do this harmlessly at start-up.",
            "If the program it belongs to works, ignore it. Otherwise reinstall that program or set the service to Automatic (Delayed Start)."),
        "update_failed" => k("updates", Look, "A Windows update failed to install",
            "Windows Update tried to install something and it failed. It will usually try again.",
            "If the same update keeps failing, run the Windows Update troubleshooter or install it by hand from the Microsoft Update Catalog using the KB number in the details."),
        "recovery_update_failed" => k("updates", Look, "The Windows recovery tools couldn't update",
            "Windows Update failed to update the recovery environment (WinRE, used by Reset this PC and start-up repair). The PC works normally; recovery may be older or unavailable.",
            "Usually fixed by a later update. If it keeps failing, the recovery partition may be too small; check with reagentc /info in an admin terminal."),
        "update_installed" => k("updates", Fyi, "Updates installed",
            "Windows Update installed updates.",
            "Nothing to do. Worth knowing when a problem starts right after an update."),
        "threat_found" => k("security", Act, "Microsoft Defender found a threat",
            "Defender detected something it thinks is malware. The details name the file and what Defender did.",
            "Open Windows Security › Protection history to see what was found and that it was removed or quarantined. If you trust the file, you can allow it there."),
        "threat_not_removed" => k("security", Act, "Defender couldn't deal with a threat",
            "Defender found something and failed to remove or quarantine it.",
            "Open Windows Security › Protection history and run a full scan or a Microsoft Defender Offline scan."),
        "protection_off" => k("security", Act, "Real-time protection was turned off",
            "Defender's real-time protection (or part of it) was turned off. If you didn't do it, something else did.",
            "Check Windows Security › Virus & threat protection and turn it back on unless another antivirus is meant to be running."),
        "defender_update_failed" => k("security", Look, "Defender couldn't update",
            "Defender failed to update its threat definitions or engine.",
            "Run Windows Update. It usually catches up by itself once the network is fine."),
        "scan_stopped" => k("security", Fyi, "A Defender scan stopped before finishing",
            "A scheduled Defender scan was stopped or failed part way, often because the PC got busy, went to sleep or restarted.",
            "Nothing to do now and then. If scans never finish, run a Quick scan by hand in Windows Security."),
        "sign_in_failed" => k("security", Look, "Failed sign-in attempts",
            "Someone (or a program with an old password) tried to sign in and got it wrong.",
            "A few after you mistype are normal. Many, or from network sign-ins you don't recognise, mean something is trying passwords; check the details for where from."),
        "account_locked" => k("security", Act, "An account was locked out",
            "Too many wrong passwords locked an account.",
            "If it wasn't you, change that account's password and look at the failed sign-ins."),
        "log_cleared" => k("security", Look, "An event log was cleared",
            "Someone or a cleanup tool emptied an event log. Older history is gone.",
            "Fine if you or a cleanup tool did it. Otherwise it can be a sign of something hiding its tracks."),
        "blocked_driver" => k("security", Look, "Windows blocked a driver or file from loading",
            "Code Integrity stopped a file that wasn't signed properly, or is on Microsoft's blocklist.",
            "Usually an old driver from a game anti-cheat, RGB or overclocking tool. Update or remove that program."),
        "dns_slow" => k("network", Fyi, "Name lookups timed out",
            "Windows couldn't look up a web address in time. A few are normal when the internet drops.",
            "Many a day: restart the router, or set a reliable DNS (for example 1.1.1.1) in the network adapter's settings."),
        "ip_conflict" => k("network", Act, "Another device has the same IP address",
            "Two devices on the network are using the same address, so one of them loses its connection.",
            "Restart the router, or give the PC a fixed address outside the router's DHCP range."),
        "ports_exhausted" => k("network", Look, "Windows ran out of network ports",
            "A program opened so many connections that Windows had no free ports left, so new connections failed for a while. Usually one program leaking connections.",
            "If connections fail at those times, find the program with the most connections (in a terminal: netstat -ano, then look up the PID in Task Manager) and update or restart it."),
        "clock_sync" => k("network", Look, "The clock couldn't sync with the internet",
            "Windows couldn't reach its time server. A drifting clock breaks sign-ins and HTTPS.",
            "Settings › Time & language › Date & time › Sync now. If it keeps failing, the network or a firewall is blocking it."),
        "network_dropped" => k("network", Fyi, "The network connection dropped",
            "The network adapter lost its link for a moment (cable, Wi-Fi or router).",
            "Many a day: update the network driver, try another cable or port, and turn off the adapter's power saving."),
        "boot_time" => k("startup", Fyi, "Start-up time",
            "Windows measured how long it took to start.",
            "Forge charts this so you can see if start-up is getting slower."),
        "slow_startup_by" => k("startup", Fyi, "{} slowed start-up",
            "Windows noticed this program, driver or service made start-up slower than usual.",
            "If start-up feels slow, stop it starting with Windows (Task Manager › Startup apps)."),
        "slow_shutdown" => k("startup", Fyi, "Shutdown was slow",
            "Windows noticed shutting down took longer than usual, often a program that wouldn't close.",
            "Nothing to do unless it keeps happening; the details name the program."),
        "went_to_sleep" => k("startup", Fyi, "The PC went to sleep", "The PC went to sleep.", "Nothing to do."),
        "woke_up" => k("startup", Fyi, "The PC woke up",
            "The PC woke from sleep. The details say what woke it (you, the network, a timer).",
            "If it wakes by itself at night, see which device woke it and turn off its \"Allow this device to wake the computer\" box in Device Manager."),
        "routine_dcom" => k("other", Routine, "DCOM permission warnings",
            "Windows components asking for permissions they don't have. Microsoft says these are expected and harmless.",
            "Nothing to do. Forge hides these."),
        "routine" => k("other", Routine, "Routine Windows messages",
            "Things Windows logs all the time that don't mean anything is wrong: licensing checks, performance counters, search, secure connections closing, app store tasks.",
            "Nothing to do. Forge hides these."),
        _ => k("other", Fyi, "{}",
            "Forge doesn't have an explanation for this event yet. It is an error or warning Windows logged.",
            "Press Ask about this to have a model look it up, or Hide it if it doesn't matter to you."),
    }
}

/// Kinds that mean the same incident as another and aren't counted on
/// their own.
pub fn counted(kind: &str) -> bool {
    kind != "unexpected_restart_note"
}

/// The title for a group, with its subject filled in.
pub fn title(kind: &str, subject: &str) -> String {
    let i = info(kind);
    if let Some(rest) = kind.strip_prefix("other:") {
        let (prov, id) = rest.rsplit_once(':').unwrap_or((rest, ""));
        return format!("{prov} event {id}");
    }
    if i.title.contains("{}") {
        let s = if subject.is_empty() {
            match i.area {
                "services" => "A",
                _ => "A program",
            }
        } else {
            subject
        };
        // "The Docker Desktop Service service" reads badly.
        let t = if s.to_lowercase().ends_with(" service") {
            i.title.replace("{} service", s)
        } else {
            i.title.replace("{}", s)
        };
        // "The A service" reads badly.
        t.replace("The A service", "A service")
    } else {
        i.title.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_from_events() {
        let c = |p: &str, id, level, msg: &str| classify("System", p, id, level, msg);
        assert_eq!(
            c("Microsoft-Windows-Kernel-Power", 41, 1, "").unwrap().kind,
            "unexpected_restart"
        );
        assert_eq!(c("nvlddmkm", 153, 2, "").unwrap().kind, "gpu_driver_error");
        assert_eq!(c("Display", 4101, 3, "").unwrap().kind, "gpu_reset");
        let crash = classify(
            "Application",
            "Application Error",
            1000,
            2,
            "Faulting application name: Code.exe, version: 1.0",
        )
        .unwrap();
        assert_eq!(crash.subject, "Code.exe");
        let svc = c(
            "Service Control Manager",
            7031,
            2,
            "The Docker Desktop Service service terminated unexpectedly.  It has done this 1 time(s).",
        )
        .unwrap();
        assert_eq!(svc.kind, "service_crash");
        assert_eq!(svc.subject, "Docker Desktop Service");
        let wait = c("Service Control Manager", 7009, 2, "A timeout was reached (30000 milliseconds) while waiting for the Foo Bar service to connect.").unwrap();
        assert_eq!(wait.subject, "Foo Bar");
        assert_eq!(
            c("Microsoft-Windows-DistributedCOM", 10016, 3, "")
                .unwrap()
                .kind,
            "routine_dcom"
        );
        // Information with no rule isn't kept; an unknown error is.
        assert!(c("SomeVendor", 5, 4, "").is_none());
        assert_eq!(
            c("SomeVendor", 5, 2, "").unwrap().kind,
            "other:SomeVendor:5"
        );
        assert_eq!(title("other:SomeVendor:5", ""), "SomeVendor event 5");
        assert_eq!(title("app_crash", "Code.exe"), "Code.exe crashed");
        assert_eq!(title("service_crash", ""), "A service crashed");
        assert_eq!(
            title("service_crash", "Docker Desktop Service"),
            "The Docker Desktop Service crashed"
        );
    }

    #[test]
    fn restarts_and_boot_times() {
        let msg = "The process C:\\WINDOWS\\uus\\AMD64\\MoUsoCoreWorker.exe (PC) has initiated the restart of computer PC on behalf of user NT AUTHORITY\\SYSTEM for the following reason: Operating System: Service pack (Planned)";
        assert_eq!(restart_by(msg), "Windows Update");
        assert_eq!(
            restart_by("The process C:\\Windows\\Explorer.EXE (PC) has initiated the power off"),
            "You, from the Start menu"
        );
        let boot =
            "Windows has started up: \n     Boot Duration : 45123ms\n     IsDegradation : false";
        assert_eq!(boot_seconds(boot), Some(45.123));
        // Every kind has words, and every area named is known.
        for kind in [
            "unexpected_restart",
            "blue_screen",
            "disk_bad_block",
            "threat_found",
            "boot_time",
            "routine",
        ] {
            let i = info(kind);
            assert!(AREAS.iter().any(|(a, _)| *a == i.area));
            assert!(!i.meaning.is_empty() && !i.todo.is_empty());
        }
    }
}
