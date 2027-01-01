//! Ending a program: first ask its windows to close, so it can save what
//! you were doing; by force only when you say so. What Windows needs to
//! keep running, and Forge itself, are refused.

use std::collections::HashMap;
use std::time::Duration;

use serde::Serialize;

use super::{family, Owner, Proc};

/// How long a program that was asked to close gets before you are offered
/// force.
pub const PATIENCE: Duration = Duration::from_millis(1500);

/// Programs Windows stops or restarts without.
const WINDOWS_NEEDS: [&str; 17] = [
    "system",
    "secure system",
    "registry",
    "memory compression",
    "memcompression",
    "system idle process",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "lsaiso",
    "svchost",
    "fontdrvhost",
    "dwm",
    "systemd",
];

/// Why Forge won't end this process, or `None` when it may.
pub fn keep(p: &Proc) -> Option<String> {
    if p.pid <= 4 || WINDOWS_NEEDS.contains(&p.name.to_lowercase().as_str()) {
        return Some("Windows needs it: ending it would stop or restart the PC.".into());
    }
    if p.owner == Owner::Forge {
        return Some(
            "It is Forge, or something one of its tasks runs: stop the task, or use Settings to stop Forge.".into(),
        );
    }
    None
}

/// How an End went.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Ended {
    /// Nothing of it is running any more.
    pub gone: bool,
    /// Processes still running.
    pub left: usize,
    /// It was asked to close and is still open: it may be asking you
    /// whether to save.
    pub asked: bool,
    /// Windows refused some of it: it runs as administrator or belongs to
    /// another user.
    pub refused: usize,
    pub words: String,
}

/// Windows wouldn't let Forge do it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Refused;

/// What ending needs from Windows, so the rules can be tested without it.
pub trait Hands {
    /// Ask the windows of these processes to close; how many were asked.
    fn close(&mut self, pids: &[u32]) -> usize;
    /// End one process, if it is still the one that started then.
    fn kill(&mut self, p: &Proc) -> Result<(), Refused>;
    fn alive(&mut self, p: &Proc) -> bool;
    fn wait(&mut self, d: Duration);
}

/// End `pick` (and all they started, with `tree`). Without `force`, a
/// program with a window is asked to close and given [`PATIENCE`]; one
/// without is ended at once, as there is nothing to ask.
pub fn end(
    name: &str,
    pick: &[Proc],
    all: &[Proc],
    tree: bool,
    force: bool,
    hands: &mut dyn Hands,
) -> Result<Ended, String> {
    let roots: Vec<u32> = pick.iter().map(|p| p.pid).collect();
    let mut list = if tree {
        family(&roots, all)
    } else {
        pick.to_vec()
    };
    if let Some(why) = list.iter().find_map(|p| keep(p).map(|w| (p, w))) {
        let (p, w) = why;
        return Err(format!("Forge won't end {}. {w}", p.name));
    }
    if list.is_empty() {
        return Ok(Ended {
            gone: true,
            words: format!("{name} is not running any more."),
            ..Default::default()
        });
    }
    // Children last started go first, so a parent doesn't start them again.
    list.sort_by_key(|p| std::cmp::Reverse((p.started, p.pid)));
    let pids: Vec<u32> = list.iter().map(|p| p.pid).collect();
    let asked = !force && hands.close(&pids) > 0;
    let mut refused = 0;
    if !asked {
        refused = list.iter().filter(|p| hands.kill(p).is_err()).count();
    }
    let until = PATIENCE.as_millis() / 100;
    let mut left = list.len();
    for _ in 0..until {
        left = list.iter().filter(|p| hands.alive(p)).count();
        if left == 0 {
            break;
        }
        hands.wait(Duration::from_millis(100));
    }
    let words = match (left, asked, refused) {
        (0, _, _) => format!("{name} is closed."),
        (_, true, _) => {
            format!("{name} was asked to close and is still open. It may be asking you whether to save.")
        }
        (_, _, r) if r > 0 => format!(
            "Windows wouldn't let Forge end {name}: it runs as administrator or belongs to Windows. Use Task Manager as administrator for it."
        ),
        _ => format!("{name} is taking its time to end."),
    };
    Ok(Ended {
        gone: left == 0,
        left,
        asked,
        refused,
        words,
    })
}

/// The real thing, on this PC.
pub struct ThisPc;

impl Hands for ThisPc {
    fn close(&mut self, pids: &[u32]) -> usize {
        #[cfg(windows)]
        {
            super::win::close_windows(pids)
        }
        #[cfg(not(windows))]
        {
            let _ = pids;
            0
        }
    }

    fn kill(&mut self, p: &Proc) -> Result<(), Refused> {
        #[cfg(windows)]
        return super::win::kill(p.pid, p.started);
        #[cfg(not(windows))]
        match look(p.pid).process(sysinfo::Pid::from_u32(p.pid)) {
            Some(q) if q.start_time() == p.started => q.kill().then_some(()).ok_or(Refused),
            _ => Ok(()),
        }
    }

    fn alive(&mut self, p: &Proc) -> bool {
        #[cfg(windows)]
        return super::win::alive(p.pid, p.started);
        #[cfg(not(windows))]
        look(p.pid)
            .process(sysinfo::Pid::from_u32(p.pid))
            .is_some_and(|q| {
                q.start_time() == p.started && q.status() != sysinfo::ProcessStatus::Zombie
            })
    }

    fn wait(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(any(test, not(windows)))]
fn look(pid: u32) -> sysinfo::System {
    let mut sys = sysinfo::System::new();
    let pid = sysinfo::Pid::from_u32(pid);
    sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    sys
}

/// The processes named by id and start time that are still the same ones.
pub fn still_there(wanted: &[(u32, u64)], all: &[Proc]) -> Vec<Proc> {
    let by: HashMap<u32, &Proc> = all.iter().map(|p| (p.pid, p)).collect();
    wanted
        .iter()
        .filter_map(|(pid, started)| by.get(pid).filter(|p| p.started == *started))
        .map(|p| (*p).clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::proc;
    use super::*;

    #[derive(Default)]
    struct Fake {
        /// Has a window, and closes when asked.
        window: bool,
        stubborn: bool,
        refuse: bool,
        killed: Vec<u32>,
        closed: bool,
    }

    impl Hands for Fake {
        fn close(&mut self, pids: &[u32]) -> usize {
            self.closed = self.window && !self.stubborn;
            if self.window {
                pids.len()
            } else {
                0
            }
        }
        fn kill(&mut self, p: &Proc) -> Result<(), Refused> {
            if self.refuse {
                return Err(Refused);
            }
            self.killed.push(p.pid);
            Ok(())
        }
        fn alive(&mut self, p: &Proc) -> bool {
            !self.closed && !self.killed.contains(&p.pid)
        }
        fn wait(&mut self, _: Duration) {}
    }

    fn app() -> Vec<Proc> {
        vec![
            proc(20, 10, 50, "app"),
            proc(21, 20, 51, "child"),
            proc(30, 10, 53, "other"),
        ]
    }

    #[test]
    fn a_program_with_a_window_is_asked_first_and_force_waits_for_you() {
        let all = app();
        let mut kind = Fake {
            window: true,
            ..Default::default()
        };
        let r = end("App", &all[..1], &all, false, false, &mut kind).unwrap();
        assert!(r.gone && r.asked && kind.killed.is_empty(), "{r:?}");

        let mut stays = Fake {
            window: true,
            stubborn: true,
            ..Default::default()
        };
        let r = end("App", &all[..1], &all, false, false, &mut stays).unwrap();
        assert!(!r.gone && stays.killed.is_empty(), "{r:?}");
        assert!(r.words.contains("whether to save"), "{}", r.words);
        let r = end("App", &all[..1], &all, false, true, &mut stays).unwrap();
        assert!(r.gone && stays.killed == [20], "{r:?}");
    }

    #[test]
    fn with_all_it_started_the_newest_goes_first_and_nothing_else() {
        let all = app();
        let mut f = Fake::default();
        end("App", &all[..1], &all, true, false, &mut f).unwrap();
        assert_eq!(f.killed, [21, 20]);
    }

    #[test]
    fn what_windows_needs_and_forge_are_refused() {
        let mut f = Fake::default();
        let lsass = vec![proc(700, 1, 5, "lsass")];
        assert!(end("x", &lsass, &lsass, false, true, &mut f).is_err());
        // Also when it only comes along with what was picked.
        let all = vec![
            proc(20, 10, 50, "app"),
            Proc {
                owner: Owner::Forge,
                ..proc(21, 20, 51, "forged")
            },
        ];
        assert!(end("x", &all[..1], &all, true, true, &mut f).is_err());
        assert!(f.killed.is_empty());
    }

    #[test]
    fn a_refusal_by_windows_says_so() {
        let all = app();
        let mut f = Fake {
            refuse: true,
            ..Default::default()
        };
        let r = end("App", &all[..1], &all, false, true, &mut f).unwrap();
        assert!(!r.gone && r.refused == 1);
        assert!(r.words.contains("administrator"), "{}", r.words);
    }

    #[test]
    fn an_id_used_again_is_not_the_same_process() {
        let all = app();
        assert_eq!(still_there(&[(20, 50), (21, 9)], &all).len(), 1);
    }

    #[test]
    fn a_real_process_is_ended() {
        #[cfg(windows)]
        let mut c = std::process::Command::new("ping");
        #[cfg(windows)]
        c.args(["-n", "60", "127.0.0.1"]);
        #[cfg(not(windows))]
        let mut c = std::process::Command::new("sleep");
        #[cfg(not(windows))]
        c.arg("60");
        let mut child = c.stdout(std::process::Stdio::null()).spawn().unwrap();
        let sys = look(child.id());
        let started = sys
            .process(sysinfo::Pid::from_u32(child.id()))
            .unwrap()
            .start_time();
        let p = Proc {
            owner: Owner::Other,
            ..proc(child.id(), 1, started, "sleeper")
        };
        // Another start time: another process, so nothing is ended.
        let wrong = Proc {
            started: started + 99,
            ..p.clone()
        };
        ThisPc.kill(&wrong).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        let list = [p];
        let r = end("Sleeper", &list, &list, false, true, &mut ThisPc).unwrap();
        assert!(r.gone, "{r:?}");
        let _ = child.wait();
    }
}
