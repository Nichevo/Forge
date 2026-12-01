//! Device tokens. Tokens are random, shown once, and stored only as a
//! SHA-256 hash.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use forge_core::Store;
use sha2::{Digest, Sha256};

/// File in the data folder that holds this PC's own token, for the CLI.
pub const LOCAL_TOKEN_FILE: &str = "daemon.token";

/// Name of this PC's own device entry.
pub const LOCAL_DEVICE: &str = "this-pc";

pub fn new_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| anyhow::anyhow!("getting random bytes: {e}"))?;
    Ok(format!(
        "forge_{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ))
}

pub fn hash_token(token: &str) -> String {
    let digest = Sha256::digest(token.trim().as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOCAL_TOKEN_FILE)
}

/// Make sure this PC's CLI and window have a token, saved in the data
/// folder. The one already there is kept while it is still valid, so a
/// window left open across a restart (an update, say) stays signed in.
pub fn write_local_token(store: &Store, data_dir: &Path) -> Result<()> {
    if let Some(existing) = read_local_token(data_dir) {
        let still_valid = store
            .device_for_token(&hash_token(&existing))?
            .is_some_and(|d| d.name == LOCAL_DEVICE);
        if still_valid {
            return Ok(());
        }
    }
    let token = new_token()?;
    store.set_device_token(LOCAL_DEVICE, &hash_token(&token), "local")?;
    let path = token_path(data_dir);
    std::fs::write(&path, &token).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// This PC's token, if the service has been started.
pub fn read_local_token(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(token_path(data_dir))
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_hashed() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with("forge_") && a.len() == 70);
        assert_eq!(hash_token(&a), hash_token(&format!(" {a}\n")));
        assert_eq!(hash_token(&a).len(), 64);
    }

    #[test]
    fn this_pcs_token_survives_a_restart_but_not_a_bad_file() {
        let dir = std::env::temp_dir().join(format!("forge-auth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("forge.db")).unwrap();
        write_local_token(&store, &dir).unwrap();
        let first = read_local_token(&dir).unwrap();
        write_local_token(&store, &dir).unwrap();
        assert_eq!(
            read_local_token(&dir).unwrap(),
            first,
            "kept across a restart"
        );
        std::fs::write(token_path(&dir), "forge_madeup").unwrap();
        write_local_token(&store, &dir).unwrap();
        let fresh = read_local_token(&dir).unwrap();
        assert_ne!(fresh, "forge_madeup");
        assert!(store
            .device_for_token(&hash_token(&fresh))
            .unwrap()
            .is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
