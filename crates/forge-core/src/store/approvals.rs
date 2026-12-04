//! Approval cards.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalStatus {
    Pending,
    Allowed,
    Denied,
    Expired,
}

impl ApprovalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }
}

impl FromStr for ApprovalStatus {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "pending" => Self::Pending,
            "allowed" => Self::Allowed,
            "denied" => Self::Denied,
            "expired" => Self::Expired,
            other => bail!("unknown approval status '{other}'"),
        })
    }
}

/// An action waiting for (or given) a person's yes or no.
#[derive(Debug, Clone, Serialize)]
pub struct Approval {
    pub id: i64,
    pub task_id: i64,
    pub run_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub action: String,
    pub reason: String,
    pub status: ApprovalStatus,
    pub decided_at: Option<DateTime<Utc>>,
    pub decided_by: Option<String>,
    pub note: Option<String>,
    /// Why, what it does and what happens next, for the card.
    pub details: Option<crate::explain::Details>,
}

impl Store {
    pub fn create_approval(
        &self,
        task_id: i64,
        run_id: Option<i64>,
        action: &str,
        reason: &str,
        details: Option<&crate::explain::Details>,
    ) -> Result<i64> {
        let details = match details {
            Some(d) => serde_json::to_string(d)?,
            None => String::new(),
        };
        self.conn.execute(
            "INSERT INTO approvals (task_id, run_id, created_at, action, reason, details) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![task_id, run_id, now(), action, reason, details],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Record a decision. Fails if the approval was already decided.
    pub fn decide_approval(
        &self,
        id: i64,
        allow: bool,
        by: &str,
        note: Option<&str>,
    ) -> Result<Approval> {
        let status = if allow {
            ApprovalStatus::Allowed
        } else {
            ApprovalStatus::Denied
        };
        let n = self.conn.execute(
            "UPDATE approvals SET status = ?2, decided_at = ?3, decided_by = ?4, note = ?5
             WHERE id = ?1 AND status = 'pending'",
            params![id, status.as_str(), now(), by, note],
        )?;
        let a = self
            .get_approval(id)?
            .ok_or_else(|| anyhow!("no approval with id {id}"))?;
        if n == 0 {
            bail!("approval {id} was already {}", a.status.as_str());
        }
        Ok(a)
    }

    /// Expire pending approvals, e.g. after a restart. Returns how many.
    pub fn expire_approvals(&self, run_id: Option<i64>) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE approvals SET status = 'expired', decided_at = ?1
             WHERE status = 'pending' AND (?2 IS NULL OR run_id = ?2)",
            params![now(), run_id],
        )?)
    }

    pub fn get_approval(&self, id: i64) -> Result<Option<Approval>> {
        Ok(self.list_approvals(None)?.into_iter().find(|a| a.id == id))
    }

    /// Approvals, newest first, optionally only one status.
    pub fn list_approvals(&self, status: Option<ApprovalStatus>) -> Result<Vec<Approval>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, run_id, created_at, action, reason, status, decided_at, decided_by, note, details
             FROM approvals WHERE (?1 IS NULL OR status = ?1) ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![status.map(|s| s.as_str())], |r| {
            let created: String = r.get(3)?;
            let status: String = r.get(6)?;
            Ok(Approval {
                id: r.get(0)?,
                task_id: r.get(1)?,
                run_id: r.get(2)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                action: r.get(4)?,
                reason: r.get(5)?,
                status: status.parse().map_err(to_sql_err)?,
                decided_at: opt_time(r.get(7)?)?,
                decided_by: r.get(8)?,
                note: r.get(9)?,
                details: serde_json::from_str(&r.get::<_, String>(10)?).ok(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
