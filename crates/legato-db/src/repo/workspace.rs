use legato_protocol::{
    IsolationMode, NativePermissionSelection, PermissionContextKind, Project, Workspace,
    WorkspaceHarnessPermission, WorkspaceMode,
};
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

    pub fn merge_verify_override(&self, workspace_id: &str) -> DbResult<Option<bool>> {
        self.with_read(|conn| {
            Ok(conn.query_row(
                "SELECT merge_verify_enabled FROM workspaces WHERE id = ?1",
                [workspace_id],
                |row| row.get(0),
            )?)
        })
    }

    pub fn set_merge_verify_override(&self, workspace_id: &str, enabled: bool) -> DbResult<()> {
        self.with_write(|conn| {
            if conn.execute(
                "UPDATE workspaces SET merge_verify_enabled = ?2, updated_at = ?3 WHERE id = ?1",
                params![workspace_id, enabled, now_ms()],
            )? == 0 {
                return Err(DbError::NotFound(format!("workspace {workspace_id}")));
            }
            Ok(())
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
    // Per-Workspace × Context × Harness Native Permission Defaults
    // -----------------------------------------------------------------------

    pub fn list_workspace_harness_permissions(
        &self,
        workspace_id: &str,
        context_kind: Option<PermissionContextKind>,
    ) -> DbResult<Vec<WorkspaceHarnessPermission>> {
        self.with_read(|conn| {
            let mut results = Vec::new();
            if let Some(ctx) = context_kind {
                let ctx_str = enum_to_str(&ctx)?;
                let mut stmt = conn.prepare(
                    "SELECT workspace_id, context_kind, agent_id, selection_json, smart_risk_assist, updated_at
                     FROM workspace_harness_permissions
                     WHERE workspace_id = ?1 AND context_kind = ?2
                     ORDER BY agent_id ASC",
                )?;
                for row in stmt.query_map(params![workspace_id, ctx_str], map_ws_harness_perm)? {
                    results.push(row?);
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT workspace_id, context_kind, agent_id, selection_json, smart_risk_assist, updated_at
                     FROM workspace_harness_permissions
                     WHERE workspace_id = ?1
                     ORDER BY context_kind ASC, agent_id ASC",
                )?;
                for row in stmt.query_map(params![workspace_id], map_ws_harness_perm)? {
                    results.push(row?);
                }
            }
            Ok(results)
        })
    }

    pub fn get_workspace_harness_permission(
        &self,
        workspace_id: &str,
        context_kind: PermissionContextKind,
        agent_id: &str,
    ) -> DbResult<Option<WorkspaceHarnessPermission>> {
        self.with_read(|conn| {
            let ctx_str = enum_to_str(&context_kind)?;
            conn.query_row(
                "SELECT workspace_id, context_kind, agent_id, selection_json, smart_risk_assist, updated_at
                 FROM workspace_harness_permissions
                 WHERE workspace_id = ?1 AND context_kind = ?2 AND agent_id = ?3",
                params![workspace_id, ctx_str, agent_id],
                map_ws_harness_perm,
            )
            .optional()
            .map_err(DbError::from)
        })
    }

    pub fn upsert_workspace_harness_permission(
        &self,
        workspace_id: &str,
        context_kind: PermissionContextKind,
        agent_id: &str,
        selection: &NativePermissionSelection,
        smart_risk_assist: bool,
    ) -> DbResult<WorkspaceHarnessPermission> {
        self.with_write(|conn| {
            let now = now_ms();
            let ctx_str = enum_to_str(&context_kind)?;
            let sel_json = serde_json::to_string(selection)?;
            conn.execute(
                "INSERT INTO workspace_harness_permissions (
                     workspace_id, context_kind, agent_id, selection_json, smart_risk_assist, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(workspace_id, context_kind, agent_id) DO UPDATE SET
                     selection_json = excluded.selection_json,
                     smart_risk_assist = excluded.smart_risk_assist,
                     updated_at = excluded.updated_at",
                params![
                    workspace_id,
                    ctx_str,
                    agent_id,
                    sel_json,
                    i64::from(smart_risk_assist),
                    now,
                ],
            )?;
            Ok(WorkspaceHarnessPermission {
                workspace_id: workspace_id.to_owned(),
                context_kind,
                agent_id: agent_id.to_owned(),
                selection: selection.clone(),
                smart_risk_assist,
                updated_at: now,
            })
        })
    }

    // -----------------------------------------------------------------------
    // Threads & Messages (+ FTS5 Search)
    // -----------------------------------------------------------------------
}

fn map_ws_harness_perm(row: &Row<'_>) -> rusqlite::Result<WorkspaceHarnessPermission> {
    let ctx_raw: String = row.get(1)?;
    let sel_raw: String = row.get(3)?;
    let smart_raw: i64 = row.get(4)?;
    let selection: NativePermissionSelection = serde_json::from_str(&sel_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            3,
            rusqlite::types::Type::Text,
            Box::new(e),
        )
    })?;
    Ok(WorkspaceHarnessPermission {
        workspace_id: row.get(0)?,
        context_kind: str_to_enum(&ctx_raw)?,
        agent_id: row.get(2)?,
        selection,
        smart_risk_assist: smart_raw != 0,
        updated_at: row.get(5)?,
    })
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
