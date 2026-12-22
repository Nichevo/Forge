//! The network: ping to a well-known address (how steady your connection
//! is for games), and which programs hold the most connections (a program
//! that leaks them runs Windows out of ports: the "TCP/IP failed to
//! establish an outgoing connection" warnings in the System log).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Pinged when you haven't chosen another (Cloudflare's public DNS).
pub const PING_HOST: &str = "1.1.1.1";
/// One program holding more connections than this is worth a look.
pub const MANY_CONNECTIONS: usize = 2000;

/// The time in a ping's answer, in any Windows language: "time=18ms",
/// "Zeit=18ms", "time<1ms".
pub fn parse_ping(out: &str) -> Option<f64> {
    for line in out.lines() {
        let Some(ms) = line.find("ms") else {
            continue;
        };
        let head = &line[..ms];
        let Some(sep) = head.rfind(['=', '<']) else {
            continue;
        };
        let num = head[sep + 1..].trim();
        if let Ok(v) = num.replace(',', ".").parse::<f64>() {
            if line.contains("TTL") || line.contains("ttl") {
                return Some(if head.as_bytes()[sep] == b'<' {
                    v / 2.0
                } else {
                    v
                });
            }
        }
    }
    None
}

/// Ping once (Windows' or Linux's ping), waiting a second at most.
pub fn ping(host: &str) -> Option<f64> {
    use crate::quiet::NoWindow;
    if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
        return None;
    }
    let mut c = std::process::Command::new("ping");
    if cfg!(windows) {
        c.args(["-n", "1", "-w", "1000", host]);
    } else {
        c.args(["-c", "1", "-W", "1", host]);
    }
    let out = c.no_window().output().ok()?;
    parse_ping(&String::from_utf8_lossy(&out.stdout))
}

/// Average, jitter (the average gap between one ping and the next) and
/// lost share of a run of pings (None: no answer).
pub fn ping_stats(pings: &[Option<f64>]) -> (Option<f64>, Option<f64>, Option<f64>) {
    if pings.is_empty() {
        return (None, None, None);
    }
    let got: Vec<f64> = pings.iter().flatten().copied().collect();
    let loss = 100.0 * (pings.len() - got.len()) as f64 / pings.len() as f64;
    if got.is_empty() {
        return (None, None, Some(loss));
    }
    let avg = got.iter().sum::<f64>() / got.len() as f64;
    let jitter = (got.len() > 1)
        .then(|| got.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (got.len() - 1) as f64);
    (Some(avg), jitter, Some(loss))
}

/// Connections held by one program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Holder {
    pub pid: u32,
    pub name: String,
    pub connections: usize,
    /// Of those, closed and waiting to be let go.
    pub waiting: usize,
}

/// Count TCP connections by process from `netstat -ano`'s output: the
/// process id is the last column, the state the one before.
pub fn parse_netstat(out: &str) -> HashMap<u32, (usize, usize)> {
    let mut by: HashMap<u32, (usize, usize)> = HashMap::new();
    for line in out.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 || !cols[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        let Ok(pid) = cols[cols.len() - 1].parse::<u32>() else {
            continue;
        };
        let state = cols[cols.len() - 2].to_ascii_uppercase();
        if state == "LISTENING" || state == "ABHÖREN" {
            continue;
        }
        let e = by.entry(pid).or_default();
        e.0 += 1;
        if state.contains("WAIT") {
            e.1 += 1;
        }
    }
    by
}

/// The programs holding the most connections now (Windows only), named.
pub fn holders(names: impl Fn(u32) -> Option<String>) -> Vec<Holder> {
    use crate::quiet::NoWindow;
    if !cfg!(windows) {
        return Vec::new();
    }
    let Ok(out) = std::process::Command::new("netstat")
        .arg("-ano")
        .no_window()
        .output()
    else {
        return Vec::new();
    };
    let mut list: Vec<Holder> = parse_netstat(&String::from_utf8_lossy(&out.stdout))
        .into_iter()
        .filter(|(pid, _)| *pid > 4)
        .map(|(pid, (n, w))| Holder {
            pid,
            name: names(pid).unwrap_or_else(|| format!("process {pid}")),
            connections: n,
            waiting: w,
        })
        .collect();
    list.sort_by_key(|h| std::cmp::Reverse(h.connections));
    list.truncate(8);
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ping_in_more_than_one_language() {
        let en = "Pinging 1.1.1.1 with 32 bytes of data:\r\nReply from 1.1.1.1: bytes=32 time=18ms TTL=57\r\n";
        assert_eq!(parse_ping(en), Some(18.0));
        let de = "Antwort von 1.1.1.1: Bytes=32 Zeit=21ms TTL=57";
        assert_eq!(parse_ping(de), Some(21.0));
        let fast = "Reply from 192.168.1.1: bytes=32 time<1ms TTL=64";
        assert_eq!(parse_ping(fast), Some(0.5));
        let linux = "64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=17.4 ms";
        assert_eq!(parse_ping(linux), Some(17.4));
        assert_eq!(parse_ping("Request timed out.\r\nPacket loss 100%"), None);
    }

    #[test]
    fn ping_stats_count_loss_and_jitter() {
        let (avg, jit, loss) = ping_stats(&[Some(10.0), Some(14.0), None, Some(12.0)]);
        assert_eq!(avg, Some(12.0));
        assert_eq!(jit, Some(3.0));
        assert_eq!(loss, Some(25.0));
        assert_eq!(ping_stats(&[]), (None, None, None));
    }

    #[test]
    fn counts_connections_by_program() {
        let out = "  Proto  Local Address  Foreign Address  State  PID\r\n\
  TCP    0.0.0.0:135    0.0.0.0:0    LISTENING    1100\r\n\
  TCP    10.0.0.2:50001  1.2.3.4:443  ESTABLISHED  4242\r\n\
  TCP    10.0.0.2:50002  1.2.3.4:443  TIME_WAIT  4242\r\n\
  TCP    10.0.0.2:50003  1.2.3.5:443  CLOSE_WAIT  77\r\n\
  UDP    0.0.0.0:500    *:*    900\r\n";
        let by = parse_netstat(out);
        assert_eq!(by.get(&4242), Some(&(2, 1)));
        assert_eq!(by.get(&77), Some(&(1, 1)));
        assert!(!by.contains_key(&1100));
        assert!(!by.contains_key(&900));
    }
}
