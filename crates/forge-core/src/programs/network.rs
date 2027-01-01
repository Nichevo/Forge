//! How much each app sent and received, today and over the last 30 days,
//! from the record Windows itself keeps (the one behind Settings › Network
//! › Data usage). So the history is there from the first day, and nothing
//! has to be watched. It gives totals, not the speed right now.

use std::collections::HashMap;

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const DAYS: i64 = 30;

/// One app's network use, in bytes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppNet {
    /// As the program list's key where it is a program file, else the
    /// name Windows gives.
    pub key: String,
    pub name: String,
    pub down: u64,
    pub up: u64,
}

/// What Windows had recorded when last asked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Use {
    pub at: DateTime<Utc>,
    pub today: Vec<AppNet>,
    pub month: Vec<AppNet>,
}

/// One line of Windows' record: whose it was (a device path such as
/// `\device\harddiskvolume3\apps\a.exe`, or a Store package), its name,
/// received, sent.
pub type Line = (String, String, u64, u64);

/// The name a line of the record goes under: the program file's, or for a
/// Store app (`Name_publisher`) the program running from its package.
fn key_and_name(id: &str, name: &str, packages: &HashMap<String, String>) -> (String, String) {
    let low = id.to_lowercase();
    if low.contains('\\') {
        let file = low.rsplit('\\').next().unwrap_or(&low);
        let file = file.strip_suffix(".exe").unwrap_or(file).to_string();
        let shown = if name.is_empty() || name.contains('\\') {
            file.clone()
        } else {
            name.to_string()
        };
        return (file, shown);
    }
    let shown = if name.is_empty() { id } else { name }.to_string();
    match packages.get(&low) {
        Some(key) => (key.clone(), shown),
        None => (low, shown),
    }
}

/// The package a program in `WindowsApps` belongs to: the folder
/// `Name_1.2.3.0_x64__hash` is of the package `name_hash`.
pub fn package_of(path: &str) -> Option<String> {
    let low = path.to_lowercase();
    let folder = low
        .split_once(r"\windowsapps\")?
        .1
        .split('\\')
        .next()?
        .to_string();
    let name = folder.split('_').next()?;
    let hash = folder.rsplit_once("__")?.1;
    Some(format!("{name}_{hash}"))
}

/// Add lines up by app, biggest first.
pub fn by_app(lines: &[Line], packages: &HashMap<String, String>) -> Vec<AppNet> {
    let mut sums: HashMap<String, AppNet> = HashMap::new();
    for (id, name, down, up) in lines {
        let (key, name) = key_and_name(id, name, packages);
        let e = sums.entry(key.clone()).or_insert_with(|| AppNet {
            key,
            name,
            ..Default::default()
        });
        e.down += down;
        e.up += up;
    }
    let mut out: Vec<AppNet> = sums.into_values().filter(|a| a.down + a.up > 0).collect();
    out.sort_by(|a, b| {
        (b.down + b.up)
            .cmp(&(a.down + a.up))
            .then(a.key.cmp(&b.key))
    });
    out
}

/// Ask Windows. Every network this PC has known is asked about, which can
/// take a while: never on a thread somebody waits for. `packages` maps a
/// Store package to the program running from it.
pub fn read(packages: &HashMap<String, String>) -> Result<Use> {
    #[cfg(windows)]
    {
        use chrono::{Duration, Local, TimeZone};
        let now = Utc::now();
        let midnight = Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|m| Local.from_local_datetime(&m).earliest())
            .map_or(now - Duration::hours(24), |m| m.with_timezone(&Utc));
        let today = imp::lines(midnight, now)?;
        let month = imp::lines(midnight - Duration::days(DAYS - 1), now)?;
        Ok(Use {
            at: now,
            today: by_app(&today, packages),
            month: by_app(&month, packages),
        })
    }
    #[cfg(not(windows))]
    {
        let _ = packages;
        anyhow::bail!("only Windows keeps a record of each app's network use")
    }
}

#[cfg(windows)]
mod imp {
    use super::Line;
    use anyhow::{Context, Result};
    use chrono::{DateTime, Utc};
    use windows::Networking::Connectivity::{NetworkInformation, NetworkUsageStates};

    /// Windows counts 100 ns steps from 1601.
    fn time(t: DateTime<Utc>) -> windows::Foundation::DateTime {
        windows::Foundation::DateTime {
            UniversalTime: (t.timestamp_millis() + 11_644_473_600_000) * 10_000,
        }
    }

    pub fn lines(from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<Line>> {
        let profiles = NetworkInformation::GetConnectionProfiles()
            .context("Windows gave no list of networks")?;
        let (mut out, mut failed) = (Vec::new(), None);
        let mut answered = false;
        for p in profiles {
            let got = (|| -> windows::core::Result<Vec<Line>> {
                let list = p
                    .GetAttributedNetworkUsageAsync(
                        time(from),
                        time(to),
                        NetworkUsageStates::default(),
                    )?
                    .get()?;
                list.into_iter()
                    .map(|a| {
                        Ok((
                            a.AttributionId()?.to_string_lossy(),
                            a.AttributionName()?.to_string_lossy(),
                            a.BytesReceived()?,
                            a.BytesSent()?,
                        ))
                    })
                    .collect()
            })();
            match got {
                Ok(l) => {
                    answered = true;
                    out.extend(l);
                }
                Err(e) => failed = Some(e),
            }
        }
        match failed {
            // One odd network out of several is no reason to show nothing.
            Some(e) if !answered => {
                Err(anyhow::Error::from(e).context("Windows wouldn't say each app's network use"))
            }
            _ => Ok(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_one_app_are_added_up_whatever_the_drive_or_network() {
        let store = r"C:\Program Files\WindowsApps\Maker.Photos_2026.1.0.0_x64__abc123\Photos.exe";
        let packages = HashMap::from([(package_of(store).unwrap(), "photos".to_string())]);
        assert_eq!(package_of(r"C:\Apps\a.exe"), None);
        let l = |id: &str, name: &str, d, u| (id.to_string(), name.to_string(), d, u);
        let got = by_app(
            &[
                l(r"\device\harddiskvolume3\apps\Browser.exe", "", 100, 10),
                l(
                    r"\device\harddiskvolume7\apps\browser.exe",
                    "Browser",
                    50,
                    5,
                ),
                l("Maker.Photos_abc123", "Photos", 30, 1),
                l("System", "System", 0, 0),
            ],
            &packages,
        );
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].key.as_str(), got[0].down, got[0].up),
            ("browser", 150, 15)
        );
        assert_eq!(
            (got[1].key.as_str(), got[1].name.as_str()),
            ("photos", "Photos")
        );
    }

    /// CI's Windows may have no record; asking must still come back.
    #[cfg(windows)]
    #[test]
    fn windows_answers_or_says_why_not() {
        match read(&HashMap::new()) {
            Ok(u) => assert!(u.today.len() <= u.month.len() + 1),
            Err(e) => eprintln!("no record here: {e:#}"),
        }
    }
}
