//! Fixes Forge can run for what a check found. Each is a fixed recipe: the
//! command is built here from the recipe and from what Forge's own fresh
//! check found (a service's name, a device's id), never from text the
//! window or a model sends. Every fix runs the same way (see the daemon's
//! `trouble_api.rs`): check again first and stop if things changed, note
//! it down before it runs, run it once, read the result back from
//! Windows, and say Fixed, Didn't change, Didn't work or Not sure.

use anyhow::{bail, Result};
use serde::Serialize;

/// How Forge tells whether a fix worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verify {
    /// The evidence it acted on is gone, or reads fine.
    Ok,
    /// The evidence's number dropped (space freed).
    Drops,
}

/// A fix Forge can run.
#[derive(Debug, Clone, Serialize)]
pub struct Repair {
    pub id: &'static str,
    /// The button's words.
    pub label: &'static str,
    /// What it does, in plain words.
    pub what: &'static str,
    /// Windows asks you to OK it.
    pub admin: bool,
    /// It interrupts something or can't be undone (it says how).
    pub disruptive: Option<&'static str>,
    /// The check run before and after.
    pub check: &'static str,
    pub verify: Verify,
}

pub const REPAIRS: &[Repair] = &[
    Repair { id: "start_service", label: "Start it", what: "Starts the service, and sets it back to how Windows normally starts it if it was Disabled.", admin: true, disruptive: None, check: "services", verify: Verify::Ok },
    Repair { id: "restart_device", label: "Restart the device", what: "Turns the device off and on again in Device Manager, which clears most Code 10 and Code 43 faults.", admin: true, disruptive: Some("The device stops for a few seconds."), check: "devices", verify: Verify::Ok },
    Repair { id: "renew_ip", label: "Ask the router again", what: "Lets go of the network address and asks the router for a new one (ipconfig /release then /renew).", admin: true, disruptive: Some("The network drops for a few seconds."), check: "network", verify: Verify::Ok },
    Repair { id: "flush_dns", label: "Clear the DNS cache", what: "Empties Windows' list of looked-up web names, so it asks afresh.", admin: true, disruptive: None, check: "internet", verify: Verify::Ok },
    Repair { id: "enable_adapter", label: "Turn it on", what: "Turns the network adapter back on.", admin: true, disruptive: None, check: "network", verify: Verify::Ok },
    Repair { id: "printer_online", label: "Turn off \"Use offline\"", what: "Turns off \"Use printer offline\", so Windows sends the jobs waiting.", admin: true, disruptive: None, check: "printers", verify: Verify::Ok },
    Repair { id: "clear_print_queue", label: "Clear the queue", what: "Stops the print spooler, deletes the jobs waiting to print, and starts it again.", admin: true, disruptive: Some("The jobs waiting are deleted: print them again afterwards."), check: "printers", verify: Verify::Ok },
    Repair { id: "clear_temp", label: "Delete old temp files", what: "Deletes files in your temp folder that haven't changed for two days. Files in use are skipped.", admin: false, disruptive: Some("Deleted temp files don't go to the Recycle Bin."), check: "disk_space", verify: Verify::Drops },
    Repair { id: "empty_recycle_bin", label: "Empty the Recycle Bin", what: "Empties the Recycle Bin on every drive.", admin: false, disruptive: Some("What's in the Recycle Bin is gone for good."), check: "disk_space", verify: Verify::Drops },
];

pub fn repair(id: &str) -> Option<&'static Repair> {
    REPAIRS.iter().find(|r| r.id == id)
}

/// A value for a PowerShell single-quoted string.
fn quote(v: &str) -> Result<String> {
    if v.is_empty() || v.len() > 300 || v.chars().any(char::is_control) {
        bail!("that name can't be used in a command");
    }
    Ok(format!("'{}'", v.replace('\'', "''")))
}

/// The command a fix runs, for what Forge's own check found.
pub fn command(id: &str, target: &str) -> Result<String> {
    Ok(match id {
        "start_service" => {
            let Some(usual) = super::read::usual_start(target) else {
                bail!("Forge only starts the services it checks");
            };
            let n = quote(target)?;
            format!(
                "$n = {n}\n$s = Get-Service -Name $n\nif ($s.StartType -eq 'Disabled') {{ Set-Service -Name $n -StartupType {usual} }}\nStart-Service -Name $n"
            )
        }
        "restart_device" => {
            if !target
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "\\&_.{}#-".contains(c))
            {
                bail!("that device id can't be used in a command");
            }
            let id = quote(target)?;
            format!("$id = {id}\nDisable-PnpDevice -InstanceId $id -Confirm:$false\nStart-Sleep -Seconds 3\nEnable-PnpDevice -InstanceId $id -Confirm:$false")
        }
        "renew_ip" => "ipconfig /release | Out-Null\nipconfig /renew | Out-Null".into(),
        "flush_dns" => "Clear-DnsClientCache".into(),
        "enable_adapter" => format!("Enable-NetAdapter -Name {} -Confirm:$false", quote(target)?),
        "printer_online" => format!(
            "$n = {}\nGet-CimInstance Win32_Printer | Where-Object {{ $_.Name -eq $n }} | Set-CimInstance -Property @{{ WorkOffline = $false }}",
            quote(target)?
        ),
        "clear_print_queue" => "Stop-Service -Name Spooler -Force\nRemove-Item -Path \"$env:SystemRoot\\System32\\spool\\PRINTERS\\*\" -Force -ErrorAction SilentlyContinue\nStart-Service -Name Spooler".into(),
        "clear_temp" => "$cut = (Get-Date).AddDays(-2)\nGet-ChildItem -LiteralPath $env:TEMP -Recurse -Force -File -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -lt $cut } | Remove-Item -Force -ErrorAction SilentlyContinue\n$global:LASTEXITCODE = 0".into(),
        "empty_recycle_bin" => "Clear-RecycleBin -Force -ErrorAction SilentlyContinue\n$global:LASTEXITCODE = 0".into(),
        other => bail!("Forge has no fix called {other}"),
    })
}

/// How a fix ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Noted down, running now.
    Pending,
    /// Read back from Windows: the problem is gone.
    Fixed,
    /// It ran, but Windows still shows the problem. Not run again.
    NoChange,
    /// The command failed, or Windows didn't get your OK.
    Failed,
    /// Forge checked first and found things changed, so it didn't run.
    Stopped,
    /// Forge couldn't tell whether it worked. That fix stays locked until
    /// you look and press Clear.
    Unsure,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Pending => "pending",
            Outcome::Fixed => "fixed",
            Outcome::NoChange => "no_change",
            Outcome::Failed => "failed",
            Outcome::Stopped => "stopped",
            Outcome::Unsure => "unsure",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "fixed" => Outcome::Fixed,
            "no_change" => Outcome::NoChange,
            "failed" => Outcome::Failed,
            "stopped" => Outcome::Stopped,
            "pending" => Outcome::Pending,
            _ => Outcome::Unsure,
        }
    }
    /// The words the page shows.
    pub fn words(self) -> &'static str {
        match self {
            Outcome::Pending => "Running",
            Outcome::Fixed => "Fixed",
            Outcome::NoChange => "Didn't change",
            Outcome::Failed => "Didn't work",
            Outcome::Stopped => "Not run",
            Outcome::Unsure => "Not sure",
        }
    }
}

/// One fix Forge ran (or was asked to run), from the fix log.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct FixRecord {
    pub id: i64,
    pub at: chrono::DateTime<chrono::Utc>,
    /// `checkup` (This PC › Overview) or `trouble` (What's wrong).
    pub source: String,
    /// The finding or evidence it acted on.
    pub key: String,
    pub label: String,
    pub command: String,
    pub admin: bool,
    pub outcome: Outcome,
    pub note: String,
    /// What Forge saw just before and just after, in its own words.
    pub before: String,
    pub after: String,
    pub done_at: Option<chrono::DateTime<chrono::Utc>>,
    /// A "Not sure" you looked at and cleared.
    pub cleared: bool,
}

impl FixRecord {
    /// Holds back the same fix until you look: it may have half run.
    pub fn locks(&self) -> bool {
        !self.cleared && matches!(self.outcome, Outcome::Unsure | Outcome::Pending)
    }
}

/// What a fix's after-check says, from the evidence before and after.
/// `after` is `None` when the check couldn't read; `found` is the
/// evidence with the fix's key after it ran (`None`: it's gone).
pub fn judge(
    verify: Verify,
    before_value: Option<f64>,
    after: Option<Option<(super::State, Option<f64>)>>,
) -> (Outcome, &'static str) {
    use super::State;
    let Some(found) = after else {
        return (
            Outcome::Unsure,
            "Forge couldn't check afterwards, so it can't tell whether it worked.",
        );
    };
    match (verify, found) {
        (_, None) => (Outcome::Fixed, "Checked again: the problem is gone."),
        (Verify::Ok, Some((State::Ok, _))) => (Outcome::Fixed, "Checked again: it reads fine now."),
        (Verify::Ok, Some((State::Unknown, _))) => (Outcome::Unsure, "Checked again, but Windows' answer was unclear."),
        (Verify::Ok, Some(_)) => (Outcome::NoChange, "It ran, but checked again Windows still shows the problem. Forge won't run it again by itself."),
        (Verify::Drops, Some((_, Some(after)))) => match before_value {
            Some(b) if after < b * 0.9 || b - after > 1e8 => (Outcome::Fixed, "Checked again: the space came back."),
            Some(_) => (Outcome::NoChange, "It ran, but hardly any space came back (files may be in use)."),
            None => (Outcome::Unsure, "Forge had no size from before to compare with."),
        },
        (Verify::Drops, Some(_)) => (Outcome::Unsure, "Checked again, but couldn't read the size."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pccare::trouble::State;

    #[test]
    fn commands_use_only_what_forge_found() {
        let c = command("start_service", "Audiosrv").unwrap();
        assert!(c.contains("'Audiosrv'") && c.contains("Automatic"));
        assert!(command("start_service", "EvilSvc").is_err());
        assert!(command("restart_device", "USB\\VID_1&PID_2\\3&ABC").is_ok());
        assert!(command("restart_device", "x'; Remove-Item C:\\ -Recurse; '").is_err());
        let p = command("printer_online", "Bob's printer").unwrap();
        assert!(p.contains("'Bob''s printer'"));
        assert!(command("enable_adapter", "Wi-Fi\nRemove-Item").is_err());
        assert!(command("format_c", "").is_err());
    }

    #[test]
    fn every_repair_has_a_command_and_a_real_check() {
        for r in REPAIRS {
            let target = match r.id {
                "start_service" => "Spooler",
                "restart_device" => "PCI\\VEN_1",
                _ => "Wi-Fi",
            };
            assert!(command(r.id, target).is_ok(), "{}", r.id);
            assert!(crate::pccare::trouble::probes::check(r.check).is_some());
        }
    }

    #[test]
    fn judging_what_came_back() {
        assert_eq!(judge(Verify::Ok, None, Some(None)).0, Outcome::Fixed);
        assert_eq!(
            judge(Verify::Ok, None, Some(Some((State::Ok, None)))).0,
            Outcome::Fixed
        );
        assert_eq!(
            judge(Verify::Ok, None, Some(Some((State::Problem, None)))).0,
            Outcome::NoChange
        );
        assert_eq!(judge(Verify::Ok, None, None).0, Outcome::Unsure);
        assert_eq!(
            judge(
                Verify::Drops,
                Some(3e9),
                Some(Some((State::Ok, Some(0.4e9))))
            )
            .0,
            Outcome::Fixed
        );
        assert_eq!(
            judge(
                Verify::Drops,
                Some(3e9),
                Some(Some((State::Look, Some(2.99e9))))
            )
            .0,
            Outcome::NoChange
        );
    }
}
