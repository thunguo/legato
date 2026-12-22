use legato_protocol::{Run, RunStatus, RunWaitingReason, SessionGoalStatus, ThreadLedger};
use rusqlite::{Connection, params};

use crate::{DbResult, Store};

// A status revision inherits the working memory, but is not a committed turn. Leave
// source_run_id unset so the memory extractor never learns from a pending/failed run.
fn status_revision(conn: &Connection, thread_id: &str, now: i64) -> DbResult<ThreadLedger> {
    let mut ledger = Store::latest_ledger(conn, thread_id)?.unwrap_or_default();
    ledger.thread_id = thread_id.to_owned();
    ledger.parent_rev = (ledger.rev > 0).then_some(ledger.rev);
    ledger.rev += 1;
    ledger.source_run_id = None;
    ledger.source_shape = None;
    ledger.created_at = now;
    Ok(ledger)
}

fn save_status(conn: &Connection, ledger: &ThreadLedger) -> DbResult<()> {
    Store::insert_ledger(conn, ledger)?;
    conn.execute(
        "INSERT OR REPLACE INTO pending_ledger_updates(thread_id, rev) VALUES (?1, ?2)",
        params![ledger.thread_id, ledger.rev],
    )?;
    Ok(())
}

pub(crate) fn sync_goal_ledger(
    conn: &Connection,
    thread_id: &str,
    new_goal: Option<(&str, Option<&[String]>)>,
    status: SessionGoalStatus,
    verdict: Option<&str>,
    now: i64,
) -> DbResult<()> {
    let mut ledger = status_revision(conn, thread_id, now)?;
    // Queue waits can predate ownership, and interrupted runs have released it.
    // An active patrol heartbeat also cannot resolve a failed run.
    let waiting: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM threads t JOIN runs r ON r.id=COALESCE(t.active_run_id,
            (SELECT id FROM runs WHERE thread_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT 1))
         WHERE t.id=?1 AND (r.status IN ('waiting_approval','interrupted')
            OR r.waiting_reason_json IS NOT NULL OR (r.status='failed' AND ?2)))",
        params![
            thread_id,
            new_goal.is_none() && status == SessionGoalStatus::Active
        ],
        |r| r.get(0),
    )?;
    let reason = match status {
        _ if waiting => ledger.blocked_reason.clone(),
        SessionGoalStatus::Blocked | SessionGoalStatus::Paused => Some(
            verdict
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Goal needs review")
                .to_owned(),
        ),
        _ => None,
    };
    if let Some((goal, criteria)) = new_goal {
        ledger.goal_md = goal.trim().to_owned();
        ledger.acceptance_criteria = match criteria {
            None => vec![ledger.goal_md.clone()],
            Some(items) => {
                let mut seen = std::collections::HashSet::new();
                items
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty() && seen.insert(*s))
                    .map(str::to_owned)
                    .collect()
            }
        };
    } else if reason == ledger.blocked_reason {
        return Ok(());
    }
    ledger.blocked_reason = reason;
    save_status(conn, &ledger)
}

pub(crate) fn sync_run_ledger(conn: &Connection, run: &Run) -> DbResult<()> {
    // Ignore late updates from runs which no longer own this thread.
    let current: bool = conn.query_row(
        "SELECT COALESCE(active_run_id, (SELECT id FROM runs WHERE thread_id=?1
            ORDER BY created_at DESC, rowid DESC LIMIT 1)) = ?2 FROM threads WHERE id=?1",
        params![run.thread_id, run.id],
        |r| r.get(0),
    )?;
    if !current {
        return Ok(());
    }
    let reason = match run.status {
        RunStatus::Queued => match &run.waiting_reason {
            Some(RunWaitingReason::WaitingConcurrencySlot { position, limit }) => Some(format!(
                "Waiting for concurrency slot (position {position}, limit {limit})"
            )),
            Some(RunWaitingReason::WaitingCooldown { reset_at_ms, .. }) => Some(
                chrono::DateTime::from_timestamp_millis(*reset_at_ms).map_or_else(
                    || "Waiting for cooldown".to_owned(),
                    |reset| format!("Waiting for cooldown until {}", reset.format("%F %T UTC")),
                ),
            ),
            None => None,
        },
        RunStatus::WaitingApproval => Some("Waiting for approval".to_owned()),
        RunStatus::Interrupted => Some("Execution interrupted, awaiting resume".to_owned()),
        // Raw error details can contain private command output. Use only the code in handoffs.
        RunStatus::Failed => Some(
            run.error_code
                .as_deref()
                .filter(|code| !code.is_empty())
                .map_or_else(
                    || "Run failed".to_owned(),
                    |code| format!("Run failed ({code})"),
                ),
        ),
        RunStatus::Running | RunStatus::Succeeded | RunStatus::Cancelled => None,
    };
    let mut ledger = status_revision(conn, &run.thread_id, run.updated_at)?;
    if ledger.blocked_reason == reason {
        return Ok(());
    }
    ledger.blocked_reason = reason;
    save_status(conn, &ledger)
}

impl Store {
    /// An asynchronous enrichment cannot replace a rollback or a newer status revision.
    pub fn enrich_thread_turn(
        &self,
        expected: &ThreadLedger,
        turn: &ThreadLedger,
    ) -> DbResult<ThreadLedger> {
        self.with_write_tx(|conn| {
            if expected.rev != turn.rev
                || expected.source_run_id.is_none()
                || expected.source_run_id != turn.source_run_id
                || Self::latest_ledger(conn, &turn.thread_id)?.as_ref() != Some(expected)
            {
                return Err(crate::DbError::Conflict("ledger turn changed".into()));
            }
            Self::insert_ledger(conn, turn)
        })
    }

    /// A turn can finish concurrently with a goal replacement or a new blocking state.
    /// Rebase the turn's memory on those fields under the writer lock.
    pub fn commit_thread_turn(&self, mut turn: ThreadLedger) -> DbResult<ThreadLedger> {
        self.with_write_tx(|conn| {
            let latest = Self::latest_ledger(conn, &turn.thread_id)?;
            let parent = turn.parent_rev.unwrap_or(0);
            let head = latest.as_ref().map_or(0, |ledger| ledger.rev);
            if head < parent
                || (head > parent
                    && conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM thread_ledgers WHERE thread_id=?1
                 AND rev>?2 AND source_run_id IS NOT NULL)",
                        params![turn.thread_id, parent],
                        |r| r.get::<_, bool>(0),
                    )?)
            {
                return Err(crate::DbError::Conflict(
                    "ledger turn was superseded".into(),
                ));
            }
            turn.rev = 0;
            if let Some(latest) = latest {
                if head != parent {
                    turn.parent_rev = Some(latest.rev);
                    turn.goal_md = latest.goal_md;
                }
                // Only run and goal transitions resolve a blocker, never a memory edit.
                turn.acceptance_criteria = latest.acceptance_criteria;
                turn.blocked_reason = latest.blocked_reason;
            }
            Self::insert_ledger(conn, &turn)
        })
    }
}
