use std::fmt::Write;

use legato_protocol::{ExternalSideEffect, ExternalSideEffectStatus};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, now_ms, sha256_hex, str_to_enum};
use crate::{DbError, DbResult, Store};

/// Never infer a run from the most recently active thread. Desktop operations
/// can happen with several runs in flight, or with no open thread at all.
#[derive(Clone, Copy, Debug)]
pub enum EffectScope<'a> {
    Node {
        run_id: &'a str,
        node_id: &'a str,
        attempt_epoch: i64,
    },
    Workspace(&'a str),
    Standalone,
}

#[derive(Clone, Copy, Debug)]
pub enum ExternalOperation<'a> {
    McpWrite(&'a str),
    GitPush,
    ForgeRead,
    ForgeWrite,
}

impl ExternalOperation<'_> {
    fn description(self) -> (&'static str, String, bool) {
        match self {
            // Server-supplied names are untrusted. Do not put arguments, URLs,
            // remote output or free-form instructions into a resume prompt.
            Self::McpWrite(name) => {
                let safe: String = name
                    .chars()
                    .take(160)
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || "._-".contains(c) {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                ("mcp.write", format!("MCP {safe}"), true)
            }
            Self::GitPush => ("git.push", "git push".into(), true),
            Self::ForgeRead => ("forge.read", "Forge API read".into(), false),
            Self::ForgeWrite => ("forge.write", "Forge API write".into(), true),
        }
    }
}

fn map_effect(row: &Row<'_>) -> rusqlite::Result<ExternalSideEffect> {
    Ok(ExternalSideEffect {
        idempotency_key: row.get("idempotency_key")?,
        run_id: row.get("run_id")?,
        node_id: row.get("node_id")?,
        attempt_epoch: row.get("attempt_epoch")?,
        op: row.get("op")?,
        call_seq: row.get("call_seq")?,
        summary: row.get("summary")?,
        status: str_to_enum(&row.get::<_, String>("status")?)?,
        created_at: row.get("created_at")?,
        finished_at: row.get("finished_at")?,
    })
}

impl Store {
    /// Reserve before dispatch. IMMEDIATE serializes sequence allocation even
    /// across independent WAL connections. A repeated transport request must
    /// never dispatch again, including while the first outcome is uncertain.
    pub fn begin_external_side_effect(
        &self,
        scope: EffectScope<'_>,
        operation: ExternalOperation<'_>,
        request_identity: Option<&str>,
    ) -> DbResult<String> {
        let (op, summary, is_write) = operation.description();
        self.with_write_tx(|conn| {
            let (workspace, thread, run, node, epoch) = match scope {
                EffectScope::Node {
                    run_id,
                    node_id,
                    attempt_epoch,
                } => {
                    let (ws, tid): (String, String) = conn
                        .query_row(
                            "SELECT t.workspace_id, t.id FROM run_nodes n
                         JOIN runs r ON r.id=n.run_id JOIN threads t ON t.id=r.thread_id
                         WHERE n.id=?1 AND n.run_id=?2 AND n.attempt_epoch=?3
                         AND n.status NOT IN ('cancelled','interrupted')
                         AND r.status NOT IN ('cancelled','interrupted')",
                            params![node_id, run_id, attempt_epoch],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?
                        .ok_or_else(|| {
                            DbError::Conflict("stale external operation attempt".into())
                        })?;
                    (
                        Some(ws),
                        Some(tid),
                        Some(run_id),
                        Some(node_id),
                        attempt_epoch,
                    )
                }
                EffectScope::Workspace(id) => (Some(id.to_owned()), None, None, None, 0),
                EffectScope::Standalone => (None, None, None, None, 0),
            };
            let run_id = run.unwrap_or_else(|| workspace.as_deref().unwrap_or("standalone"));
            let node_id = node.unwrap_or("desktop");
            let request_hash = request_identity
                .map(|id| sha256_hex(format!("{run_id}:{node_id}:e{epoch}:{id}").as_bytes()));
            if let Some(hash) = &request_hash
                && let Some(key) = conn
                    .query_row(
                        "SELECT idempotency_key FROM external_side_effects WHERE request_hash=?1",
                        [hash],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
            {
                return Err(DbError::Conflict(format!(
                    "external operation already reserved: {key}"
                )));
            }
            let seq: i64 = conn.query_row(
                "SELECT COALESCE(MAX(call_seq),0)+1 FROM external_side_effects
                 WHERE run_id IS ?1 AND node_id IS ?2 AND attempt_epoch=?3 AND workspace_id IS ?4",
                params![run, node, epoch, workspace],
                |row| row.get(0),
            )?;
            let key = format!("{run_id}:{node_id}:e{epoch}:{op}:{seq}");
            conn.execute(
                "INSERT INTO external_side_effects
                 (idempotency_key,workspace_id,thread_id,run_id,node_id,attempt_epoch,op,call_seq,
                  request_hash,summary,is_write,status,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'pending',?12)",
                params![
                    key,
                    workspace,
                    thread,
                    run,
                    node,
                    epoch,
                    op,
                    seq,
                    request_hash,
                    summary,
                    is_write,
                    now_ms()
                ],
            )?;
            Ok(key)
        })
    }

    /// Record the original attempt's outcome even if a newer epoch has started.
    /// A late result must never rewrite another attempt or a terminal result.
    pub fn finish_external_side_effect(
        &self,
        key: &str,
        status: ExternalSideEffectStatus,
    ) -> DbResult<()> {
        if status == ExternalSideEffectStatus::Pending {
            return Err(DbError::Invalid(
                "expected a final external operation status".into(),
            ));
        }
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE external_side_effects SET status=?2, finished_at=?3
                 WHERE idempotency_key=?1 AND status='pending'",
                params![key, enum_to_str(&status)?, now_ms()],
            )?;
            if changed != 1 {
                return Err(DbError::Conflict(format!(
                    "external operation is not pending: {key}"
                )));
            }
            Ok(())
        })
    }

    pub fn external_side_effect(&self, key: &str) -> DbResult<ExternalSideEffect> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT * FROM external_side_effects WHERE idempotency_key=?1",
                [key],
                map_effect,
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("external operation {key}")))
        })
    }

    pub fn completed_side_effect_summary(&self, run_id: &str) -> DbResult<String> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT * FROM external_side_effects WHERE run_id=?1 AND is_write=1
                 AND status='completed' ORDER BY rowid",
            )?;
            let mut text = String::new();
            for row in stmt.query_map([run_id], map_effect)? {
                let effect = row?;
                if text.is_empty() {
                    text.push_str(
                        "External writes already completed. Do not repeat these operations:\n",
                    );
                }
                let _ = writeln!(text, "- {} [{}]", effect.summary, effect.idempotency_key);
            }
            Ok(text)
        })
    }

    /// Match the rollback boundary, including later turns. Use rowid to break
    /// ties between runs created in one millisecond. Include unbound desktop
    /// writes only in the same workspace, without attributing them to a run.
    pub fn rollback_side_effects(
        &self,
        thread_id: &str,
        target_run_id: &str,
    ) -> DbResult<Vec<ExternalSideEffect>> {
        self.with_read(|conn| {
            let (workspace, cutoff, ordinal): (String,i64,i64) = conn.query_row(
                "SELECT t.workspace_id,r.created_at,r.rowid FROM runs r JOIN threads t ON t.id=r.thread_id
                 WHERE r.id=?1 AND r.thread_id=?2", params![target_run_id, thread_id],
                |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
            ).optional()?.ok_or_else(|| DbError::Invalid("target run does not belong to thread".into()))?;
            let mut stmt = conn.prepare(
                "SELECT e.* FROM external_side_effects e LEFT JOIN runs r ON r.id=e.run_id
                 WHERE e.workspace_id=?1 AND e.is_write=1 AND e.status!='failed'
                   AND ((e.thread_id=?2 AND (r.created_at,r.rowid)>=(?3,?4))
                     OR (e.thread_id IS NULL AND e.created_at>=?3))
                 ORDER BY e.rowid",
            )?;
            Ok(stmt.query_map(params![workspace,thread_id,cutoff,ordinal], map_effect)?
                .collect::<Result<Vec<_>,_>>()?)
        })
    }
}
