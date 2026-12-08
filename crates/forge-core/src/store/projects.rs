//! Projects.

use super::*;

/// A project and where its files live.
#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    /// Folder (usually a git repository) the project's tasks work in.
    pub root: Option<String>,
    /// Command that checks a task's work, e.g. `cargo test`.
    pub check_cmd: Option<String>,
    /// Colour shown in the window, e.g. `#2f6fb0`.
    pub color: Option<String>,
    /// 1 high, 0 normal, -1 low: which project's work starts first.
    pub priority: i64,
    /// What new tasks in this project use unless they say otherwise.
    pub defaults: ProjectDefaults,
}

/// A project's defaults for new tasks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProjectDefaults {
    pub role: Option<String>,
    pub profile: Option<String>,
    /// Which PC or backend; none means wherever there is room.
    pub backend: Option<String>,
    /// Python choice, as on a task ("shared", "own:data", "off").
    pub python: Option<String>,
    /// Its tasks are given only facts kept to this project, not those for
    /// every task.
    #[serde(default)]
    pub memory_only_own: bool,
}

pub(super) fn project_from_row(r: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get(0)?,
        name: r.get(1)?,
        root: r.get(2)?,
        check_cmd: r.get(3)?,
        color: r.get(4)?,
        priority: r.get(5)?,
        defaults: r
            .get::<_, Option<String>>(6)?
            .and_then(|d| serde_json::from_str(&d).ok())
            .unwrap_or_default(),
    })
}

pub(super) const PROJECT_COLUMNS: &str = "id, name, root, check_cmd, color, priority, defaults";

impl Store {
    /// Id of the named project, creating it if needed.
    pub fn ensure_project(&self, name: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            bail!("project name cannot be empty");
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO projects (name, created_at) VALUES (?1, ?2)",
            params![name, now()],
        )?;
        Ok(self.conn.query_row(
            "SELECT id FROM projects WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )?)
    }

    pub fn get_project(&self, name: &str) -> Result<Option<Project>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE name = ?1"),
                params![name],
                project_from_row,
            )
            .optional()?)
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects ORDER BY name"
        ))?;
        let rows = stmt.query_map([], project_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Create or update a project's folder and check command.
    pub fn set_project(
        &self,
        name: &str,
        root: Option<&str>,
        check_cmd: Option<&str>,
    ) -> Result<Project> {
        let id = self.ensure_project(name)?;
        if let Some(r) = root {
            self.conn.execute(
                "UPDATE projects SET root = ?2 WHERE id = ?1",
                params![id, r],
            )?;
        }
        if let Some(c) = check_cmd {
            let c = (!c.trim().is_empty()).then_some(c);
            self.conn.execute(
                "UPDATE projects SET check_cmd = ?2 WHERE id = ?1",
                params![id, c],
            )?;
        }
        self.get_project(name.trim())?
            .ok_or_else(|| anyhow!("project vanished"))
    }

    /// Set a project's colour, priority (clamped to -1..=1) and defaults.
    /// `None` leaves that part as it is.
    pub fn set_project_style(
        &self,
        name: &str,
        color: Option<&str>,
        priority: Option<i64>,
        defaults: Option<&ProjectDefaults>,
    ) -> Result<Project> {
        let id = self.ensure_project(name)?;
        if let Some(c) = color {
            let c = (!c.trim().is_empty()).then_some(c.trim());
            self.conn.execute(
                "UPDATE projects SET color = ?2 WHERE id = ?1",
                params![id, c],
            )?;
        }
        if let Some(p) = priority {
            self.conn.execute(
                "UPDATE projects SET priority = ?2 WHERE id = ?1",
                params![id, p.clamp(-1, 1)],
            )?;
        }
        if let Some(d) = defaults {
            self.conn.execute(
                "UPDATE projects SET defaults = ?2 WHERE id = ?1",
                params![id, serde_json::to_string(d)?],
            )?;
        }
        self.get_project(name.trim())?
            .ok_or_else(|| anyhow!("project vanished"))
    }

    /// Move a task to another project (made if it is new).
    pub fn move_task(&self, id: i64, project: &str) -> Result<()> {
        let pid = self.ensure_project(project)?;
        self.conn.execute(
            "UPDATE tasks SET project_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, pid, now()],
        )?;
        Ok(())
    }

    /// The project works in a scratch folder again.
    pub fn clear_project_root(&self, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE projects SET root = NULL WHERE name = ?1",
            params![name.trim()],
        )?;
        Ok(())
    }
}
