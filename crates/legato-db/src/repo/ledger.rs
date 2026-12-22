use legato_protocol::{
    LedgerAnchor, LedgerConstraint, LedgerDecision, RunShape, ThreadLedger, WorkspaceFingerprint,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

mod lifecycle;
#[cfg(test)]
mod stage4_ledger_tests;
pub(super) use lifecycle::{sync_goal_ledger, sync_run_ledger};

use crate::codec::{enum_to_str, now_ms, str_to_enum};
use crate::error::DbResult;
use crate::pool::Store;

impl Store {
    /// Insert a new versioned `ThreadLedger` revision (returns the persisted ledger with exact rev).
    pub fn insert_thread_ledger(&self, ledger: &ThreadLedger) -> DbResult<ThreadLedger> {
        self.with_write_tx(|conn| Self::insert_ledger(conn, ledger))
    }

    fn insert_ledger(conn: &Connection, ledger: &ThreadLedger) -> DbResult<ThreadLedger> {
        let criteria_json = serde_json::to_string(&ledger.acceptance_criteria)?;
        let decisions_json = serde_json::to_string(&ledger.decisions)?;
        let constraints_json = serde_json::to_string(&ledger.constraints)?;
        let anchors_json = serde_json::to_string(&ledger.verified_anchors)?;
        let changes_json = serde_json::to_string(&ledger.changes_digest)?;
        let questions_json = serde_json::to_string(&ledger.open_questions)?;
        let fp_json = ledger
            .workspace_fingerprint
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let shape_str = ledger.source_shape.map(|s| enum_to_str(&s)).transpose()?;
        let created_at = if ledger.created_at > 0 {
            ledger.created_at
        } else {
            now_ms()
        };

        let next_rev: i64 = if ledger.rev > 0 {
            ledger.rev
        } else {
            let max_rev: i64 = conn.query_row(
                "SELECT COALESCE(MAX(rev), 0) FROM thread_ledgers WHERE thread_id = ?1",
                params![ledger.thread_id],
                |row| row.get(0),
            )?;
            max_rev + 1
        };
        conn.execute(
                "INSERT OR REPLACE INTO thread_ledgers (
                    thread_id, rev, parent_rev, source_run_id, source_shape,
                    goal_md, decisions_json, constraints_json, verified_anchors_json,
                    changes_digest_json, open_questions_json, workspace_fingerprint_json, created_at,
                        acceptance_criteria_json, blocked_reason
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    ledger.thread_id,
                    next_rev,
                    ledger.parent_rev,
                    ledger.source_run_id,
                    shape_str,
                    ledger.goal_md,
                    decisions_json,
                    constraints_json,
                    anchors_json,
                    changes_json,
                    questions_json,
                    fp_json,
                    created_at,
                    criteria_json,
                    ledger.blocked_reason,
                ],
            )?;
        let mut saved = ledger.clone();
        saved.rev = next_rev;
        saved.created_at = created_at;
        Ok(saved)
    }

    pub fn get_latest_thread_ledger(&self, thread_id: &str) -> DbResult<Option<ThreadLedger>> {
        self.with_read(|conn| Self::latest_ledger(conn, thread_id))
    }

    pub(super) fn latest_ledger(
        conn: &Connection,
        thread_id: &str,
    ) -> DbResult<Option<ThreadLedger>> {
        conn.query_row(
                "SELECT thread_id, rev, parent_rev, source_run_id, source_shape,
                        goal_md, decisions_json, constraints_json, verified_anchors_json,
                        changes_digest_json, open_questions_json, workspace_fingerprint_json, created_at,
                        acceptance_criteria_json, blocked_reason
                 FROM thread_ledgers
                 WHERE thread_id = ?1
                 ORDER BY rev DESC
                 LIMIT 1",
                params![thread_id],
                map_thread_ledger,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_thread_ledger_at_rev(
        &self,
        thread_id: &str,
        rev: i64,
    ) -> DbResult<Option<ThreadLedger>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT thread_id, rev, parent_rev, source_run_id, source_shape,
                        goal_md, decisions_json, constraints_json, verified_anchors_json,
                        changes_digest_json, open_questions_json, workspace_fingerprint_json, created_at,
                        acceptance_criteria_json, blocked_reason
                 FROM thread_ledgers
                 WHERE thread_id = ?1 AND rev = ?2",
                params![thread_id, rev],
                map_thread_ledger,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn list_thread_ledgers(&self, thread_id: &str) -> DbResult<Vec<ThreadLedger>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT thread_id, rev, parent_rev, source_run_id, source_shape,
                        goal_md, decisions_json, constraints_json, verified_anchors_json,
                        changes_digest_json, open_questions_json, workspace_fingerprint_json, created_at,
                        acceptance_criteria_json, blocked_reason
                 FROM thread_ledgers
                 WHERE thread_id = ?1
                 ORDER BY rev ASC",
            )?;
            let rows = stmt
                .query_map(params![thread_id], map_thread_ledger)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Find the latest ledger rev at or before a given `source_run_id` (used for 3-state rollback G9).
    pub fn find_thread_ledger_rev_before_run(
        &self,
        thread_id: &str,
        run_id: &str,
    ) -> DbResult<Option<i64>> {
        self.with_read(|conn| {
            let run_created: Option<i64> = conn
                .query_row(
                    "SELECT created_at FROM runs WHERE id = ?1",
                    params![run_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(ts) = run_created else {
                return Ok(None);
            };
            // Prefer the parent_rev of the ledger created by this run, or the latest rev strictly before it.
            let rev: Option<i64> = conn
                .query_row(
                    "SELECT rev FROM thread_ledgers
                     WHERE thread_id = ?1
                       AND (source_run_id IS NULL OR source_run_id != ?2)
                       AND created_at <= ?3
                     ORDER BY rev DESC
                     LIMIT 1",
                    params![thread_id, run_id, ts],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(rev)
        })
    }

    /// Truncate ledger revisions strictly newer than `keep_rev` (time-travel rollback).
    pub fn truncate_thread_ledgers_after_rev(
        &self,
        thread_id: &str,
        keep_rev: i64,
    ) -> DbResult<usize> {
        self.with_write(|conn| {
            let removed = conn.execute(
                "DELETE FROM thread_ledgers WHERE thread_id = ?1 AND rev > ?2",
                params![thread_id, keep_rev],
            )?;
            Ok(removed)
        })
    }
}

fn map_thread_ledger(row: &Row<'_>) -> rusqlite::Result<ThreadLedger> {
    let shape_opt: Option<String> = row.get(4)?;
    let source_shape: Option<RunShape> = match shape_opt {
        Some(s) if !s.is_empty() => Some(str_to_enum(&s)?),
        _ => None,
    };
    let decisions_json: String = row.get(6)?;
    let constraints_json: String = row.get(7)?;
    let anchors_json: String = row.get(8)?;
    let changes_json: String = row.get(9)?;
    let questions_json: String = row.get(10)?;
    let fp_json: Option<String> = row.get(11)?;

    let decisions: Vec<LedgerDecision> = serde_json::from_str(&decisions_json).unwrap_or_default();
    let constraints: Vec<LedgerConstraint> =
        serde_json::from_str(&constraints_json).unwrap_or_default();
    let verified_anchors: Vec<LedgerAnchor> =
        serde_json::from_str(&anchors_json).unwrap_or_default();
    let changes_digest: Vec<String> = serde_json::from_str(&changes_json).unwrap_or_default();
    let open_questions: Vec<String> = serde_json::from_str(&questions_json).unwrap_or_default();
    let workspace_fingerprint: Option<WorkspaceFingerprint> = fp_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok());

    Ok(ThreadLedger {
        thread_id: row.get(0)?,
        rev: row.get(1)?,
        parent_rev: row.get(2)?,
        source_run_id: row.get(3)?,
        source_shape,
        goal_md: row.get(5)?,
        acceptance_criteria: serde_json::from_str(&row.get::<_, String>(13)?).unwrap_or_default(),
        blocked_reason: row.get(14)?,
        decisions,
        constraints,
        verified_anchors,
        changes_digest,
        open_questions,
        workspace_fingerprint,
        created_at: row.get(12)?,
    })
}
