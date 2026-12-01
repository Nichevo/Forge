//! Keys and other secrets.
//!
//! Secrets are referred to by name (`secret:brave`) everywhere: in
//! `forge.toml`, in tasks, in logs. The value is looked up only when a request
//! is about to be sent, and never shown to a model.
//!
//! Where a value comes from, first match wins:
//!
//! 1. This process's memory, for the rest of the session.
//! 2. An environment variable `FORGE_SECRET_<NAME>`.
//! 3. Windows Credential Manager (service `Forge`), which also acts as the
//!    cache that lets scheduled jobs run while Bitwarden is locked.
//! 4. Bitwarden Password Manager, through the `bw` CLI, reading only items
//!    in the configured folder (default `Forge`). Needs `BW_SESSION`.
//! 5. Bitwarden Secrets Manager, through the `bws` CLI, when enabled.
//!    Needs `BWS_ACCESS_TOKEN`.

use crate::quiet::NoWindow;
use std::collections::HashMap;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

/// The `[secrets]` section of `forge.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SecretsConfig {
    /// Read secrets from Bitwarden Password Manager with the `bw` CLI.
    pub bitwarden: bool,
    /// Only items in this Bitwarden folder are read.
    pub bitwarden_folder: String,
    /// Read secrets from Bitwarden Secrets Manager with the `bws` CLI.
    pub secrets_manager: bool,
    /// Keep values fetched from Bitwarden in Windows Credential Manager, so
    /// scheduled jobs keep working while the vault is locked.
    pub cache: bool,
}

impl Default for SecretsConfig {
    fn default() -> Self {
        Self {
            bitwarden: true,
            bitwarden_folder: "Forge".into(),
            secrets_manager: false,
            cache: true,
        }
    }
}

/// Where a secret was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Memory,
    Environment,
    CredentialManager,
    Bitwarden,
    SecretsManager,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Environment => "environment variable",
            Self::CredentialManager => "Windows Credential Manager",
            Self::Bitwarden => "Bitwarden",
            Self::SecretsManager => "Bitwarden Secrets Manager",
        }
    }
}

/// If `text` is a secret reference like `secret:brave`, the name.
pub fn reference_name(text: &str) -> Option<&str> {
    let name = text.trim().strip_prefix("secret:")?.trim();
    valid_name(name).then_some(name)
}

/// Secret names are short and plain so they are safe in env var names,
/// command arguments and logs.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn env_var_name(name: &str) -> String {
    let upper: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("FORGE_SECRET_{upper}")
}

/// Looks up secrets and masks them in anything Forge writes or sends.
pub struct Secrets {
    config: SecretsConfig,
    known: Mutex<HashMap<String, String>>,
}

impl Secrets {
    pub fn new(config: SecretsConfig) -> Self {
        Self {
            config,
            known: Mutex::new(HashMap::new()),
        }
    }

    /// Secrets that only come from the given values. For tests and for runs
    /// with no secrets at all.
    pub fn fixed(values: &[(&str, &str)]) -> Self {
        let s = Self::new(SecretsConfig {
            bitwarden: false,
            secrets_manager: false,
            cache: false,
            ..Default::default()
        });
        {
            let mut known = s.known.lock().unwrap();
            for (k, v) in values {
                known.insert(k.to_string(), v.to_string());
            }
        }
        s
    }

    pub fn config(&self) -> &SecretsConfig {
        &self.config
    }

    /// The value of a secret, and where it came from.
    pub fn get(&self, name: &str) -> Result<(String, Source)> {
        if !valid_name(name) {
            bail!("'{name}' is not a valid secret name (letters, digits, - _ . only)");
        }
        if let Some(v) = self.known.lock().unwrap().get(name) {
            return Ok((v.clone(), Source::Memory));
        }
        let found = self.lookup(name)?;
        let Some((value, source)) = found else {
            bail!(
                "secret '{name}' was not found. Add an item named '{name}' to the '{}' folder in Bitwarden \
                 (then run `bw unlock` and set BW_SESSION), or set {}",
                self.config.bitwarden_folder,
                env_var_name(name)
            );
        };
        if self.config.cache && matches!(source, Source::Bitwarden | Source::SecretsManager) {
            // A failed cache write only means Bitwarden is asked again next time.
            let _ = credential_manager::set(name, &value);
        }
        self.known
            .lock()
            .unwrap()
            .insert(name.to_string(), value.clone());
        Ok((value, source))
    }

    fn lookup(&self, name: &str) -> Result<Option<(String, Source)>> {
        if let Ok(v) = std::env::var(env_var_name(name)) {
            if !v.is_empty() {
                return Ok(Some((v, Source::Environment)));
            }
        }
        if let Some(v) = credential_manager::get(name) {
            return Ok(Some((v, Source::CredentialManager)));
        }
        if self.config.bitwarden && std::env::var("BW_SESSION").is_ok() {
            if let Some(v) = bitwarden_get(&self.config.bitwarden_folder, name)? {
                return Ok(Some((v, Source::Bitwarden)));
            }
        }
        if self.config.secrets_manager && std::env::var("BWS_ACCESS_TOKEN").is_ok() {
            if let Some(v) = secrets_manager_get(name)? {
                return Ok(Some((v, Source::SecretsManager)));
            }
        }
        Ok(None)
    }

    /// Resolve a `secret:name` reference. Plain text is refused, so keys
    /// cannot end up written into config files.
    pub fn resolve_reference(&self, text: &str) -> Result<String> {
        let name = reference_name(text).ok_or_else(|| {
            anyhow!("expected a secret reference like 'secret:my-key', not a value")
        })?;
        Ok(self.get(name)?.0)
    }

    /// Save a secret in Windows Credential Manager on this PC.
    pub fn save_on_this_pc(name: &str, value: &str) -> Result<()> {
        if !valid_name(name) {
            bail!("'{name}' is not a valid secret name (letters, digits, - _ . only)");
        }
        if value.is_empty() {
            bail!("the value is empty");
        }
        credential_manager::set(name, value)
    }

    /// Forget values held in memory and in the Credential Manager cache.
    pub fn clear_cache(&self, names: &[String]) {
        self.known.lock().unwrap().clear();
        for n in names {
            let _ = credential_manager::delete(n);
        }
    }

    /// Mask every secret value this process has seen, and anything shaped
    /// like a common API key or private key.
    pub fn redact(&self, text: &str) -> String {
        let known = self.known.lock().unwrap();
        let mut pairs: Vec<(&String, &String)> =
            known.iter().filter(|(_, v)| v.len() >= 6).collect();
        // Longest first, so a value that contains another is masked whole.
        pairs.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
        let mut out = text.to_string();
        for (name, value) in pairs {
            if out.contains(value.as_str()) {
                out = out.replace(value.as_str(), &format!("[secret:{name}]"));
            }
        }
        redact_key_shapes(&out)
    }

    /// True if `text` contains a value this process holds as a secret.
    pub fn contains_secret(&self, text: &str) -> Option<String> {
        let known = self.known.lock().unwrap();
        known
            .iter()
            .filter(|(_, v)| v.len() >= 6)
            .find(|(_, v)| text.contains(v.as_str()))
            .map(|(k, _)| k.clone())
    }
}

fn key_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
            r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_\-]{20,}",
            r"\bgh[pousr]_[A-Za-z0-9]{30,}",
            r"\bgithub_pat_[A-Za-z0-9_]{30,}",
            r"\bAKIA[0-9A-Z]{16}\b",
            r"\bxox[abposr]-[A-Za-z0-9\-]{10,}",
            r"\bAIza[0-9A-Za-z_\-]{35}",
            r"(?i)\bbearer\s+[A-Za-z0-9._\-]{20,}",
        ]
        .iter()
        .map(|p| Regex::new(p).expect("valid pattern"))
        .collect()
    })
}

/// Mask text that looks like a well-known kind of key, even if Forge never
/// saw the value.
pub fn redact_key_shapes(text: &str) -> String {
    let mut out = text.to_string();
    for re in key_patterns() {
        out = re.replace_all(&out, "[redacted]").into_owned();
    }
    out
}

/// True if `text` looks like it holds a key.
pub fn has_key_shape(text: &str) -> bool {
    key_patterns().iter().any(|re| re.is_match(text))
}

#[derive(Deserialize)]
struct BwFolder {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct BwItem {
    name: String,
    #[serde(default, rename = "folderId")]
    folder_id: Option<String>,
    #[serde(default)]
    login: Option<BwLogin>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    fields: Vec<BwField>,
}

#[derive(Deserialize)]
struct BwLogin {
    #[serde(default)]
    password: Option<String>,
}

#[derive(Deserialize)]
struct BwField {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    value: Option<String>,
}

/// Pick the secret value from `bw list items` output: the item with exactly
/// this name in the given folder. The value is its password, else a custom
/// field named `value`, else its notes.
pub fn pick_bitwarden_item(
    items_json: &str,
    folder_id: &str,
    name: &str,
) -> Result<Option<String>> {
    let items: Vec<BwItem> =
        serde_json::from_str(items_json).context("reading Bitwarden's item list")?;
    let Some(item) = items
        .into_iter()
        .find(|i| i.name == name && i.folder_id.as_deref() == Some(folder_id))
    else {
        return Ok(None);
    };
    let from_field = item
        .fields
        .iter()
        .find(|f| f.name.as_deref() == Some("value"))
        .and_then(|f| f.value.clone());
    Ok(item
        .login
        .and_then(|l| l.password)
        .or(from_field)
        .or(item.notes)
        .filter(|v| !v.is_empty()))
}

/// The id of the folder with exactly this name, from `bw list folders`.
pub fn pick_bitwarden_folder(folders_json: &str, folder: &str) -> Result<Option<String>> {
    let folders: Vec<BwFolder> =
        serde_json::from_str(folders_json).context("reading Bitwarden's folder list")?;
    Ok(folders.into_iter().find(|f| f.name == folder).map(|f| f.id))
}

#[derive(Deserialize)]
struct BwsSecret {
    key: String,
    value: String,
}

/// The value of the secret with this key, from `bws secret list` output.
pub fn pick_bws_secret(list_json: &str, name: &str) -> Result<Option<String>> {
    let secrets: Vec<BwsSecret> =
        serde_json::from_str(list_json).context("reading Bitwarden Secrets Manager's list")?;
    Ok(secrets.into_iter().find(|s| s.key == name).map(|s| s.value))
}

fn run_cli(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .no_window()
        .args(args)
        .output()
        .with_context(|| format!("running `{program}`; is it installed and on PATH?"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("`{program}` failed: {}", redact_key_shapes(err.trim()));
    }
    String::from_utf8(out.stdout).context("non-UTF-8 output")
}

fn bitwarden_get(folder: &str, name: &str) -> Result<Option<String>> {
    let folders = run_cli("bw", &["list", "folders", "--search", folder])?;
    let Some(folder_id) = pick_bitwarden_folder(&folders, folder)? else {
        return Ok(None);
    };
    let items = run_cli(
        "bw",
        &["list", "items", "--folderid", &folder_id, "--search", name],
    )?;
    pick_bitwarden_item(&items, &folder_id, name)
}

fn secrets_manager_get(name: &str) -> Result<Option<String>> {
    let list = run_cli("bws", &["secret", "list", "--output", "json"])?;
    pick_bws_secret(&list, name)
}

/// Windows Credential Manager, used as a local cache. On other systems
/// these do nothing.
mod credential_manager {
    #[cfg(windows)]
    const SERVICE: &str = "Forge";

    #[cfg(windows)]
    pub fn get(name: &str) -> Option<String> {
        keyring::Entry::new(SERVICE, name).ok()?.get_password().ok()
    }

    #[cfg(windows)]
    pub fn set(name: &str, value: &str) -> anyhow::Result<()> {
        keyring::Entry::new(SERVICE, name)?.set_password(value)?;
        Ok(())
    }

    #[cfg(windows)]
    pub fn delete(name: &str) -> anyhow::Result<()> {
        keyring::Entry::new(SERVICE, name)?.delete_credential()?;
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn get(_name: &str) -> Option<String> {
        None
    }

    #[cfg(not(windows))]
    pub fn set(_name: &str, _value: &str) -> anyhow::Result<()> {
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn delete(_name: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_names_not_values() {
        assert_eq!(reference_name("secret:brave"), Some("brave"));
        assert_eq!(reference_name(" secret:my_key.2 "), Some("my_key.2"));
        assert_eq!(reference_name("sk-abc"), None);
        assert_eq!(reference_name("secret:has space"), None);
        let s = Secrets::fixed(&[("brave", "BSA123456789")]);
        assert_eq!(s.resolve_reference("secret:brave").unwrap(), "BSA123456789");
        assert!(s.resolve_reference("BSA123456789").is_err());
    }

    #[test]
    fn env_vars_are_read() {
        std::env::set_var("FORGE_SECRET_TEST_ENV_KEY", "from-env-123");
        let s = Secrets::fixed(&[]);
        let (v, src) = s.get("test-env-key").unwrap();
        assert_eq!(v, "from-env-123");
        assert_eq!(src, Source::Environment);
        assert!(s.get("missing-one").is_err());
    }

    #[test]
    fn known_values_and_key_shapes_are_masked() {
        let s = Secrets::fixed(&[("brave", "BSAvalue123456")]);
        let _ = s.get("brave");
        let text = "key=BSAvalue123456 and sk-ant-abcdefghijklmnopqrstuvwx and ghp_abcdefghijklmnopqrstuvwxyz0123456789";
        let masked = s.redact(text);
        assert!(masked.contains("[secret:brave]"), "{masked}");
        assert!(!masked.contains("BSAvalue123456"));
        assert!(!masked.contains("sk-ant-"));
        assert!(!masked.contains("ghp_"));
        assert_eq!(
            s.contains_secret("x BSAvalue123456 y").as_deref(),
            Some("brave")
        );
        assert!(has_key_shape("AKIAABCDEFGHIJKLMNOP"));
        assert!(!has_key_shape("just some words"));
    }

    #[test]
    fn bitwarden_items_come_only_from_the_forge_folder() {
        let folders = r#"[{"id":"f1","name":"Forge"},{"id":"f2","name":"Forge old"}]"#;
        assert_eq!(
            pick_bitwarden_folder(folders, "Forge").unwrap().as_deref(),
            Some("f1")
        );
        let items = r#"[
            {"name":"brave","folderId":"f2","login":{"password":"wrong"}},
            {"name":"brave","folderId":"f1","login":{"password":"right"}},
            {"name":"notes-key","folderId":"f1","notes":"from-notes"},
            {"name":"field-key","folderId":"f1","login":{"password":null},"fields":[{"name":"value","value":"from-field"}]}
        ]"#;
        assert_eq!(
            pick_bitwarden_item(items, "f1", "brave")
                .unwrap()
                .as_deref(),
            Some("right")
        );
        assert_eq!(
            pick_bitwarden_item(items, "f1", "notes-key")
                .unwrap()
                .as_deref(),
            Some("from-notes")
        );
        assert_eq!(
            pick_bitwarden_item(items, "f1", "field-key")
                .unwrap()
                .as_deref(),
            Some("from-field")
        );
        assert_eq!(pick_bitwarden_item(items, "f1", "nope").unwrap(), None);
    }

    #[test]
    fn secrets_manager_list_is_read() {
        let list =
            r#"[{"id":"1","key":"brave","value":"v1"},{"id":"2","key":"other","value":"v2"}]"#;
        assert_eq!(
            pick_bws_secret(list, "brave").unwrap().as_deref(),
            Some("v1")
        );
        assert_eq!(pick_bws_secret(list, "x").unwrap(), None);
    }
}
