//! The checks themselves: fixed, read-only PowerShell scripts that print
//! JSON, and one (how busy the PC is now) read in Rust. Every script is
//! Forge's own; nothing a model or the window sends is ever run here.
//!
//! Each run is bounded: a time limit, and a cap on what it may print. A
//! check that fails, runs out of time or prints too much gives no
//! evidence and says why; it is never read as "fine".

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// A check Forge can run.
pub struct Check {
    pub id: &'static str,
    /// What it looks at, in plain words.
    pub title: &'static str,
    /// What it reads, for the page ("Reads the Application log…").
    pub reads: &'static str,
    /// The PowerShell script; empty for checks read in Rust.
    pub script: &'static str,
    /// Seconds it may take.
    pub secs: u64,
    /// It contacts something beyond this PC.
    pub network: bool,
}

/// The most a check may print before Forge stops reading it.
pub const MAX_OUTPUT: usize = 512 * 1024;

const SERVICES: &str = r#"
$o = [ordered]@{ services = @() }
foreach ($n in 'Audiosrv','AudioEndpointBuilder','Spooler','wuauserv','BITS','CryptSvc','bthserv','Dhcp','Dnscache','WlanSvc') {
  $s = Get-Service -Name $n -ErrorAction SilentlyContinue
  if ($s) { $o.services += [ordered]@{ name = $n; title = "$($s.DisplayName)"; status = "$($s.Status)"; start = "$($s.StartType)" } }
  else { $o.services += [ordered]@{ name = $n; status = 'Missing' } }
}
"#;

const AUDIO: &str = r#"
$o = [ordered]@{ endpoints = @() }
$o.endpoints = @(Get-CimInstance Win32_PnPEntity -Filter "PNPClass='AudioEndpoint'" | ForEach-Object { [ordered]@{ name = "$($_.Name)"; status = "$($_.Status)"; code = [int]$_.ConfigManagerErrorCode; present = [bool]$_.Present } })
"#;

const DEVICES: &str = r#"
$o = [ordered]@{ devices = @(); counts = [ordered]@{} }
$o.devices = @(Get-CimInstance Win32_PnPEntity -Filter 'ConfigManagerErrorCode <> 0' | ForEach-Object { [ordered]@{ name = "$($_.Name)"; class = "$($_.PNPClass)"; code = [int]$_.ConfigManagerErrorCode; present = [bool]$_.Present; id = "$($_.PNPDeviceID)" } })
$all = @(Get-CimInstance Win32_PnPEntity | Where-Object { $_.Present })
foreach ($c in 'Bluetooth','Camera','Image','AudioEndpoint','Printer','Net') { $o.counts[$c] = @($all | Where-Object { $_.PNPClass -eq $c }).Count }
"#;

const NETWORK: &str = r#"
$o = [ordered]@{ adapters = @(); ip = @() }
$o.adapters = @(Get-NetAdapter -Physical | ForEach-Object { [ordered]@{ name = "$($_.Name)"; desc = "$($_.InterfaceDescription)"; status = "$($_.Status)"; speed = "$($_.LinkSpeed)"; wifi = ("$($_.PhysicalMediaType)" -match '802\.11') } })
$o.ip = @(Get-NetIPConfiguration | Where-Object { $_.NetAdapter.Status -eq 'Up' } | ForEach-Object { [ordered]@{ name = "$($_.InterfaceAlias)"; ipv4 = @($_.IPv4Address | ForEach-Object { "$($_.IPAddress)" }); gateway = @($_.IPv4DefaultGateway | ForEach-Object { "$($_.NextHop)" }); dns = @($_.DNSServer | Where-Object { $_.AddressFamily -eq 2 } | ForEach-Object { $_.ServerAddresses }) } })
"#;

const INTERNET: &str = r#"
$o = [ordered]@{}
$gw = @(Get-NetIPConfiguration | Where-Object { $_.NetAdapter.Status -eq 'Up' } | ForEach-Object { $_.IPv4DefaultGateway.NextHop } | Where-Object { $_ })
$o.gateway = "$($gw | Select-Object -First 1)"
if ($o.gateway) { $o.gateway_ok = [bool](Test-Connection -ComputerName $o.gateway -Count 2 -Quiet) }
$o.internet_ok = [bool](Test-Connection -ComputerName 1.1.1.1 -Count 2 -Quiet)
try { $null = Resolve-DnsName -Name www.microsoft.com -Type A -DnsOnly -QuickTimeout -ErrorAction Stop; $o.dns_ok = $true } catch { $o.dns_ok = $false; $o.dns_error = "$($_.Exception.Message)" }
try { $w = Invoke-WebRequest -Uri 'http://www.msftconnecttest.com/connecttest.txt' -UseBasicParsing -TimeoutSec 8; $o.web_ok = ("$($w.Content)" -like 'Microsoft Connect Test*') } catch { $o.web_ok = $false; $o.web_error = "$($_.Exception.Message)" }
"#;

const WIFI: &str = r#"
$o = [ordered]@{}
$t = netsh wlan show interfaces 2>&1
$o.text = ($t | Out-String)
$o.drops = @(Get-WinEvent -FilterHashtable @{ LogName = 'Microsoft-Windows-WLAN-AutoConfig/Operational'; Id = 8003; StartTime = (Get-Date).AddDays(-7) } -MaxEvents 500 -ErrorAction SilentlyContinue).Count
$global:LASTEXITCODE = 0
"#;

const PRINTERS: &str = r#"
$o = [ordered]@{}
$o.printers = @(Get-CimInstance Win32_Printer | ForEach-Object { [ordered]@{ name = "$($_.Name)"; default = [bool]$_.Default; offline = [bool]$_.WorkOffline; status = [int]$_.PrinterStatus; error = [int]$_.DetectedErrorState; network = [bool]$_.Network } })
$o.jobs = @(Get-CimInstance Win32_PrintJob | ForEach-Object { [ordered]@{ printer = ("$($_.Name)" -split ',')[0]; status = "$($_.JobStatus)"; submitted = $(if ($_.TimeSubmitted) { $_.TimeSubmitted.ToUniversalTime().ToString('o') } else { $null }) } })
"#;

const DISK_SPACE: &str = r#"
$o = [ordered]@{}
$o.drives = @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | ForEach-Object { [ordered]@{ name = "$($_.DeviceID)"; size = [double]$_.Size; free = [double]$_.FreeSpace } })
try { $o.temp = [double]((Get-ChildItem -LiteralPath $env:TEMP -Recurse -Force -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum) } catch { }
try { $rb = (New-Object -ComObject Shell.Application).NameSpace(10); $o.recycle = [double](($rb.Items() | Measure-Object -Property Size -Sum).Sum) } catch { }
try { $dl = Join-Path ([Environment]::GetFolderPath('UserProfile')) 'Downloads'; if (Test-Path -LiteralPath $dl) { $o.downloads = [double]((Get-ChildItem -LiteralPath $dl -Recurse -Force -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum) } } catch { }
"#;

const UPDATE: &str = r#"
$o = [ordered]@{ history = @() }
$s = New-Object -ComObject Microsoft.Update.Session
$h = $s.CreateUpdateSearcher()
$n = $h.GetTotalHistoryCount()
if ($n -gt 0) { $o.history = @($h.QueryHistory(0, [math]::Min($n, 60)) | ForEach-Object { [ordered]@{ title = "$($_.Title)"; at = $_.Date.ToUniversalTime().ToString('o'); result = [int]$_.ResultCode; hresult = [int64]$_.HResult } }) }
"#;

const REBOOT: &str = r#"
$o = [ordered]@{ pending = @() }
if (Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired') { $o.pending += 'Windows Update' }
if (Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending') { $o.pending += 'Windows components' }
$o.boot = (Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToUniversalTime().ToString('o')
"#;

const STARTUP: &str = r#"
$o = [ordered]@{ apps = @(Get-CimInstance Win32_StartupCommand | ForEach-Object { "$($_.Name)" }) }
"#;

const POWER: &str = r#"
$o = [ordered]@{ plan = ((powercfg /getactivescheme) -join ' ').Trim() }
"#;

const APP_CRASHES: &str = r#"
$o = [ordered]@{ events = @() }
$o.events = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000, 1002; StartTime = (Get-Date).AddDays(-7) } -MaxEvents 300 -ErrorAction SilentlyContinue | ForEach-Object { $p = $_.Properties; [ordered]@{ id = $_.Id; at = $_.TimeCreated.ToUniversalTime().ToString('o'); app = "$($p[0].Value)"; module = $(if ($_.Id -eq 1000 -and $p.Count -gt 3) { "$($p[3].Value)" } else { '' }); code = $(if ($_.Id -eq 1000 -and $p.Count -gt 6) { "$($p[6].Value)" } else { '' }) } })
"#;

const GPU_DRIVER: &str = r#"
$o = [ordered]@{ events = @(); video = @() }
$o.events = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; Id = 4101, 13, 14, 153, 1001; StartTime = (Get-Date).AddDays(-14) } -MaxEvents 300 -ErrorAction SilentlyContinue | Where-Object { $_.ProviderName -match 'nvlddmkm|Display|amdkmdag|igfx|dxgkrnl|SystemErrorReporting' } | ForEach-Object { [ordered]@{ id = $_.Id; provider = "$($_.ProviderName)"; at = $_.TimeCreated.ToUniversalTime().ToString('o'); text = $(if ($_.Id -eq 1001) { ("$($_.Message)" -replace '\s+', ' ').Substring(0, [math]::Min(300, ("$($_.Message)").Length)) } else { '' }) } })
$o.video = @(Get-CimInstance Win32_VideoController | ForEach-Object { [ordered]@{ name = "$($_.Name)"; code = [int]$_.ConfigManagerErrorCode; driver = "$($_.DriverVersion)"; date = $(if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') } else { $null }) } })
"#;

const PRIVACY: &str = r#"
$o = [ordered]@{}
$base = 'Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore'
foreach ($c in 'microphone', 'webcam') {
  $u = (Get-ItemProperty "HKCU:\$base\$c" -Name Value -ErrorAction SilentlyContinue).Value
  $m = (Get-ItemProperty "HKLM:\$base\$c" -Name Value -ErrorAction SilentlyContinue).Value
  $d = (Get-ItemProperty "HKCU:\$base\$c\NonPackaged" -Name Value -ErrorAction SilentlyContinue).Value
  $o[$c] = [ordered]@{ user = "$u"; machine = "$m"; desktop = "$d" }
}
"#;

/// Every check, in the order the page lists them.
pub const CHECKS: &[Check] = &[
    Check { id: "services", title: "Windows services", reads: "The state of the services behind sound, printing, updates, Bluetooth and the network.", script: SERVICES, secs: 20, network: false },
    Check { id: "audio", title: "Sound devices", reads: "The speakers, headphones and microphones Windows sees.", script: AUDIO, secs: 20, network: false },
    Check { id: "devices", title: "Devices with a problem", reads: "Device Manager's list of devices that report a problem code.", script: DEVICES, secs: 30, network: false },
    Check { id: "network", title: "Network connection", reads: "Each network adapter, its link, address, router and DNS servers.", script: NETWORK, secs: 20, network: false },
    Check { id: "internet", title: "Getting online", reads: "Pings your router and 1.1.1.1, looks up www.microsoft.com and fetches Windows' own connection test page.", script: INTERNET, secs: 40, network: true },
    Check { id: "wifi", title: "Wi-Fi", reads: "Windows' Wi-Fi report (signal, speed) and how often it dropped in 7 days.", script: WIFI, secs: 20, network: false },
    Check { id: "printers", title: "Printers", reads: "Each printer's state and the jobs waiting to print.", script: PRINTERS, secs: 20, network: false },
    Check { id: "disk_space", title: "Free space", reads: "Free space on each drive, and the size of your temp files, Recycle Bin and Downloads.", script: DISK_SPACE, secs: 60, network: false },
    Check { id: "update", title: "Windows Update", reads: "The last 60 entries of Windows Update's history and their result codes.", script: UPDATE, secs: 45, network: false },
    Check { id: "reboot", title: "Restart waiting", reads: "Whether Windows is waiting for a restart, and how long since the last one.", script: REBOOT, secs: 15, network: false },
    Check { id: "startup", title: "Start-up apps", reads: "The programs set to start with Windows.", script: STARTUP, secs: 20, network: false },
    Check { id: "power", title: "Power plan", reads: "The power plan in use.", script: POWER, secs: 10, network: false },
    Check { id: "app_crashes", title: "Programs that crashed", reads: "Crashes and hangs in the Application log, last 7 days.", script: APP_CRASHES, secs: 30, network: false },
    Check { id: "gpu_driver", title: "Graphics driver", reads: "Driver resets and blue screens in the System log (14 days), and the graphics driver's version.", script: GPU_DRIVER, secs: 30, network: false },
    Check { id: "privacy", title: "Microphone and camera access", reads: "Windows' privacy switches for the microphone and camera.", script: PRIVACY, secs: 10, network: false },
    Check { id: "busy_now", title: "How busy the PC is", reads: "The processor and memory right now, and the programs using most.", script: "", secs: 5, network: false },
];

pub fn check(id: &str) -> Option<&'static Check> {
    CHECKS.iter().find(|c| c.id == id)
}

/// What one run printed.
#[derive(Debug, Clone, Default)]
pub struct Raw {
    /// Its JSON, when it printed any it could read.
    pub json: Option<Value>,
    /// Why there is no evidence: it failed, timed out or printed too much.
    pub problem: Option<String>,
    /// The start of what it printed, for the raw view.
    pub text: String,
    pub ms: u64,
}

/// Run a check, bounded. Off Windows only the Rust ones run.
pub fn run(c: &Check) -> Raw {
    let started = Instant::now();
    let mut raw = if c.script.is_empty() {
        busy_now()
    } else if !cfg!(windows) {
        Raw {
            problem: Some("This check reads Windows, so it runs on Windows only.".into()),
            ..Default::default()
        }
    } else {
        powershell(c)
    };
    raw.ms = started.elapsed().as_millis() as u64;
    raw
}

fn powershell(c: &Check) -> Raw {
    use crate::quiet::NoWindow;
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n$ProgressPreference = 'SilentlyContinue'\n{}\n$o | ConvertTo-Json -Depth 6 -Compress\n",
        c.script
    );
    let child = Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &crate::slowdown::presentmon::encode_ps(&script),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_window()
        .spawn();
    let mut child = match child {
        Ok(ch) => ch,
        Err(e) => {
            return Raw {
                problem: Some(format!("Couldn't start PowerShell: {e}")),
                ..Default::default()
            }
        }
    };
    let out = bounded_reader(child.stdout.take());
    let err = bounded_reader(child.stderr.take());
    let deadline = Instant::now() + Duration::from_secs(c.secs);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    let (out, cut) = out.join().unwrap_or_default();
    let (err, _) = err.join().unwrap_or_default();
    let text = String::from_utf8_lossy(&out).to_string();
    let err = String::from_utf8_lossy(&err).trim().to_string();
    let head: String = text.chars().take(8000).collect();
    let problem = match status {
        None => Some(format!(
            "It didn't finish in {} seconds, so Forge stopped it.",
            c.secs
        )),
        Some(_) if cut => {
            Some("It printed more than Forge reads, so what it found was cut short.".into())
        }
        Some(s) if !s.success() => Some(format!(
            "It failed (exit code {}){}",
            s.code().unwrap_or(-1),
            if err.is_empty() {
                ".".to_string()
            } else {
                format!(": {}", err.chars().take(300).collect::<String>())
            }
        )),
        Some(_) => None,
    };
    if let Some(p) = problem {
        return Raw {
            problem: Some(p),
            text: head,
            ..Default::default()
        };
    }
    match parse_json(&text) {
        Some(v) => Raw {
            json: Some(v),
            text: head,
            ..Default::default()
        },
        None => Raw {
            problem: Some("It printed nothing Forge could read.".into()),
            text: head,
            ..Default::default()
        },
    }
}

/// Read a pipe on its own thread, keeping at most [`MAX_OUTPUT`] bytes; the
/// flag says there was more.
fn bounded_reader<R: Read + Send + 'static>(
    pipe: Option<R>,
) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let Some(p) = pipe else {
            return (Vec::new(), false);
        };
        let mut buf = Vec::new();
        let mut limited = p.take(MAX_OUTPUT as u64 + 1);
        let _ = limited.read_to_end(&mut buf);
        let cut = buf.len() > MAX_OUTPUT;
        buf.truncate(MAX_OUTPUT);
        // Drain the rest so the program isn't stuck writing.
        let mut rest = limited.into_inner();
        let _ = std::io::copy(&mut rest, &mut std::io::sink());
        (buf, cut)
    })
}

/// The JSON a script printed, after any warnings before it.
pub fn parse_json(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    serde_json::from_str(text[start..].trim()).ok()
}

/// How busy the processor and memory are now, and the programs using most.
fn busy_now() -> Raw {
    use sysinfo::{ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_cpu_usage();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.max(Duration::from_millis(600)));
    sys.refresh_cpu_usage();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sys.refresh_memory();
    let cores = sys.cpus().len().max(1) as f32;
    // Programs by name, so a browser's many processes count as one.
    let mut by: std::collections::BTreeMap<String, (f32, u64)> = Default::default();
    for p in sys.processes().values() {
        let name = p.name().to_string_lossy().to_string();
        if name.is_empty() || name.eq_ignore_ascii_case("System Idle Process") {
            continue;
        }
        let e = by.entry(name).or_default();
        e.0 += p.cpu_usage() / cores;
        e.1 += p.memory();
    }
    let mut cpu: Vec<(&String, &(f32, u64))> = by.iter().collect();
    cpu.sort_by(|a, b| b.1 .0.total_cmp(&a.1 .0));
    let mut ram = cpu.clone();
    ram.sort_by_key(|r| std::cmp::Reverse(r.1 .1));
    let total = sys.total_memory().max(1);
    let v = json!({
        "cpu": sys.global_cpu_usage(),
        "ram_pct": sys.used_memory() as f64 * 100.0 / total as f64,
        "ram_gb": total as f64 / 1e9,
        "top_cpu": cpu.iter().take(5).map(|(n, (c, _))| json!({"name": n, "pct": c})).collect::<Vec<_>>(),
        "top_ram": ram.iter().take(5).map(|(n, (_, m))| json!({"name": n, "mb": *m as f64 / 1e6})).collect::<Vec<_>>(),
    });
    Raw {
        text: v.to_string(),
        json: Some(v),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_check_has_a_unique_id_and_ends_with_its_json() {
        let mut ids: Vec<&str> = CHECKS.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), CHECKS.len());
        for c in CHECKS.iter().filter(|c| !c.script.is_empty()) {
            assert!(c.script.contains("$o"), "{} builds $o", c.id);
            // Read-only: nothing that changes the PC.
            for bad in [
                "Set-",
                "Remove-",
                "Stop-",
                "Start-Service",
                "Restart-",
                "Clear-",
                "Disable-",
                "Enable-",
                "New-Item",
                "reg add",
                "sc config",
            ] {
                assert!(!c.script.contains(bad), "{} must only read ({bad})", c.id);
            }
        }
    }

    #[test]
    fn reads_json_after_warnings() {
        assert_eq!(parse_json("WARNING: x\n{\"a\":1}").unwrap()["a"], 1);
        assert!(parse_json("nothing").is_none());
    }

    #[test]
    fn off_windows_powershell_checks_say_so() {
        if cfg!(windows) {
            return;
        }
        let r = run(check("services").unwrap());
        assert!(r.json.is_none());
        assert!(r.problem.unwrap().contains("Windows only"));
        let b = run(check("busy_now").unwrap());
        assert!(b.json.unwrap()["cpu"].is_number());
    }
}
