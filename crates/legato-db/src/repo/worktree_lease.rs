use legato_protocol::{VerificationStatus, WorktreeLeaseRecord, WorktreeLeaseStatus};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;
use crate::types::CasOutcome;

const LEASE_SELECT_COLS: &str = "id, thread_id, run_id, node_id, repo_root, worktree_path,
    base_ref, base_snapshot_id, status, lease_epoch, verify_status,
    verify_command, verify_log, strategy_summary, created_at, updated_at";

impl Store {
    #[allow(clippy::too_many_arguments)]
    pub fn create_worktree_lease(
        &self,
        thread_id: &str,
        run_id: &str,
        node_id: Option<&str>,
        repo_root: &str,
        worktree_path: &str,
        base_ref: Option<&str>,
        base_snapshot_id: Option<&str>,
    ) -> DbResult<WorktreeLeaseRecord> {
        let now = now_ms();
        let rec = WorktreeLeaseRecord {
            id: new_id("wt"),
            thread_id: thread_id.to_owned(),
            run_id: run_id.to_owned(),
            node_id: node_id.map(str::to_owned),
            repo_root: repo_root.to_owned(),
            worktree_path: worktree_path.to_owned(),
            base_ref: base_ref.map(str::to_owned),
            base_snapshot_id: base_snapshot_id.map(str::to_owned),
            status: WorktreeLeaseStatus::Running,
            lease_epoch: 1,
            verify_status: VerificationStatus::Pending,
            verify_command: None,
            verify_log: None,
            strategy_summary: None,
            created_at: now,
            updated_at: now,
        };
        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO worktree_leases (
                    id, thread_id, run_id, node_id, repo_root, worktree_path,
                    base_ref, base_snapshot_id, status, lease_epoch, verify_status,
                    verify_command, verify_log, strategy_summary, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, NULL, NULL, NULL, ?11, ?11)",
                params![
                    rec.id,
                    rec.thread_id,
                    rec.run_id,
                    rec.node_id,
                    rec.repo_root,
                    rec.worktree_path,
                    rec.base_ref,
                    rec.base_snapshot_id,
                    enum_to_str(&rec.status)?,
                    enum_to_str(&rec.verify_status)?,
                    rec.created_at,
                ],
            )?;
            Ok(rec)
        })
    }

    pub fn get_worktree_lease(&self, lease_id: &str) -> DbResult<WorktreeLeaseRecord> {
        self.with_read(|conn| {
            let sql = format!("SELECT {LEASE_SELECT_COLS} FROM worktree_leases WHERE id = ?1");
            conn.query_row(&sql, params![lease_id], map_worktree_lease)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("worktree_lease {lease_id}")))
        })
    }

    pub fn list_worktree_leases_for_thread(
        &self,
        thread_id: &str,
    ) -> DbResult<Vec<WorktreeLeaseRecord>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {LEASE_SELECT_COLS} FROM worktree_leases WHERE thread_id = ?1 ORDER BY updated_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![thread_id], map_worktree_lease)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_worktree_leases_for_run(
        &self,
        run_id: &str,
    ) -> DbResult<Vec<WorktreeLeaseRecord>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {LEASE_SELECT_COLS} FROM worktree_leases WHERE run_id = ?1 ORDER BY created_at ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![run_id], map_worktree_lease)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_all_worktree_leases(&self) -> DbResult<Vec<WorktreeLeaseRecord>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {LEASE_SELECT_COLS} FROM worktree_leases ORDER BY updated_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map([], map_worktree_lease)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn update_worktree_lease_status(
        &self,
        lease_id: &str,
        status: WorktreeLeaseStatus,
    ) -> DbResult<WorktreeLeaseRecord> {
        let now = now_ms();
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE worktree_leases
                 SET status = ?1, lease_epoch = lease_epoch + 1, updated_at = ?2
                 WHERE id = ?3",
                params![enum_to_str(&status)?, now, lease_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("worktree_lease {lease_id}")));
            }
            Ok(())
        })?;
        self.get_worktree_lease(lease_id)
    }

    /// Atomic CAS #5a: transition a worktree lease status ONLY when `lease_epoch` matches (if
    /// specified) and current status is in `allowed_from`. Protects `ParkedInDiscuss`/`Fusing`
    /// from premature cleanup and enforces single-winner adoption per Compare run.
    pub fn transition_worktree_lease_cas(
        &self,
        lease_id: &str,
        expected_epoch: Option<i64>,
        allowed_from: &[WorktreeLeaseStatus],
        next_status: WorktreeLeaseStatus,
    ) -> DbResult<CasOutcome<WorktreeLeaseRecord>> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            let select_sql =
                format!("SELECT {LEASE_SELECT_COLS} FROM worktree_leases WHERE id = ?1");
            let current = conn
                .query_row(&select_sql, params![lease_id], map_worktree_lease)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("worktree_lease {lease_id}")))?;

            if let Some(exp) = expected_epoch
                && current.lease_epoch != exp
            {
                return Ok(CasOutcome::Stale {
                    current_epoch: current.lease_epoch,
                    current_status: enum_to_str(&current.status)?,
                });
            }
            if !allowed_from.contains(&current.status) {
                return Ok(CasOutcome::Stale {
                    current_epoch: current.lease_epoch,
                    current_status: enum_to_str(&current.status)?,
                });
            }
            // Enforce SingleWinnerApplied: never adopt a second lease in the same run.
            if next_status == WorktreeLeaseStatus::Adopted {
                let already_adopted: bool = conn.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM worktree_leases
                        WHERE run_id = ?1 AND status = 'adopted' AND id != ?2
                    )",
                    params![current.run_id, lease_id],
                    |row| row.get(0),
                )?;
                if already_adopted {
                    return Ok(CasOutcome::Stale {
                        current_epoch: current.lease_epoch,
                        current_status: "run_already_adopted".to_owned(),
                    });
                }
            }

            let update_sql = format!(
                "UPDATE worktree_leases
                 SET status = ?1,
                     lease_epoch = lease_epoch + 1,
                     updated_at = ?2
                 WHERE id = ?3 AND lease_epoch = ?4
                 RETURNING {LEASE_SELECT_COLS}"
            );
            if let Some(updated) = conn
                .query_row(
                    &update_sql,
                    params![enum_to_str(&next_status)?, now, lease_id, current.lease_epoch],
                    map_worktree_lease,
                )
                .optional()?
            {
                Ok(CasOutcome::Applied(updated))
            } else {
                let latest = conn
                    .query_row(&select_sql, params![lease_id], map_worktree_lease)
                    .optional()?
                    .ok_or_else(|| DbError::NotFound(format!("worktree_lease {lease_id}")))?;
                Ok(CasOutcome::Stale {
                    current_epoch: latest.lease_epoch,
                    current_status: enum_to_str(&latest.status)?,
                })
            }
        })
    }

    /// Atomic CAS #5b: write background auto-verification progress/results ONLY if `lease_epoch`
    /// still matches AND the lease has not transitioned to a terminal state (`Adopted`/`Discarded`/`Cleaned`).
    pub fn update_worktree_lease_verify_if_epoch(
        &self,
        lease_id: &str,
        expected_epoch: i64,
        verify_status: VerificationStatus,
        verify_command: Option<&str>,
        verify_log: Option<&str>,
    ) -> DbResult<CasOutcome<WorktreeLeaseRecord>> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            let update_sql = format!(
                "UPDATE worktree_leases
                 SET verify_status = ?1,
                     verify_command = COALESCE(?2, verify_command),
                     verify_log = COALESCE(?3, verify_log),
                     updated_at = ?4
                 WHERE id = ?5
                   AND lease_epoch = ?6
                   AND status NOT IN ('adopted', 'discarded', 'cleaned')
                 RETURNING {LEASE_SELECT_COLS}"
            );
            if let Some(updated) = conn
                .query_row(
                    &update_sql,
                    params![
                        enum_to_str(&verify_status)?,
                        verify_command,
                        verify_log,
                        now,
                        lease_id,
                        expected_epoch,
                    ],
                    map_worktree_lease,
                )
                .optional()?
            {
                return Ok(CasOutcome::Applied(updated));
            }
            let select_sql =
                format!("SELECT {LEASE_SELECT_COLS} FROM worktree_leases WHERE id = ?1");
            let current = conn
                .query_row(&select_sql, params![lease_id], map_worktree_lease)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("worktree_lease {lease_id}")))?;
            Ok(CasOutcome::Stale {
                current_epoch: current.lease_epoch,
                current_status: enum_to_str(&current.status)?,
            })
        })
    }

    /// Atomic CAS #5c: write background candidate strategy summary ONLY if `lease_epoch` still
    /// matches and lease is non-terminal.
    pub fn update_worktree_lease_strategy_if_epoch(
        &self,
        lease_id: &str,
        expected_epoch: i64,
        strategy_summary: &str,
    ) -> DbResult<CasOutcome<WorktreeLeaseRecord>> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            let update_sql = format!(
                "UPDATE worktree_leases
                 SET strategy_summary = ?1,
                     updated_at = ?2
                 WHERE id = ?3
                   AND lease_epoch = ?4
                   AND status NOT IN ('adopted', 'discarded', 'cleaned')
                 RETURNING {LEASE_SELECT_COLS}"
            );
            if let Some(updated) = conn
                .query_row(
                    &update_sql,
                    params![strategy_summary, now, lease_id, expected_epoch],
                    map_worktree_lease,
                )
                .optional()?
            {
                return Ok(CasOutcome::Applied(updated));
            }
            let select_sql =
                format!("SELECT {LEASE_SELECT_COLS} FROM worktree_leases WHERE id = ?1");
            let current = conn
                .query_row(&select_sql, params![lease_id], map_worktree_lease)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("worktree_lease {lease_id}")))?;
            Ok(CasOutcome::Stale {
                current_epoch: current.lease_epoch,
                current_status: enum_to_str(&current.status)?,
            })
        })
    }

    pub fn update_worktree_lease_verify(
        &self,
        lease_id: &str,
        verify_status: VerificationStatus,
        verify_command: Option<&str>,
        verify_log: Option<&str>,
    ) -> DbResult<WorktreeLeaseRecord> {
        let now = now_ms();
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE worktree_leases
                 SET verify_status = ?1,
                     verify_command = COALESCE(?2, verify_command),
                     verify_log = COALESCE(?3, verify_log),
                     updated_at = ?4
                 WHERE id = ?5",
                params![
                    enum_to_str(&verify_status)?,
                    verify_command,
                    verify_log,
                    now,
                    lease_id,
                ],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("worktree_lease {lease_id}")));
            }
            Ok(())
        })?;
        self.get_worktree_lease(lease_id)
    }

    pub fn update_worktree_lease_strategy(
        &self,
        lease_id: &str,
        strategy_summary: &str,
    ) -> DbResult<WorktreeLeaseRecord> {
        let now = now_ms();
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE worktree_leases SET strategy_summary = ?1, updated_at = ?2 WHERE id = ?3",
                params![strategy_summary, now, lease_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("worktree_lease {lease_id}")));
            }
            Ok(())
        })?;
        self.get_worktree_lease(lease_id)
    }

    /// Startup reconciliation (G12): transition `running`/`fusing` leases to `awaiting_decision`
    /// if their worktree directory still exists on disk, or `cleaned` if gone.
    pub fn reconcile_interrupted_worktree_leases(&self) -> DbResult<Vec<WorktreeLeaseRecord>> {
        let leases = self.list_all_worktree_leases()?;
        let mut updated = Vec::new();
        for lease in leases {
            match lease.status {
                WorktreeLeaseStatus::Running | WorktreeLeaseStatus::Fusing => {
                    let exists = std::path::Path::new(&lease.worktree_path).is_dir();
                    let next = if exists {
                        WorktreeLeaseStatus::AwaitingDecision
                    } else {
                        WorktreeLeaseStatus::Cleaned
                    };
                    if let Ok(rec) = self.update_worktree_lease_status(&lease.id, next) {
                        updated.push(rec);
                    }
                }
                WorktreeLeaseStatus::AwaitingDecision | WorktreeLeaseStatus::ParkedInDiscuss => {
                    if !std::path::Path::new(&lease.worktree_path).is_dir()
                        && let Ok(rec) = self
                            .update_worktree_lease_status(&lease.id, WorktreeLeaseStatus::Cleaned)
                    {
                        updated.push(rec);
                    }
                }
                _ => {}
            }
        }
        Ok(updated)
    }
}

fn map_worktree_lease(row: &Row<'_>) -> rusqlite::Result<WorktreeLeaseRecord> {
    let status_str: String = row.get(8)?;
    let verify_str: String = row.get(10)?;
    Ok(WorktreeLeaseRecord {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        run_id: row.get(2)?,
        node_id: row.get(3)?,
        repo_root: row.get(4)?,
        worktree_path: row.get(5)?,
        base_ref: row.get(6)?,
        base_snapshot_id: row.get(7)?,
        status: str_to_enum(&status_str)?,
        lease_epoch: row.get(9)?,
        verify_status: str_to_enum(&verify_str)?,
        verify_command: row.get(11)?,
        verify_log: row.get(12)?,
        strategy_summary: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}
