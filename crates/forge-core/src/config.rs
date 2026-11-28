//! Where Forge keeps its data, and how settings are resolved.

use std::path::PathBuf;

use anyhow::{anyhow, Result};

/// Folder for Forge's database and logs.
///
/// `FORGE_HOME` wins if set. Otherwise the platform data folder is used,
/// which on Windows is `%APPDATA%\Forge\data`.
pub fn data_dir() -> Result<PathBuf> {
    if let Ok(home) = std::env::var("FORGE_HOME") {
        if !home.trim().is_empty() {
            return Ok(PathBuf::from(home));
        }
    }
    directories::ProjectDirs::from("", "", "Forge")
        .map(|d| d.data_dir().to_path_buf())
        .ok_or_else(|| anyhow!("could not find a data folder; set FORGE_HOME"))
}

pub fn db_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("forge.db"))
}

/// The settings file: `FORGE_CONFIG` if set, else `forge.toml` in the data folder.
pub fn config_path() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("FORGE_CONFIG") {
        if !p.trim().is_empty() {
            return Ok(PathBuf::from(p));
        }
    }
    Ok(data_dir()?.join("forge.toml"))
}

/// Pick the model for a run: the task's own model, then the one passed on the
/// command line, then `FORGE_MODEL`.
pub fn resolve_model(task_model: Option<&str>, cli_model: Option<&str>) -> Option<String> {
    let env_model = std::env::var("FORGE_MODEL").ok();
    let chosen = [task_model, cli_model, env_model.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|m| !m.is_empty())
        .map(str::to_string);
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_model_wins_over_cli() {
        assert_eq!(resolve_model(Some("a"), Some("b")).as_deref(), Some("a"));
        assert_eq!(resolve_model(None, Some("b")).as_deref(), Some("b"));
        assert_eq!(resolve_model(Some("  "), Some("b")).as_deref(), Some("b"));
    }
}
