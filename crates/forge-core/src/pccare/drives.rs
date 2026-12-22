//! Drives: what Windows says of each one's health (no rights needed), and
//! its wear, heat and errors from the daily drive check.
//!
//! Reading wear and heat needs administrator rights, so Forge doesn't do
//! it itself. **Allow drive checks** (one Windows OK) puts a small script in
//! a folder only administrators can change, `%ProgramData%\ForgeDriveCheck`,
//! and a scheduled task that runs it once a day as the system account. The
//! script writes `drives.json` next to itself, which Forge reads.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::facts::Disk;
use super::{Finding, Fix, Level};

/// The scheduled task's name.
pub const TASK: &str = "Forge drive check";
/// The folder under %ProgramData%.
pub const FOLDER: &str = "ForgeDriveCheck";

/// What the drive check found for one drive.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Wear {
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub name: String,
    /// Percent of its rated life used (NVMe "percentage used").
    #[serde(default)]
    pub wear: Option<u32>,
    #[serde(default)]
    pub temp: Option<u32>,
    #[serde(default)]
    pub temp_max: Option<u32>,
    #[serde(default)]
    pub read_errors: Option<u64>,
    #[serde(default)]
    pub write_errors: Option<u64>,
    #[serde(default)]
    pub hours: Option<u64>,
    #[serde(default)]
    pub at: Option<String>,
}

/// The script the scheduled task runs.
const CHECK_PS: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
$out = Join-Path $PSScriptRoot 'drives.json'
$list = @(Get-PhysicalDisk | ForEach-Object {
  $r = $_ | Get-StorageReliabilityCounter
  [ordered]@{ device_id = "" + $_.DeviceId; name = ("" + $_.FriendlyName).Trim(); wear = $r.Wear; temp = $r.Temperature; temp_max = $r.TemperatureMax; read_errors = $r.ReadErrorsUncorrected; write_errors = $r.WriteErrorsUncorrected; hours = $r.PowerOnHours; at = (Get-Date).ToUniversalTime().ToString('o') }
})
ConvertTo-Json -InputObject $list -Depth 3 | Set-Content -Path $out -Encoding UTF8
"#;

/// Run as administrator: make the folder only administrators can change,
/// put the script in it, register the daily task and run it once now.
pub fn allow_script() -> String {
    format!(
        r#"$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:ProgramData '{FOLDER}'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
icacls $dir /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-545:(OI)(CI)RX' | Out-Null
$script = @'
{CHECK_PS}'@
Set-Content -Path (Join-Path $dir 'check.ps1') -Value $script -Encoding UTF8
$a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument ('-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "' + (Join-Path $dir 'check.ps1') + '"')
$t = New-ScheduledTaskTrigger -Daily -At 12:00
$s = New-ScheduledTaskSettingsSet -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Minutes 5)
Register-ScheduledTask -TaskName '{TASK}' -Action $a -Trigger $t -Settings $s -User 'SYSTEM' -RunLevel Highest -Force | Out-Null
Start-ScheduledTask -TaskName '{TASK}'
exit 0
"#
    )
}

/// Run as administrator: take the task and its folder away again.
pub fn remove_script() -> String {
    format!(
        r#"Unregister-ScheduledTask -TaskName '{TASK}' -Confirm:$false -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force (Join-Path $env:ProgramData '{FOLDER}') -ErrorAction SilentlyContinue
exit 0
"#
    )
}

/// Where the drive check writes, on this PC.
pub fn results_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("ProgramData")?;
    Some(
        std::path::PathBuf::from(base)
            .join(FOLDER)
            .join("drives.json"),
    )
}

/// Read the drive check's file: one drive or a list.
pub fn parse(text: &str) -> Result<Vec<Wear>> {
    let t = text.trim_start_matches('\u{feff}').trim();
    if t.starts_with('[') {
        Ok(serde_json::from_str(t)?)
    } else {
        Ok(vec![
            serde_json::from_str(t).context("the drive check's file")?
        ])
    }
}

/// The drive check's last results, if it has run.
pub fn read_results() -> Option<Vec<Wear>> {
    let text = std::fs::read_to_string(results_path()?).ok()?;
    parse(&text).ok()
}

/// One drive for the page: Windows' word on it and the check's numbers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub name: String,
    pub kind: String,
    pub gb: Option<f64>,
    pub health: String,
    pub life_left: Option<u32>,
    pub temp: Option<u32>,
    pub errors: Option<u64>,
    pub hours: Option<u64>,
    pub level: Level,
    pub words: String,
}

/// Join Windows' view with the check's numbers, and judge each drive.
pub fn rows(disks: &[Disk], wear: &[Wear]) -> Vec<Row> {
    disks
        .iter()
        .map(|d| {
            let w = wear
                .iter()
                .find(|w| (!w.device_id.is_empty() && w.device_id == d.device_id) || (!w.name.is_empty() && w.name == d.name));
            let life_left = w.and_then(|w| w.wear).map(|u| 100u32.saturating_sub(u));
            let errors = w.map(|w| w.read_errors.unwrap_or(0) + w.write_errors.unwrap_or(0)).filter(|_| {
                w.is_some_and(|w| w.read_errors.is_some() || w.write_errors.is_some())
            });
            let temp = w.and_then(|w| w.temp).filter(|t| *t > 0);
            let healthy = d.health.is_empty() || d.health.eq_ignore_ascii_case("Healthy");
            let (level, words) = if !healthy {
                (Level::Fix, format!("Windows says this drive is {}. Copy off anything you need now, and plan to replace it.", d.health))
            } else if life_left.is_some_and(|l| l <= 10) {
                (Level::Fix, "Nearly worn out: it has used 90% or more of its rated writes. Plan to replace it, and keep backups current.".into())
            } else if errors.is_some_and(|e| e > 0) {
                (Level::Fix, "It reported errors it couldn't correct. Back it up, then run a full check (chkdsk /r) on it.".into())
            } else if temp.is_some_and(|t| t >= 70) {
                (Level::Look, "Runs hot. An NVMe drive slows itself down near 70-80°C; a heatsink or more airflow helps.".into())
            } else if life_left.is_some_and(|l| l <= 30) {
                (Level::Look, "Well used: less than a third of its rated life left. Fine for now; keep an eye on it.".into())
            } else {
                (Level::Ok, "Healthy.".into())
            };
            Row {
                name: d.name.clone(),
                kind: [d.bus.as_str(), d.media.as_str()]
                    .iter()
                    .filter(|s| !s.is_empty() && **s != "Unspecified")
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" "),
                gb: d.gb,
                health: if d.health.is_empty() { "Unknown".into() } else { d.health.clone() },
                life_left,
                temp,
                errors,
                hours: w.and_then(|w| w.hours),
                level,
                words,
            }
        })
        .collect()
}

/// The checkup's findings for the drives.
pub fn findings(rows: &[Row], checked: bool) -> Vec<Finding> {
    let mut out: Vec<Finding> = rows
        .iter()
        .filter(|r| r.level != Level::Ok)
        .map(|r| {
            Finding::new(
                &format!("drive:{}", r.name),
                "drives",
                r.level,
                format!("{}: {}", r.name, short_words(r)),
                r.words.clone(),
            )
            .with(Fix::Link {
                label: "See drives".into(),
                href: "#/hardware".into(),
            })
        })
        .collect();
    if !rows.is_empty() && out.is_empty() {
        let lowest = rows
            .iter()
            .filter_map(|r| r.life_left.map(|l| (l, r.name.as_str())))
            .min();
        let words = match lowest {
            Some((l, n)) => format!("Lowest life left {l}% ({n})."),
            None if checked => "Windows says every drive is healthy.".into(),
            None => "Windows says every drive is healthy. Allow drive checks on Hardware for wear and heat.".into(),
        };
        out.push(Finding::new(
            "drives",
            "drives",
            Level::Ok,
            "Drives healthy",
            words,
        ));
    }
    out
}

fn short_words(r: &Row) -> String {
    if !r.health.eq_ignore_ascii_case("Healthy") && r.health != "Unknown" {
        return format!("Windows says {}", r.health.to_lowercase());
    }
    if let Some(l) = r.life_left.filter(|l| *l <= 30) {
        return format!("{l}% of its life left");
    }
    if r.errors.is_some_and(|e| e > 0) {
        return "errors it couldn't correct".into();
    }
    if let Some(t) = r.temp.filter(|t| *t >= 70) {
        return format!("running at {t}°C");
    }
    "worth a look".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(name: &str, health: &str) -> Disk {
        Disk {
            device_id: "0".into(),
            name: name.into(),
            media: "SSD".into(),
            bus: "NVMe".into(),
            health: health.into(),
            status: "OK".into(),
            gb: Some(1863.0),
        }
    }

    #[test]
    fn reads_one_drive_or_many() {
        let one = "\u{feff}{\"device_id\":\"0\",\"name\":\"A\",\"wear\":9,\"temp\":41,\"read_errors\":0,\"write_errors\":0,\"hours\":4120}";
        assert_eq!(parse(one).unwrap()[0].wear, Some(9));
        let many = r#"[{"device_id":"0","wear":1},{"device_id":"1","wear":null}]"#;
        assert_eq!(parse(many).unwrap().len(), 2);
    }

    #[test]
    fn judges_wear_heat_and_windows_word() {
        let w = vec![Wear {
            device_id: "0".into(),
            wear: Some(9),
            temp: Some(41),
            read_errors: Some(0),
            write_errors: Some(0),
            hours: Some(4120),
            ..Default::default()
        }];
        let r = rows(&[disk("Fast SSD", "Healthy")], &w);
        assert_eq!(r[0].life_left, Some(91));
        assert_eq!(r[0].level, Level::Ok);
        assert_eq!(r[0].kind, "NVMe SSD");
        let f = findings(&r, true);
        assert_eq!(f[0].level, Level::Ok);
        assert!(f[0].words.contains("91%"));

        let hot = vec![Wear {
            device_id: "0".into(),
            temp: Some(78),
            ..Default::default()
        }];
        assert_eq!(
            rows(&[disk("Fast SSD", "Healthy")], &hot)[0].level,
            Level::Look
        );

        let bad = rows(&[disk("Old HDD", "Warning")], &[]);
        assert_eq!(bad[0].level, Level::Fix);
        let f = findings(&bad, false);
        assert!(f[0].title.contains("Windows says warning"));
    }

    #[test]
    fn the_allow_script_locks_the_folder_and_runs_as_system() {
        let s = allow_script();
        assert!(s.contains("/inheritance:r"));
        assert!(
            s.contains("'*S-1-5-32-545:(OI)(CI)RX'"),
            "users may only read"
        );
        assert!(s.contains("-User 'SYSTEM'"));
        assert!(s.contains("Get-StorageReliabilityCounter"));
        assert!(remove_script().contains("Unregister-ScheduledTask"));
    }
}
