use legato_protocol::{
    BindingScopeKind, IsolationMode, NodeKind, NodeStatus, Run, RunNode, RunShape, RunStatus,
};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;
use crate::types::CasOutcome;

const RUN_SELECT_COLS: &str = "id, thread_id, shape, status, run_epoch, isolation_mode, prompt,
    primary_agent_id, workflow_def_id, base_snapshot_id,
    summary_md, error_code, error_detail,
    started_at, finished_at, created_at, updated_at";

const NODE_SELECT_COLS: &str = "id, run_id, node_key, kind, label, agent_id, model, status,
    attempt_epoch, deps_json, worktree_path, input_text, output_md, exit_code,
    tokens_in, tokens_out, cost_usd, error_code, started_at, finished_at";

impl Store {
    pub fn create_run(
        &self,
        thread_id: &str,
        shape: RunShape,
        isolation_mode: IsolationMode,
        prompt: &str,
        primary_agent_id: Option<&str>,
        workflow_def_id: Option<&str>,
    ) -> DbResult<Run> {
        self.with_write(|conn| {
            let now = now_ms();
            let run = Run {
                id: new_id("run"),
                thread_id: thread_id.to_owned(),
                shape,
                status: RunStatus::Queued,
                run_epoch: 1,
                isolation_mode,
                prompt: prompt.to_owned(),
                primary_agent_id: primary_agent_id.map(str::to_owned),
                workflow_def_id: workflow_def_id.map(str::to_owned),
                base_snapshot_id: None,
                summary_md: None,
                error_code: None,
                error_detail: None,
                started_at: None,
                finished_at: None,
                created_at: now,
                updated_at: now,
            };
            conn.execute(
                "INSERT INTO runs (
                    id, thread_id, shape, status, run_epoch, isolation_mode, prompt,
                    primary_agent_id, workflow_def_id, base_snapshot_id,
                    summary_md, error_code, error_detail,
                    started_at, finished_at, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, NULL, NULL, NULL, NULL, NULL, NULL, ?9, ?10)",
                params![
                    run.id,
                    run.thread_id,
                    enum_to_str(&run.shape)?,
                    enum_to_str(&run.status)?,
                    enum_to_str(&run.isolation_mode)?,
                    run.prompt,
                    run.primary_agent_id,
                    run.workflow_def_id,
                    run.created_at,
                    run.updated_at,
                ],
            )?;
            Ok(run)
        })
    }

    pub fn get_run(&self, run_id: &str) -> DbResult<Run> {
        self.with_read(|conn| {
            let sql = format!("SELECT {RUN_SELECT_COLS} FROM runs WHERE id = ?1");
            conn.query_row(&sql, params![run_id], map_run)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("run {run_id}")))
        })
    }

    pub fn list_runs(&self, thread_id: &str) -> DbResult<Vec<Run>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {RUN_SELECT_COLS} FROM runs WHERE thread_id = ?1 ORDER BY created_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![thread_id], map_run)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn update_run_status(
        &self,
        run_id: &str,
        status: RunStatus,
        summary_md: Option<&str>,
        error_code: Option<&str>,
        error_detail: Option<&str>,
    ) -> DbResult<Run> {
        self.with_write(|conn| {
            let now = now_ms();
            let started_at = matches!(status, RunStatus::Running).then_some(now);
            let finished_at = status.is_terminal().then_some(now);
            let changed = conn.execute(
                "UPDATE runs
                 SET status = ?1,
                     run_epoch = run_epoch + 1,
                     summary_md = COALESCE(?2, summary_md),
                     error_code = COALESCE(?3, error_code),
                     error_detail = COALESCE(?4, error_detail),
                     started_at = COALESCE(started_at, ?5),
                     finished_at = COALESCE(?6, finished_at),
                     updated_at = ?7
                 WHERE id = ?8",
                params![
                    enum_to_str(&status)?,
                    summary_md,
                    error_code,
                    error_detail,
                    started_at,
                    finished_at,
                    now,
                    run_id,
                ],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("run {run_id}")));
            }
            Ok(())
        })?;
        self.get_run(run_id)
    }

    /// Atomic CAS #3: transition a run's status ONLY if its current status is in `allowed_from`
    /// AND is NOT already terminal (`Succeeded | Failed | Cancelled`). Increments `run_epoch`.
    pub fn transition_run_status_cas(
        &self,
        run_id: &str,
        allowed_from: &[RunStatus],
        next_status: RunStatus,
        summary_md: Option<&str>,
        error_code: Option<&str>,
        error_detail: Option<&str>,
    ) -> DbResult<CasOutcome<Run>> {
        self.with_write_tx(|conn| {
            let select_sql = format!("SELECT {RUN_SELECT_COLS} FROM runs WHERE id = ?1");
            let current = conn
                .query_row(&select_sql, params![run_id], map_run)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("run {run_id}")))?;

            if current.status.is_terminal() || !allowed_from.contains(&current.status) {
                return Ok(CasOutcome::Stale {
                    current_epoch: current.run_epoch,
                    current_status: enum_to_str(&current.status)?,
                });
            }

            let now = now_ms();
            let started_at = matches!(next_status, RunStatus::Running).then_some(now);
            let finished_at = next_status.is_terminal().then_some(now);
            let update_sql = format!(
                "UPDATE runs
                 SET status = ?1,
                     run_epoch = run_epoch + 1,
                     summary_md = COALESCE(?2, summary_md),
                     error_code = COALESCE(?3, error_code),
                     error_detail = COALESCE(?4, error_detail),
                     started_at = COALESCE(started_at, ?5),
                     finished_at = COALESCE(?6, finished_at),
                     updated_at = ?7
                 WHERE id = ?8 AND run_epoch = ?9
                 RETURNING {RUN_SELECT_COLS}"
            );
            if let Some(updated) = conn
                .query_row(
                    &update_sql,
                    params![
                        enum_to_str(&next_status)?,
                        summary_md,
                        error_code,
                        error_detail,
                        started_at,
                        finished_at,
                        now,
                        run_id,
                        current.run_epoch,
                    ],
                    map_run,
                )
                .optional()?
            {
                Ok(CasOutcome::Applied(updated))
            } else {
                let latest = conn
                    .query_row(&select_sql, params![run_id], map_run)
                    .optional()?
                    .ok_or_else(|| DbError::NotFound(format!("run {run_id}")))?;
                Ok(CasOutcome::Stale {
                    current_epoch: latest.run_epoch,
                    current_status: enum_to_str(&latest.status)?,
                })
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_run_node(
        &self,
        run_id: &str,
        node_key: &str,
        kind: NodeKind,
        label: &str,
        agent_id: Option<&str>,
        model: Option<&str>,
        deps: &[String],
        input_text: Option<&str>,
    ) -> DbResult<RunNode> {
        self.with_write(|conn| {
            let node = RunNode {
                id: new_id("node"),
                run_id: run_id.to_owned(),
                node_key: node_key.to_owned(),
                kind,
                label: label.to_owned(),
                agent_id: agent_id.map(str::to_owned),
                model: model.map(str::to_owned),
                status: NodeStatus::Pending,
                attempt_epoch: 1,
                deps: deps.to_vec(),
                worktree_path: None,
                input_text: input_text.map(str::to_owned),
                output_md: String::new(),
                exit_code: None,
                tokens_in: 0,
                tokens_out: 0,
                cost_usd: 0.0,
                error_code: None,
                started_at: None,
                finished_at: None,
            };
            let deps_json = serde_json::to_string(&node.deps)?;
            conn.execute(
                "INSERT INTO run_nodes (
                    id, run_id, node_key, kind, label, agent_id, model, status,
                    attempt_epoch, deps_json, worktree_path, input_text, output_md, exit_code,
                    tokens_in, tokens_out, cost_usd, error_code, started_at, finished_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, NULL, ?10, '', NULL, 0, 0, 0.0, NULL, NULL, NULL)",
                params![
                    node.id,
                    node.run_id,
                    node.node_key,
                    enum_to_str(&node.kind)?,
                    node.label,
                    node.agent_id,
                    node.model,
                    enum_to_str(&node.status)?,
                    deps_json,
                    node.input_text,
                ],
            )?;
            Ok(node)
        })
    }

    pub fn get_run_node(&self, node_id: &str) -> DbResult<RunNode> {
        self.with_read(|conn| {
            let sql = format!("SELECT {NODE_SELECT_COLS} FROM run_nodes WHERE id = ?1");
            conn.query_row(&sql, params![node_id], map_run_node)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("run_node {node_id}")))
        })
    }

    pub fn list_run_nodes_for_run(&self, run_id: &str) -> DbResult<Vec<RunNode>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {NODE_SELECT_COLS} FROM run_nodes WHERE run_id = ?1 ORDER BY rowid ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![run_id], map_run_node)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_run_nodes_for_thread(&self, thread_id: &str) -> DbResult<Vec<RunNode>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT n.id, n.run_id, n.node_key, n.kind, n.label, n.agent_id, n.model, n.status,
                        n.attempt_epoch, n.deps_json, n.worktree_path, n.input_text, n.output_md, n.exit_code,
                        n.tokens_in, n.tokens_out, n.cost_usd, n.error_code, n.started_at, n.finished_at
                 FROM run_nodes n
                 JOIN runs r ON r.id = n.run_id
                 WHERE r.thread_id = ?1
                 ORDER BY n.rowid ASC",
            )?;
            let rows = stmt
                .query_map(params![thread_id], map_run_node)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn update_run_node_worktree(
        &self,
        node_id: &str,
        worktree_path: &str,
    ) -> DbResult<RunNode> {
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE run_nodes SET worktree_path = ?1 WHERE id = ?2",
                params![worktree_path, node_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("run_node {node_id}")));
            }
            Ok(())
        })?;
        self.get_run_node(node_id)
    }

    pub fn update_run_node(
        &self,
        node_id: &str,
        status: NodeStatus,
        output_md: Option<&str>,
        exit_code: Option<i32>,
        tokens_in: Option<i64>,
        tokens_out: Option<i64>,
        error_code: Option<&str>,
    ) -> DbResult<RunNode> {
        self.with_write(|conn| {
            let now = now_ms();
            let started_at = matches!(status, NodeStatus::Running).then_some(now);
            let finished_at = matches!(
                status,
                NodeStatus::Succeeded
                    | NodeStatus::Failed
                    | NodeStatus::Skipped
                    | NodeStatus::Cancelled
            )
            .then_some(now);
            let changed = conn.execute(
                "UPDATE run_nodes
                 SET status = ?1,
                     output_md = COALESCE(?2, output_md),
                     exit_code = COALESCE(?3, exit_code),
                     tokens_in = COALESCE(?4, tokens_in),
                     tokens_out = COALESCE(?5, tokens_out),
                     error_code = COALESCE(?6, error_code),
                     started_at = COALESCE(started_at, ?7),
                     finished_at = COALESCE(?8, finished_at)
                 WHERE id = ?9",
                params![
                    enum_to_str(&status)?,
                    output_md,
                    exit_code,
                    tokens_in,
                    tokens_out,
                    error_code,
                    started_at,
                    finished_at,
                    node_id,
                ],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("run_node {node_id}")));
            }
            Ok(())
        })?;
        self.get_run_node(node_id)
    }

    /// Atomic CAS #4a: fence out any in-flight prior attempt on `node_id` by monotonically
    /// incrementing `attempt_epoch` before starting a failover, retry, or cancellation.
    pub fn advance_node_attempt_epoch(&self, node_id: &str) -> DbResult<RunNode> {
        self.with_write_tx(|conn| {
            let sql = format!(
                "UPDATE run_nodes
                 SET attempt_epoch = attempt_epoch + 1
                 WHERE id = ?1
                 RETURNING {NODE_SELECT_COLS}"
            );
            conn.query_row(&sql, params![node_id], map_run_node)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("run_node {node_id}")))
        })
    }

    /// Atomic CAS #4b: update a node ONLY when its `attempt_epoch == expected_epoch` (and never
    /// revive a `Cancelled` node), rejecting stale late-arriving subprocess writes.
    #[allow(clippy::too_many_arguments)]
    pub fn update_run_node_if_epoch(
        &self,
        node_id: &str,
        expected_epoch: i64,
        status: NodeStatus,
        output_md: Option<&str>,
        exit_code: Option<i32>,
        tokens_in: Option<i64>,
        tokens_out: Option<i64>,
        error_code: Option<&str>,
    ) -> DbResult<CasOutcome<RunNode>> {
        self.with_write_tx(|conn| {
            let now = now_ms();
            let started_at = matches!(status, NodeStatus::Running).then_some(now);
            let finished_at = matches!(
                status,
                NodeStatus::Succeeded
                    | NodeStatus::Failed
                    | NodeStatus::Skipped
                    | NodeStatus::Cancelled
            )
            .then_some(now);
            let update_sql = format!(
                "UPDATE run_nodes
                 SET status = ?1,
                     output_md = COALESCE(?2, output_md),
                     exit_code = COALESCE(?3, exit_code),
                     tokens_in = COALESCE(?4, tokens_in),
                     tokens_out = COALESCE(?5, tokens_out),
                     error_code = COALESCE(?6, error_code),
                     started_at = COALESCE(started_at, ?7),
                     finished_at = COALESCE(?8, finished_at)
                 WHERE id = ?9 AND attempt_epoch = ?10 AND status != 'cancelled'
                 RETURNING {NODE_SELECT_COLS}"
            );
            if let Some(updated) = conn
                .query_row(
                    &update_sql,
                    params![
                        enum_to_str(&status)?,
                        output_md,
                        exit_code,
                        tokens_in,
                        tokens_out,
                        error_code,
                        started_at,
                        finished_at,
                        node_id,
                        expected_epoch,
                    ],
                    map_run_node,
                )
                .optional()?
            {
                return Ok(CasOutcome::Applied(updated));
            }
            let select_sql = format!("SELECT {NODE_SELECT_COLS} FROM run_nodes WHERE id = ?1");
            let current = conn
                .query_row(&select_sql, params![node_id], map_run_node)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("run_node {node_id}")))?;
            Ok(CasOutcome::Stale {
                current_epoch: current.attempt_epoch,
                current_status: enum_to_str(&current.status)?,
            })
        })
    }

    /// Fence and cancel all non-terminal nodes belonging to a cancelled run.
    pub fn cancel_non_terminal_nodes_for_run(&self, run_id: &str) -> DbResult<Vec<RunNode>> {
        self.with_write_tx(|conn| {
            let now = now_ms();
            conn.execute(
                "UPDATE run_nodes
                 SET status = 'cancelled',
                     attempt_epoch = attempt_epoch + 1,
                     finished_at = COALESCE(finished_at, ?1)
                 WHERE run_id = ?2
                   AND status NOT IN ('succeeded', 'failed', 'skipped', 'cancelled')",
                params![now, run_id],
            )?;
            let sql = format!(
                "SELECT {NODE_SELECT_COLS} FROM run_nodes WHERE run_id = ?1 ORDER BY rowid ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![run_id], map_run_node)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn reset_run_node_for_resume(
        &self,
        node_id: &str,
        override_input: Option<&str>,
    ) -> DbResult<RunNode> {
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE run_nodes
                 SET status = ?1,
                     attempt_epoch = attempt_epoch + 1,
                     input_text = COALESCE(?2, input_text),
                     error_code = NULL,
                     finished_at = NULL
                 WHERE id = ?3",
                params![enum_to_str(&NodeStatus::Pending)?, override_input, node_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("run_node {node_id}")));
            }
            Ok(())
        })?;
        self.get_run_node(node_id)
    }

    pub fn update_run_base_snapshot(&self, run_id: &str, snapshot_id: &str) -> DbResult<()> {
        self.with_write(|conn| {
            conn.execute(
                "UPDATE runs SET base_snapshot_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![snapshot_id, now_ms(), run_id],
            )?;
            Ok(())
        })
    }

    pub fn upsert_native_binding(
        &self,
        thread_id: &str,
        agent_id: &str,
        native_session_id: &str,
        cwd: &str,
        metadata_json: &str,
    ) -> DbResult<()> {
        self.upsert_scoped_native_binding(
            thread_id,
            BindingScopeKind::Main,
            "",
            agent_id,
            native_session_id,
            cwd,
            0,
            metadata_json,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_scoped_native_binding(
        &self,
        thread_id: &str,
        scope_kind: BindingScopeKind,
        scope_id: &str,
        agent_id: &str,
        native_session_id: &str,
        cwd: &str,
        ledger_rev: i64,
        metadata_json: &str,
    ) -> DbResult<()> {
        let scope_str = enum_to_str(&scope_kind)?;
        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO native_bindings (
                    id, thread_id, scope_kind, scope_id, agent_id,
                    native_session_id, cwd, ledger_rev, metadata_json, last_used_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(thread_id, scope_kind, scope_id, agent_id) DO UPDATE SET
                    native_session_id = excluded.native_session_id,
                    cwd = excluded.cwd,
                    ledger_rev = CASE WHEN excluded.ledger_rev > 0 THEN excluded.ledger_rev ELSE native_bindings.ledger_rev END,
                    metadata_json = excluded.metadata_json,
                    last_used_at = excluded.last_used_at",
                params![
                    new_id("bind"),
                    thread_id,
                    scope_str,
                    scope_id,
                    agent_id,
                    native_session_id,
                    cwd,
                    ledger_rev,
                    metadata_json,
                    now_ms(),
                ],
            )?;
            Ok(())
        })
    }

    pub fn get_native_session_id(
        &self,
        thread_id: &str,
        agent_id: &str,
    ) -> DbResult<Option<String>> {
        Ok(self
            .get_native_binding(thread_id, agent_id)?
            .map(|(session_id, _)| session_id))
    }

    pub fn get_native_binding(
        &self,
        thread_id: &str,
        agent_id: &str,
    ) -> DbResult<Option<(String, String)>> {
        Ok(self
            .get_scoped_native_binding(thread_id, BindingScopeKind::Main, "", agent_id)?
            .map(|(sid, meta, _rev)| (sid, meta)))
    }

    /// Returns `(native_session_id, metadata_json, ledger_rev)` for an exact `(thread, scope_kind, scope_id, agent)`.
    pub fn get_scoped_native_binding(
        &self,
        thread_id: &str,
        scope_kind: BindingScopeKind,
        scope_id: &str,
        agent_id: &str,
    ) -> DbResult<Option<(String, String, i64)>> {
        let scope_str = enum_to_str(&scope_kind)?;
        self.with_read(|conn| {
            let binding = conn
                .query_row(
                    "SELECT native_session_id, metadata_json, ledger_rev
                     FROM native_bindings
                     WHERE thread_id = ?1 AND scope_kind = ?2 AND scope_id = ?3 AND agent_id = ?4",
                    params![thread_id, scope_str, scope_id, agent_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )
                .optional()?;
            Ok(binding)
        })
    }

    /// Invalidate `main` native bindings whose `ledger_rev > keep_ledger_rev` or `last_used_at >= since_ts`
    /// so HotResume NEVER resurrects rolled-back turns (D13 / G9).
    pub fn invalidate_native_bindings_after(
        &self,
        thread_id: &str,
        keep_ledger_rev: i64,
        since_ts: i64,
    ) -> DbResult<usize> {
        self.with_write(|conn| {
            let removed = conn.execute(
                "DELETE FROM native_bindings
                 WHERE thread_id = ?1
                   AND scope_kind = 'main'
                   AND (ledger_rev > ?2 OR last_used_at >= ?3)",
                params![thread_id, keep_ledger_rev, since_ts],
            )?;
            Ok(removed)
        })
    }

    /// Startup reconciliation (G12): mark any `queued`/`running` runs left over from a prior
    /// daemon process as `cancelled` and clear stale `threads.active_run_id`.
    pub fn reconcile_interrupted_runs(&self) -> DbResult<Vec<Run>> {
        self.with_write(|conn| {
            let now = now_ms();
            let ids: Vec<String> = {
                let mut stmt = conn.prepare(
                    "SELECT id FROM runs WHERE status IN ('queued', 'running')",
                )?;
                let mapped = stmt.query_map([], |row| row.get::<_, String>(0))?;
                mapped.collect::<Result<Vec<_>, _>>()?
            };
            if !ids.is_empty() {
                conn.execute(
                    "UPDATE runs
                     SET status = 'cancelled',
                         error_code = COALESCE(error_code, 'DAEMON_RESTARTED'),
                         error_detail = COALESCE(error_detail, 'interrupted by daemon restart; safe to resume'),
                         finished_at = COALESCE(finished_at, ?1),
                         updated_at = ?1
                     WHERE status IN ('queued', 'running')",
                    params![now],
                )?;
                conn.execute(
                    "UPDATE run_nodes
                     SET status = 'cancelled', finished_at = COALESCE(finished_at, ?1)
                     WHERE status = 'running'",
                    params![now],
                )?;
            }
            // ALWAYS clear stale `threads.active_run_id` even when `ids` is empty
            // (e.g. when `attention.reconcile_on_startup()` already transitioned crashed runs to `failed`).
            conn.execute(
                "UPDATE threads
                 SET active_run_id = NULL, updated_at = ?1
                 WHERE active_run_id IS NOT NULL
                   AND active_run_id NOT IN (
                       SELECT id FROM runs WHERE status IN ('queued', 'running', 'waiting_approval')
                   )",
                params![now],
            )?;
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                let select_sql = format!("SELECT {RUN_SELECT_COLS} FROM runs WHERE id = ?1");
                if let Some(run) = conn
                    .query_row(&select_sql, params![id], map_run)
                    .optional()?
                {
                    out.push(run);
                }
            }
            Ok(out)
        })
    }
}

fn map_run(row: &Row<'_>) -> rusqlite::Result<Run> {
    let shape: String = row.get(2)?;
    let status: String = row.get(3)?;
    let isolation: String = row.get(5)?;
    Ok(Run {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        shape: str_to_enum(&shape)?,
        status: str_to_enum(&status)?,
        run_epoch: row.get(4)?,
        isolation_mode: str_to_enum(&isolation)?,
        prompt: row.get(6)?,
        primary_agent_id: row.get(7)?,
        workflow_def_id: row.get(8)?,
        base_snapshot_id: row.get(9)?,
        summary_md: row.get(10)?,
        error_code: row.get(11)?,
        error_detail: row.get(12)?,
        started_at: row.get(13)?,
        finished_at: row.get(14)?,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
    })
}

fn map_run_node(row: &Row<'_>) -> rusqlite::Result<RunNode> {
    let kind: String = row.get(3)?;
    let status: String = row.get(7)?;
    let deps_json: String = row.get(9)?;
    let deps: Vec<String> = serde_json::from_str(&deps_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(RunNode {
        id: row.get(0)?,
        run_id: row.get(1)?,
        node_key: row.get(2)?,
        kind: str_to_enum(&kind)?,
        label: row.get(4)?,
        agent_id: row.get(5)?,
        model: row.get(6)?,
        status: str_to_enum(&status)?,
        attempt_epoch: row.get(8)?,
        deps,
        worktree_path: row.get(10)?,
        input_text: row.get(11)?,
        output_md: row.get(12)?,
        exit_code: row.get(13)?,
        tokens_in: row.get(14)?,
        tokens_out: row.get(15)?,
        cost_usd: row.get(16)?,
        error_code: row.get(17)?,
        started_at: row.get(18)?,
        finished_at: row.get(19)?,
    })
}
