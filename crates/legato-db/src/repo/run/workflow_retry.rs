use legato_protocol::RunNode;
use rusqlite::{Connection, OptionalExtension, params};

use super::{NODE_SELECT_COLS, map_run_node};
use crate::codec::now_ms;
use crate::{DbError, DbResult, Store};

// Called under BEGIN IMMEDIATE. A gate may have advanced run_epoch legitimately,
// so fence the individual node epochs and verify the running workflow snapshot.
fn check_workflow(conn: &Connection, run_id: &str, fingerprint: Option<&str>) -> DbResult<()> {
    let active: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs r
         LEFT JOIN workflow_frozen_defs f ON f.run_id = r.id
         WHERE r.id = ?1 AND r.shape = 'dag' AND r.status = 'running'
           AND COALESCE(f.borrowed_for_chat, 0) = 0
           AND (?2 IS NULL OR f.frozen_fingerprint = ?2))",
        params![run_id, fingerprint],
        |row| row.get(0),
    )?;
    if !active {
        return Err(DbError::Conflict(format!(
            "workflow {run_id} is no longer active or its definition changed"
        )));
    }
    Ok(())
}

impl Store {
    /// Claim a whole ready layer before spawning any worker. RETURNING hydrates
    /// persisted retry counters and feedback even on the first layer after resume.
    pub fn begin_workflow_attempts_cas(
        &self,
        run_id: &str,
        fingerprint: Option<&str>,
        ready: &[RunNode],
    ) -> DbResult<Vec<RunNode>> {
        self.with_write_tx(|conn| {
            check_workflow(conn, run_id, fingerprint)?;
            let sql = format!(
                "UPDATE run_nodes SET status = 'running', attempt_count = attempt_count + 1,
                     started_at = ?1, finished_at = NULL
                 WHERE id = ?2 AND run_id = ?3 AND attempt_epoch = ?4
                   AND attempt_count = ?5 AND status = 'pending'
                 RETURNING {NODE_SELECT_COLS}"
            );
            let mut stmt = conn.prepare(&sql)?;
            let now = now_ms();
            ready
                .iter()
                .map(|node| {
                    stmt.query_row(
                        params![now, node.id, run_id, node.attempt_epoch, node.attempt_count],
                        map_run_node,
                    )
                    .optional()?
                    .ok_or_else(|| {
                        DbError::Conflict(format!("stale workflow attempt for {}", node.id))
                    })
                })
                .collect()
        })
    }

    /// Debit the failed command and reopen both nodes as a single checkpoint.
    /// Any stale row aborts the transaction, including a stale second update.
    pub fn retry_workflow_nodes_cas(
        &self,
        failed: &RunNode,
        target: &RunNode,
        max_retries: u32,
        feedback: &str,
        fingerprint: Option<&str>,
    ) -> DbResult<[RunNode; 2]> {
        if failed.id == target.id || failed.run_id != target.run_id {
            return Err(DbError::Invalid("invalid workflow retry target".into()));
        }
        self.with_write_tx(|conn| {
            check_workflow(conn, &failed.run_id, fingerprint)?;
            let reset = "status = 'pending', attempt_epoch = attempt_epoch + 1,
                         started_at = NULL, finished_at = NULL, error_code = NULL, exit_code = NULL";
            let debit_sql = format!(
                "UPDATE run_nodes SET {reset}, retry_count = retry_count + 1
                 WHERE id = ?1 AND run_id = ?2 AND attempt_epoch = ?3 AND attempt_count = ?4
                   AND kind = 'command' AND status = 'failed'
                   AND retry_count = ?5 AND retry_count < ?6
                 RETURNING {NODE_SELECT_COLS}"
            );
            let command = conn
                .query_row(
                    &debit_sql,
                    params![
                        failed.id,
                        failed.run_id,
                        failed.attempt_epoch,
                        failed.attempt_count,
                        failed.retry_count,
                        max_retries.min(5)
                    ],
                    map_run_node,
                )
                .optional()?
                .ok_or_else(|| {
                    DbError::Conflict(format!("stale or exhausted workflow retry for {}", failed.id))
                })?;
            // Parallel checks can share a repair target already reopened by a sibling.
            let repair_sql = format!(
                "UPDATE run_nodes SET {reset}, last_retry_feedback = ?1
                 WHERE id = ?2 AND run_id = ?3 AND attempt_epoch = ?4 AND attempt_count = ?5
                   AND status IN ('succeeded', 'pending')
                 RETURNING {NODE_SELECT_COLS}"
            );
            let repair = conn
                .query_row(
                    &repair_sql,
                    params![
                        feedback,
                        target.id,
                        failed.run_id,
                        target.attempt_epoch,
                        target.attempt_count
                    ],
                    map_run_node,
                )
                .optional()?
                .ok_or_else(|| {
                    DbError::Conflict(format!("stale workflow repair target {}", target.id))
                })?;
            Ok([repair, command])
        })
    }
}
