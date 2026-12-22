use legato_protocol::{SessionGoalConfig, SessionGoalStatus, ThreadGoalSetParams};
use rusqlite::{OptionalExtension, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::DbResult;
use crate::pool::Store;

impl Store {
    pub fn upsert_session_goal(&self, params: &ThreadGoalSetParams) -> DbResult<SessionGoalConfig> {
        let now = now_ms();
        let id = new_id("goal");
        let max_turns = params.max_turns.clamp(1, 50);
        let max_tokens = params.max_tokens.max(10_000);
        let silence_secs = params.silence_check_secs.clamp(15, 600);
        self.with_write_tx(|conn| {
            // Supersede any previously active goal on this thread.
            conn.execute(
                "UPDATE session_goals SET status = 'cancelled', updated_at = ?1
                 WHERE thread_id = ?2 AND status = 'active'",
                params![now, params.thread_id],
            )?;
            conn.execute(
                "INSERT INTO session_goals (
                    id, thread_id, goal_md, max_turns, turns_used, max_tokens, tokens_used,
                    silence_check_secs, status, last_verdict, last_checked_at, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, 0, ?5, 0, ?6, 'active', NULL, NULL, ?7, ?7)",
                params![
                    id,
                    params.thread_id,
                    params.goal_md.trim(),
                    i64::from(max_turns),
                    max_tokens as i64,
                    silence_secs as i64,
                    now,
                ],
            )?;
            super::ledger::sync_goal_ledger(
                conn, &params.thread_id, Some((&params.goal_md, params.acceptance_criteria.as_deref())),
                SessionGoalStatus::Active, None, now,
            )?;
            Ok(SessionGoalConfig {
                id,
                thread_id: params.thread_id.clone(),
                goal_md: params.goal_md.trim().to_owned(),
                max_turns,
                turns_used: 0,
                max_tokens,
                tokens_used: 0,
                silence_check_secs: silence_secs,
                status: SessionGoalStatus::Active,
                last_verdict: None,
                last_checked_at: None,
                created_at: now,
                updated_at: now,
            })
        })
    }

    pub fn get_session_goal(&self, thread_id: &str) -> DbResult<Option<SessionGoalConfig>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, thread_id, goal_md, max_turns, turns_used, max_tokens, tokens_used,
                        silence_check_secs, status, last_verdict, last_checked_at, created_at, updated_at
                 FROM session_goals
                 WHERE thread_id = ?1
                 ORDER BY updated_at DESC, rowid DESC
                 LIMIT 1",
                params![thread_id],
                row_to_goal,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn list_active_session_goals(&self) -> DbResult<Vec<SessionGoalConfig>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, thread_id, goal_md, max_turns, turns_used, max_tokens, tokens_used,
                        silence_check_secs, status, last_verdict, last_checked_at, created_at, updated_at
                 FROM session_goals
                 WHERE status = 'active'
                 ORDER BY updated_at ASC",
            )?;
            let rows = stmt.query_map([], row_to_goal)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn update_session_goal_progress(
        &self,
        goal_id: &str,
        status: SessionGoalStatus,
        turns_used: u32,
        tokens_used: u64,
        last_verdict: Option<&str>,
    ) -> DbResult<Option<SessionGoalConfig>> {
        let now = now_ms();
        let status_str = enum_to_str(&status)?;
        self.with_write_tx(|conn| {
            // A delayed patrol verdict must never overwrite a stopped or superseded goal.
            let changed = conn.execute(
                "UPDATE session_goals
                 SET status = ?1, turns_used = ?2, tokens_used = ?3,
                     last_verdict = ?4, last_checked_at = ?5, updated_at = ?5
                 WHERE id = ?6 AND status NOT IN ('cancelled', 'done')
                   AND rowid = (SELECT MAX(g.rowid) FROM session_goals g
                                WHERE g.thread_id = session_goals.thread_id)",
                params![
                    status_str,
                    i64::from(turns_used),
                    tokens_used as i64,
                    last_verdict,
                    now,
                    goal_id,
                ],
            )?;
            if changed == 0 {
                return Ok(None);
            }
            let goal = conn.query_row(
                "SELECT id, thread_id, goal_md, max_turns, turns_used, max_tokens, tokens_used,
                        silence_check_secs, status, last_verdict, last_checked_at, created_at, updated_at
                 FROM session_goals WHERE id = ?1",
                params![goal_id],
                row_to_goal,
            )?;
            super::ledger::sync_goal_ledger(conn, &goal.thread_id, None, status, last_verdict, now)?;
            Ok(Some(goal))
        })
    }

    pub fn stop_session_goal(&self, thread_id: &str) -> DbResult<bool> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            let updated = conn.execute(
                "UPDATE session_goals SET status = 'cancelled', updated_at = ?1
                 WHERE thread_id = ?2 AND status IN ('active', 'blocked', 'paused')
                   AND rowid = (SELECT MAX(rowid) FROM session_goals WHERE thread_id = ?2)",
                params![now, thread_id],
            )?;
            if updated > 0 {
                super::ledger::sync_goal_ledger(
                    conn,
                    thread_id,
                    None,
                    SessionGoalStatus::Cancelled,
                    None,
                    now,
                )?;
            }
            Ok(updated > 0)
        })
    }
}

fn row_to_goal(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionGoalConfig> {
    Ok(SessionGoalConfig {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        goal_md: row.get(2)?,
        max_turns: row.get::<_, i64>(3)?.max(1) as u32,
        turns_used: row.get::<_, i64>(4)?.max(0) as u32,
        max_tokens: row.get::<_, i64>(5)?.max(0) as u64,
        tokens_used: row.get::<_, i64>(6)?.max(0) as u64,
        silence_check_secs: row.get::<_, i64>(7)?.max(15) as u64,
        status: str_to_enum::<SessionGoalStatus>(&row.get::<_, String>(8)?)?,
        last_verdict: row.get(9)?,
        last_checked_at: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}
