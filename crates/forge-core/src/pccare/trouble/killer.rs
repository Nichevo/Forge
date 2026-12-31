//! KillerBench's KillerMCP as one of your MCP servers. KillerBench is a
//! free, open-source (GPLv3) Windows diagnose-and-repair app; KillerMCP
//! is its local MCP server, which gives tasks its 49 read-only check
//! areas. Its repairs are off until you turn them on inside KillerBench.
//! Forge only finds it and adds it to forge.toml when you press the
//! button; it never installs or runs anything of KillerBench's itself.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;

/// Where KillerBench's site says to get it.
pub const SITE: &str = "https://killerbench.net/mcp.html";

/// What Forge found.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Found {
    /// KillerMCP's program.
    pub mcp: Option<PathBuf>,
    /// KillerBench itself (KillerMCP needs it).
    pub bench: Option<PathBuf>,
}

/// Folders KillerSetup, winget and the stand-alone installers use, and
/// the PATH.
fn candidates(exe: &str, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let stem = exe.trim_end_matches(".exe");
    let mut out = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(base) = env(var) {
            let base = PathBuf::from(base);
            let base = if var == "LOCALAPPDATA" {
                base.join("Programs")
            } else {
                base
            };
            out.push(base.join(stem).join(exe));
            out.push(base.join("Killer Tools").join(stem).join(exe));
            out.push(base.join("KillerTools").join(stem).join(exe));
        }
    }
    if let Some(path) = env("PATH") {
        for d in std::env::split_paths(&path) {
            out.push(d.join(exe));
        }
    }
    out
}

/// Look for KillerMCP and KillerBench on this PC.
pub fn find() -> Found {
    let env = |k: &str| std::env::var(k).ok();
    let first = |exe: &str| candidates(exe, &env).into_iter().find(|p| p.is_file());
    Found {
        mcp: first("KillerMCP.exe"),
        bench: first("KillerBench.exe"),
    }
}

/// Whether one of your MCP servers already is KillerMCP.
pub fn in_config(servers: &[crate::mcp_client::McpServerConfig]) -> bool {
    servers
        .iter()
        .any(|s| s.name == "killer" || s.command.to_lowercase().contains("killermcp"))
}

/// The forge.toml lines for it.
pub fn snippet(exe: &Path) -> Result<String> {
    let p = exe.to_string_lossy();
    if p.contains('\'') || p.chars().any(char::is_control) {
        bail!("KillerMCP's path has characters forge.toml can't hold as written: add it by hand");
    }
    Ok(format!(
        "\n# KillerBench's checks for tasks, added from This PC › What's wrong.\n\
         # Its repairs stay off unless you turn them on in KillerBench's settings,\n\
         # and every call asks first unless you list it under read_only.\n\
         [[mcp_servers]]\nname = \"killer\"\ncommand = '{p}'\nstart_seconds = 60\n"
    ))
}

/// Add KillerMCP to forge.toml, keeping a copy of the file as it was.
/// The copy's path. Forge reads it at its next start.
pub fn add(config: &Path, exe: &Path) -> Result<Option<PathBuf>> {
    let old = std::fs::read_to_string(config).unwrap_or_default();
    let text = format!("{}{}", old.trim_end_matches('\n'), snippet(exe)?);
    let parsed: crate::backend::ForgeConfig = toml::from_str(&text)
        .context("forge.toml wouldn't read with KillerMCP added, so it wasn't changed")?;
    if !in_config(&parsed.mcp_servers) {
        bail!("forge.toml didn't take the new MCP server, so it wasn't changed");
    }
    let backup = if config.is_file() {
        let b = config.with_extension(format!(
            "toml.bak-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ));
        std::fs::copy(config, &b).context("couldn't keep a copy of forge.toml")?;
        Some(b)
    } else {
        None
    };
    std::fs::write(config, text).context("couldn't write forge.toml")?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_in_the_install_folders_and_path() {
        let env = |k: &str| match k {
            "ProgramFiles" => Some("C:\\Program Files".to_string()),
            "PATH" => Some(String::new()),
            _ => None,
        };
        let c = candidates("KillerMCP.exe", &env);
        assert!(c.iter().any(|p| p.to_string_lossy().contains("KillerMCP")));
    }

    #[test]
    fn adds_itself_once_and_keeps_a_copy() {
        let dir = std::env::temp_dir().join(format!("forge-killer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("forge.toml");
        std::fs::write(&cfg, "default_model = 'm'\n").unwrap();
        let exe = dir.join("KillerMCP.exe");
        let backup = add(&cfg, &exe).unwrap().unwrap();
        assert!(backup.is_file());
        let text = std::fs::read_to_string(&cfg).unwrap();
        assert!(text.starts_with("default_model = 'm'"));
        let parsed: crate::backend::ForgeConfig = toml::from_str(&text).unwrap();
        assert!(in_config(&parsed.mcp_servers));
        assert!(snippet(Path::new("C:\\it's\\KillerMCP.exe")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
