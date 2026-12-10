//! Every program the service starts runs without a console window, or on
//! Windows each one flashes a black window that closes again. This reads
//! the source and fails for a `Command::new` that never calls
//! `no_window()` (or sets `CREATE_NO_WINDOW` itself) within its function.

use std::path::{Path, PathBuf};

/// Programs meant to be seen: a browser, Explorer, the Forge window.
const SEEN: &[(&str, &str)] = &[
    ("forge-daemon/src/desktop.rs", ""),
    ("forge-core/src/sandbox.rs", "Command::new(&desktop)"),
    ("forge-daemon/src/plan_api.rs", "Command::new(program)"),
    // A terminal window you asked for from the Terminal panel.
    ("forge-core/src/live.rs", "Command::new(\"wt.exe\")"),
    // The service starter is run from a console you opened.
    ("forge-core/src/service.rs", ""),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn every_command_the_service_runs_has_no_window() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for c in ["forge-core/src", "forge-files/src", "forge-daemon/src"] {
        rust_files(&crates.join(c), &mut files);
    }
    let mut missing = Vec::new();
    for f in files {
        let rel = f
            .strip_prefix(crates)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        // Windows checkouts have CRLF line ends.
        let text = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
        // Tests run in a console; leave them out, inline or in tests.rs.
        if rel.ends_with("/tests.rs") {
            continue;
        }
        let text = text.split("#[cfg(test)]\nmod tests").next().unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !line.contains("Command::new(") || line.trim_start().starts_with("//") {
                continue;
            }
            if SEEN
                .iter()
                .any(|(file, what)| rel == *file && (what.is_empty() || line.contains(what)))
            {
                continue;
            }
            // The function around it: from the line to the next `fn `.
            let end = lines[i + 1..]
                .iter()
                .position(|l| l.contains("fn "))
                .map_or(lines.len(), |n| i + 1 + n);
            let around = lines[i.saturating_sub(6)..end].join("\n");
            if !around.contains("no_window") && !around.contains("creation_flags") {
                missing.push(format!("{rel}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "call .no_window() (forge_core::quiet::NoWindow) on these:\n{}",
        missing.join("\n")
    );
}
