//! Error codes in plain words: Windows error and HRESULT codes (0x80070005),
//! Windows Update and Setup results (0x8024…, 0xC1900101), crash codes
//! (0xC0000005), installer exit codes (1603, 3010), Device Manager's
//! "Code 43" and stop codes from a blue screen (0x116).
//!
//! Forge keeps its own list of the common ones, with what to try. Any
//! other Windows or HRESULT code is looked up in Windows' own message
//! table on this PC (offline). A code says what Windows reported, not why
//! it happened, and it is never by itself a reason to change anything.

use serde::{Deserialize, Serialize};

/// What kind of code it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Device Manager's problem code ("Code 43").
    Device,
    /// An HRESULT, Windows Update or Setup result (0x8…).
    Hresult,
    /// A crash or NTSTATUS code (0xC…).
    Crash,
    /// A Win32 error or a program's exit code (5, 1603).
    Win32,
    /// A blue screen's stop code.
    StopCode,
}

/// One code explained.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Explained {
    /// The code as Forge writes it: `0x80070005`, `Code 43`, `1603`.
    pub code: String,
    pub kind: Kind,
    /// Its name, where it has one (`E_ACCESSDENIED`).
    pub name: String,
    /// What it means, in plain words.
    pub meaning: String,
    /// What usually helps. Empty when Forge has no advice.
    pub try_this: String,
    /// `forge` (Forge's own list) or `windows` (this PC's message table).
    pub source: String,
}

/// Device Manager problem codes: (code, meaning, what to try).
const DEVICE: &[(u32, &str, &str)] = &[
    (1, "The device isn't set up properly.", "Update its driver, or uninstall it in Device Manager and restart so Windows sets it up again."),
    (3, "Its driver may be damaged, or Windows is short of memory.", "Close a few programs, then update or reinstall the driver."),
    (10, "The device can't start.", "Unplug it and plug it back in (or restart), then update its driver from the maker's site."),
    (12, "It can't find enough free resources: another device may be in the way.", "Turn off a device you don't use, or update the BIOS and the chipset drivers."),
    (14, "It won't work until the PC restarts.", "Restart the PC."),
    (18, "Its drivers need reinstalling.", "Uninstall it in Device Manager, then restart, or install the maker's driver."),
    (19, "Its settings in the registry are damaged.", "Uninstall it in Device Manager and restart; if it's a DVD or USB drive, the maker's driver helps."),
    (21, "Windows is removing it.", "Wait a moment and refresh Device Manager, or restart."),
    (22, "It's turned off in Device Manager.", "If you didn't mean to, right-click it in Device Manager and choose Enable device."),
    (24, "It isn't there, isn't working properly, or has no driver installed.", "Check the cable and plug, then install its driver."),
    (28, "Its driver isn't installed.", "Install the driver from the maker's site, or let Windows Update find one (Optional updates)."),
    (29, "It's turned off in the BIOS or firmware.", "Turn it on in the BIOS setup."),
    (31, "Windows can't load its driver.", "Update or reinstall the driver."),
    (32, "Its driver is turned off.", "Reinstall the driver; a policy or another program may have turned it off."),
    (37, "Windows can't start its driver.", "Reinstall the driver from the maker's site."),
    (38, "An older copy of its driver is still in memory.", "Restart the PC."),
    (39, "Its driver is damaged or missing.", "Reinstall the driver; if that fails, uninstall the device and restart."),
    (41, "Windows loaded the driver but can't find the device.", "Check it's plugged in, then uninstall it and restart."),
    (43, "Windows stopped it because it reported a problem.", "Unplug it and plug it into another port, try another cable, update its driver. For a graphics card, a clean driver install often helps."),
    (45, "It isn't plugged in right now.", "Nothing to do unless you expected it to be there."),
    (47, "It's waiting to be removed safely.", "Unplug it, then plug it back in."),
    (48, "Its driver is blocked because it's known to cause problems.", "Get a newer driver from the maker."),
    (52, "Windows can't check its driver's signature.", "Get a signed driver from the maker; check Secure Boot and the date and time."),
];

/// HRESULTs and Windows Update / Setup results.
const HRESULT: &[(u32, &str, &str, &str)] = &[
    (0x8000_4005, "E_FAIL", "Something failed without saying what.", "Look at the lines around it in the log for the real cause."),
    (0x8000_FFFF, "E_UNEXPECTED", "Something failed that the program didn't expect.", "Run it again; if it repeats, restart the PC."),
    (0x8007_0002, "ERROR_FILE_NOT_FOUND", "A file it needed isn't there.", "Reinstall the program, or for Windows Update reset its cache."),
    (0x8007_0003, "ERROR_PATH_NOT_FOUND", "A folder it needed isn't there.", "Reinstall the program."),
    (0x8007_0005, "E_ACCESSDENIED", "Access denied: it wasn't allowed to do that.", "Run it as administrator, or check that antivirus isn't blocking it."),
    (0x8007_000E, "E_OUTOFMEMORY", "It ran out of memory.", "Close other programs, or restart the PC."),
    (0x8007_0020, "ERROR_SHARING_VIOLATION", "A file was in use by another program.", "Close the other program, or restart, then try again."),
    (0x8007_0057, "E_INVALIDARG", "It was given something it couldn't use.", "Usually a program bug: update the program."),
    (0x8007_0070, "ERROR_DISK_FULL", "The drive is full.", "Free up space, then try again."),
    (0x8007_00C1, "ERROR_BAD_EXE_FORMAT", "The program file is damaged or for another kind of PC.", "Download and install it again."),
    (0x8007_0422, "ERROR_SERVICE_DISABLED", "A service it needs is turned off.", "Set the service back to Manual or Automatic (for Windows Update: wuauserv and BITS)."),
    (0x8007_045D, "ERROR_IO_DEVICE", "The drive or device had a read or write error.", "Check the drive's health on This PC › Hardware; back up first."),
    (0x8007_04C7, "ERROR_CANCELLED", "It was cancelled.", "Nothing failed; start it again if you meant to."),
    (0x8007_0643, "ERROR_INSTALL_FAILURE", "An install failed (often .NET or the recovery partition update).", "Restart and try again; for the recovery update, the recovery partition may be too small."),
    (0x8007_0652, "ERROR_INSTALL_ALREADY_RUNNING", "Another install is already running.", "Wait for it to finish, or restart, then try again."),
    (0x8007_06BA, "RPC_S_SERVER_UNAVAILABLE", "A Windows service it talks to isn't answering.", "Restart the PC."),
    (0x8007_1A91, "ERROR_RESOURCE_TYPE_NOT_FOUND", "Something it expected isn't there.", "Update the program."),
    (0x8007_2EE2, "ERROR_INTERNET_TIMEOUT", "The connection timed out.", "Check the internet connection, VPN or proxy, then try again."),
    (0x8007_2EE7, "ERROR_INTERNET_NAME_NOT_RESOLVED", "A web address didn't look up (DNS).", "Check the internet connection; flushing DNS can help."),
    (0x8007_2EFD, "ERROR_INTERNET_CANNOT_CONNECT", "It couldn't connect to the server.", "Check the internet connection, firewall or VPN."),
    (0x8007_2EFE, "ERROR_INTERNET_CONNECTION_ABORTED", "The connection dropped.", "Try again on a steadier connection."),
    (0x8007_2F8F, "ERROR_INTERNET_SECURE_FAILURE", "A secure connection failed: often the PC's clock is wrong.", "Check the date, time and time zone, then try again."),
    (0x8007_3712, "ERROR_SXS_COMPONENT_STORE_CORRUPT", "Windows' store of components is damaged.", "Run DISM /Online /Cleanup-Image /RestoreHealth as administrator, then sfc /scannow."),
    (0x800B_0109, "CERT_E_UNTRUSTEDROOT", "A certificate isn't trusted.", "Check the date and time, and update Windows' root certificates."),
    (0x8024_0017, "WU_E_NOT_APPLICABLE", "The update doesn't apply to this PC.", "Nothing to do."),
    (0x8024_001E, "WU_E_SERVICE_STOP", "Windows Update stopped, often because the PC was shutting down.", "Restart and let it try again."),
    (0x8024_0034, "WU_E_DOWNLOAD_FAILED", "The update didn't download.", "Check the connection and free space; resetting the update cache helps."),
    (0x8024_200D, "WU_E_UH_NEEDANOTHERDOWNLOAD", "The update needs more downloading.", "Let Windows Update try again."),
    (0x8024_402C, "WU_E_PT_WINHTTP_NAME_NOT_RESOLVED", "Windows Update couldn't look up its server (DNS or proxy).", "Check the internet connection and any proxy or VPN."),
    (0x8024_402F, "WU_E_PT_ECP_SUCCEEDED_WITH_ERRORS", "Downloads were blocked part way, often by a firewall or filter.", "Check the firewall, VPN or web filter."),
    (0x8024_4022, "WU_E_PT_HTTP_STATUS_SERVICE_UNAVAIL", "Microsoft's update server was busy.", "Try again later."),
    (0x8024_6007, "WU_E_DM_NOTDOWNLOADED", "The update hasn't finished downloading.", "Let it carry on; check the connection."),
    (0x8024_6008, "WU_E_DM_FAILTOCONNECTTOBITS", "Windows Update couldn't use BITS, the download service.", "Start the BITS service (or restart), then try again."),
    (0x8024_A105, "WU_E_AU_NO_REGISTERED_SERVICE", "Windows Update's settings are muddled.", "Reset Windows Update's cache, or run its troubleshooter."),
    (0x8024_A206, "WU_E_AU_OOBE_IN_PROGRESS", "Windows is still setting itself up.", "Let set-up finish."),
    (0x800F_0831, "CBS_E_STORE_CORRUPTION", "A part the update builds on is missing.", "Install the update before it, or run DISM /RestoreHealth."),
    (0x800F_081F, "CBS_E_SOURCE_MISSING", "Files the update needs weren't found.", "Run DISM /Online /Cleanup-Image /RestoreHealth with the internet on."),
    (0x800F_0922, "CBS_E_INSTALLERS_FAILED", "An update step failed: often no connection to Microsoft or the system reserved partition is full.", "Check the connection and VPN, restart, and try again."),
    (0x800F_0988, "PSFX_E_INVALID_DELTA_COMBINATION", "The update couldn't be applied over what's there.", "Run DISM /Online /Cleanup-Image /StartComponentCleanup, then try again."),
    (0xC190_0101, "", "A driver stopped the Windows upgrade.", "Update drivers (graphics, storage, network), unplug extra USB devices, then try again."),
    (0xC190_0208, "", "A program on the PC isn't compatible with the upgrade.", "Uninstall or update the program it names (often antivirus)."),
    (0xC190_0200, "", "The PC doesn't meet the upgrade's minimum needs.", "Check TPM, Secure Boot and the processor list for the new version."),
    (0xC190_020E, "", "There isn't enough free space for the upgrade.", "Free up space (20 GB or more), then try again."),
    (0x8019_019A, "", "Signing in to a Microsoft account failed.", "Remove and add the account again in Settings."),
    (0xE043_4352, "", "A .NET program crashed with an error it didn't handle.", "Update the program and the .NET runtime it needs."),
];

/// Crash (NTSTATUS) codes.
const CRASH: &[(u32, &str, &str, &str)] = &[
    (0x8000_0003, "STATUS_BREAKPOINT", "The program hit a breakpoint: usually a bug that stops it on purpose.", "Update the program."),
    (0xC000_0005, "STATUS_ACCESS_VIOLATION", "The program read or wrote memory it shouldn't: a bug, a damaged install, or an add-on.", "Update or reinstall it; turn off overlays and add-ons; if many programs do it, test the memory."),
    (0xC000_001D, "STATUS_ILLEGAL_INSTRUCTION", "The program ran an instruction this processor doesn't have.", "Update the program; check it's the right version for this PC."),
    (0xC000_0094, "STATUS_INTEGER_DIVIDE_BY_ZERO", "The program divided by zero: a bug.", "Update the program."),
    (0xC000_00FD, "STATUS_STACK_OVERFLOW", "The program ran out of stack: a bug.", "Update the program."),
    (0xC000_0135, "STATUS_DLL_NOT_FOUND", "A DLL the program needs is missing.", "Reinstall it, and the Visual C++ or .NET runtime it needs."),
    (0xC000_0139, "STATUS_ENTRYPOINT_NOT_FOUND", "A DLL is the wrong version.", "Reinstall the program and its runtimes."),
    (0xC000_0142, "STATUS_DLL_INIT_FAILED", "A DLL failed to start.", "Restart the PC; reinstall the program."),
    (0xC000_0374, "STATUS_HEAP_CORRUPTION", "The program damaged its own memory: a bug or a bad add-on.", "Update it and turn off add-ons."),
    (0xC000_0409, "STATUS_STACK_BUFFER_OVERRUN", "The program stopped itself after a fault (Windows' fail-fast).", "Update or reinstall it; check its add-ons."),
    (0xC000_041D, "STATUS_FATAL_USER_CALLBACK_EXCEPTION", "A fault happened inside a call from Windows.", "Update the program and the graphics driver."),
    (0xC000_0602, "STATUS_FAIL_FAST_EXCEPTION", "The program stopped itself on purpose after a fault.", "Update or reinstall it."),
    (0xC000_013A, "STATUS_CONTROL_C_EXIT", "It was stopped with Ctrl+C or closed.", "Nothing failed."),
    (0xC000_0017, "STATUS_NO_MEMORY", "It ran out of memory.", "Close other programs, raise the page file, or add RAM."),
    (0xC000_0006, "STATUS_IN_PAGE_ERROR", "Windows couldn't read part of the program from the drive.", "Check the drive's health; reinstall the program."),
];

/// Win32 errors and installers' exit codes.
const WIN32: &[(u32, &str, &str, &str)] = &[
    (1, "ERROR_INVALID_FUNCTION", "The program reported a general failure (exit code 1).", "Read the program's own output for why."),
    (2, "ERROR_FILE_NOT_FOUND", "A file isn't there.", "Check the path."),
    (3, "ERROR_PATH_NOT_FOUND", "A folder isn't there.", "Check the path."),
    (5, "ERROR_ACCESS_DENIED", "Access denied.", "Run it as administrator, or check permissions."),
    (32, "ERROR_SHARING_VIOLATION", "A file is in use by another program.", "Close the other program, then try again."),
    (87, "ERROR_INVALID_PARAMETER", "It was given something it can't use.", "Check the command's options."),
    (112, "ERROR_DISK_FULL", "The drive is full.", "Free up space."),
    (1223, "ERROR_CANCELLED", "You (or a prompt) cancelled it.", "Nothing failed."),
    (1602, "ERROR_INSTALL_USEREXIT", "The install was cancelled.", "Run it again if you meant to install."),
    (1603, "ERROR_INSTALL_FAILURE", "The installer failed (a general install error).", "Restart, run it as administrator, and check its log; an older version may need removing first."),
    (1618, "ERROR_INSTALL_ALREADY_RUNNING", "Another install is running.", "Wait for it, or restart, then try again."),
    (1619, "ERROR_INSTALL_PACKAGE_OPEN_FAILED", "The installer file couldn't be opened.", "Download it again."),
    (1638, "ERROR_PRODUCT_VERSION", "Another version is already installed.", "Uninstall it first, or use the update."),
    (1641, "ERROR_SUCCESS_REBOOT_INITIATED", "It worked, and the PC is restarting to finish.", "Nothing to do."),
    (3010, "ERROR_SUCCESS_REBOOT_REQUIRED", "It worked; Windows needs a restart to finish.", "Restart when it suits you."),
];

/// Blue screen stop codes.
const STOP: &[(u32, &str, &str, &str)] = &[
    (0x0A, "IRQL_NOT_LESS_OR_EQUAL", "A driver touched memory it shouldn't.", "Update drivers, then test the memory; undo any overclock."),
    (0x1E, "KMODE_EXCEPTION_NOT_HANDLED", "A driver hit an error it didn't handle.", "Update drivers, especially ones installed just before."),
    (0x3B, "SYSTEM_SERVICE_EXCEPTION", "A driver or Windows part faulted.", "Update the graphics driver and Windows; run sfc /scannow."),
    (0x50, "PAGE_FAULT_IN_NONPAGED_AREA", "Bad memory or a faulty driver.", "Test the memory; update or roll back recent drivers."),
    (0x7E, "SYSTEM_THREAD_EXCEPTION_NOT_HANDLED", "A driver faulted.", "Update or roll back the driver it names."),
    (0x9F, "DRIVER_POWER_STATE_FAILURE", "A driver didn't handle sleep or wake.", "Update drivers; turn off fast start-up to test."),
    (0xEF, "CRITICAL_PROCESS_DIED", "A core Windows process stopped.", "Run sfc /scannow and DISM /RestoreHealth; check the drive."),
    (0x116, "VIDEO_TDR_FAILURE", "The graphics driver stopped answering and couldn't recover.", "Clean-install the graphics driver; check the card's temperature and power cables; undo any overclock."),
    (0x124, "WHEA_UNCORRECTABLE_ERROR", "The hardware reported an error it couldn't fix (processor, memory, power).", "Undo overclocks and XMP to test, check temperatures and the power supply."),
    (0x133, "DPC_WATCHDOG_VIOLATION", "A driver took too long (often storage or network).", "Update storage, chipset and SSD firmware."),
    (0x139, "KERNEL_SECURITY_CHECK_FAILURE", "Windows found damaged data in a driver.", "Update drivers; test the memory."),
    (0x1A, "MEMORY_MANAGEMENT", "Memory got muddled: often bad RAM or a driver.", "Test the memory (Windows Memory Diagnostic)."),
];

fn hex(v: u32) -> String {
    format!("0x{v:08X}")
}

fn row(code: String, kind: Kind, name: &str, meaning: &str, try_this: &str) -> Explained {
    Explained {
        code,
        kind,
        name: name.into(),
        meaning: meaning.into(),
        try_this: try_this.into(),
        source: "forge".into(),
    }
}

/// A Device Manager problem code explained.
pub fn device(code: u32) -> Explained {
    match DEVICE.iter().find(|(c, ..)| *c == code) {
        Some((_, m, t)) => row(format!("Code {code}"), Kind::Device, "", m, t),
        None => row(
            format!("Code {code}"),
            Kind::Device,
            "",
            "Device Manager reports a problem with it.",
            "Update or reinstall its driver.",
        ),
    }
}

/// Look up one number. `stop` says it came as a stop code.
fn number(v: u32, stop: bool) -> Option<Explained> {
    if stop {
        return STOP
            .iter()
            .find(|(c, ..)| *c == v)
            .map(|(c, n, m, t)| row(format!("0x{c:X}"), Kind::StopCode, n, m, t));
    }
    if let Some((_, n, m, t)) = HRESULT.iter().find(|(c, ..)| *c == v) {
        return Some(row(hex(v), Kind::Hresult, n, m, t));
    }
    if let Some((_, n, m, t)) = CRASH.iter().find(|(c, ..)| *c == v) {
        return Some(row(hex(v), Kind::Crash, n, m, t));
    }
    if let Some((_, n, m, t)) = WIN32.iter().find(|(c, ..)| *c == v) {
        return Some(row(v.to_string(), Kind::Win32, n, m, t));
    }
    // An HRESULT made from a Win32 error (0x8007xxxx).
    if v & 0xFFFF_0000 == 0x8007_0000 {
        if let Some((_, n, m, t)) = WIN32.iter().find(|(c, ..)| *c == v & 0xFFFF) {
            return Some(row(hex(v), Kind::Hresult, n, m, t));
        }
    }
    None
}

/// The kind a code Forge doesn't list belongs to, from its shape.
fn kind_of(v: u32) -> Kind {
    match v >> 28 {
        0x8 => Kind::Hresult,
        0xC | 0xE => Kind::Crash,
        _ => Kind::Win32,
    }
}

/// A code as written: `0x80070005`, `80070005`, `-2147024891`,
/// `Code 43`, `1603`, `stop 0x116`, `0xc0000005 (crash)`. Several codes in
/// one text are each read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub value: u32,
    pub device: bool,
    pub stop: bool,
}

/// Every code in a piece of text, in order, without repeats.
pub fn find(text: &str) -> Vec<Found> {
    let lower = text.to_lowercase();
    let mut out: Vec<Found> = Vec::new();
    let mut push = |f: Found| {
        if !out.contains(&f) {
            out.push(f);
        }
    };
    let re = regex::Regex::new(
        r"(?x)
        (?P<dev>\bcode\s*\#?\s*(?P<d>\d{1,2})\b)
        | (?P<stop>\b(?:stop|bug\s*check|bugcheck)(?:\s*code)?\s*[:=]?\s*(?P<s>0x[0-9a-f]{1,8}|\d{1,4})\b)
        | (?P<h>\b0x[0-9a-f]{1,8}\b)
        | (?P<neg>-\d{6,10}\b)
        | (?P<bare>\b[0-9a-f]{8}\b)
        | (?P<n>\b\d{1,5}\b)",
    )
    .expect("valid code pattern");
    for c in re.captures_iter(&lower) {
        if let Some(d) = c.name("d") {
            if let Ok(v) = d.as_str().parse() {
                push(Found {
                    value: v,
                    device: true,
                    stop: false,
                });
            }
        } else if let Some(s) = c.name("s") {
            let t = s.as_str();
            let v = t
                .strip_prefix("0x")
                .map_or_else(|| t.parse().ok(), |h| u32::from_str_radix(h, 16).ok());
            if let Some(v) = v {
                push(Found {
                    value: v,
                    device: false,
                    stop: true,
                });
            }
        } else if let Some(h) = c.name("h") {
            if let Ok(v) = u32::from_str_radix(&h.as_str()[2..], 16) {
                push(Found {
                    value: v,
                    device: false,
                    stop: false,
                });
            }
        } else if let Some(n) = c.name("neg") {
            if let Ok(v) = n.as_str().parse::<i64>() {
                if v >= i64::from(i32::MIN) {
                    push(Found {
                        value: v as i32 as u32,
                        device: false,
                        stop: false,
                    });
                }
            }
        } else if let Some(b) = c.name("bare") {
            // Eight hex digits with no 0x only when they look like a code.
            let t = b.as_str();
            if t.starts_with('8') || t.starts_with('c') {
                if let Ok(v) = u32::from_str_radix(t, 16) {
                    push(Found {
                        value: v,
                        device: false,
                        stop: false,
                    });
                }
            }
        } else if let Some(n) = c.name("n") {
            // A plain number only when it is the whole text, or one Forge
            // knows (a year or a count in a sentence is not a code).
            if let Ok(v) = n.as_str().parse::<u32>() {
                let whole = lower.trim() == n.as_str();
                if whole || (v >= 1600 && WIN32.iter().any(|(c, ..)| *c == v)) {
                    push(Found {
                        value: v,
                        device: false,
                        stop: false,
                    });
                }
            }
        }
    }
    out
}

/// Explain one code Forge found, from its own list. `None` when Forge
/// doesn't list it: ask Windows with [`windows_message`].
pub fn explain_found(f: Found) -> Option<Explained> {
    if f.device {
        return Some(device(f.value));
    }
    number(f.value, f.stop)
}

/// Explain every code in a text: Forge's own list first, then (on Windows)
/// the message Windows has for it. Codes nobody knows say so.
pub fn explain(text: &str) -> Vec<Explained> {
    find(text)
        .into_iter()
        .take(12)
        .map(|f| {
            explain_found(f).unwrap_or_else(|| {
                let code = if f.stop {
                    format!("0x{:X}", f.value)
                } else if f.value > 0xFFFF {
                    hex(f.value)
                } else {
                    f.value.to_string()
                };
                let kind = if f.stop {
                    Kind::StopCode
                } else {
                    kind_of(f.value)
                };
                match windows_message(f.value).filter(|m| !f.stop && !m.is_empty()) {
                    Some(m) => Explained {
                        code,
                        kind,
                        name: String::new(),
                        meaning: m,
                        try_this: String::new(),
                        source: "windows".into(),
                    },
                    None => Explained {
                        code,
                        kind,
                        name: String::new(),
                        meaning: "Forge doesn't know this code, and Windows has no message for it on this PC.".into(),
                        try_this: "Search the web for the code with the program's name.".into(),
                        source: "forge".into(),
                    },
                }
            })
        })
        .collect()
}

/// Windows' own message for a code, from this PC's message table (no
/// network). `None` off Windows or when Windows has none.
pub fn windows_message(v: u32) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    use crate::quiet::NoWindow;
    // An HRESULT from a Win32 error reads best as that error.
    let n = if v & 0xFFFF_0000 == 0x8007_0000 {
        v & 0xFFFF
    } else {
        v
    };
    let script = format!(
        "$m = [ComponentModel.Win32Exception]::new([int]{}).Message; if ($m -notmatch '^Unknown error') {{ $m }}",
        n as i32
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .no_window()
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then(|| text.chars().take(400).collect())
}

/// The explanations as plain lines, for a model or a report.
pub fn as_text(list: &[Explained]) -> String {
    if list.is_empty() {
        return "No error code found in that. Give it as 0x80070005, -2147024891, 1603 or Code 43."
            .into();
    }
    list.iter()
        .map(|e| {
            let mut s = e.code.clone();
            if !e.name.is_empty() {
                s.push_str(&format!(" ({})", e.name));
            }
            s.push_str(&format!(": {}", e.meaning));
            if !e.try_this.is_empty() {
                s.push_str(&format!(" Try: {}", e.try_this));
            }
            if e.source == "windows" {
                s.push_str(" (Windows' own message on this PC.)");
            }
            s
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_codes_however_they_are_written() {
        let f = find("Update failed 0x80070005 then 0x8024402C, exit -1073741819, Code 43");
        assert_eq!(f.len(), 4);
        assert_eq!(f[0].value, 0x8007_0005);
        assert_eq!(f[2].value, 0xC000_0005);
        assert!(f[3].device && f[3].value == 43);
        assert_eq!(find("1603")[0].value, 1603);
        assert_eq!(find("80070643")[0].value, 0x8007_0643);
        let s = find("stop code 0x116 at boot");
        assert!(s[0].stop && s[0].value == 0x116);
    }

    #[test]
    fn plain_numbers_in_a_sentence_are_not_codes() {
        assert!(find("I have 32 GB and 2 drives since 2024").is_empty());
        assert_eq!(find("the installer said 1603 again")[0].value, 1603);
    }

    #[test]
    fn explains_from_forges_list() {
        let e = explain("0x80070005");
        assert_eq!(e[0].name, "E_ACCESSDENIED");
        assert_eq!(e[0].source, "forge");
        assert!(explain("Code 43")[0].meaning.contains("stopped it"));
        assert_eq!(explain("-1073741819")[0].kind, Kind::Crash);
        // A Win32 error wrapped in an HRESULT.
        assert_eq!(explain("0x80070070")[0].name, "ERROR_DISK_FULL");
        assert_eq!(
            explain("0x80070652")[0].name,
            "ERROR_INSTALL_ALREADY_RUNNING"
        );
        assert_eq!(explain("stop 0x116")[0].name, "VIDEO_TDR_FAILURE");
        assert!(explain("3010")[0].meaning.contains("restart"));
    }

    #[test]
    fn unknown_codes_say_so() {
        let e = explain("0x8BADF00D");
        assert_eq!(e.len(), 1);
        if !cfg!(windows) {
            assert!(e[0].meaning.contains("doesn't know"));
        }
        assert!(as_text(&[]).contains("No error code"));
    }
}
