//! One look at the PC's settings and parts, with PowerShell, read as JSON.
//! Nothing here needs administrator rights, and nothing is changed.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A screen: its size now, the refresh rate it runs at, and the fastest it
/// offers at that size.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Display {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub hz: u32,
    #[serde(default)]
    pub max_hz: u32,
    #[serde(default)]
    pub primary: bool,
}

/// A memory module: the speed it reports and the speed it runs at, in MT/s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ram {
    #[serde(default)]
    pub speed: Option<u32>,
    #[serde(default)]
    pub configured: Option<u32>,
    #[serde(default)]
    pub gb: Option<f64>,
    #[serde(default)]
    pub part: Option<String>,
}

/// An event log's largest size and its size now, in bytes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Log {
    pub name: String,
    #[serde(default)]
    pub max_bytes: Option<u64>,
    #[serde(default)]
    pub file_bytes: Option<u64>,
}

/// A program that starts with Windows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Startup {
    pub name: String,
    #[serde(default)]
    pub command: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// An installed program, from Windows' uninstall list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// yyyymmdd, when the installer said.
    #[serde(default)]
    pub installed: Option<String>,
}

/// A Windows update.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hotfix {
    pub id: String,
    #[serde(default)]
    pub installed: Option<String>,
    #[serde(default)]
    pub what: Option<String>,
}

/// A drive as Windows sees it, without administrator rights.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Disk {
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub media: String,
    #[serde(default)]
    pub bus: String,
    #[serde(default)]
    pub health: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub gb: Option<f64>,
}

/// A graphics adapter's driver.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Video {
    pub name: String,
    #[serde(default)]
    pub driver: String,
    /// yyyy-mm-dd.
    #[serde(default)]
    pub driver_date: Option<String>,
}

/// A device Device Manager reports a problem with.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DeviceFault {
    #[serde(default)]
    pub name: String,
    /// Windows' device class (MEDIA, USB, Display…).
    #[serde(default)]
    pub class: String,
    /// Device Manager's problem code.
    #[serde(default)]
    pub code: u32,
    #[serde(default)]
    pub present: bool,
    #[serde(default)]
    pub id: String,
}

/// Everything one look found. Every part is optional: a look that fails
/// leaves it empty and the checks skip it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    #[serde(default)]
    pub displays: Vec<Display>,
    /// The active power plan's GUID and name.
    #[serde(default)]
    pub power_plan: Option<String>,
    #[serde(default)]
    pub ram: Vec<Ram>,
    /// HKCU GameBar AutoGameModeEnabled (missing means on).
    #[serde(default)]
    pub game_mode: Option<u32>,
    /// HwSchMode: 2 on, 1 off.
    #[serde(default)]
    pub hags: Option<u32>,
    /// GameDVR HistoricalCaptureEnabled: 1 records in the background.
    #[serde(default)]
    pub dvr_background: Option<u32>,
    /// Core isolation's Memory integrity: 1 on.
    #[serde(default)]
    pub memory_integrity: Option<u32>,
    /// fsutil's DisableDeleteNotify line (0 means TRIM is on).
    #[serde(default)]
    pub trim: Option<String>,
    #[serde(default)]
    pub logs: Vec<Log>,
    #[serde(default)]
    pub startup: Vec<Startup>,
    #[serde(default)]
    pub boot: Option<DateTime<Utc>>,
    #[serde(default)]
    pub bios: Option<String>,
    #[serde(default)]
    pub programs: Vec<Program>,
    #[serde(default)]
    pub hotfixes: Vec<Hotfix>,
    #[serde(default)]
    pub disks: Vec<Disk>,
    #[serde(default)]
    pub video: Vec<Video>,
    /// Devices with a problem code. `None`: not read (an older look).
    #[serde(default)]
    pub devices: Option<Vec<DeviceFault>>,
    /// Parts of the look that failed, in its own words.
    #[serde(default)]
    pub failed: Vec<String>,
    #[serde(default)]
    pub read_at: Option<DateTime<Utc>>,
}

/// Reads the screens' modes: C# through Add-Type, since PowerShell has no
/// command for the fastest refresh rate a screen offers.
const DISPLAYS_CS: &str = r#"
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public class ForgeDisplays {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  public struct DM {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string name;
    public short spec; public short drv; public short size; public short extra; public int fields;
    public int x; public int y; public int orient; public int fixedOut;
    public short color; public short duplex; public short yres; public short tt; public short collate;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string form;
    public short logPixels; public int bpp; public int w; public int h; public int flags; public int freq;
    public int icm; public int icmIntent; public int media; public int dither; public int r1; public int r2; public int pw; public int ph;
  }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  public struct DD {
    public int cb;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string name;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string text;
    public int flags;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string id;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string key;
  }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettings(string dev, int mode, ref DM dm);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplayDevices(string dev, uint i, ref DD dd, uint flags);
  public static List<object> Read() {
    var list = new List<object>();
    for (uint i = 0; i < 16; i++) {
      var dd = new DD(); dd.cb = Marshal.SizeOf(dd);
      if (!EnumDisplayDevices(null, i, ref dd, 0)) break;
      if ((dd.flags & 1) == 0) continue;
      var cur = new DM(); cur.size = (short)Marshal.SizeOf(cur);
      if (!EnumDisplaySettings(dd.name, -1, ref cur)) continue;
      int max = cur.freq;
      for (int m = 0; m < 2000; m++) {
        var dm = new DM(); dm.size = (short)Marshal.SizeOf(dm);
        if (!EnumDisplaySettings(dd.name, m, ref dm)) break;
        if (dm.w == cur.w && dm.h == cur.h && dm.freq > max) max = dm.freq;
      }
      var mon = new DD(); mon.cb = Marshal.SizeOf(mon);
      string label = EnumDisplayDevices(dd.name, 0, ref mon, 0) ? mon.text : dd.text;
      var d = new Dictionary<string, object>();
      d["name"] = label; d["width"] = cur.w; d["height"] = cur.h; d["hz"] = cur.freq; d["max_hz"] = max; d["primary"] = (dd.flags & 4) != 0;
      list.Add(d);
    }
    return list;
  }
}
"#;

/// The look itself. Each part is tried on its own, so one failing (a
/// policy, a missing command) doesn't lose the rest.
const LOOK_PS: &str = r#"
$ErrorActionPreference = 'Stop'
$o = [ordered]@{ failed = @() }
function Try-Part($name, [scriptblock]$b) { try { & $b } catch { $script:o.failed += ($name + ': ' + $_.Exception.Message) } }
function Reg($path, $name) { try { (Get-ItemProperty -Path $path -Name $name -ErrorAction Stop).$name } catch { $null } }
Try-Part 'displays' { Add-Type -TypeDefinition $env:FORGE_DISPLAYS_CS -Language CSharp; $o.displays = @([ForgeDisplays]::Read() | ForEach-Object { [pscustomobject]$_ }) }
Try-Part 'power plan' { $o.power_plan = ((powercfg /getactivescheme) -join ' ').Trim() }
Try-Part 'memory' { $o.ram = @(Get-CimInstance Win32_PhysicalMemory | ForEach-Object { [ordered]@{ speed = $_.Speed; configured = $_.ConfiguredClockSpeed; gb = [math]::Round($_.Capacity / 1GB, 1); part = ("" + $_.PartNumber).Trim() } }) }
$o.game_mode = Reg 'HKCU:\Software\Microsoft\GameBar' 'AutoGameModeEnabled'
$o.hags = Reg 'HKLM:\SYSTEM\CurrentControlSet\Control\GraphicsDrivers' 'HwSchMode'
$o.dvr_background = Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\GameDVR' 'HistoricalCaptureEnabled'
$o.memory_integrity = Reg 'HKLM:\SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity' 'Enabled'
Try-Part 'TRIM' { $o.trim = ((fsutil behavior query DisableDeleteNotify) -join ' ').Trim() }
Try-Part 'event logs' { $o.logs = @('Application', 'System' | ForEach-Object { $l = Get-WinEvent -ListLog $_; [ordered]@{ name = $_; max_bytes = $l.MaximumSizeInBytes; file_bytes = $l.FileSize } }) }
Try-Part 'start-up apps' {
  $approved = @{}
  foreach ($k in 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run', 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder') {
    if (Test-Path $k) { $p = Get-ItemProperty $k; foreach ($n in $p.PSObject.Properties) { if ($n.Value -is [byte[]]) { $approved[$n.Name] = ($n.Value[0] % 2) -eq 0 } } }
  }
  $list = @()
  foreach ($k in 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run', 'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run') {
    if (Test-Path $k) { $p = Get-ItemProperty $k; foreach ($n in $p.PSObject.Properties) { if ($n.Name -notlike 'PS*') { $on = $true; if ($approved.ContainsKey($n.Name)) { $on = $approved[$n.Name] }; $list += [ordered]@{ name = $n.Name; command = "" + $n.Value; enabled = $on } } } }
  }
  foreach ($d in [Environment]::GetFolderPath('Startup'), [Environment]::GetFolderPath('CommonStartup')) {
    if ($d -and (Test-Path $d)) { Get-ChildItem $d -File | Where-Object { $_.Name -ne 'desktop.ini' } | ForEach-Object { $on = $true; if ($approved.ContainsKey($_.Name)) { $on = $approved[$_.Name] }; $list += [ordered]@{ name = $_.BaseName; command = $_.FullName; enabled = $on } } }
  }
  $o.startup = $list
}
Try-Part 'Windows' { $os = Get-CimInstance Win32_OperatingSystem; $o.boot = $os.LastBootUpTime.ToUniversalTime().ToString('o') }
Try-Part 'BIOS' { $b = Get-CimInstance Win32_BIOS; $o.bios = ("" + $b.SMBIOSBIOSVersion).Trim() }
Try-Part 'programs' {
  $o.programs = @(foreach ($k in 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*') {
    Get-ItemProperty $k -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -and -not $_.SystemComponent } | ForEach-Object { [ordered]@{ name = ("" + $_.DisplayName).Trim(); version = ("" + $_.DisplayVersion).Trim(); installed = ("" + $_.InstallDate).Trim() } }
  })
}
Try-Part 'Windows updates' { $o.hotfixes = @(Get-HotFix | ForEach-Object { [ordered]@{ id = $_.HotFixID; what = $_.Description; installed = $(if ($_.InstalledOn) { $_.InstalledOn.ToString('yyyy-MM-dd') } else { $null }) } }) }
Try-Part 'drives' { $o.disks = @(Get-PhysicalDisk | ForEach-Object { [ordered]@{ device_id = "" + $_.DeviceId; name = ("" + $_.FriendlyName).Trim(); media = "" + $_.MediaType; bus = "" + $_.BusType; health = "" + $_.HealthStatus; status = ("" + $_.OperationalStatus); gb = [math]::Round($_.Size / 1GB) } }) }
Try-Part 'graphics driver' { $o.video = @(Get-CimInstance Win32_VideoController | ForEach-Object { [ordered]@{ name = "" + $_.Name; driver = "" + $_.DriverVersion; driver_date = $(if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') } else { $null }) } }) }
Try-Part 'devices' { $o.devices = @(Get-CimInstance Win32_PnPEntity -Filter 'ConfigManagerErrorCode <> 0' | ForEach-Object { [ordered]@{ name = "" + $_.Name; class = "" + $_.PNPClass; code = [int]$_.ConfigManagerErrorCode; present = [bool]$_.Present; id = "" + $_.PNPDeviceID } }) }
$o | ConvertTo-Json -Depth 5 -Compress
"#;

/// Read what the look printed.
pub fn parse(text: &str) -> Result<Facts> {
    let start = text.find('{').context("the look printed no JSON")?;
    let mut f: Facts = serde_json::from_str(text[start..].trim()).context("the look's JSON")?;
    for p in &mut f.programs {
        p.name = p.name.trim().to_string();
    }
    f.programs.retain(|p| !p.name.is_empty());
    Ok(f)
}

/// Take the look (Windows only). A few seconds; run it off the async
/// threads.
pub fn read() -> Result<Facts> {
    if !cfg!(windows) {
        anyhow::bail!("the PC checkup reads Windows settings, so it runs on Windows only");
    }
    use crate::quiet::NoWindow;
    let out = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &crate::slowdown::presentmon::encode_ps(LOOK_PS),
        ])
        .env("FORGE_DISPLAYS_CS", DISPLAYS_CS)
        .no_window()
        .output()
        .context("couldn't start PowerShell for the PC checkup")?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut f = parse(&text).with_context(|| {
        let err = String::from_utf8_lossy(&out.stderr);
        format!(
            "the PC checkup's look failed: {}",
            err.trim().chars().take(300).collect::<String>()
        )
    })?;
    f.read_at = Some(Utc::now());
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_powershell_printed() {
        let text = r#"WARNING: something first
{"failed":["TRIM: Access is denied."],"displays":[{"name":"Generic Monitor","width":2560,"height":1440,"hz":60,"max_hz":165,"primary":true}],
"power_plan":"Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)",
"ram":[{"speed":4800,"configured":4800,"gb":32.0,"part":"F5-6000J3038F16G"}],
"game_mode":null,"hags":2,"dvr_background":1,"memory_integrity":1,
"logs":[{"name":"Application","max_bytes":20971520,"file_bytes":20975616}],
"startup":[{"name":"Steam","command":"\"C:\\Steam\\steam.exe\" -silent","enabled":true}],
"boot":"2026-12-01T08:00:00Z","bios":"F12",
"programs":[{"name":" 7-Zip ","version":"24.0","installed":"20261201"},{"name":"","version":""}],
"hotfixes":[{"id":"KB5034441","what":"Security Update","installed":"2026-12-10"}],
"disks":[{"device_id":"0","name":"Samsung SSD 990 PRO 2TB","media":"SSD","bus":"NVMe","health":"Healthy","status":"OK","gb":1863}],
"video":[{"name":"NVIDIA GeForce RTX 5090","driver":"32.0.15.7216","driver_date":"2026-12-03"}]}"#;
        let f = parse(text).unwrap();
        assert_eq!(f.displays[0].max_hz, 165);
        assert_eq!(f.ram[0].configured, Some(4800));
        assert_eq!(f.game_mode, None);
        assert_eq!(f.programs.len(), 1);
        assert_eq!(f.programs[0].name, "7-Zip");
        assert_eq!(f.failed.len(), 1);
        assert!(f.startup[0].enabled);
    }

    #[test]
    fn a_look_that_printed_nothing_says_so() {
        assert!(parse("").is_err());
    }
}
