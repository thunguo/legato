use legato_protocol::{McpReferenceWarning, WorkflowRecord};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{new_id, now_ms};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

impl Store {
    #[allow(clippy::too_many_arguments)]
    pub fn save_workflow(
        &self,
        id: Option<&str>,
        workspace_id: Option<&str>,
        name: &str,
        description: &str,
        yaml_source: &str,
        schedule_cron: Option<&str>,
        schedule_enabled: bool,
    ) -> DbResult<WorkflowRecord> {
        self.with_write(|conn| {
            let now = now_ms();
            let wf_id = id.map(str::to_owned).unwrap_or_else(|| new_id("wf"));
            conn.execute(
                "INSERT INTO workflow_defs (
                    id, workspace_id, name, description, yaml_source,
                    schedule_cron, schedule_enabled, next_run_at, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                    workspace_id = excluded.workspace_id,
                    name = excluded.name,
                    description = excluded.description,
                    yaml_source = excluded.yaml_source,
                    schedule_cron = excluded.schedule_cron,
                    schedule_enabled = excluded.schedule_enabled,
                    updated_at = excluded.updated_at",
                params![
                    wf_id,
                    workspace_id,
                    name,
                    description,
                    yaml_source,
                    schedule_cron,
                    i64::from(schedule_enabled),
                    now,
                ],
            )?;
            let record = conn.query_row(
                "SELECT id, workspace_id, name, description, yaml_source,
                        schedule_cron, schedule_enabled, next_run_at, created_at, updated_at
                 FROM workflow_defs WHERE id = ?1",
                params![wf_id],
                map_workflow,
            )?;
            Ok(record)
        })
    }

    pub fn list_workflows(&self) -> DbResult<Vec<WorkflowRecord>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, workspace_id, name, description, yaml_source,
                        schedule_cron, schedule_enabled, next_run_at, created_at, updated_at
                 FROM workflow_defs ORDER BY updated_at DESC",
            )?;
            let rows = stmt
                .query_map([], map_workflow)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn get_workflow(&self, workflow_id: &str) -> DbResult<WorkflowRecord> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, workspace_id, name, description, yaml_source,
                        schedule_cron, schedule_enabled, next_run_at, created_at, updated_at
                 FROM workflow_defs WHERE id = ?1",
                params![workflow_id],
                map_workflow,
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("workflow {workflow_id}")))
        })
    }

    pub fn delete_workflow(&self, workflow_id: &str) -> DbResult<bool> {
        self.with_write(|conn| {
            let deleted = conn.execute(
                "DELETE FROM workflow_defs WHERE id = ?1",
                params![workflow_id],
            )?;
            Ok(deleted > 0)
        })
    }

    pub fn update_workflow_next_run(
        &self,
        workflow_id: &str,
        next_run_at: Option<i64>,
    ) -> DbResult<()> {
        self.with_write(|conn| {
            conn.execute(
                "UPDATE workflow_defs SET next_run_at = ?1, updated_at = ?2 WHERE id = ?3",
                params![next_run_at, now_ms(), workflow_id],
            )?;
            Ok(())
        })
    }

    /// Scan all saved workflows to detect references to an MCP server slug, name, or id
    /// before uninstalling so the user receives an explicit warning.
    pub fn find_workflows_referencing_mcp(
        &self,
        server_id: &str,
        server_slug: &str,
        server_name: &str,
    ) -> DbResult<Vec<McpReferenceWarning>> {
        let workflows = self.list_workflows()?;
        let mut needles: Vec<String> = Vec::new();
        for raw in [server_id, server_slug, server_name] {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !needles.iter().any(|n| n.eq_ignore_ascii_case(trimmed)) {
                needles.push(trimmed.to_owned());
            }
        }
        let slug_prefix = format!("{server_slug}__");
        let at_ref = format!("@{server_slug}");
        let mut warnings = Vec::new();
        for wf in workflows {
            let lower = wf.yaml_source.to_ascii_lowercase();
            let mut matched: Option<String> = None;
            if lower.contains(&slug_prefix.to_ascii_lowercase()) {
                matched = Some(slug_prefix.clone());
            } else if lower.contains(&at_ref.to_ascii_lowercase()) {
                matched = Some(at_ref.clone());
            } else {
                for needle in &needles {
                    let nl = needle.to_ascii_lowercase();
                    if nl.len() >= 2 && lower.contains(&nl) {
                        matched = Some(needle.clone());
                        break;
                    }
                }
            }
            if let Some(matched_text) = matched {
                warnings.push(McpReferenceWarning {
                    workflow_id: wf.id,
                    workflow_name: wf.name,
                    matched_text,
                });
            }
        }
        Ok(warnings)
    }

    /// Find persisted workflows referencing a Skill by `$slug`, `skill:slug`, slug, or name.
    pub fn find_workflows_referencing_skill(
        &self,
        slug: &str,
        name: &str,
    ) -> DbResult<Vec<legato_protocol::SkillReferenceWarning>> {
        let workflows = self.list_workflows()?;
        let mut warnings = Vec::new();
        let needles = [
            format!("${slug}"),
            format!("skill:{slug}"),
            format!("skill_read(\"{slug}\")"),
            slug.to_owned(),
            name.to_owned(),
        ];
        for wf in workflows {
            let hay = format!("{}\n{}", wf.description, wf.yaml_source);
            let lower = hay.to_ascii_lowercase();
            let mut matched = None;
            for needle in &needles {
                let nl = needle.to_ascii_lowercase();
                if nl.len() >= 2 && lower.contains(&nl) {
                    matched = Some(needle.clone());
                    break;
                }
            }
            if let Some(matched_text) = matched {
                warnings.push(legato_protocol::SkillReferenceWarning {
                    workflow_id: wf.id,
                    workflow_name: wf.name,
                    matched_text,
                });
            }
        }
        Ok(warnings)
    }
}

fn map_workflow(row: &Row<'_>) -> rusqlite::Result<WorkflowRecord> {
    let enabled: i64 = row.get(6)?;
    Ok(WorkflowRecord {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        yaml_source: row.get(4)?,
        schedule_cron: row.get(5)?,
        schedule_enabled: enabled != 0,
        next_run_at: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}
