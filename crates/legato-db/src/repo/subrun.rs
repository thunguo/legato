use legato_protocol::{
    PermissionMode, PermissionRiskTier, PlanInlineComment, SubRunDelegateMode,
    SubRunDelegateRecord, SubRunDelegateStatus,
};
use rusqlite::{OptionalExtension, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::DbResult;
use crate::pool::Store;

/// Persisted immutable workflow definition snapshot bound to a DAG run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowFrozenDefRecord {
    pub run_id: String,
    pub yaml_source: String,
    pub frozen_fingerprint: String,
    pub rework_count: u32,
    pub borrowed_for_chat: bool,
    pub paused_node_key: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Store {
    pub fn upsert_sub_run(&self, record: &SubRunDelegateRecord) -> DbResult<()> {
        let mode_str = enum_to_str(&record.mode)?;
        let perm_str = enum_to_str(&record.permission_ceiling)?;
        let tier_str = record.risk_tier.as_ref().map(enum_to_str).transpose()?;
        let status_str = enum_to_str(&record.status)?;
        self.with_write_tx(|conn| {
            conn.execute(
                "INSERT INTO sub_runs (
                    id, parent_run_id, thread_id, agent_id, model, mode, prompt,
                    depth, permission_ceiling, risk_tier, status, output_preview, error,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT(id) DO UPDATE SET
                    status = excluded.status,
                    output_preview = excluded.output_preview,
                    error = excluded.error,
                    updated_at = excluded.updated_at",
                params![
                    record.id,
                    record.parent_run_id,
                    record.thread_id,
                    record.agent_id,
                    record.model,
                    mode_str,
                    record.prompt,
                    i64::from(record.depth),
                    perm_str,
                    tier_str,
                    status_str,
                    record.output_preview,
                    record.error,
                    record.created_at,
                    record.updated_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn get_sub_run(&self, id: &str) -> DbResult<Option<SubRunDelegateRecord>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, parent_run_id, thread_id, agent_id, model, mode, prompt,
                        depth, permission_ceiling, risk_tier, status, output_preview, error,
                        created_at, updated_at
                 FROM sub_runs WHERE id = ?1",
                params![id],
                row_to_sub_run,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn list_sub_runs(
        &self,
        parent_run_id: Option<&str>,
        thread_id: Option<&str>,
    ) -> DbResult<Vec<SubRunDelegateRecord>> {
        self.with_read(|conn| {
            let mut out = Vec::new();
            if let Some(pid) = parent_run_id {
                let mut stmt = conn.prepare(
                    "SELECT id, parent_run_id, thread_id, agent_id, model, mode, prompt,
                            depth, permission_ceiling, risk_tier, status, output_preview, error,
                            created_at, updated_at
                     FROM sub_runs WHERE parent_run_id = ?1 ORDER BY created_at ASC",
                )?;
                for row in stmt.query_map(params![pid], row_to_sub_run)? {
                    out.push(row?);
                }
            } else if let Some(tid) = thread_id {
                let mut stmt = conn.prepare(
                    "SELECT id, parent_run_id, thread_id, agent_id, model, mode, prompt,
                            depth, permission_ceiling, risk_tier, status, output_preview, error,
                            created_at, updated_at
                     FROM sub_runs WHERE thread_id = ?1 ORDER BY updated_at DESC LIMIT 50",
                )?;
                for row in stmt.query_map(params![tid], row_to_sub_run)? {
                    out.push(row?);
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT id, parent_run_id, thread_id, agent_id, model, mode, prompt,
                            depth, permission_ceiling, risk_tier, status, output_preview, error,
                            created_at, updated_at
                     FROM sub_runs ORDER BY updated_at DESC LIMIT 50",
                )?;
                for row in stmt.query_map([], row_to_sub_run)? {
                    out.push(row?);
                }
            }
            Ok(out)
        })
    }

    pub fn add_plan_comment(
        &self,
        run_id: &str,
        node_id: &str,
        line: u32,
        quote: &str,
        comment: &str,
    ) -> DbResult<PlanInlineComment> {
        let id = new_id("pcmt");
        let now = now_ms();
        self.with_write_tx(|conn| {
            conn.execute(
                "INSERT INTO plan_comments (id, run_id, node_id, line, quote, comment, resolved, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
                params![id, run_id, node_id, i64::from(line), quote, comment, now],
            )?;
            Ok(PlanInlineComment {
                id,
                run_id: run_id.to_owned(),
                node_id: node_id.to_owned(),
                line,
                quote: quote.to_owned(),
                comment: comment.to_owned(),
                resolved: false,
                created_at: now,
            })
        })
    }

    pub fn list_plan_comments(
        &self,
        run_id: &str,
        node_id: Option<&str>,
    ) -> DbResult<Vec<PlanInlineComment>> {
        self.with_read(|conn| {
            let mut out = Vec::new();
            if let Some(nid) = node_id {
                let mut stmt = conn.prepare(
                    "SELECT id, run_id, node_id, line, quote, comment, resolved, created_at
                     FROM plan_comments WHERE run_id = ?1 AND node_id = ?2 ORDER BY line ASC, created_at ASC",
                )?;
                for row in stmt.query_map(params![run_id, nid], row_to_plan_comment)? {
                    out.push(row?);
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT id, run_id, node_id, line, quote, comment, resolved, created_at
                     FROM plan_comments WHERE run_id = ?1 ORDER BY line ASC, created_at ASC",
                )?;
                for row in stmt.query_map(params![run_id], row_to_plan_comment)? {
                    out.push(row?);
                }
            }
            Ok(out)
        })
    }

    pub fn save_workflow_frozen_def(
        &self,
        run_id: &str,
        yaml_source: &str,
        frozen_fingerprint: &str,
    ) -> DbResult<()> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            conn.execute(
                "INSERT INTO workflow_frozen_defs (
                    run_id, yaml_source, frozen_fingerprint, rework_count,
                    borrowed_for_chat, paused_node_key, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, 0, 0, NULL, ?4, ?4)
                 ON CONFLICT(run_id) DO UPDATE SET
                    yaml_source = excluded.yaml_source,
                    frozen_fingerprint = excluded.frozen_fingerprint,
                    updated_at = excluded.updated_at",
                params![run_id, yaml_source, frozen_fingerprint, now],
            )?;
            Ok(())
        })
    }

    pub fn get_workflow_frozen_def(
        &self,
        run_id: &str,
    ) -> DbResult<Option<WorkflowFrozenDefRecord>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT run_id, yaml_source, frozen_fingerprint, rework_count,
                        borrowed_for_chat, paused_node_key, created_at, updated_at
                 FROM workflow_frozen_defs WHERE run_id = ?1",
                params![run_id],
                |row| {
                    Ok(WorkflowFrozenDefRecord {
                        run_id: row.get(0)?,
                        yaml_source: row.get(1)?,
                        frozen_fingerprint: row.get(2)?,
                        rework_count: row.get::<_, i64>(3)?.max(0) as u32,
                        borrowed_for_chat: row.get::<_, i64>(4)? != 0,
                        paused_node_key: row.get(5)?,
                        created_at: row.get(6)?,
                        updated_at: row.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn increment_workflow_rework(&self, run_id: &str) -> DbResult<u32> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            conn.execute(
                "UPDATE workflow_frozen_defs
                 SET rework_count = rework_count + 1, updated_at = ?1
                 WHERE run_id = ?2",
                params![now, run_id],
            )?;
            let count: i64 = conn
                .query_row(
                    "SELECT rework_count FROM workflow_frozen_defs WHERE run_id = ?1",
                    params![run_id],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(0);
            Ok(count.max(0) as u32)
        })
    }

    pub fn set_workflow_borrowed_for_chat(
        &self,
        run_id: &str,
        borrowed: bool,
        paused_node_key: Option<&str>,
    ) -> DbResult<()> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            conn.execute(
                "UPDATE workflow_frozen_defs
                 SET borrowed_for_chat = ?1, paused_node_key = ?2, updated_at = ?3
                 WHERE run_id = ?4",
                params![i64::from(borrowed), paused_node_key, now, run_id],
            )?;
            Ok(())
        })
    }

    pub fn get_workflow_last_fingerprint(&self, workflow_id: &str) -> DbResult<(Option<String>, bool)> {
        self.with_read(|conn| {
            let row = conn
                .query_row(
                    "SELECT last_fingerprint, skip_if_unchanged FROM workflow_defs WHERE id = ?1",
                    params![workflow_id],
                    |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)? != 0)),
                )
                .optional()?;
            Ok(row.unwrap_or((None, true)))
        })
    }

    pub fn set_workflow_last_fingerprint(
        &self,
        workflow_id: &str,
        fingerprint: &str,
    ) -> DbResult<()> {
        self.with_write_tx(|conn| {
            conn.execute(
                "UPDATE workflow_defs SET last_fingerprint = ?1 WHERE id = ?2",
                params![fingerprint, workflow_id],
            )?;
            Ok(())
        })
    }
}

fn row_to_sub_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<SubRunDelegateRecord> {
    let tier_raw: Option<String> = row.get(9)?;
    let risk_tier = match tier_raw {
        Some(s) if !s.is_empty() => Some(str_to_enum::<PermissionRiskTier>(&s)?),
        _ => None,
    };
    Ok(SubRunDelegateRecord {
        id: row.get(0)?,
        parent_run_id: row.get(1)?,
        thread_id: row.get(2)?,
        agent_id: row.get(3)?,
        model: row.get(4)?,
        mode: str_to_enum::<SubRunDelegateMode>(&row.get::<_, String>(5)?)?,
        prompt: row.get(6)?,
        depth: row.get::<_, i64>(7)?.clamp(0, 255) as u8,
        permission_ceiling: str_to_enum::<PermissionMode>(&row.get::<_, String>(8)?)?,
        risk_tier,
        status: str_to_enum::<SubRunDelegateStatus>(&row.get::<_, String>(10)?)?,
        output_preview: row.get(11)?,
        error: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
    })
}

fn row_to_plan_comment(row: &rusqlite::Row<'_>) -> rusqlite::Result<PlanInlineComment> {
    Ok(PlanInlineComment {
        id: row.get(0)?,
        run_id: row.get(1)?,
        node_id: row.get(2)?,
        line: row.get::<_, i64>(3)?.max(1) as u32,
        quote: row.get(4)?,
        comment: row.get(5)?,
        resolved: row.get::<_, i64>(6)? != 0,
        created_at: row.get(7)?,
    })
}
