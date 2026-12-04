//! Devices and memory keys: who may reach this PC.

use super::*;

/// A phone or laptop paired with the background service.
#[derive(Debug, Clone, Serialize)]
pub struct Device {
    pub id: i64,
    pub name: String,
    /// `local` (this PC) or `remote`.
    pub role: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

/// A key another tool or PC uses to reach memory.
#[derive(Debug, Clone, Serialize)]
pub struct MemoryKey {
    pub id: i64,
    pub name: String,
    /// `read`, `read-write` or `pc`.
    pub access: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

/// One time a tool or PC read memory.
#[derive(Debug, Clone, Serialize)]
pub struct MemoryRead {
    pub at: DateTime<Utc>,
    pub reader: String,
    /// `search`, `read`, `sync` or `write`.
    pub action: String,
    pub detail: String,
    pub facts: Vec<String>,
}

impl Store {
    pub fn add_device(&self, name: &str, token_hash: &str, role: &str) -> Result<i64> {
        // A device you removed can be paired again under the same name.
        self.conn.execute(
            "DELETE FROM devices WHERE name = ?1 AND revoked_at IS NOT NULL",
            params![name.trim()],
        )?;
        self.conn
            .execute(
                "INSERT INTO devices (name, token_hash, role, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![name.trim(), token_hash, role, now()],
            )
            .with_context(|| format!("a device called '{name}' is already paired; remove it first or choose another name"))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Replace a device's token, e.g. the local CLI's token on each start.
    pub fn set_device_token(&self, name: &str, token_hash: &str, role: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO devices (name, token_hash, role, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(name) DO UPDATE SET token_hash = ?2, role = ?3, revoked_at = NULL",
            params![name, token_hash, role, now()],
        )?;
        Ok(())
    }

    /// The device holding this token, if it is not revoked. Records when it was last seen.
    pub fn device_for_token(&self, token_hash: &str) -> Result<Option<Device>> {
        let found = self
            .list_devices()?
            .into_iter()
            .find(|d| !d.revoked && self.token_hash_of(d.id).ok().as_deref() == Some(token_hash));
        if let Some(d) = &found {
            self.conn.execute(
                "UPDATE devices SET last_seen_at = ?2 WHERE id = ?1",
                params![d.id, now()],
            )?;
        }
        Ok(found)
    }

    pub(super) fn token_hash_of(&self, id: i64) -> Result<String> {
        Ok(self.conn.query_row(
            "SELECT token_hash FROM devices WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?)
    }

    pub fn list_devices(&self) -> Result<Vec<Device>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, role, created_at, last_seen_at, revoked_at FROM devices ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| {
            let created: String = r.get(3)?;
            Ok(Device {
                id: r.get(0)?,
                name: r.get(1)?,
                role: r.get(2)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                last_seen_at: opt_time(r.get(4)?)?,
                revoked: r.get::<_, Option<String>>(5)?.is_some(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn revoke_device(&self, name: &str) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE devices SET revoked_at = ?2 WHERE name = ?1 AND revoked_at IS NULL",
            params![name, now()],
        )?;
        if n == 0 {
            bail!("no active device named '{name}'");
        }
        Ok(())
    }

    /// Add a key for another tool or PC to reach memory. `access` is
    /// `read`, `read-write` or `pc`; `metrics` keys open only `/metrics`.
    pub fn add_memory_key(&self, name: &str, token_hash: &str, access: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.len() > 60 {
            bail!("give the key a short name, such as the tool or PC it is for");
        }
        if !matches!(access, "read" | "read-write" | "pc" | "metrics") {
            bail!("access is read, read-write, pc or metrics");
        }
        let taken: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT revoked_at FROM memory_keys WHERE name = ?1",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        match taken {
            Some(None) => bail!("there is already a key named '{name}'; remove it first"),
            Some(Some(_)) => {
                self.conn.execute(
                    "UPDATE memory_keys SET token_hash = ?2, access = ?3, created_at = ?4,
                     last_used_at = NULL, revoked_at = NULL WHERE name = ?1",
                    params![name, token_hash, access, now()],
                )?;
            }
            None => {
                self.conn.execute(
                    "INSERT INTO memory_keys (name, token_hash, access, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![name, token_hash, access, now()],
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn memory_keys_where(
        &self,
        filter: &str,
        arg: Option<&str>,
    ) -> Result<Vec<MemoryKey>> {
        let sql = format!(
            "SELECT id, name, access, created_at, last_used_at, revoked_at FROM memory_keys {filter} ORDER BY name"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let map = |r: &Row| -> rusqlite::Result<MemoryKey> {
            let created: String = r.get(3)?;
            Ok(MemoryKey {
                id: r.get(0)?,
                name: r.get(1)?,
                access: r.get(2)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                last_used_at: opt_time(r.get(4)?)?,
                revoked: r.get::<_, Option<String>>(5)?.is_some(),
            })
        };
        let rows = match arg {
            Some(a) => stmt
                .query_map(params![a], map)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => stmt
                .query_map([], map)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(rows)
    }

    /// Keys that are in use, by name.
    pub fn memory_keys(&self) -> Result<Vec<MemoryKey>> {
        self.memory_keys_where("WHERE revoked_at IS NULL", None)
    }

    /// The key with this hash, if it is in use. Records when it was used.
    pub fn memory_key_for(&self, token_hash: &str) -> Result<Option<MemoryKey>> {
        let found = self
            .memory_keys_where(
                "WHERE token_hash = ?1 AND revoked_at IS NULL",
                Some(token_hash),
            )?
            .into_iter()
            .next();
        if let Some(k) = &found {
            self.conn.execute(
                "UPDATE memory_keys SET last_used_at = ?2 WHERE id = ?1",
                params![k.id, now()],
            )?;
        }
        Ok(found)
    }

    pub fn revoke_memory_key(&self, name: &str) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE memory_keys SET revoked_at = ?2 WHERE name = ?1 AND revoked_at IS NULL",
            params![name, now()],
        )?;
        if n == 0 {
            bail!("no memory key named '{name}'");
        }
        Ok(())
    }

    /// Note that `reader` read memory: what it did, and which facts it got.
    pub fn log_memory_read(
        &self,
        reader: &str,
        action: &str,
        detail: &str,
        facts: &[String],
    ) -> Result<()> {
        let detail: String = detail.chars().take(300).collect();
        self.conn.execute(
            "INSERT INTO memory_reads (at, reader, action, detail, facts) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![now(), reader, action, detail, serde_json::to_string(facts)?],
        )?;
        // Keep the last 5000.
        self.conn.execute(
            "DELETE FROM memory_reads WHERE id <= (SELECT MAX(id) - 5000 FROM memory_reads)",
            [],
        )?;
        Ok(())
    }

    /// The latest reads, newest first; only `reader`'s when given.
    pub fn memory_reads(&self, reader: Option<&str>, limit: usize) -> Result<Vec<MemoryRead>> {
        let mut stmt = self.conn.prepare(
            "SELECT at, reader, action, detail, facts FROM memory_reads
             WHERE ?1 IS NULL OR reader = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![reader, limit as i64], |r| {
            let at: String = r.get(0)?;
            let facts: String = r.get(4)?;
            Ok(MemoryRead {
                at: parse_time(&at).map_err(to_sql_err)?,
                reader: r.get(1)?,
                action: r.get(2)?,
                detail: r.get(3)?,
                facts: serde_json::from_str(&facts).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
