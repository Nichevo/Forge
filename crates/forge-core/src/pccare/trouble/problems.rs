//! The everyday problems Forge knows, which checks look into each, and
//! matching what you typed ("no sound", "printr offline") to one of them.

/// A problem Forge knows how to look into.
pub struct Problem {
    pub id: &'static str,
    pub title: &'static str,
    /// Words and phrases that point at it.
    pub words: &'static [&'static str],
    /// The checks, in order.
    pub checks: &'static [&'static str],
    /// Keys a shared check's evidence must start with to count here
    /// (services, devices): empty keeps everything.
    pub focus: &'static [&'static str],
    /// What else to try when the checks find nothing.
    pub more: &'static [&'static str],
    /// The part of the PC picture it belongs to.
    pub part: &'static str,
}

pub const PROBLEMS: &[Problem] = &[
    Problem {
        id: "no_sound", title: "No sound", part: "speakers",
        words: &["no sound", "sound", "audio", "speaker", "speakers", "headphones", "headset", "volume", "can't hear", "cant hear", "mute", "muted", "silent"],
        checks: &["services", "audio", "devices"],
        focus: &["service:Audiosrv", "service:AudioEndpointBuilder", "device:MEDIA", "device:AudioEndpoint"],
        more: &["Click the speaker in the taskbar and check the output device and volume.", "Open the volume mixer: a single app can be muted on its own.", "For HDMI or DisplayPort sound, the monitor or TV must be on and its own volume up."],
    },
    Problem {
        id: "mic", title: "Microphone not working", part: "mic",
        words: &["mic", "microphone", "can't hear me", "cant hear me", "voice chat", "discord", "talk", "teams call", "zoom"],
        checks: &["privacy", "services", "audio", "devices"],
        focus: &["privacy:microphone", "service:Audiosrv", "service:AudioEndpointBuilder", "device:AudioEndpoint", "device:MEDIA"],
        more: &["In Sound settings, pick the microphone as the input and watch its level move as you talk.", "In the app itself (Discord, Teams), check it uses the same microphone."],
    },
    Problem {
        id: "camera", title: "Camera not working", part: "camera",
        words: &["camera", "webcam", "web cam", "video call"],
        checks: &["privacy", "devices"],
        focus: &["privacy:webcam", "device:Camera", "device:Image"],
        more: &["Close other apps that may hold the camera (only one app can use it at a time).", "Some laptops have a camera switch or a key with a camera on it."],
    },
    Problem {
        id: "no_internet", title: "No internet", part: "network",
        words: &["no internet", "internet", "offline", "no connection", "can't connect", "cant connect", "network", "ethernet", "websites", "won't load", "wont load", "dns", "no network"],
        checks: &["network", "internet", "services"],
        focus: &["service:Dhcp", "service:Dnscache", "service:WlanSvc"],
        more: &["Restart the router and modem: off for 30 seconds, then on.", "Turn off a VPN to test.", "If other devices are offline too, the trouble is the router or your provider."],
    },
    Problem {
        id: "wifi", title: "Wi-Fi drops or is slow", part: "network",
        words: &["wifi", "wi-fi", "wireless", "signal", "drops", "dropping", "disconnects", "slow internet", "lag spikes", "keeps disconnecting"],
        checks: &["wifi", "network", "internet", "devices"],
        focus: &["device:Net"],
        more: &["Move closer to the router, or use a cable for games.", "Update the Wi-Fi adapter's driver from the PC or adapter maker."],
    },
    Problem {
        id: "printer", title: "Printer offline or not printing", part: "printer",
        words: &["printer", "print", "printing", "won't print", "wont print", "print queue", "spooler", "scanner"],
        checks: &["services", "printers", "devices"],
        focus: &["service:Spooler", "device:Printer", "device:PrintQueue"],
        more: &["Turn the printer off and on, and check it shows on the same network.", "Remove the printer in Settings and add it again."],
    },
    Problem {
        id: "slow_pc", title: "PC is slow", part: "tower",
        words: &["slow", "sluggish", "laggy", "lag", "freezing", "freezes", "hangs", "takes ages", "high cpu", "100%", "fan loud", "struggling"],
        checks: &["busy_now", "disk_space", "reboot", "startup", "power"],
        focus: &[],
        more: &["This PC › Live use shows who is busy, minute by minute.", "This PC › Slowdowns lists the stutters you felt and what was busy then."],
    },
    Problem {
        id: "disk_full", title: "Drive is full", part: "drive",
        words: &["disk full", "drive full", "full", "space", "storage", "low disk", "free up", "out of space", "no room"],
        checks: &["disk_space"],
        focus: &[],
        more: &["Storage Sense in Settings clears old files by itself once turned on.", "Games are the biggest: move one to another drive from its launcher."],
    },
    Problem {
        id: "update", title: "Windows Update fails or is stuck", part: "windows",
        words: &["windows update", "update", "updates", "stuck update", "update failed", "won't update", "wont update", "patch", "0x8024", "0x800f"],
        checks: &["services", "update", "reboot", "disk_space"],
        focus: &["service:wuauserv", "service:BITS", "service:CryptSvc"],
        more: &["Restart, then try Windows Update again.", "Settings › System › Troubleshoot › Other troubleshooters › Windows Update."],
    },
    Problem {
        id: "crashes", title: "A program keeps crashing", part: "apps",
        words: &["crash", "crashes", "crashing", "keeps closing", "closes", "not responding", "stopped working", "quits", "error message"],
        checks: &["app_crashes", "busy_now"],
        focus: &[],
        more: &["Update or reinstall the program.", "Turn off overlays (Discord, GeForce, Steam) to test a game."],
    },
    Problem {
        id: "gpu", title: "Black screen or graphics driver crashes", part: "screen",
        words: &["black screen", "screen goes black", "driver crash", "display driver", "gpu crash", "flicker", "flickering", "tdr", "nvidia", "artifacts", "blue screen", "bsod"],
        checks: &["gpu_driver", "devices", "power"],
        focus: &["device:Display"],
        more: &["This PC › Hardware shows the card's heat and power brakes.", "A clean driver install (the maker's installer has the option) clears most driver resets."],
    },
    Problem {
        id: "usb", title: "USB device not working", part: "usb",
        words: &["usb", "keyboard", "mouse", "controller", "gamepad", "not recognised", "not recognized", "plugged in", "flash drive", "thumb drive"],
        checks: &["devices", "power"],
        focus: &["device:USB", "device:HIDClass", "device:Keyboard", "device:Mouse", "device:USBDevice", "device:XboxComposite", "device:DiskDrive"],
        more: &["Try another port, ideally on the back of the PC, and another cable.", "A powered hub helps drives and devices that draw a lot."],
    },
    Problem {
        id: "bluetooth", title: "Bluetooth not working", part: "bluetooth",
        words: &["bluetooth", "earbuds", "airpods", "pair", "pairing", "bt"],
        checks: &["services", "devices"],
        focus: &["service:bthserv", "device:Bluetooth"],
        more: &["Remove the device in Bluetooth settings and pair it again.", "Turn Bluetooth off and on in Quick Settings."],
    },
    Problem {
        id: "devices", title: "A device has a problem", part: "tower",
        words: &["device manager", "yellow", "driver", "code 43", "code 10", "code 28", "hardware", "device"],
        checks: &["devices"],
        focus: &[],
        more: &["Device Manager (right-click Start) shows every device and its driver."],
    },
    Problem {
        id: "game_stutter", title: "Games stutter or run slow", part: "screen",
        words: &["stutter", "stuttering", "fps", "frame", "frames", "game", "games", "low fps", "frame drops"],
        checks: &["busy_now", "power", "gpu_driver", "reboot"],
        focus: &[],
        more: &["This PC › Games shows each game's frame rate and 1% low over time.", "This PC › Slowdowns names what was busy when a game stuttered."],
    },
    Problem {
        id: "slow_start", title: "PC is slow to start", part: "tower",
        words: &["slow to start", "slow start", "startup", "start up", "boot", "booting", "slow boot", "login", "sign in"],
        checks: &["startup", "reboot", "disk_space", "devices"],
        focus: &[],
        more: &["Turn off start-up apps you don't need straight away."],
    },
];

pub fn problem(id: &str) -> Option<&'static Problem> {
    PROBLEMS.iter().find(|p| p.id == id)
}

/// One letter different, for typos ("printr", "bluetoth").
fn near(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()] <= 1
}

/// The problems your words point at, best first, with a score. Empty when
/// nothing matches: the window then asks a model, or shows the list.
pub fn matching(text: &str) -> Vec<(&'static Problem, u32)> {
    let lower = text.to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '\'')
        .filter(|t| !t.is_empty())
        .collect();
    let mut out: Vec<(&Problem, u32)> = PROBLEMS
        .iter()
        .filter_map(|p| {
            let score: u32 = p
                .words
                .iter()
                .map(|w| {
                    let weight = w.split(' ').count() as u32 * 2;
                    if w.contains(' ') || w.len() < 4 {
                        // Phrases and short words: whole words only.
                        let hit = if w.contains(' ') {
                            lower.contains(w)
                        } else {
                            tokens.contains(w)
                        };
                        if hit {
                            weight
                        } else {
                            0
                        }
                    } else if tokens.contains(w)
                        || (w.len() >= 5 && tokens.iter().any(|t| t.len() >= 4 && near(t, w)))
                    {
                        weight
                    } else {
                        0
                    }
                })
                .sum();
            (score > 0).then_some((p, score))
        })
        .collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.1));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pccare::trouble::probes;

    #[test]
    fn every_problem_uses_real_checks() {
        for p in PROBLEMS {
            for c in p.checks {
                assert!(probes::check(c).is_some(), "{} uses {c}", p.id);
            }
        }
    }

    #[test]
    fn matches_plain_words_and_typos() {
        assert_eq!(matching("No sound from my speakers")[0].0.id, "no_sound");
        assert_eq!(matching("printr says offline")[0].0.id, "printer");
        assert_eq!(matching("the wifi keeps dropping")[0].0.id, "wifi");
        assert_eq!(
            matching("Windows update stuck at 0x80070005")[0].0.id,
            "update"
        );
        assert_eq!(matching("discord can't hear me")[0].0.id, "mic");
        assert_eq!(
            matching("my bluetoth earbuds won't pair")[0].0.id,
            "bluetooth"
        );
        assert!(matching("make me a sandwich").is_empty());
    }
}
