use legato_protocol::{IsolationMode, Project, Workspace, WorkspaceMode};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

impl Store {
    /// List all non-internal base tables created by the schema (used by tests & diagnostics).
    pub fn list_core_tables(&self) -> DbResult<Vec<String>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table'
                   AND name NOT LIKE 'sqlite_%'
                   AND name NOT LIKE 'messages_fts%'
                   AND name NOT LIKE 'memory_items_fts%'
                 ORDER BY name ASC",
            )?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    // -----------------------------------------------------------------------
    // Workspaces & Projects
    // -----------------------------------------------------------------------

    pub fn create_workspace(
        &self,
        name: &str,
        root_path: &str,
        mode: WorkspaceMode,
        default_isolation: IsolationMode,
    ) -> DbResult<Workspace> {
        self.with_write(|conn| {
            let now = now_ms();
            let ws = Workspace {
                id: new_id("ws"),
                name: name.to_owned(),
                root_path: root_path.to_owned(),
                mode,
                default_isolation,
                created_at: now,
                updated_at: now,
            };
            conn.execute(
                "INSERT INTO workspaces (id, name, root_path, mode, default_isolation, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    ws.id,
                    ws.name,
                    ws.root_path,
                    enum_to_str(&ws.mode)?,
                    enum_to_str(&ws.default_isolation)?,
                    ws.created_at,
                    ws.updated_at,
                ],
            )?;
            Ok(ws)
        })
    }

    pub fn get_workspace(&self, workspace_id: &str) -> DbResult<Workspace> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, name, root_path, mode, default_isolation, created_at, updated_at
                 FROM workspaces WHERE id = ?1",
                params![workspace_id],
                map_workspace,
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("workspace {workspace_id}")))
        })
    }

    pub fn list_workspaces(&self) -> DbResult<Vec<Workspace>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, root_path, mode, default_isolation, created_at, updated_at
                 FROM workspaces ORDER BY created_at ASC",
            )?;
            let rows = stmt
                .query_map([], map_workspace)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn delete_workspace(&self, workspace_id: &str) -> DbResult<bool> {
        self.with_write(|conn| {
            let changed = conn.execute(
                "DELETE FROM workspaces WHERE id = ?1",
                params![workspace_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn create_project(
        &self,
        workspace_id: &str,
        name: &str,
        path: &str,
        git_remote: Option<&str>,
        default_branch: Option<&str>,
    ) -> DbResult<Project> {
        self.with_write(|conn| {
            let now = now_ms();
            let project = Project {
                id: new_id("proj"),
                workspace_id: workspace_id.to_owned(),
                name: name.to_owned(),
                path: path.to_owned(),
                git_remote: git_remote.map(str::to_owned),
                default_branch: default_branch.map(str::to_owned),
                created_at: now,
                updated_at: now,
            };
            conn.execute(
                "INSERT INTO projects (id, workspace_id, name, path, git_remote, default_branch, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    project.id,
                    project.workspace_id,
                    project.name,
                    project.path,
                    project.git_remote,
                    project.default_branch,
                    project.created_at,
                    project.updated_at,
                ],
            )?;
            Ok(project)
        })
    }

    pub fn list_projects(&self, workspace_id: Option<&str>) -> DbResult<Vec<Project>> {
        self.with_read(|conn| {
            let mut results = Vec::new();
            if let Some(ws_id) = workspace_id {
                let mut stmt = conn.prepare(
                    "SELECT id, workspace_id, name, path, git_remote, default_branch, created_at, updated_at
                     FROM projects WHERE workspace_id = ?1 ORDER BY created_at ASC",
                )?;
                for row in stmt.query_map(params![ws_id], map_project)? {
                    results.push(row?);
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT id, workspace_id, name, path, git_remote, default_branch, created_at, updated_at
                     FROM projects ORDER BY created_at ASC",
                )?;
                for row in stmt.query_map([], map_project)? {
                    results.push(row?);
                }
            }
            Ok(results)
        })
    }

    // -----------------------------------------------------------------------
    // Threads & Messages (+ FTS5 Search)
    // -----------------------------------------------------------------------
}

fn map_workspace(row: &Row<'_>) -> rusqlite::Result<Workspace> {
    let mode: String = row.get(3)?;
    let isolation: String = row.get(4)?;
    Ok(Workspace {
        id: row.get(0)?,
        name: row.get(1)?,
        root_path: row.get(2)?,
        mode: str_to_enum(&mode)?,
        default_isolation: str_to_enum(&isolation)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn map_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        path: row.get(3)?,
        git_remote: row.get(4)?,
        default_branch: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}
