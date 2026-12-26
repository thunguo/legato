use legato_protocol::{MemoryKind, MemoryScope, MemorySource, MemoryState};
use rusqlite::{Connection, OptionalExtension, params};

use crate::codec::enum_to_str;
use crate::error::DbResult;

const SCHEMA_SQL: &str = include_str!("schema.sql");

pub(crate) fn initialize_schema(conn: &Connection) -> DbResult<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    migrate_before_schema(conn)?;
    // Install new tables, indexes, views and triggers on existing databases too.
    conn.execute_batch(SCHEMA_SQL)?;
    conn.execute(
        "DELETE FROM code_artifacts WHERE expires_at <= ?1",
        [crate::codec::now_ms()],
    )?;
    migrate_workflow_retry_context(conn)?;
    migrate_legacy_approvals(conn)?;
    migrate_legacy_rules_memory(conn)?;
    Ok(())
}

fn migrate_workflow_retry_context(conn: &Connection) -> DbResult<()> {
    // Run after schema creation so even pre-artifact databases have node_artifacts.
    crate::tx::tx_immediate(conn, |conn| {
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('run_nodes')")?;
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let missing = |name: &str| !columns.iter().any(|col| col == name);
        if missing("retry_count") {
            conn.execute(
                "ALTER TABLE run_nodes ADD COLUMN retry_count INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if missing("attempt_count") {
            conn.execute(
                "ALTER TABLE run_nodes ADD COLUMN attempt_count INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if missing("last_retry_feedback") {
            conn.execute(
                "ALTER TABLE run_nodes ADD COLUMN last_retry_feedback TEXT",
                [],
            )?;
        }
        if missing("retry_count") || missing("attempt_count") {
            // Legacy attempt numbers restarted at one on resume. Count surviving artifacts
            // too, and account for failed commands already reset before the next dispatch.
            // Epochs alone also include cancellation, manual resets and agent failover.
            conn.execute(
                "UPDATE run_nodes AS n
                 SET attempt_count = MAX(n.attempt_count, a.highest, a.total),
                     retry_count = CASE WHEN n.kind = 'command'
                         THEN MAX(n.retry_count, a.highest - 1, MIN(a.failures, n.attempt_epoch - 1))
                         ELSE n.retry_count END
                 FROM (SELECT node_id, MAX(attempt) AS highest, COUNT(*) AS total,
                              SUM(verdict = 'fail') AS failures
                       FROM node_artifacts GROUP BY node_id) AS a
                 WHERE n.id = a.node_id",
                [],
            )?;
        }
        Ok(())
    })
}

fn migrate_before_schema(conn: &Connection) -> DbResult<()> {
    // Protect every existing title, including old automatically truncated titles.
    let needs_title_source: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('threads'))
            AND NOT EXISTS(SELECT 1 FROM pragma_table_info('threads') WHERE name='title_source')",
        [],
        |row| row.get(0),
    )?;
    if needs_title_source {
        conn.execute(
            "ALTER TABLE threads ADD COLUMN title_source TEXT NOT NULL DEFAULT 'manual'",
            [],
        )?;
    }

    // 1. Add nullable `tag` column to `messages` for follow-up Q&A badges without polluting `last_assistant_agent`.
    let has_messages: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='messages')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_messages {
        let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        if !cols.iter().any(|c| c == "tag") {
            conn.execute("ALTER TABLE messages ADD COLUMN tag TEXT", [])?;
        }
    }

    // 2. Make `events.run_id` and `events.thread_id` nullable so global PushEvents can persist seqs cleanly.
    let has_events: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='events')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_events {
        let mut stmt = conn.prepare("PRAGMA table_info(events)")?;
        let mut run_id_notnull = false;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(3)?)))? {
            if let Ok((name, notnull)) = row
                && name == "run_id"
                && notnull != 0
            {
                run_id_notnull = true;
            }
        }
        drop(stmt);
        if run_id_notnull {
            conn.pragma_update(None, "foreign_keys", "OFF")?;
            conn.execute_batch(
                "BEGIN TRANSACTION;
                 CREATE TABLE events_v2 (
                     seq          INTEGER PRIMARY KEY AUTOINCREMENT,
                     run_id       TEXT REFERENCES runs(id) ON DELETE CASCADE,
                     node_id      TEXT REFERENCES run_nodes(id) ON DELETE SET NULL,
                     thread_id    TEXT REFERENCES threads(id) ON DELETE CASCADE,
                     event_type   TEXT NOT NULL,
                     payload_json TEXT NOT NULL,
                     created_at   INTEGER NOT NULL
                 );
                 INSERT INTO events_v2 (seq, run_id, node_id, thread_id, event_type, payload_json, created_at)
                 SELECT seq, run_id, node_id, thread_id, event_type, payload_json, created_at FROM events;
                 DROP TABLE events;
                 ALTER TABLE events_v2 RENAME TO events;
                 CREATE INDEX IF NOT EXISTS idx_events_run_seq ON events(run_id, seq ASC);
                 CREATE INDEX IF NOT EXISTS idx_events_type_seq ON events(event_type, seq ASC);
                 COMMIT;",
            )?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
        }
    }

    // 3. Upgrade `native_bindings` to scoped bindings: UNIQUE(thread_id, scope_kind, scope_id, agent_id) + ledger_rev.
    let has_native_bindings: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='native_bindings')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_native_bindings {
        let mut stmt = conn.prepare("PRAGMA table_info(native_bindings)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        if !cols.iter().any(|c| c == "scope_kind") {
            conn.pragma_update(None, "foreign_keys", "OFF")?;
            conn.execute_batch(
                "BEGIN TRANSACTION;
                 CREATE TABLE native_bindings_v2 (
                     id                TEXT PRIMARY KEY NOT NULL,
                     thread_id         TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
                     scope_kind        TEXT NOT NULL DEFAULT 'main',
                     scope_id          TEXT NOT NULL DEFAULT '',
                     agent_id          TEXT NOT NULL,
                     native_session_id TEXT NOT NULL,
                     cwd               TEXT NOT NULL,
                     ledger_rev        INTEGER NOT NULL DEFAULT 0,
                     metadata_json     TEXT NOT NULL DEFAULT '{}',
                     last_used_at      INTEGER NOT NULL,
                     UNIQUE(thread_id, scope_kind, scope_id, agent_id)
                 );
                 INSERT INTO native_bindings_v2 (
                     id, thread_id, scope_kind, scope_id, agent_id,
                     native_session_id, cwd, ledger_rev, metadata_json, last_used_at
                 )
                 SELECT id, thread_id, 'main', '', agent_id,
                        native_session_id, cwd, 0, metadata_json, last_used_at
                 FROM native_bindings;
                 DROP TABLE native_bindings;
                 ALTER TABLE native_bindings_v2 RENAME TO native_bindings;
                 CREATE INDEX IF NOT EXISTS idx_native_bindings_thread_scope
                     ON native_bindings(thread_id, scope_kind, scope_id);
                 COMMIT;",
            )?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
        }
    }

    // 4. Extend `memory_items` with path/glob scopes, anchor files, freshness, auto_mode, confidence, supersedes, bilingual tags.
    let has_memory_items: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='memory_items')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_memory_items {
        let mut stmt = conn.prepare("PRAGMA table_info(memory_items)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let alters: &[(&str, &str)] = &[
            (
                "category",
                "ALTER TABLE memory_items ADD COLUMN category TEXT NOT NULL DEFAULT 'general'",
            ),
            (
                "path_globs_json",
                "ALTER TABLE memory_items ADD COLUMN path_globs_json TEXT NOT NULL DEFAULT '[]'",
            ),
            (
                "anchor_files_json",
                "ALTER TABLE memory_items ADD COLUMN anchor_files_json TEXT NOT NULL DEFAULT '[]'",
            ),
            (
                "freshness_state",
                "ALTER TABLE memory_items ADD COLUMN freshness_state TEXT NOT NULL DEFAULT 'fresh'",
            ),
            (
                "auto_mode",
                "ALTER TABLE memory_items ADD COLUMN auto_mode TEXT NOT NULL DEFAULT 'manual'",
            ),
            (
                "confidence",
                "ALTER TABLE memory_items ADD COLUMN confidence REAL",
            ),
            (
                "supersedes_memory_id",
                "ALTER TABLE memory_items ADD COLUMN supersedes_memory_id TEXT",
            ),
            (
                "tags_text",
                "ALTER TABLE memory_items ADD COLUMN tags_text TEXT NOT NULL DEFAULT ''",
            ),
        ];
        for (col, sql) in alters {
            if !cols.iter().any(|c| c == col) {
                conn.execute(sql, [])?;
            }
        }

        // Upgrade `memory_items_fts` to also index `tags_text` for cross-language bilingual FTS5 retrieval.
        let fts_sql: Option<String> = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='memory_items_fts'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(sql) = fts_sql
            && !sql.contains("tags_text")
        {
            conn.execute_batch(
                "BEGIN TRANSACTION;
                 DROP TRIGGER IF EXISTS memory_items_ai;
                 DROP TRIGGER IF EXISTS memory_items_ad;
                 DROP TRIGGER IF EXISTS memory_items_au;
                 DROP TABLE IF EXISTS memory_items_fts;
                 CREATE VIRTUAL TABLE memory_items_fts USING fts5(
                     memory_id UNINDEXED,
                     scope UNINDEXED,
                     workspace_id UNINDEXED,
                     content_md,
                     tags_text,
                     tokenize = 'unicode61'
                 );
                 INSERT INTO memory_items_fts(memory_id, scope, workspace_id, content_md, tags_text)
                 SELECT id, scope, COALESCE(workspace_id, ''), content_md, COALESCE(tags_text, '')
                 FROM memory_items;
                 COMMIT;",
            )?;
        }
    }

    // 5. Wave 2 additive columns on `attention_items` (`seen_at`, `axis_state`, `run_duration_ms`, `tool_calls_count`).
    let has_attention: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='attention_items')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_attention {
        let mut stmt = conn.prepare("PRAGMA table_info(attention_items)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let alters: &[(&str, &str)] = &[
            (
                "seen_at",
                "ALTER TABLE attention_items ADD COLUMN seen_at INTEGER",
            ),
            (
                "axis_state",
                "ALTER TABLE attention_items ADD COLUMN axis_state TEXT",
            ),
            (
                "run_duration_ms",
                "ALTER TABLE attention_items ADD COLUMN run_duration_ms INTEGER",
            ),
            (
                "tool_calls_count",
                "ALTER TABLE attention_items ADD COLUMN tool_calls_count INTEGER",
            ),
        ];
        for (col, sql) in alters {
            if !cols.iter().any(|c| c == col) {
                conn.execute(sql, [])?;
            }
        }
    }

    // 6. Wave 2 additive `sort_order` column on `thread_message_queue` for drag/reorder support.
    let has_queue: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='thread_message_queue')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_queue {
        let mut stmt = conn.prepare("PRAGMA table_info(thread_message_queue)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        if !cols.iter().any(|c| c == "sort_order") {
            conn.execute(
                "ALTER TABLE thread_message_queue ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
    }

    // 7. Wave 3 additive columns on `workflow_defs` for Cron 0-token fingerprint skip.
    let has_workflows: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='workflow_defs')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_workflows {
        let mut stmt = conn.prepare("PRAGMA table_info(workflow_defs)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        if !cols.iter().any(|c| c == "last_fingerprint") {
            conn.execute(
                "ALTER TABLE workflow_defs ADD COLUMN last_fingerprint TEXT",
                [],
            )?;
        }
        if !cols.iter().any(|c| c == "skip_if_unchanged") {
            conn.execute(
                "ALTER TABLE workflow_defs ADD COLUMN skip_if_unchanged INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
    }

    // 8. Phase 1 additive `risk_tier` column on `sub_runs` for PermissionRiskTier monotonic attenuation.
    let has_sub_runs: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sub_runs')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_sub_runs {
        let mut stmt = conn.prepare("PRAGMA table_info(sub_runs)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        if !cols.iter().any(|c| c == "risk_tier") {
            conn.execute("ALTER TABLE sub_runs ADD COLUMN risk_tier TEXT", [])?;
        }
    }

    // 9. Monotonic fencing tokens, recovery state and merge verification settings.
    let column_alters: &[(&str, &str, &str)] = &[
        (
            "workspaces",
            "merge_verify_enabled",
            "ALTER TABLE workspaces ADD COLUMN merge_verify_enabled INTEGER",
        ),
        (
            "runs",
            "resume_context_json",
            "ALTER TABLE runs ADD COLUMN resume_context_json TEXT",
        ),
        (
            "runs",
            "resume_checkpoint_json",
            "ALTER TABLE runs ADD COLUMN resume_checkpoint_json TEXT",
        ),
        (
            "threads",
            "active_run_epoch",
            "ALTER TABLE threads ADD COLUMN active_run_epoch INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "runs",
            "run_epoch",
            "ALTER TABLE runs ADD COLUMN run_epoch INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "runs",
            "waiting_reason_json",
            "ALTER TABLE runs ADD COLUMN waiting_reason_json TEXT",
        ),
        (
            "run_nodes",
            "attempt_epoch",
            "ALTER TABLE run_nodes ADD COLUMN attempt_epoch INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "run_nodes",
            "native_session_id",
            "ALTER TABLE run_nodes ADD COLUMN native_session_id TEXT",
        ),
        (
            "run_nodes",
            "native_session_slot_key",
            "ALTER TABLE run_nodes ADD COLUMN native_session_slot_key TEXT",
        ),
        (
            "run_nodes",
            "native_session_cwd",
            "ALTER TABLE run_nodes ADD COLUMN native_session_cwd TEXT",
        ),
        (
            "blob_store",
            "code_only",
            "ALTER TABLE blob_store ADD COLUMN code_only INTEGER NOT NULL DEFAULT 0 CHECK(code_only IN (0, 1))",
        ),
        (
            "mcp_audit_logs",
            "idempotency_key",
            "ALTER TABLE mcp_audit_logs ADD COLUMN idempotency_key TEXT",
        ),
        (
            "worktree_leases",
            "lease_epoch",
            "ALTER TABLE worktree_leases ADD COLUMN lease_epoch INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "messages",
            "preview_run_id",
            "ALTER TABLE messages ADD COLUMN preview_run_id TEXT REFERENCES runs(id) ON DELETE SET NULL",
        ),
        (
            "messages",
            "user_input",
            "ALTER TABLE messages ADD COLUMN user_input TEXT",
        ),
        (
            "messages",
            "latest_live_input",
            "ALTER TABLE messages ADD COLUMN latest_live_input TEXT",
        ),
        (
            "thread_message_queue",
            "drawing_options_json",
            "ALTER TABLE thread_message_queue ADD COLUMN drawing_options_json TEXT",
        ),
        (
            "thread_message_queue",
            "board_enabled",
            "ALTER TABLE thread_message_queue ADD COLUMN board_enabled INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "thread_message_queue",
            "user_input",
            "ALTER TABLE thread_message_queue ADD COLUMN user_input TEXT",
        ),
    ];
    for (table, col, alter_sql) in column_alters {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                params![table],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if exists {
            let pragma_sql = format!("PRAGMA table_info({table})");
            let mut stmt = conn.prepare(&pragma_sql)?;
            let cols: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            if !cols.iter().any(|c| c == col) {
                conn.execute(alter_sql, [])?;
            }
        }
    }

    // Existing ledgers may have been upgraded only partially before a restart.
    for (column, ddl) in [
        (
            "acceptance_criteria_json",
            "ALTER TABLE thread_ledgers ADD COLUMN acceptance_criteria_json TEXT NOT NULL DEFAULT '[]'",
        ),
        (
            "blocked_reason",
            "ALTER TABLE thread_ledgers ADD COLUMN blocked_reason TEXT",
        ),
    ] {
        let needs_column: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('thread_ledgers'))
                AND NOT EXISTS(SELECT 1 FROM pragma_table_info('thread_ledgers') WHERE name = ?1)",
            params![column],
            |row| row.get(0),
        )?;
        if needs_column {
            conn.execute(ddl, [])?;
        }
    }

    // 10. Phase 3 additive catalog columns on `mcp_tool_schemas` for 0ms restart progressive discovery.
    let has_mcp_schemas: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='mcp_tool_schemas')",
        [],
        |row| row.get(0),
    )?;
    if has_mcp_schemas {
        let mut stmt = conn.prepare("PRAGMA table_info(mcp_tool_schemas)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        if !cols.iter().any(|c| c == "description") {
            conn.execute(
                "ALTER TABLE mcp_tool_schemas ADD COLUMN description TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        if !cols.iter().any(|c| c == "input_schema_json") {
            conn.execute(
                "ALTER TABLE mcp_tool_schemas ADD COLUMN input_schema_json TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
    }

    Ok(())
}

/// Migrate any rows from legacy `approvals` table into `attention_items`, then drop `approvals`
/// so Legato maintains strictly one authoritative Inbox data source.
fn migrate_legacy_approvals(conn: &Connection) -> DbResult<()> {
    let has_approvals: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='approvals')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !has_approvals {
        return Ok(());
    }
    conn.execute_batch(
        "BEGIN TRANSACTION;
         INSERT OR IGNORE INTO attention_items (
             id, kind, blocking, status, version,
             workspace_id, workspace_name, thread_id, thread_title,
             run_id, node_id, agent_id, slot_key, slot_label, group_key,
             title, question, consequence, evidence_json, options_json,
             original_input, summary_json, summary_state, summary_error,
             decision_json, decided_by, delivery_state, delivery_error,
             resolver_ref, expire_reason, last_client_request_id, read_at,
             created_at, updated_at
         )
         SELECT
             a.id,
             a.kind,
             1,
             CASE a.status
                 WHEN 'approved' THEN 'resolved'
                 WHEN 'rejected' THEN 'resolved'
                 WHEN 'expired' THEN 'expired'
                 ELSE 'pending'
             END,
             1,
             t.workspace_id,
             COALESCE(w.name, a.workspace_label),
             a.thread_id,
             COALESCE(t.title, ''),
             a.run_id,
             a.node_id,
             r.primary_agent_id,
             NULL,
             NULL,
             a.run_id,
             a.title,
             a.summary,
             '',
             a.payload_json,
             '[]',
             COALESCE(r.prompt, ''),
             NULL,
             'none',
             NULL,
             a.decision_json,
             a.decided_by,
             CASE a.status
                 WHEN 'approved' THEN 'delivered'
                 WHEN 'rejected' THEN 'delivered'
                 ELSE 'none'
             END,
             NULL,
             a.node_id,
             CASE WHEN a.status = 'expired' THEN 'migrated_expired' ELSE NULL END,
             NULL,
             a.resolved_at,
             a.created_at,
             COALESCE(a.resolved_at, a.created_at)
         FROM approvals a
         JOIN threads t ON t.id = a.thread_id
         LEFT JOIN workspaces w ON w.id = t.workspace_id
         LEFT JOIN runs r ON r.id = a.run_id;
         DROP TABLE approvals;
         COMMIT;",
    )?;
    Ok(())
}

/// Migrate legacy `rules_memory` rows into `memory_items` + `memory_revisions`, then drop `rules_memory`.
/// Migration policy (§4.1):
/// - `global`  -> Personal + Memory (Local, Active)
/// - `project` -> Workspace + Rule (if `instruction`) or Memory (Local, Active); resolves
///   `scope_id` via workspaces / projects, falling back to the oldest workspace.
/// - `thread`  -> Archived (session memory retired in favor of pinned verbatim turns).
fn migrate_legacy_rules_memory(conn: &Connection) -> DbResult<()> {
    let has_legacy: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='rules_memory')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !has_legacy {
        return Ok(());
    }

    #[allow(clippy::type_complexity)]
    let legacy_rows: Vec<(
        String,
        String,
        Option<String>,
        String,
        String,
        String,
        i64,
        i64,
    )> = {
        let mut stmt = conn.prepare(
            "SELECT id, scope, scope_id, category, title, content_md, created_at, updated_at
             FROM rules_memory
             ORDER BY created_at ASC",
        )?;
        let mapped = stmt.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ))
        })?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };

    let default_ws: Option<String> = conn
        .query_row(
            "SELECT id FROM workspaces ORDER BY created_at ASC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;

    crate::tx::tx_immediate(conn, |conn| {
        for (id, scope_raw, scope_id, category, title, content_md, created_at, updated_at) in
            legacy_rows
        {
            let body = if !content_md.trim().is_empty() {
                content_md.trim().to_owned()
            } else {
                title.trim().to_owned()
            };
            if body.is_empty() {
                continue;
            }

            let (scope, workspace_id, kind, state) = match scope_raw.as_str() {
                "global" => (
                    MemoryScope::Personal,
                    None,
                    MemoryKind::Memory,
                    MemoryState::Active,
                ),
                "project" => {
                    let resolved_ws = resolve_legacy_workspace_id(
                        conn,
                        scope_id.as_deref(),
                        default_ws.as_deref(),
                    )?;
                    let kind = if category == "instruction" {
                        MemoryKind::Rule
                    } else {
                        MemoryKind::Memory
                    };
                    match resolved_ws {
                        Some(ws_id) => (
                            MemoryScope::Workspace,
                            Some(ws_id),
                            kind,
                            MemoryState::Active,
                        ),
                        None => (MemoryScope::Personal, None, kind, MemoryState::Active),
                    }
                }
                "thread" => {
                    let thread_ws = scope_id.as_deref().and_then(|tid| {
                        conn.query_row(
                            "SELECT workspace_id FROM threads WHERE id = ?1",
                            params![tid],
                            |row| row.get::<_, String>(0),
                        )
                        .optional()
                        .ok()
                        .flatten()
                    });
                    let ws = thread_ws.or_else(|| default_ws.clone());
                    let scope = if ws.is_some() {
                        MemoryScope::Workspace
                    } else {
                        MemoryScope::Personal
                    };
                    (scope, ws, MemoryKind::Memory, MemoryState::Archived)
                }
                _ => (
                    MemoryScope::Personal,
                    None,
                    MemoryKind::Memory,
                    MemoryState::Active,
                ),
            };

            let source_json = serde_json::to_string(&MemorySource::Manual)?;
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO memory_items (
                    id, scope, workspace_id, kind, storage, state,
                    content_md, source_json, last_used_at, use_count, rev,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, 'local', ?5, ?6, ?7, NULL, 0, 1, ?8, ?9)",
                params![
                    id,
                    enum_to_str(&scope)?,
                    workspace_id,
                    enum_to_str(&kind)?,
                    enum_to_str(&state)?,
                    body,
                    source_json,
                    created_at,
                    updated_at,
                ],
            )?;
            if inserted > 0 {
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, 1, ?2, ?3, 'migration', ?4)",
                    params![id, body, enum_to_str(&state)?, updated_at],
                )?;
            }
        }
        conn.execute("DROP TABLE rules_memory", [])?;
        Ok(())
    })
}

pub(crate) fn resolve_legacy_workspace_id(
    conn: &Connection,
    scope_id: Option<&str>,
    default_ws: Option<&str>,
) -> DbResult<Option<String>> {
    if let Some(sid) = scope_id.map(str::trim).filter(|s| !s.is_empty()) {
        let is_ws: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = ?1)",
                params![sid],
                |row| row.get(0),
            )
            .unwrap_or(false);
        if is_ws {
            return Ok(Some(sid.to_owned()));
        }
        if let Some(ws_id) = conn
            .query_row(
                "SELECT workspace_id FROM projects WHERE id = ?1",
                params![sid],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok(Some(ws_id));
        }
    }
    Ok(default_ws.map(str::to_owned))
}
