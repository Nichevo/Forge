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
    /// The group it sits in on the Tasks page, e.g. `Coding`; empty when
    /// it has none yet.
    pub group: String,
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
    /// Forge leaves its summary alone: no refresh from finished work.
    #[serde(default)]
    pub summary_off: bool,
    /// A command run in each new task folder before the model starts:
    /// install packages, copy a `.env`, pick a port (`workspace::run_setup`).
    #[serde(default)]
    pub setup: Option<String>,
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
        group: r.get(7)?,
    })
}

pub(super) const PROJECT_COLUMNS: &str =
    "id, name, root, check_cmd, color, priority, defaults, grp";

/// A project's living summary as stored (see `project_notes.rs`).
#[derive(Debug, Clone, Serialize)]
pub struct ProjectNote {
    pub project: String,
    pub body: String,
    /// When the body last changed, by a model or by you.
    pub updated_at: DateTime<Utc>,
    /// The model that last rewrote it; empty when only you have.
    pub by_model: String,
    /// When you last edited it by hand.
    pub edited_at: Option<DateTime<Utc>>,
    /// The newest finished task it has taken in.
    pub last_task: Option<i64>,
    /// What its sources looked like at the last refresh (see
    /// `project_notes::source_mark`).
    pub mark: String,
    /// When Forge last tried to refresh it, worked or not.
    pub tried_at: Option<DateTime<Utc>>,
}

fn note_from_row(r: &Row<'_>) -> rusqlite::Result<ProjectNote> {
    let time = |i: usize| -> rusqlite::Result<Option<DateTime<Utc>>> {
        r.get::<_, Option<String>>(i)?
            .map(|s| parse_time(&s).map_err(to_sql_err))
            .transpose()
    };
    Ok(ProjectNote {
        project: r.get(0)?,
        body: r.get(1)?,
        updated_at: time(2)?.unwrap_or_else(Utc::now),
        by_model: r.get(3)?,
        edited_at: time(4)?,
        last_task: r.get(5)?,
        mark: r.get(6)?,
        tried_at: time(7)?,
    })
}

const NOTE_COLUMNS: &str =
    "p.name, n.body, n.updated_at, n.by_model, n.edited_at, n.last_task, n.mark, n.tried_at";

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

    /// Put a project in a group (empty takes it out of every group).
    pub fn set_project_group(&self, name: &str, group: &str) -> Result<()> {
        let id = self.ensure_project(name)?;
        let group: String = group.trim().chars().take(40).collect();
        self.conn.execute(
            "UPDATE projects SET grp = ?2 WHERE id = ?1",
            params![id, group],
        )?;
        Ok(())
    }

    /// A project's summary, if it has one.
    pub fn project_note(&self, name: &str) -> Result<Option<ProjectNote>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {NOTE_COLUMNS} FROM project_notes n JOIN projects p ON p.id = n.project_id WHERE p.name = ?1"
                ),
                params![name.trim()],
                note_from_row,
            )
            .optional()?)
    }

    /// Every project's summary.
    pub fn project_notes(&self) -> Result<Vec<ProjectNote>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {NOTE_COLUMNS} FROM project_notes n JOIN projects p ON p.id = n.project_id ORDER BY p.name"
        ))?;
        let rows = stmt.query_map([], note_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Your own edit of a project's summary.
    pub fn edit_project_note(&self, name: &str, body: &str) -> Result<ProjectNote> {
        let id = self.ensure_project(name)?;
        let at = now();
        self.conn.execute(
            "INSERT INTO project_notes (project_id, body, updated_at, edited_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(project_id) DO UPDATE SET body = ?2, updated_at = ?3, edited_at = ?3",
            params![id, body, at],
        )?;
        self.project_note(name)?
            .ok_or_else(|| anyhow!("project summary vanished"))
    }

    /// A model's rewrite of a project's summary, after taking in work up to
    /// `last_task` and sources that looked like `mark`.
    pub fn refresh_project_note(
        &self,
        name: &str,
        body: &str,
        model: &str,
        last_task: Option<i64>,
        mark: &str,
    ) -> Result<ProjectNote> {
        let id = self.ensure_project(name)?;
        let at = now();
        self.conn.execute(
            "INSERT INTO project_notes (project_id, body, updated_at, by_model, last_task, mark, tried_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?3)
             ON CONFLICT(project_id) DO UPDATE SET body = ?2, updated_at = ?3, by_model = ?4,
               last_task = COALESCE(?5, last_task), mark = ?6, tried_at = ?3",
            params![id, body, at, model, last_task, mark],
        )?;
        self.project_note(name)?
            .ok_or_else(|| anyhow!("project summary vanished"))
    }

    /// Forge tried to refresh the summary (so it waits before trying again).
    pub fn tried_project_note(&self, name: &str) -> Result<()> {
        let id = self.ensure_project(name)?;
        let at = now();
        self.conn.execute(
            "INSERT INTO project_notes (project_id, updated_at, tried_at) VALUES (?1, ?2, ?2)
             ON CONFLICT(project_id) DO UPDATE SET tried_at = ?2",
            params![id, at],
        )?;
        Ok(())
    }
}
