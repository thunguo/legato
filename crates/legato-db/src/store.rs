use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use legato_protocol::{
    AttentionAskMode, AttentionAskParams, AttentionAskStatus, AttentionDecision, AttentionItem,
    AttentionKind, AttentionLane, AttentionListParams, AttentionMessage, AttentionOption,
    AttentionResolveParams, AttentionStatus, AttentionSummary, AttentionSummaryState, ErrorCode,
    EventsReplayResult, IsolationMode, McpApprovalPolicy, McpAuditLogEntry, McpReferenceWarning,
    MemoryItem, MemoryKind, MemoryListParams, MemoryResolveSuggestionParams, MemoryRevision,
    MemoryScope, MemorySource, MemoryState, MemoryStorage, MemoryUpsertParams, Message,
    MessageRole, MessageSearchHit, NodeKind, NodeStatus, NoteDeliveryMode, Patch, PatchApplyStatus,
    PatchFileSummary, Project, PushEvent, ReviewComment, RpcError, RuleCategory, RuleMemory,
    RuleScope, Run, RunNode, RunShape, RunStatus, SequencedPushEvent, SnapshotSummary, Thread,
    VerificationStatus, WorkflowRecord, Workspace, WorkspaceMode,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

const SCHEMA_SQL: &str = include_str!("schema.sql");
const MAX_RETAINED_PUSH_EVENTS: i64 = 10_000;

/// Input descriptor for creating a new `AttentionItem` via `AttentionBus::raise`.
#[derive(Debug, Clone)]
pub struct NewAttentionItem {
    pub kind: AttentionKind,
    pub workspace_id: String,
    pub workspace_name: String,
    pub thread_id: String,
    pub thread_title: String,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub agent_id: Option<String>,
    pub slot_key: Option<String>,
    pub slot_label: Option<String>,
    pub group_key: Option<String>,
    pub title: String,
    pub question: String,
    pub consequence: String,
    pub evidence_json: String,
    pub options: Vec<AttentionOption>,
    pub original_input: String,
    pub summary: Option<AttentionSummary>,
    pub summary_state: AttentionSummaryState,
    pub resolver_ref: Option<String>,
}

/// Persisted outbox row for durable decision delivery.
#[derive(Debug, Clone)]
pub struct AttentionOutboxEntry {
    pub id: String,
    pub item_id: String,
    pub item_version: i64,
    pub client_request_id: String,
    pub payload_json: String,
    pub status: String,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub delivered_at: Option<i64>,
}

/// Result of atomically recording a user resolve decision into `attention_items` + `attention_outbox`.
#[derive(Debug, Clone)]
pub enum BeginResolveOutcome {
    Accepted {
        item: AttentionItem,
        outbox_id: String,
        decision: AttentionDecision,
    },
    IdempotentReplay {
        item: AttentionItem,
        outbox_id: String,
        outbox_status: String,
    },
    Conflict {
        latest_item: AttentionItem,
    },
}

/// Result of atomically recording a follow-up ask question on an `AttentionItem`.
#[derive(Debug, Clone)]
pub enum CreateAskOutcome {
    Created {
        item: AttentionItem,
        message: AttentionMessage,
    },
    IdempotentReplay {
        item: AttentionItem,
        message: AttentionMessage,
    },
    Conflict {
        latest_item: AttentionItem,
    },
}

#[derive(Debug, Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("lock poisoned")]
    LockPoisoned,
    #[error("not found: {0}")]
    NotFound(String),
    #[error("approval already resolved: {0}")]
    ApprovalAlreadyResolved(String),
    #[error("invalid input: {0}")]
    Invalid(String),
}

impl From<DbError> for RpcError {
    fn from(value: DbError) -> Self {
        match value {
            DbError::NotFound(msg) => RpcError::new(ErrorCode::NotFound, msg),
            DbError::ApprovalAlreadyResolved(id) => {
                RpcError::new(ErrorCode::ApprovalAlreadyResolved, id)
            }
            DbError::Invalid(msg) => RpcError::new(ErrorCode::InvalidParams, msg),
            DbError::Sqlite(err) => RpcError::new(ErrorCode::DatabaseError, err.to_string()),
            DbError::Serde(err) => RpcError::new(ErrorCode::InternalError, err.to_string()),
            DbError::LockPoisoned => {
                RpcError::new(ErrorCode::InternalError, "database lock poisoned")
            }
        }
    }
}

pub type DbResult<T> = Result<T, DbError>;

/// Thread-safe handle to the Legato v2 SQLite database (WAL + FTS5).
#[derive(Debug, Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

impl Store {
    /// Open or create a persistent SQLite database at `path` in WAL mode.
    pub fn open(path: impl AsRef<Path>) -> DbResult<Self> {
        let conn = Connection::open(path)?;
        Self::init_connection(conn)
    }

    /// Open an isolated in-memory SQLite database (for tests).
    pub fn open_in_memory() -> DbResult<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn)
    }

    fn init_connection(conn: Connection) -> DbResult<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        Self::migrate_before_schema(&conn)?;
        conn.execute_batch(SCHEMA_SQL)?;
        Self::migrate_legacy_approvals(&conn)?;
        Self::migrate_legacy_rules_memory(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Upgrade existing SQLite databases in-place before running `SCHEMA_SQL`.
    fn migrate_before_schema(conn: &Connection) -> DbResult<()> {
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

        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<()> = (|| {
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
                        let resolved_ws = Self::resolve_legacy_workspace_id(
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
                            Some(ws_id) => {
                                (MemoryScope::Workspace, Some(ws_id), kind, MemoryState::Active)
                            }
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
        })();
        match tx_res {
            Ok(()) => {
                conn.execute("COMMIT", [])?;
                Ok(())
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    fn resolve_legacy_workspace_id(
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

    fn lock(&self) -> DbResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| DbError::LockPoisoned)
    }

    /// List all non-internal base tables created by the schema (used by tests & diagnostics).
    pub fn list_core_tables(&self) -> DbResult<Vec<String>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table'
               AND name NOT LIKE 'sqlite_%'
               AND name NOT LIKE 'messages_fts%'
               AND name NOT LIKE 'memory_items_fts%'
             ORDER BY name ASC",
        )?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -----------------------------------------------------------------------
    // Workspaces & Projects
    // -----------------------------------------------------------------------

    pub fn create_workspace(
        &self,
        name: &str,
        root_path: &str,
        mode: WorkspaceMode,
        default_isolation: IsolationMode,
    ) -> DbResult<Workspace> {
        let conn = self.lock()?;
        let now = now_ms();
        let ws = Workspace {
            id: new_id("ws"),
            name: name.to_owned(),
            root_path: root_path.to_owned(),
            mode,
            default_isolation,
            created_at: now,
            updated_at: now,
        };
        conn.execute(
            "INSERT INTO workspaces (id, name, root_path, mode, default_isolation, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                ws.id,
                ws.name,
                ws.root_path,
                enum_to_str(&ws.mode)?,
                enum_to_str(&ws.default_isolation)?,
                ws.created_at,
                ws.updated_at,
            ],
        )?;
        Ok(ws)
    }

    pub fn get_workspace(&self, workspace_id: &str) -> DbResult<Workspace> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, name, root_path, mode, default_isolation, created_at, updated_at
             FROM workspaces WHERE id = ?1",
            params![workspace_id],
            map_workspace,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("workspace {workspace_id}")))
    }

    pub fn list_workspaces(&self) -> DbResult<Vec<Workspace>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, root_path, mode, default_isolation, created_at, updated_at
             FROM workspaces ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], map_workspace)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_workspace(&self, workspace_id: &str) -> DbResult<bool> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "DELETE FROM workspaces WHERE id = ?1",
            params![workspace_id],
        )?;
        Ok(changed > 0)
    }

    pub fn create_project(
        &self,
        workspace_id: &str,
        name: &str,
        path: &str,
        git_remote: Option<&str>,
        default_branch: Option<&str>,
    ) -> DbResult<Project> {
        let conn = self.lock()?;
        let now = now_ms();
        let project = Project {
            id: new_id("proj"),
            workspace_id: workspace_id.to_owned(),
            name: name.to_owned(),
            path: path.to_owned(),
            git_remote: git_remote.map(str::to_owned),
            default_branch: default_branch.map(str::to_owned),
            created_at: now,
            updated_at: now,
        };
        conn.execute(
            "INSERT INTO projects (id, workspace_id, name, path, git_remote, default_branch, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                project.id,
                project.workspace_id,
                project.name,
                project.path,
                project.git_remote,
                project.default_branch,
                project.created_at,
                project.updated_at,
            ],
        )?;
        Ok(project)
    }

    pub fn list_projects(&self, workspace_id: Option<&str>) -> DbResult<Vec<Project>> {
        let conn = self.lock()?;
        let mut results = Vec::new();
        if let Some(ws_id) = workspace_id {
            let mut stmt = conn.prepare(
                "SELECT id, workspace_id, name, path, git_remote, default_branch, created_at, updated_at
                 FROM projects WHERE workspace_id = ?1 ORDER BY created_at ASC",
            )?;
            for row in stmt.query_map(params![ws_id], map_project)? {
                results.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, workspace_id, name, path, git_remote, default_branch, created_at, updated_at
                 FROM projects ORDER BY created_at ASC",
            )?;
            for row in stmt.query_map([], map_project)? {
                results.push(row?);
            }
        }
        Ok(results)
    }

    // -----------------------------------------------------------------------
    // Threads & Messages (+ FTS5 Search)
    // -----------------------------------------------------------------------

    pub fn create_thread(
        &self,
        workspace_id: &str,
        project_id: Option<&str>,
        title: &str,
        mode: WorkspaceMode,
    ) -> DbResult<Thread> {
        let conn = self.lock()?;
        let now = now_ms();
        let thread = Thread {
            id: new_id("thr"),
            workspace_id: workspace_id.to_owned(),
            project_id: project_id.map(str::to_owned),
            title: title.to_owned(),
            mode,
            pinned: false,
            archived: false,
            active_run_id: None,
            created_at: now,
            updated_at: now,
        };
        conn.execute(
            "INSERT INTO threads (id, workspace_id, project_id, title, mode, pinned, archived, active_run_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, NULL, ?6, ?7)",
            params![
                thread.id,
                thread.workspace_id,
                thread.project_id,
                thread.title,
                enum_to_str(&thread.mode)?,
                thread.created_at,
                thread.updated_at,
            ],
        )?;
        Ok(thread)
    }

    pub fn get_thread(&self, thread_id: &str) -> DbResult<Thread> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, workspace_id, project_id, title, mode, pinned, archived, active_run_id, created_at, updated_at
             FROM threads WHERE id = ?1",
            params![thread_id],
            map_thread,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("thread {thread_id}")))
    }

    pub fn list_threads(
        &self,
        workspace_id: Option<&str>,
        include_archived: bool,
    ) -> DbResult<Vec<Thread>> {
        let conn = self.lock()?;
        let mut out = Vec::new();
        match (workspace_id, include_archived) {
            (Some(ws_id), true) => {
                let mut stmt = conn.prepare(
                    "SELECT id, workspace_id, project_id, title, mode, pinned, archived, active_run_id, created_at, updated_at
                     FROM threads WHERE workspace_id = ?1 ORDER BY pinned DESC, updated_at DESC",
                )?;
                for row in stmt.query_map(params![ws_id], map_thread)? {
                    out.push(row?);
                }
            }
            (Some(ws_id), false) => {
                let mut stmt = conn.prepare(
                    "SELECT id, workspace_id, project_id, title, mode, pinned, archived, active_run_id, created_at, updated_at
                     FROM threads WHERE workspace_id = ?1 AND archived = 0 ORDER BY pinned DESC, updated_at DESC",
                )?;
                for row in stmt.query_map(params![ws_id], map_thread)? {
                    out.push(row?);
                }
            }
            (None, true) => {
                let mut stmt = conn.prepare(
                    "SELECT id, workspace_id, project_id, title, mode, pinned, archived, active_run_id, created_at, updated_at
                     FROM threads ORDER BY pinned DESC, updated_at DESC",
                )?;
                for row in stmt.query_map([], map_thread)? {
                    out.push(row?);
                }
            }
            (None, false) => {
                let mut stmt = conn.prepare(
                    "SELECT id, workspace_id, project_id, title, mode, pinned, archived, active_run_id, created_at, updated_at
                     FROM threads WHERE archived = 0 ORDER BY pinned DESC, updated_at DESC",
                )?;
                for row in stmt.query_map([], map_thread)? {
                    out.push(row?);
                }
            }
        }
        Ok(out)
    }

    pub fn set_thread_active_run(&self, thread_id: &str, run_id: Option<&str>) -> DbResult<Thread> {
        let conn = self.lock()?;
        let now = now_ms();
        let changed = conn.execute(
            "UPDATE threads SET active_run_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![run_id, now, thread_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(format!("thread {thread_id}")));
        }
        drop(conn);
        self.get_thread(thread_id)
    }

    pub fn append_message(
        &self,
        thread_id: &str,
        run_id: Option<&str>,
        node_id: Option<&str>,
        role: MessageRole,
        agent_id: Option<&str>,
        content_md: &str,
    ) -> DbResult<Message> {
        self.append_tagged_message(thread_id, run_id, node_id, role, agent_id, content_md, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_tagged_message(
        &self,
        thread_id: &str,
        run_id: Option<&str>,
        node_id: Option<&str>,
        role: MessageRole,
        agent_id: Option<&str>,
        content_md: &str,
        tag: Option<&str>,
    ) -> DbResult<Message> {
        let conn = self.lock()?;
        let now = now_ms();
        let msg = Message {
            id: new_id("msg"),
            thread_id: thread_id.to_owned(),
            run_id: run_id.map(str::to_owned),
            node_id: node_id.map(str::to_owned),
            role,
            agent_id: agent_id.map(str::to_owned),
            content_md: content_md.to_owned(),
            tag: tag.map(str::to_owned),
            created_at: now,
        };
        conn.execute(
            "INSERT INTO messages (id, thread_id, run_id, node_id, role, agent_id, content_md, tag, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                msg.id,
                msg.thread_id,
                msg.run_id,
                msg.node_id,
                enum_to_str(&msg.role)?,
                msg.agent_id,
                msg.content_md,
                msg.tag,
                msg.created_at,
            ],
        )?;
        conn.execute(
            "UPDATE threads SET updated_at = ?1 WHERE id = ?2",
            params![now, thread_id],
        )?;
        Ok(msg)
    }

    pub fn list_messages(&self, thread_id: &str) -> DbResult<Vec<Message>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, run_id, node_id, role, agent_id, content_md, tag, created_at
             FROM messages WHERE thread_id = ?1 ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt
            .query_map(params![thread_id], map_message)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn last_assistant_agent(&self, thread_id: &str) -> DbResult<Option<String>> {
        let conn = self.lock()?;
        let agent = conn
            .query_row(
                "SELECT agent_id FROM messages
                 WHERE thread_id = ?1 AND role = 'assistant' AND agent_id IS NOT NULL AND tag IS NULL
                 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                params![thread_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(agent)
    }

    /// Full-text search across thread messages using SQLite FTS5 with CJK substring fallback.
    pub fn search_messages(&self, query: &str, limit: u32) -> DbResult<Vec<MessageSearchHit>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let capped_limit = i64::from(limit.clamp(1, 100));
        let conn = self.lock()?;

        // Try FTS5 MATCH first (fast tokenized search).
        let fts_query = format!("\"{}\"", trimmed.replace('"', "\"\""));
        let mut hits = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT m.id, m.thread_id, t.title,
                        snippet(messages_fts, 2, '[', ']', '...', 18),
                        m.created_at
                 FROM messages_fts
                 JOIN messages m ON m.id = messages_fts.message_id
                 JOIN threads t ON t.id = m.thread_id
                 WHERE messages_fts MATCH ?1
                 ORDER BY m.created_at DESC
                 LIMIT ?2",
            )?;
            for row in stmt.query_map(params![fts_query, capped_limit], |row| {
                Ok(MessageSearchHit {
                    message_id: row.get(0)?,
                    thread_id: row.get(1)?,
                    thread_title: row.get(2)?,
                    snippet: row.get(3)?,
                    created_at: row.get(4)?,
                })
            })? {
                hits.push(row?);
            }
        }

        // Fallback LIKE scan for CJK or partial-word substrings not split by unicode61.
        if hits.is_empty() {
            let pattern = format!("%{trimmed}%");
            let mut stmt = conn.prepare(
                "SELECT m.id, m.thread_id, t.title, m.content_md, m.created_at
                 FROM messages m
                 JOIN threads t ON t.id = m.thread_id
                 WHERE m.content_md LIKE ?1
                 ORDER BY m.created_at DESC
                 LIMIT ?2",
            )?;
            for row in stmt.query_map(params![pattern, capped_limit], |row| {
                let content: String = row.get(3)?;
                let snippet: String = content.chars().take(120).collect();
                Ok(MessageSearchHit {
                    message_id: row.get(0)?,
                    thread_id: row.get(1)?,
                    thread_title: row.get(2)?,
                    snippet,
                    created_at: row.get(4)?,
                })
            })? {
                hits.push(row?);
            }
        }

        Ok(hits)
    }

    // -----------------------------------------------------------------------
    // Runs, Run Nodes, Events & Snapshots
    // -----------------------------------------------------------------------

    pub fn create_run(
        &self,
        thread_id: &str,
        shape: RunShape,
        isolation_mode: IsolationMode,
        prompt: &str,
        primary_agent_id: Option<&str>,
        workflow_def_id: Option<&str>,
    ) -> DbResult<Run> {
        let conn = self.lock()?;
        let now = now_ms();
        let run = Run {
            id: new_id("run"),
            thread_id: thread_id.to_owned(),
            shape,
            status: RunStatus::Queued,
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
                id, thread_id, shape, status, isolation_mode, prompt,
                primary_agent_id, workflow_def_id, base_snapshot_id,
                summary_md, error_code, error_detail,
                started_at, finished_at, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL, NULL, NULL, NULL, NULL, ?9, ?10)",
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
    }

    pub fn get_run(&self, run_id: &str) -> DbResult<Run> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, thread_id, shape, status, isolation_mode, prompt,
                    primary_agent_id, workflow_def_id, base_snapshot_id,
                    summary_md, error_code, error_detail,
                    started_at, finished_at, created_at, updated_at
             FROM runs WHERE id = ?1",
            params![run_id],
            map_run,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("run {run_id}")))
    }

    pub fn list_runs(&self, thread_id: &str) -> DbResult<Vec<Run>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, shape, status, isolation_mode, prompt,
                    primary_agent_id, workflow_def_id, base_snapshot_id,
                    summary_md, error_code, error_detail,
                    started_at, finished_at, created_at, updated_at
             FROM runs WHERE thread_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map(params![thread_id], map_run)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn update_run_status(
        &self,
        run_id: &str,
        status: RunStatus,
        summary_md: Option<&str>,
        error_code: Option<&str>,
        error_detail: Option<&str>,
    ) -> DbResult<Run> {
        let conn = self.lock()?;
        let now = now_ms();
        let started_at = matches!(status, RunStatus::Running).then_some(now);
        let finished_at = matches!(
            status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        )
        .then_some(now);
        let changed = conn.execute(
            "UPDATE runs
             SET status = ?1,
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
        drop(conn);
        self.get_run(run_id)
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
        let conn = self.lock()?;
        let node = RunNode {
            id: new_id("node"),
            run_id: run_id.to_owned(),
            node_key: node_key.to_owned(),
            kind,
            label: label.to_owned(),
            agent_id: agent_id.map(str::to_owned),
            model: model.map(str::to_owned),
            status: NodeStatus::Pending,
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
                deps_json, worktree_path, input_text, output_md, exit_code,
                tokens_in, tokens_out, cost_usd, error_code, started_at, finished_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, '', NULL, 0, 0, 0.0, NULL, NULL, NULL)",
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
    }

    pub fn get_run_node(&self, node_id: &str) -> DbResult<RunNode> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, run_id, node_key, kind, label, agent_id, model, status,
                    deps_json, worktree_path, input_text, output_md, exit_code,
                    tokens_in, tokens_out, cost_usd, error_code, started_at, finished_at
             FROM run_nodes WHERE id = ?1",
            params![node_id],
            map_run_node,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("run_node {node_id}")))
    }

    pub fn list_run_nodes_for_run(&self, run_id: &str) -> DbResult<Vec<RunNode>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, run_id, node_key, kind, label, agent_id, model, status,
                    deps_json, worktree_path, input_text, output_md, exit_code,
                    tokens_in, tokens_out, cost_usd, error_code, started_at, finished_at
             FROM run_nodes WHERE run_id = ?1 ORDER BY rowid ASC",
        )?;
        let rows = stmt
            .query_map(params![run_id], map_run_node)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_run_nodes_for_thread(&self, thread_id: &str) -> DbResult<Vec<RunNode>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT n.id, n.run_id, n.node_key, n.kind, n.label, n.agent_id, n.model, n.status,
                    n.deps_json, n.worktree_path, n.input_text, n.output_md, n.exit_code,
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
    }

    pub fn update_run_node_worktree(
        &self,
        node_id: &str,
        worktree_path: &str,
    ) -> DbResult<RunNode> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "UPDATE run_nodes SET worktree_path = ?1 WHERE id = ?2",
            params![worktree_path, node_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(format!("run_node {node_id}")));
        }
        drop(conn);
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
        let conn = self.lock()?;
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
        drop(conn);
        self.get_run_node(node_id)
    }

    pub fn append_event(
        &self,
        run_id: &str,
        node_id: Option<&str>,
        thread_id: &str,
        event_type: &str,
        payload_json: &str,
    ) -> DbResult<i64> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO events (run_id, node_id, thread_id, event_type, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                run_id,
                node_id,
                thread_id,
                event_type,
                payload_json,
                now_ms()
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Return the highest persisted sequence number in `events` (0 if empty).
    pub fn max_event_seq(&self) -> DbResult<u64> {
        let conn = self.lock()?;
        let max_seq: Option<i64> =
            conn.query_row("SELECT MAX(seq) FROM events", [], |row| row.get(0))?;
        Ok(max_seq.and_then(|v| u64::try_from(v).ok()).unwrap_or(0))
    }

    /// Persist a durable `PushEvent` with a monotonic database-backed sequence number for `events.replay`.
    pub fn persist_push_event(
        &self,
        run_id: Option<&str>,
        node_id: Option<&str>,
        thread_id: Option<&str>,
        event: &PushEvent,
    ) -> DbResult<u64> {
        let payload = serde_json::to_string(event)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO events (run_id, node_id, thread_id, event_type, payload_json, created_at)
             VALUES (?1, ?2, ?3, 'push_event', ?4, ?5)",
            params![run_id, node_id, thread_id, payload, now_ms()],
        )?;
        let seq_i64 = conn.last_insert_rowid();
        // Keep the replay buffer bounded while preserving recent durable push history.
        if seq_i64 > MAX_RETAINED_PUSH_EVENTS && seq_i64 % 500 == 0 {
            let cutoff = seq_i64 - MAX_RETAINED_PUSH_EVENTS;
            let _ = conn.execute(
                "DELETE FROM events WHERE event_type = 'push_event' AND seq <= ?1",
                params![cutoff],
            );
        }
        Ok(u64::try_from(seq_i64).unwrap_or(0))
    }

    /// Replay persisted `PushEvent` frames strictly after `since_seq`.
    /// Sets `needs_snapshot = true` if the gap exceeds retained history or `limit`.
    pub fn replay_push_events(
        &self,
        since_seq: u64,
        limit: usize,
    ) -> DbResult<EventsReplayResult> {
        let conn = self.lock()?;
        let latest_seq: u64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM events WHERE event_type = 'push_event'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|v| u64::try_from(v).unwrap_or(0))?;
        let oldest_seq: u64 = conn
            .query_row(
                "SELECT COALESCE(MIN(seq), 0) FROM events WHERE event_type = 'push_event'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|v| u64::try_from(v).unwrap_or(0))?;

        if latest_seq == 0 || since_seq >= latest_seq {
            return Ok(EventsReplayResult {
                events: Vec::new(),
                latest_seq,
                oldest_seq,
                needs_snapshot: false,
            });
        }

        // If the client's cursor fell behind the oldest retained push event (and oldest_seq > 1),
        // or since_seq == 0 with more events than `limit`, instruct client to fall back to snapshot.
        if oldest_seq > 1 && since_seq + 1 < oldest_seq {
            return Ok(EventsReplayResult {
                events: Vec::new(),
                latest_seq,
                oldest_seq,
                needs_snapshot: true,
            });
        }

        let capped = limit.clamp(1, 2000);
        let since_i64 = i64::try_from(since_seq).unwrap_or(i64::MAX);
        let query_limit = i64::try_from(capped + 1).unwrap_or(2001);
        let mut stmt = conn.prepare(
            "SELECT seq, payload_json
             FROM events
             WHERE event_type = 'push_event' AND seq > ?1
             ORDER BY seq ASC
             LIMIT ?2",
        )?;
        let mut events = Vec::new();
        for row in stmt.query_map(params![since_i64, query_limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })? {
            let (seq_i64, payload) = row?;
            if let Ok(event) = serde_json::from_str::<PushEvent>(&payload) {
                events.push(SequencedPushEvent {
                    seq: u64::try_from(seq_i64).unwrap_or(0),
                    event,
                });
            }
        }
        let needs_snapshot = events.len() > capped;
        if needs_snapshot {
            events.truncate(capped);
        }
        Ok(EventsReplayResult {
            events,
            latest_seq,
            oldest_seq,
            needs_snapshot,
        })
    }

    pub fn update_run_base_snapshot(&self, run_id: &str, snapshot_id: &str) -> DbResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE runs SET base_snapshot_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![snapshot_id, now_ms(), run_id],
        )?;
        Ok(())
    }

    pub fn create_snapshot(
        &self,
        thread_id: &str,
        run_id: Option<&str>,
        kind: &str,
        git_head: Option<&str>,
        tree_manifest_json: &str,
    ) -> DbResult<String> {
        let conn = self.lock()?;
        let id = new_id("snap");
        conn.execute(
            "INSERT INTO snapshots (id, thread_id, run_id, kind, git_head, tree_manifest_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                thread_id,
                run_id,
                kind,
                git_head,
                tree_manifest_json,
                now_ms(),
            ],
        )?;
        Ok(id)
    }

    pub fn get_snapshot_manifest(&self, snapshot_id: &str) -> DbResult<(SnapshotSummary, String)> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, thread_id, run_id, kind, git_head, tree_manifest_json, created_at
             FROM snapshots WHERE id = ?1",
            params![snapshot_id],
            |row| {
                let manifest: String = row.get(5)?;
                let file_count = serde_json::from_str::<serde_json::Value>(&manifest)
                    .ok()
                    .and_then(|v| {
                        v.get("files")
                            .and_then(|f| f.as_object())
                            .map(serde_json::Map::len)
                    })
                    .unwrap_or(0);
                Ok((
                    SnapshotSummary {
                        id: row.get(0)?,
                        thread_id: row.get(1)?,
                        run_id: row.get(2)?,
                        kind: row.get(3)?,
                        git_head: row.get(4)?,
                        file_count,
                        created_at: row.get(6)?,
                    },
                    manifest,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("snapshot {snapshot_id}")))
    }

    pub fn list_snapshots(&self, thread_id: &str) -> DbResult<Vec<SnapshotSummary>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, run_id, kind, git_head, tree_manifest_json, created_at
             FROM snapshots WHERE thread_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map(params![thread_id], |row| {
                let manifest: String = row.get(5)?;
                let file_count = serde_json::from_str::<serde_json::Value>(&manifest)
                    .ok()
                    .and_then(|v| {
                        v.get("files")
                            .and_then(|f| f.as_object())
                            .map(serde_json::Map::len)
                    })
                    .unwrap_or(0);
                Ok(SnapshotSummary {
                    id: row.get(0)?,
                    thread_id: row.get(1)?,
                    run_id: row.get(2)?,
                    kind: row.get(3)?,
                    git_head: row.get(4)?,
                    file_count,
                    created_at: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -----------------------------------------------------------------------
    // Content-Addressed Blobs, Patches & Review Comments
    // -----------------------------------------------------------------------

    /// Store raw bytes in `blob_store` keyed by SHA-256 hex digest (deduplicated).
    pub fn put_blob(&self, bytes: &[u8]) -> DbResult<String> {
        let hash = sha256_hex(bytes);
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR IGNORE INTO blob_store (hash, size_bytes, content, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![hash, bytes.len() as i64, bytes, now_ms()],
        )?;
        Ok(hash)
    }

    pub fn get_blob(&self, hash: &str) -> DbResult<Vec<u8>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT content FROM blob_store WHERE hash = ?1",
            params![hash],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("blob {hash}")))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_patch(
        &self,
        run_id: &str,
        node_id: Option<&str>,
        thread_id: &str,
        title: &str,
        summary: &str,
        base_ref: Option<&str>,
        target_branch: Option<&str>,
        worktree_path: Option<&str>,
        diff_text: &str,
        files_changed: &[PatchFileSummary],
    ) -> DbResult<Patch> {
        let diff_blob_hash = self.put_blob(diff_text.as_bytes())?;
        let conn = self.lock()?;
        let now = now_ms();
        let patch = Patch {
            id: new_id("patch"),
            run_id: run_id.to_owned(),
            node_id: node_id.map(str::to_owned),
            thread_id: thread_id.to_owned(),
            title: title.to_owned(),
            summary: summary.to_owned(),
            base_ref: base_ref.map(str::to_owned),
            target_branch: target_branch.map(str::to_owned),
            worktree_path: worktree_path.map(str::to_owned),
            diff_blob_hash,
            files_changed: files_changed.to_vec(),
            verification_status: VerificationStatus::Pending,
            verification_log: None,
            apply_status: PatchApplyStatus::Draft,
            created_at: now,
            updated_at: now,
        };
        let files_json = serde_json::to_string(&patch.files_changed)?;
        conn.execute(
            "INSERT INTO patches (
                id, run_id, node_id, thread_id, title, summary,
                base_ref, target_branch, worktree_path, diff_blob_hash,
                files_changed_json, verification_status, verification_log,
                apply_status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL, ?13, ?14, ?15)",
            params![
                patch.id,
                patch.run_id,
                patch.node_id,
                patch.thread_id,
                patch.title,
                patch.summary,
                patch.base_ref,
                patch.target_branch,
                patch.worktree_path,
                patch.diff_blob_hash,
                files_json,
                enum_to_str(&patch.verification_status)?,
                enum_to_str(&patch.apply_status)?,
                patch.created_at,
                patch.updated_at,
            ],
        )?;
        Ok(patch)
    }

    pub fn get_patch(&self, patch_id: &str) -> DbResult<Patch> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, run_id, node_id, thread_id, title, summary,
                    base_ref, target_branch, worktree_path, diff_blob_hash,
                    files_changed_json, verification_status, verification_log,
                    apply_status, created_at, updated_at
             FROM patches WHERE id = ?1",
            params![patch_id],
            map_patch,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("patch {patch_id}")))
    }

    pub fn list_patches(&self, thread_id: &str) -> DbResult<Vec<Patch>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, run_id, node_id, thread_id, title, summary,
                    base_ref, target_branch, worktree_path, diff_blob_hash,
                    files_changed_json, verification_status, verification_log,
                    apply_status, created_at, updated_at
             FROM patches WHERE thread_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map(params![thread_id], map_patch)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_patches_for_run(&self, run_id: &str) -> DbResult<Vec<Patch>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, run_id, node_id, thread_id, title, summary,
                    base_ref, target_branch, worktree_path, diff_blob_hash,
                    files_changed_json, verification_status, verification_log,
                    apply_status, created_at, updated_at
             FROM patches WHERE run_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![run_id], map_patch)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn update_patch_verification(
        &self,
        patch_id: &str,
        status: VerificationStatus,
        log: Option<&str>,
    ) -> DbResult<Patch> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "UPDATE patches
             SET verification_status = ?1,
                 verification_log = COALESCE(?2, verification_log),
                 updated_at = ?3
             WHERE id = ?4",
            params![enum_to_str(&status)?, log, now_ms(), patch_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(format!("patch {patch_id}")));
        }
        drop(conn);
        self.get_patch(patch_id)
    }

    pub fn update_patch_apply_status(
        &self,
        patch_id: &str,
        status: PatchApplyStatus,
    ) -> DbResult<Patch> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "UPDATE patches SET apply_status = ?1, updated_at = ?2 WHERE id = ?3",
            params![enum_to_str(&status)?, now_ms(), patch_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(format!("patch {patch_id}")));
        }
        drop(conn);
        self.get_patch(patch_id)
    }

    pub fn add_review_comment(
        &self,
        patch_id: &str,
        file_path: &str,
        line_number: u32,
        author: &str,
        body: &str,
    ) -> DbResult<ReviewComment> {
        let conn = self.lock()?;
        let comment = ReviewComment {
            id: new_id("rc"),
            patch_id: patch_id.to_owned(),
            file_path: file_path.to_owned(),
            line_number,
            author: author.to_owned(),
            body: body.to_owned(),
            resolved: false,
            created_at: now_ms(),
        };
        conn.execute(
            "INSERT INTO review_comments (id, patch_id, file_path, line_number, author, body, resolved, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
            params![
                comment.id,
                comment.patch_id,
                comment.file_path,
                i64::from(comment.line_number),
                comment.author,
                comment.body,
                comment.created_at,
            ],
        )?;
        Ok(comment)
    }

    pub fn list_review_comments(&self, patch_id: &str) -> DbResult<Vec<ReviewComment>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, patch_id, file_path, line_number, author, body, resolved, created_at
             FROM review_comments WHERE patch_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![patch_id], |row| {
                let line: i64 = row.get(3)?;
                let resolved: i64 = row.get(6)?;
                Ok(ReviewComment {
                    id: row.get(0)?,
                    patch_id: row.get(1)?,
                    file_path: row.get(2)?,
                    line_number: u32::try_from(line).unwrap_or(0),
                    author: row.get(4)?,
                    body: row.get(5)?,
                    resolved: resolved != 0,
                    created_at: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -----------------------------------------------------------------------
    // Global Attention Bus (`attention_items`, `attention_messages`, `attention_outbox`)
    // -----------------------------------------------------------------------

    pub fn create_attention_item(&self, input: NewAttentionItem) -> DbResult<AttentionItem> {
        let conn = self.lock()?;
        let now = now_ms();
        let blocking = input.kind.is_blocking();
        let status = if blocking {
            AttentionStatus::Pending
        } else {
            AttentionStatus::Unread
        };
        let id = new_id("attn");
        let options_json = serde_json::to_string(&input.options)?;
        let summary_json = input
            .summary
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        conn.execute(
            "INSERT INTO attention_items (
                id, kind, blocking, status, version,
                workspace_id, workspace_name, thread_id, thread_title,
                run_id, node_id, agent_id, slot_key, slot_label, group_key,
                title, question, consequence, evidence_json, options_json,
                original_input, summary_json, summary_state, summary_error,
                decision_json, decided_by, delivery_state, delivery_error,
                resolver_ref, expire_reason, last_client_request_id, read_at,
                created_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, 1,
                ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18, ?19,
                ?20, ?21, ?22, NULL,
                NULL, NULL, 'none', NULL,
                ?23, NULL, NULL, NULL,
                ?24, ?24
             )",
            params![
                id,
                enum_to_str(&input.kind)?,
                i32::from(blocking),
                enum_to_str(&status)?,
                input.workspace_id,
                input.workspace_name,
                input.thread_id,
                input.thread_title,
                input.run_id,
                input.node_id,
                input.agent_id,
                input.slot_key,
                input.slot_label,
                input.group_key,
                input.title,
                input.question,
                input.consequence,
                input.evidence_json,
                options_json,
                input.original_input,
                summary_json,
                enum_to_str(&input.summary_state)?,
                input.resolver_ref,
                now,
            ],
        )?;
        drop(conn);
        self.get_attention_item(&id)
    }

    pub fn get_attention_item(&self, item_id: &str) -> DbResult<AttentionItem> {
        let conn = self.lock()?;
        get_attention_item_conn(&conn, item_id)
    }

    pub fn list_attention_items(
        &self,
        params_in: &AttentionListParams,
    ) -> DbResult<Vec<AttentionItem>> {
        let conn = self.lock()?;
        let blocking_filter: Option<i32> = params_in.lane.map(|lane| match lane {
            AttentionLane::Actionable => 1,
            AttentionLane::Activity => 0,
        });
        let status_filter = params_in.status.map(|s| enum_to_str(&s)).transpose()?;
        let include_resolved = i32::from(params_in.include_resolved);
        let mut stmt = conn.prepare(
            "SELECT id, kind, blocking, status, version,
                    workspace_id, workspace_name, thread_id, thread_title,
                    run_id, node_id, agent_id, slot_key, slot_label, group_key,
                    title, question, consequence, evidence_json, options_json,
                    original_input, summary_json, summary_state, summary_error,
                    decision_json, decided_by, delivery_state, delivery_error,
                    resolver_ref, expire_reason, read_at, created_at, updated_at
             FROM attention_items
             WHERE (?1 IS NULL OR blocking = ?1)
               AND (?2 IS NULL OR workspace_id = ?2)
               AND (?3 IS NULL OR thread_id = ?3)
               AND (?4 IS NULL OR status = ?4)
               AND (?5 = 1 OR blocking = 0 OR status NOT IN ('resolved', 'expired'))
             ORDER BY
               CASE WHEN blocking = 1 AND status IN ('pending', 'needs_redo', 'asking', 'awaiting_delivery') THEN 0 ELSE 1 END ASC,
               created_at DESC",
        )?;
        let mut items = stmt
            .query_map(
                params![
                    blocking_filter,
                    params_in.workspace_id,
                    params_in.thread_id,
                    status_filter,
                    include_resolved,
                ],
                map_attention_item,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        for item in &mut items {
            item.messages = list_attention_messages_conn(&conn, &item.id)?;
        }
        Ok(items)
    }

    pub fn count_actionable_attention(&self) -> DbResult<usize> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM attention_items
             WHERE blocking = 1 AND status IN ('pending', 'needs_redo')",
            [],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    pub fn count_unread_activity(&self) -> DbResult<usize> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM attention_items
             WHERE blocking = 0 AND status = 'unread'",
            [],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Atomically validate idempotency (`client_request_id`) and optimistic concurrency
    /// (`expected_version`), persist the user's explicit decision into `attention_items`,
    /// and enqueue a durable outbox record in `attention_outbox`.
    pub fn begin_attention_resolve(
        &self,
        p: &AttentionResolveParams,
        note_delivery: NoteDeliveryMode,
    ) -> DbResult<BeginResolveOutcome> {
        let conn = self.lock()?;
        // 1. Idempotency check by `client_request_id` in outbox.
        if let Some((outbox_id, existing_item_id, outbox_status)) = conn
            .query_row(
                "SELECT id, item_id, status FROM attention_outbox WHERE client_request_id = ?1",
                params![p.client_request_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
        {
            let item = get_attention_item_conn(&conn, &existing_item_id)?;
            return Ok(BeginResolveOutcome::IdempotentReplay {
                item,
                outbox_id,
                outbox_status,
            });
        }

        // 2. Load current item & enforce optimistic version + resolvable state.
        let current = get_attention_item_conn(&conn, &p.item_id)?;
        let resolvable = matches!(
            current.status,
            AttentionStatus::Pending | AttentionStatus::Asking | AttentionStatus::NeedsRedo
        );
        if !resolvable || current.version != p.expected_version {
            return Ok(BeginResolveOutcome::Conflict {
                latest_item: current,
            });
        }

        let decision = AttentionDecision {
            action: p.action,
            selected_option_ids: p.selected_option_ids.clone(),
            answer_text: p.answer_text.clone(),
            note: p.note.clone().filter(|s| !s.trim().is_empty()),
            note_delivery,
            chosen_node_id: p.chosen_node_id.clone(),
            client_request_id: Some(p.client_request_id.clone()),
        };
        let decision_json = serde_json::to_string(&decision)?;
        let next_version = current.version + 1;
        let outbox_id = new_id("outbox");
        let now = now_ms();
        let decided_by = p.decided_by.as_deref().unwrap_or("user");

        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<()> = (|| {
            let changed = conn.execute(
                "UPDATE attention_items
                 SET status = 'awaiting_delivery',
                     version = ?1,
                     decision_json = ?2,
                     decided_by = ?3,
                     delivery_state = 'queued',
                     delivery_error = NULL,
                     last_client_request_id = ?4,
                     updated_at = ?5
                 WHERE id = ?6 AND version = ?7",
                params![
                    next_version,
                    decision_json,
                    decided_by,
                    p.client_request_id,
                    now,
                    p.item_id,
                    p.expected_version,
                ],
            )?;
            if changed == 0 {
                return Err(DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows));
            }
            conn.execute(
                "INSERT INTO attention_outbox (
                    id, item_id, item_version, client_request_id, payload_json,
                    status, attempts, last_error, created_at, updated_at, delivered_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', 0, NULL, ?6, ?6, NULL)",
                params![
                    outbox_id,
                    p.item_id,
                    next_version,
                    p.client_request_id,
                    decision_json,
                    now,
                ],
            )?;
            Ok(())
        })();
        match tx_res {
            Ok(()) => {
                conn.execute("COMMIT", [])?;
            }
            Err(_) => {
                let _ = conn.execute("ROLLBACK", []);
                let latest = get_attention_item_conn(&conn, &p.item_id)?;
                return Ok(BeginResolveOutcome::Conflict {
                    latest_item: latest,
                });
            }
        }
        let updated = get_attention_item_conn(&conn, &p.item_id)?;
        Ok(BeginResolveOutcome::Accepted {
            item: updated,
            outbox_id,
            decision,
        })
    }

    /// Mark an outbox delivery acknowledged by the target resolver and transition item -> `resolved`.
    pub fn mark_outbox_delivered(&self, outbox_id: &str, item_id: &str) -> DbResult<AttentionItem> {
        let conn = self.lock()?;
        let now = now_ms();
        conn.execute(
            "UPDATE attention_outbox
             SET status = 'delivered', attempts = attempts + 1, last_error = NULL,
                 updated_at = ?1, delivered_at = ?1
             WHERE id = ?2",
            params![now, outbox_id],
        )?;
        conn.execute(
            "UPDATE attention_items
             SET status = 'resolved', delivery_state = 'delivered', delivery_error = NULL,
                 version = version + 1, read_at = COALESCE(read_at, ?1), updated_at = ?1
             WHERE id = ?2",
            params![now, item_id],
        )?;
        get_attention_item_conn(&conn, item_id)
    }

    /// Record a delivery error while keeping the outbox row retryable with the same `client_request_id`.
    pub fn mark_outbox_failed(
        &self,
        outbox_id: &str,
        item_id: &str,
        error: &str,
    ) -> DbResult<AttentionItem> {
        let conn = self.lock()?;
        let now = now_ms();
        conn.execute(
            "UPDATE attention_outbox
             SET status = 'failed', attempts = attempts + 1, last_error = ?1, updated_at = ?2
             WHERE id = ?3",
            params![error, now, outbox_id],
        )?;
        conn.execute(
            "UPDATE attention_items
             SET delivery_state = 'failed', delivery_error = ?1, version = version + 1, updated_at = ?2
             WHERE id = ?3",
            params![error, now, item_id],
        )?;
        get_attention_item_conn(&conn, item_id)
    }

    /// Update the persisted `note_delivery` mode on an item's decision after delivery finishes.
    pub fn update_decision_note_delivery(
        &self,
        item_id: &str,
        note_delivery: NoteDeliveryMode,
    ) -> DbResult<AttentionItem> {
        let conn = self.lock()?;
        let item = get_attention_item_conn(&conn, item_id)?;
        if let Some(mut dec) = item.decision {
            dec.note_delivery = note_delivery;
            let json = serde_json::to_string(&dec)?;
            conn.execute(
                "UPDATE attention_items SET decision_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![json, now_ms(), item_id],
            )?;
        }
        get_attention_item_conn(&conn, item_id)
    }

    pub fn list_pending_outbox(&self) -> DbResult<Vec<AttentionOutboxEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, item_id, item_version, client_request_id, payload_json,
                    status, attempts, last_error, created_at, updated_at, delivered_at
             FROM attention_outbox
             WHERE status IN ('pending', 'failed')
             ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AttentionOutboxEntry {
                    id: row.get(0)?,
                    item_id: row.get(1)?,
                    item_version: row.get(2)?,
                    client_request_id: row.get(3)?,
                    payload_json: row.get(4)?,
                    status: row.get(5)?,
                    attempts: row.get(6)?,
                    last_error: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                    delivered_at: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Atomically create a follow-up ask record (`bypass` or `queued`) with idempotency & version check.
    pub fn create_attention_ask(
        &self,
        p: &AttentionAskParams,
        responder_agent_id: Option<&str>,
        responder_slot_key: Option<&str>,
        mode: AttentionAskMode,
    ) -> DbResult<CreateAskOutcome> {
        let conn = self.lock()?;
        // 1. Idempotency check by `(item_id, client_request_id)`.
        if let Some(existing_msg) = conn
            .query_row(
                "SELECT id, item_id, question, responder_agent_id, responder_slot_key,
                        mode, status, answer_md, bypass_run_id, client_request_id,
                        created_at, answered_at
                 FROM attention_messages
                 WHERE item_id = ?1 AND client_request_id = ?2",
                params![p.item_id, p.client_request_id],
                map_attention_message,
            )
            .optional()?
        {
            let item = get_attention_item_conn(&conn, &p.item_id)?;
            return Ok(CreateAskOutcome::IdempotentReplay {
                item,
                message: existing_msg,
            });
        }

        let current = get_attention_item_conn(&conn, &p.item_id)?;
        let askable = matches!(
            current.status,
            AttentionStatus::Pending | AttentionStatus::Asking | AttentionStatus::NeedsRedo
        );
        if !askable || current.version != p.expected_version {
            return Ok(CreateAskOutcome::Conflict {
                latest_item: current,
            });
        }

        let msg_id = new_id("amsg");
        let init_status = match mode {
            AttentionAskMode::Bypass => AttentionAskStatus::Running,
            AttentionAskMode::Queued => AttentionAskStatus::Queued,
        };
        let next_item_status = match mode {
            AttentionAskMode::Bypass => AttentionStatus::Asking,
            AttentionAskMode::Queued => AttentionStatus::Asking,
        };
        let now = now_ms();

        conn.execute(
            "INSERT INTO attention_messages (
                id, item_id, question, responder_agent_id, responder_slot_key,
                mode, status, answer_md, bypass_run_id, client_request_id,
                created_at, answered_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL, ?8, ?9, NULL)",
            params![
                msg_id,
                p.item_id,
                p.question,
                responder_agent_id,
                responder_slot_key,
                enum_to_str(&mode)?,
                enum_to_str(&init_status)?,
                p.client_request_id,
                now,
            ],
        )?;
        conn.execute(
            "UPDATE attention_items
             SET status = ?1, version = version + 1, updated_at = ?2
             WHERE id = ?3",
            params![enum_to_str(&next_item_status)?, now, p.item_id],
        )?;
        let item = get_attention_item_conn(&conn, &p.item_id)?;
        let msg = get_attention_message_conn(&conn, &msg_id)?;
        Ok(CreateAskOutcome::Created { item, message: msg })
    }

    pub fn complete_attention_ask(
        &self,
        message_id: &str,
        status: AttentionAskStatus,
        answer_md: Option<&str>,
        bypass_run_id: Option<&str>,
    ) -> DbResult<(AttentionItem, AttentionMessage)> {
        let conn = self.lock()?;
        let now = now_ms();
        let existing = get_attention_message_conn(&conn, message_id)?;
        conn.execute(
            "UPDATE attention_messages
             SET status = ?1,
                 answer_md = COALESCE(?2, answer_md),
                 bypass_run_id = COALESCE(?3, bypass_run_id),
                 answered_at = CASE WHEN ?1 IN ('answered', 'failed') THEN ?4 ELSE answered_at END
             WHERE id = ?5",
            params![
                enum_to_str(&status)?,
                answer_md,
                bypass_run_id,
                now,
                message_id,
            ],
        )?;
        // Return item from `asking` back to `pending` once answered or failed (if not already resolved/expired).
        conn.execute(
            "UPDATE attention_items
             SET status = 'pending', version = version + 1, updated_at = ?1
             WHERE id = ?2 AND status = 'asking'",
            params![now, existing.item_id],
        )?;
        let item = get_attention_item_conn(&conn, &existing.item_id)?;
        let msg = get_attention_message_conn(&conn, message_id)?;
        Ok((item, msg))
    }

    pub fn list_queued_asks_for_thread(&self, thread_id: &str) -> DbResult<Vec<AttentionMessage>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT m.id, m.item_id, m.question, m.responder_agent_id, m.responder_slot_key,
                    m.mode, m.status, m.answer_md, m.bypass_run_id, m.client_request_id,
                    m.created_at, m.answered_at
             FROM attention_messages m
             JOIN attention_items i ON i.id = m.item_id
             WHERE i.thread_id = ?1 AND m.mode = 'queued' AND m.status = 'queued'
             ORDER BY m.created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![thread_id], map_attention_message)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn update_attention_summary(
        &self,
        item_id: &str,
        state: AttentionSummaryState,
        summary: Option<&AttentionSummary>,
        error: Option<&str>,
    ) -> DbResult<AttentionItem> {
        let conn = self.lock()?;
        let summary_json = summary.map(serde_json::to_string).transpose()?;
        let now = now_ms();
        conn.execute(
            "UPDATE attention_items
             SET summary_state = ?1,
                 summary_json = COALESCE(?2, summary_json),
                 summary_error = ?3,
                 version = version + 1,
                 updated_at = ?4
             WHERE id = ?5",
            params![enum_to_str(&state)?, summary_json, error, now, item_id],
        )?;
        get_attention_item_conn(&conn, item_id)
    }

    pub fn mark_attention_read(&self, item_ids: &[String]) -> DbResult<(usize, usize)> {
        let conn = self.lock()?;
        let now = now_ms();
        let mut updated = 0usize;
        for id in item_ids {
            let changed = conn.execute(
                "UPDATE attention_items
                 SET status = CASE WHEN blocking = 0 AND status = 'unread' THEN 'read' ELSE status END,
                     read_at = COALESCE(read_at, ?1),
                     updated_at = ?1
                 WHERE id = ?2 AND (read_at IS NULL OR (blocking = 0 AND status = 'unread'))",
                params![now, id],
            )?;
            updated += changed;
        }
        let unread: i64 = conn.query_row(
            "SELECT COUNT(*) FROM attention_items WHERE blocking = 0 AND status = 'unread'",
            [],
            |row| row.get(0),
        )?;
        Ok((updated, usize::try_from(unread).unwrap_or(0)))
    }

    pub fn expire_attention_item(&self, item_id: &str, reason: &str) -> DbResult<AttentionItem> {
        let conn = self.lock()?;
        let now = now_ms();
        conn.execute(
            "UPDATE attention_items
             SET status = 'expired', expire_reason = ?1, version = version + 1, updated_at = ?2
             WHERE id = ?3 AND blocking = 1 AND status NOT IN ('resolved', 'expired')",
            params![reason, now, item_id],
        )?;
        get_attention_item_conn(&conn, item_id)
    }

    pub fn mark_attention_needs_redo(
        &self,
        item_id: &str,
        reason: &str,
    ) -> DbResult<AttentionItem> {
        let conn = self.lock()?;
        let now = now_ms();
        conn.execute(
            "UPDATE attention_items
             SET status = 'needs_redo', expire_reason = ?1, version = version + 1, updated_at = ?2
             WHERE id = ?3 AND blocking = 1 AND status NOT IN ('resolved', 'expired')",
            params![reason, now, item_id],
        )?;
        get_attention_item_conn(&conn, item_id)
    }

    pub fn list_non_terminal_blocking_attention(&self) -> DbResult<Vec<AttentionItem>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, blocking, status, version,
                    workspace_id, workspace_name, thread_id, thread_title,
                    run_id, node_id, agent_id, slot_key, slot_label, group_key,
                    title, question, consequence, evidence_json, options_json,
                    original_input, summary_json, summary_state, summary_error,
                    decision_json, decided_by, delivery_state, delivery_error,
                    resolver_ref, expire_reason, read_at, created_at, updated_at
             FROM attention_items
             WHERE blocking = 1 AND status NOT IN ('resolved', 'expired')
             ORDER BY created_at ASC",
        )?;
        let mut items = stmt
            .query_map([], map_attention_item)?
            .collect::<Result<Vec<_>, _>>()?;
        for item in &mut items {
            item.messages = list_attention_messages_conn(&conn, &item.id)?;
        }
        Ok(items)
    }

    pub fn list_pending_similar_attention(
        &self,
        thread_id: &str,
        kind: AttentionKind,
        exclude_id: &str,
    ) -> DbResult<Vec<AttentionItem>> {
        let conn = self.lock()?;
        let kind_str = enum_to_str(&kind)?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, blocking, status, version,
                    workspace_id, workspace_name, thread_id, thread_title,
                    run_id, node_id, agent_id, slot_key, slot_label, group_key,
                    title, question, consequence, evidence_json, options_json,
                    original_input, summary_json, summary_state, summary_error,
                    decision_json, decided_by, delivery_state, delivery_error,
                    resolver_ref, expire_reason, read_at, created_at, updated_at
             FROM attention_items
             WHERE thread_id = ?1 AND kind = ?2 AND id != ?3
               AND blocking = 1 AND status IN ('pending', 'needs_redo')
             ORDER BY created_at ASC",
        )?;
        let mut items = stmt
            .query_map(params![thread_id, kind_str, exclude_id], map_attention_item)?
            .collect::<Result<Vec<_>, _>>()?;
        for item in &mut items {
            item.messages = list_attention_messages_conn(&conn, &item.id)?;
        }
        Ok(items)
    }

    // -----------------------------------------------------------------------
    // Rules & Memory (`memory_items` + `memory_revisions` + FTS5)
    // -----------------------------------------------------------------------

    /// Monotonic global revision counter across all memory mutations (used for HotResume deltas).
    pub fn current_memory_rev(&self) -> DbResult<i64> {
        let conn = self.lock()?;
        let seq: i64 = conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM memory_revisions",
            [],
            |row| row.get(0),
        )?;
        Ok(seq)
    }

    pub fn get_memory_item(&self, id: &str) -> DbResult<MemoryItem> {
        let conn = self.lock()?;
        get_memory_item_conn(&conn, id)
    }

    pub fn list_memory_items(&self, p: &MemoryListParams) -> DbResult<Vec<MemoryItem>> {
        let conn = self.lock()?;
        let scope_str = p.scope.map(|s| enum_to_str(&s)).transpose()?;
        let kind_str = p.kind.map(|k| enum_to_str(&k)).transpose()?;
        let state_str = p.state.map(|s| enum_to_str(&s)).transpose()?;
        let ws_id = p
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut stmt = conn.prepare(
            "SELECT id, scope, workspace_id, kind, storage, state,
                    content_md, source_json, last_used_at, use_count, rev,
                    created_at, updated_at
             FROM memory_items
             WHERE (?1 IS NULL OR scope = ?1)
               AND (?2 IS NULL OR (scope = 'personal' AND ?1 IS NULL) OR workspace_id = ?2)
               AND (?3 IS NULL OR kind = ?3)
               AND (
                    (?4 IS NOT NULL AND state = ?4)
                    OR (?4 IS NULL AND state != 'archived')
               )
             ORDER BY
               CASE state WHEN 'suggested' THEN 0 ELSE 1 END ASC,
               CASE kind WHEN 'rule' THEN 0 ELSE 1 END ASC,
               updated_at DESC",
        )?;
        let mut items = stmt
            .query_map(params![scope_str, ws_id, kind_str, state_str], map_memory_item)?
            .collect::<Result<Vec<_>, _>>()?;

        // If searching by query, keep items matching either FTS5 or case-insensitive substring.
        if let Some(q) = p.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let fts_ids = search_memory_fts_ids(&conn, q);
            let q_lower = q.to_lowercase();
            items.retain(|item| {
                fts_ids.contains_key(&item.id) || item.content_md.to_lowercase().contains(&q_lower)
            });
            items.sort_by(|a, b| {
                let sa = fts_ids.get(&a.id).copied().unwrap_or(0.0);
                let sb = fts_ids.get(&b.id).copied().unwrap_or(0.0);
                sb.partial_cmp(&sa)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });
        }
        Ok(items)
    }

    pub fn upsert_memory_item(
        &self,
        p: &MemoryUpsertParams,
        changed_by: &str,
    ) -> DbResult<MemoryItem> {
        let content = p.content_md.trim();
        if content.is_empty() {
            return Err(DbError::Invalid("memory content cannot be empty".into()));
        }
        let (workspace_id, storage) = match p.scope {
            MemoryScope::Personal => (None, MemoryStorage::Local),
            MemoryScope::Workspace => {
                let ws = p
                    .workspace_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        DbError::Invalid(
                            "workspace_id is required when scope is workspace".into(),
                        )
                    })?
                    .to_owned();
                let requested_storage = p.storage.unwrap_or(MemoryStorage::Local);
                let storage = if p.kind == MemoryKind::Rule {
                    requested_storage
                } else {
                    MemoryStorage::Local
                };
                (Some(ws), storage)
            }
        };

        let conn = self.lock()?;
        let now = now_ms();
        let scope_str = enum_to_str(&p.scope)?;
        let kind_str = enum_to_str(&p.kind)?;
        let storage_str = enum_to_str(&storage)?;

        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<MemoryItem> = (|| {
            if let Some(existing_id) = p.id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && let Ok(existing) = get_memory_item_conn(&conn, existing_id)
            {
                let next_rev = existing.rev + 1;
                conn.execute(
                    "UPDATE memory_items
                     SET scope = ?1,
                         workspace_id = ?2,
                         kind = ?3,
                         storage = ?4,
                         state = 'active',
                         content_md = ?5,
                         rev = ?6,
                         updated_at = ?7
                     WHERE id = ?8",
                    params![
                        scope_str,
                        workspace_id,
                        kind_str,
                        storage_str,
                        content,
                        i64::from(next_rev),
                        now,
                        existing_id,
                    ],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, ?2, ?3, 'active', ?4, ?5)",
                    params![existing_id, i64::from(next_rev), content, changed_by, now],
                )?;
                return get_memory_item_conn(&conn, existing_id);
            }

            let id = p
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| new_id("mem"));
            let source = p.source.clone().unwrap_or(MemorySource::Manual);
            let source_json = serde_json::to_string(&source)?;
            conn.execute(
                "INSERT INTO memory_items (
                    id, scope, workspace_id, kind, storage, state,
                    content_md, source_json, last_used_at, use_count, rev,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 'active', ?6, ?7, NULL, 0, 1, ?8, ?8)",
                params![
                    id,
                    scope_str,
                    workspace_id,
                    kind_str,
                    storage_str,
                    content,
                    source_json,
                    now,
                ],
            )?;
            conn.execute(
                "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                 VALUES (?1, 1, ?2, 'active', ?3, ?4)",
                params![id, content, changed_by, now],
            )?;
            get_memory_item_conn(&conn, &id)
        })();

        match tx_res {
            Ok(item) => {
                conn.execute("COMMIT", [])?;
                Ok(item)
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    /// Soft-delete a memory item (archives it & records a revision so `undo_memory_item` can restore it).
    pub fn delete_memory_item(&self, id: &str, changed_by: &str) -> DbResult<Option<MemoryItem>> {
        let conn = self.lock()?;
        let existing = match get_memory_item_conn(&conn, id) {
            Ok(item) => item,
            Err(DbError::NotFound(_)) => return Ok(None),
            Err(err) => return Err(err),
        };
        let next_rev = existing.rev + 1;
        let now = now_ms();
        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<MemoryItem> = (|| {
            conn.execute(
                "UPDATE memory_items
                 SET state = 'archived', rev = ?1, updated_at = ?2
                 WHERE id = ?3",
                params![i64::from(next_rev), now, id],
            )?;
            conn.execute(
                "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                 VALUES (?1, ?2, ?3, 'archived', ?4, ?5)",
                params![id, i64::from(next_rev), existing.content_md, changed_by, now],
            )?;
            get_memory_item_conn(&conn, id)
        })();
        match tx_res {
            Ok(item) => {
                conn.execute("COMMIT", [])?;
                Ok(Some(item))
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    /// Undo either a soft-delete (restores from `archived` to `active`) or the latest content edit
    /// (rolls back `content_md` to the previous revision). Always appends a monotonic revision row.
    pub fn undo_memory_item(&self, id: &str, changed_by: &str) -> DbResult<(MemoryItem, bool)> {
        let conn = self.lock()?;
        let current = get_memory_item_conn(&conn, id)?;
        let revisions = list_memory_revisions_conn(&conn, id)?;
        let now = now_ms();
        let next_rev = current.rev + 1;

        if current.state == MemoryState::Archived {
            let restore_content = revisions
                .iter()
                .find(|r| r.state != MemoryState::Archived)
                .map(|r| r.content_md.clone())
                .unwrap_or_else(|| current.content_md.clone());
            conn.execute("BEGIN IMMEDIATE", [])?;
            let tx_res: DbResult<MemoryItem> = (|| {
                conn.execute(
                    "UPDATE memory_items
                     SET state = 'active', content_md = ?1, rev = ?2, updated_at = ?3
                     WHERE id = ?4",
                    params![restore_content, i64::from(next_rev), now, id],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, ?2, ?3, 'active', ?4, ?5)",
                    params![id, i64::from(next_rev), restore_content, changed_by, now],
                )?;
                get_memory_item_conn(&conn, id)
            })();
            return match tx_res {
                Ok(item) => {
                    conn.execute("COMMIT", [])?;
                    Ok((item, true))
                }
                Err(err) => {
                    let _ = conn.execute("ROLLBACK", []);
                    Err(err)
                }
            };
        }

        // Active item: roll back to the previous revision with different content (or the second latest rev).
        let previous = revisions
            .iter()
            .skip(1)
            .find(|r| r.state == MemoryState::Active && r.content_md != current.content_md)
            .or_else(|| {
                revisions
                    .iter()
                    .skip(1)
                    .find(|r| r.content_md != current.content_md)
            })
            .ok_or_else(|| DbError::Invalid(format!("memory {id} has no previous revision")))?
            .clone();

        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<MemoryItem> = (|| {
            conn.execute(
                "UPDATE memory_items
                 SET state = 'active', content_md = ?1, rev = ?2, updated_at = ?3
                 WHERE id = ?4",
                params![previous.content_md, i64::from(next_rev), now, id],
            )?;
            conn.execute(
                "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                 VALUES (?1, ?2, ?3, 'active', ?4, ?5)",
                params![id, i64::from(next_rev), previous.content_md, changed_by, now],
            )?;
            get_memory_item_conn(&conn, id)
        })();
        match tx_res {
            Ok(item) => {
                conn.execute("COMMIT", [])?;
                Ok((item, false))
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    pub fn list_memory_revisions(&self, memory_id: &str) -> DbResult<Vec<MemoryRevision>> {
        let conn = self.lock()?;
        list_memory_revisions_conn(&conn, memory_id)
    }

    /// Create a `Suggested` memory item (used by `legato_remember`).
    /// Strictly enforces D2: NEVER creates an `Active` item, caps at 3 suggestions per run,
    /// and deduplicates against existing non-archived items.
    pub fn create_suggested_memory(
        &self,
        scope: MemoryScope,
        workspace_id: Option<&str>,
        kind: MemoryKind,
        content_md: &str,
        source: MemorySource,
        run_id: Option<&str>,
    ) -> DbResult<Option<MemoryItem>> {
        let content = content_md.trim();
        if content.is_empty() {
            return Ok(None);
        }
        let ws = match scope {
            MemoryScope::Personal => None,
            MemoryScope::Workspace => workspace_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        };
        let effective_scope = if scope == MemoryScope::Workspace && ws.is_none() {
            MemoryScope::Personal
        } else {
            scope
        };

        let conn = self.lock()?;
        // Cap at 3 suggestions per run.
        if let Some(rid) = run_id.filter(|s| !s.is_empty()) {
            let needle = format!("\"run_id\":\"{rid}\"");
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM memory_items WHERE source_json LIKE ?1",
                params![format!("%{needle}%")],
                |row| row.get(0),
            )?;
            if count >= 3 {
                return Ok(None);
            }
        }

        // Deduplicate against active or already-suggested items in Personal or same workspace.
        let normalized = normalize_memory_text(content);
        let existing_texts: Vec<String> = {
            let mut stmt = conn.prepare(
                "SELECT content_md FROM memory_items
                 WHERE state != 'archived'
                   AND (scope = 'personal' OR (?1 IS NOT NULL AND workspace_id = ?1))",
            )?;
            let mapped = stmt.query_map(params![ws], |row| row.get::<_, String>(0))?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };
        if existing_texts
            .iter()
            .any(|t| normalize_memory_text(t) == normalized)
        {
            return Ok(None);
        }

        let id = new_id("mem");
        let now = now_ms();
        let source_json = serde_json::to_string(&source)?;
        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<MemoryItem> = (|| {
            conn.execute(
                "INSERT INTO memory_items (
                    id, scope, workspace_id, kind, storage, state,
                    content_md, source_json, last_used_at, use_count, rev,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, 'local', 'suggested', ?5, ?6, NULL, 0, 1, ?7, ?7)",
                params![
                    id,
                    enum_to_str(&effective_scope)?,
                    ws,
                    enum_to_str(&kind)?,
                    content,
                    source_json,
                    now,
                ],
            )?;
            conn.execute(
                "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                 VALUES (?1, 1, ?2, 'suggested', 'agent_suggested', ?3)",
                params![id, content, now],
            )?;
            get_memory_item_conn(&conn, &id)
        })();
        match tx_res {
            Ok(item) => {
                conn.execute("COMMIT", [])?;
                Ok(Some(item))
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    /// Accept (with optional overrides & optional replacement of conflicting item) or dismiss a suggestion.
    pub fn resolve_memory_suggestion(
        &self,
        p: &MemoryResolveSuggestionParams,
    ) -> DbResult<MemoryItem> {
        let conn = self.lock()?;
        let current = get_memory_item_conn(&conn, &p.id)?;
        if current.state != MemoryState::Suggested {
            return Err(DbError::Invalid(format!(
                "memory {} is not in suggested state",
                p.id
            )));
        }
        let now = now_ms();
        let next_rev = current.rev + 1;

        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<MemoryItem> = (|| {
            if !p.accept {
                conn.execute(
                    "UPDATE memory_items
                     SET state = 'archived', rev = ?1, updated_at = ?2
                     WHERE id = ?3",
                    params![i64::from(next_rev), now, current.id],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, ?2, ?3, 'archived', 'user_dismiss', ?4)",
                    params![current.id, i64::from(next_rev), current.content_md, now],
                )?;
                return get_memory_item_conn(&conn, &current.id);
            }

            let scope = p.scope.unwrap_or(current.scope);
            let kind = p.kind.unwrap_or(current.kind);
            let content = p
                .content_md
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&current.content_md)
                .to_owned();
            let (workspace_id, storage) = match scope {
                MemoryScope::Personal => (None, MemoryStorage::Local),
                MemoryScope::Workspace => {
                    let ws = p
                        .workspace_id
                        .as_deref()
                        .or(current.workspace_id.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            DbError::Invalid("workspace_id required for workspace memory".into())
                        })?
                        .to_owned();
                    let requested = p.storage.unwrap_or(current.storage);
                    let storage = if kind == MemoryKind::Rule {
                        requested
                    } else {
                        MemoryStorage::Local
                    };
                    (Some(ws), storage)
                }
            };

            if let Some(replace_id) = p
                .replace_memory_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != current.id)
                && let Ok(old_item) = get_memory_item_conn(&conn, replace_id)
            {
                let old_next_rev = old_item.rev + 1;
                conn.execute(
                    "UPDATE memory_items SET state = 'archived', rev = ?1, updated_at = ?2 WHERE id = ?3",
                    params![i64::from(old_next_rev), now, old_item.id],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, ?2, ?3, 'archived', 'replaced_by_suggestion', ?4)",
                    params![old_item.id, i64::from(old_next_rev), old_item.content_md, now],
                )?;
            }

            conn.execute(
                "UPDATE memory_items
                 SET scope = ?1,
                     workspace_id = ?2,
                     kind = ?3,
                     storage = ?4,
                     state = 'active',
                     content_md = ?5,
                     rev = ?6,
                     updated_at = ?7
                 WHERE id = ?8",
                params![
                    enum_to_str(&scope)?,
                    workspace_id,
                    enum_to_str(&kind)?,
                    enum_to_str(&storage)?,
                    content,
                    i64::from(next_rev),
                    now,
                    current.id,
                ],
            )?;
            conn.execute(
                "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                 VALUES (?1, ?2, ?3, 'active', 'user_accept', ?4)",
                params![current.id, i64::from(next_rev), content, now],
            )?;
            get_memory_item_conn(&conn, &current.id)
        })();
        match tx_res {
            Ok(item) => {
                conn.execute("COMMIT", [])?;
                Ok(item)
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    /// Strict workspace-isolated active rules for prompt injection (§4.3).
    /// NEVER returns `Suggested` or `Archived`, and NEVER leaks rules from other workspaces.
    pub fn list_active_rules_for_workspace(
        &self,
        workspace_id: &str,
        excluded_ids: &[String],
    ) -> DbResult<Vec<MemoryItem>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, scope, workspace_id, kind, storage, state,
                    content_md, source_json, last_used_at, use_count, rev,
                    created_at, updated_at
             FROM memory_items
             WHERE state = 'active'
               AND kind = 'rule'
               AND (scope = 'personal' OR (scope = 'workspace' AND workspace_id = ?1))
             ORDER BY
               CASE scope WHEN 'personal' THEN 0 ELSE 1 END ASC,
               created_at ASC",
        )?;
        let mut items = stmt
            .query_map(params![workspace_id], map_memory_item)?
            .collect::<Result<Vec<_>, _>>()?;
        if !excluded_ids.is_empty() {
            items.retain(|i| !excluded_ids.iter().any(|e| e == &i.id));
        }
        Ok(items)
    }

    /// Strict workspace-isolated active memories ranked by FTS5 + CJK/token overlap + recency/usage,
    /// capped at `max_items` and `token_budget` (§4.3, fixes B4).
    pub fn rank_active_memories_for_prompt(
        &self,
        workspace_id: &str,
        prompt: &str,
        excluded_ids: &[String],
        max_items: usize,
        token_budget: usize,
    ) -> DbResult<Vec<MemoryItem>> {
        if max_items == 0 || token_budget == 0 {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, scope, workspace_id, kind, storage, state,
                    content_md, source_json, last_used_at, use_count, rev,
                    created_at, updated_at
             FROM memory_items
             WHERE state = 'active'
               AND kind = 'memory'
               AND (scope = 'personal' OR (scope = 'workspace' AND workspace_id = ?1))
             ORDER BY updated_at DESC",
        )?;
        let mut candidates = stmt
            .query_map(params![workspace_id], map_memory_item)?
            .collect::<Result<Vec<_>, _>>()?;
        if !excluded_ids.is_empty() {
            candidates.retain(|i| !excluded_ids.iter().any(|e| e == &i.id));
        }
        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        let trimmed_prompt = prompt.trim();
        let fts_scores = if trimmed_prompt.is_empty() {
            std::collections::HashMap::new()
        } else {
            search_memory_fts_ids(&conn, trimmed_prompt)
        };
        let prompt_terms = extract_relevance_terms(trimmed_prompt);
        let now = now_ms();

        let mut scored: Vec<(MemoryItem, f64, f64)> = candidates
            .into_iter()
            .map(|item| {
                let fts = fts_scores.get(&item.id).copied().unwrap_or(0.0);
                let lex = compute_lexical_overlap(&prompt_terms, &item.content_md);
                let relevance = fts + lex;
                let ws_bonus = if relevance > 0.0 && item.scope == MemoryScope::Workspace {
                    0.35
                } else {
                    0.0
                };
                let use_bonus = ((1.0 + f64::from(item.use_count)).ln()) * 0.12;
                let recency_bonus = item
                    .last_used_at
                    .or(Some(item.updated_at))
                    .map(|ts| {
                        let age_days = ((now - ts).max(0) as f64) / 86_400_000.0;
                        0.25 / (1.0 + age_days / 7.0)
                    })
                    .unwrap_or(0.0);
                let total = relevance + ws_bonus + use_bonus + recency_bonus;
                (item, relevance, total)
            })
            .collect();

        scored.sort_by(|a, b| {
            b.2.partial_cmp(&a.2)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.0.updated_at.cmp(&a.0.updated_at))
        });

        let has_prompt = !trimmed_prompt.is_empty();
        let any_relevant = scored.iter().any(|(_, rel, _)| *rel > 0.0);

        let mut selected = Vec::new();
        let mut used_tokens = 0usize;
        for (item, relevance, _) in scored {
            if selected.len() >= max_items {
                break;
            }
            if has_prompt && any_relevant && relevance <= 0.0 {
                break;
            }
            if has_prompt && !any_relevant && selected.len() >= 3 {
                break;
            }
            let est = estimate_memory_tokens(&item.content_md);
            if used_tokens + est > token_budget {
                continue;
            }
            used_tokens += est;
            selected.push(item);
        }
        Ok(selected)
    }

    /// Return all personal or workspace-scoped items that changed after `since_seq` (excluding `Suggested`),
    /// for compact HotResume delta injection (§4.3, fixes B5).
    pub fn list_memory_changes_since(
        &self,
        workspace_id: &str,
        since_seq: i64,
    ) -> DbResult<Vec<(MemoryItem, String)>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT m.id, m.scope, m.workspace_id, m.kind, m.storage, m.state,
                    m.content_md, m.source_json, m.last_used_at, m.use_count, m.rev,
                    m.created_at, m.updated_at,
                    MAX(r.seq) AS max_seq
             FROM memory_items m
             JOIN memory_revisions r ON r.memory_id = m.id
             WHERE r.seq > ?1
               AND r.changed_by != 'agent_suggested'
               AND m.state != 'suggested'
               AND (m.scope = 'personal' OR (m.scope = 'workspace' AND m.workspace_id = ?2))
             GROUP BY m.id
             ORDER BY max_seq ASC",
        )?;
        let rows = stmt
            .query_map(params![since_seq, workspace_id], |row| {
                let item = map_memory_item(row)?;
                let action = if item.state == MemoryState::Archived {
                    "removed".to_owned()
                } else if item.rev <= 1 {
                    "added".to_owned()
                } else {
                    "updated".to_owned()
                };
                Ok((item, action))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Record injection usage without bumping `memory_revisions` (so HotResume delta doesn't trigger).
    pub fn record_memory_usage(&self, ids: &[String]) -> DbResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let conn = self.lock()?;
        let now = now_ms();
        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<()> = (|| {
            for id in ids {
                conn.execute(
                    "UPDATE memory_items
                     SET last_used_at = ?1, use_count = use_count + 1
                     WHERE id = ?2 AND state = 'active'",
                    params![now, id],
                )?;
            }
            Ok(())
        })();
        match tx_res {
            Ok(()) => {
                conn.execute("COMMIT", [])?;
                Ok(())
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    /// Reconcile `SharedAgentsMd` workspace rules with the bullets parsed from `AGENTS.md` managed block.
    /// Returns `true` if any database row was added, updated, or archived.
    pub fn sync_shared_agents_md_rules(
        &self,
        workspace_id: &str,
        bullets: &[String],
    ) -> DbResult<bool> {
        let desired: Vec<String> = bullets
            .iter()
            .map(|b| b.trim().to_owned())
            .filter(|b| !b.is_empty())
            .collect();
        let conn = self.lock()?;
        let existing: Vec<MemoryItem> = {
            let mut stmt = conn.prepare(
                "SELECT id, scope, workspace_id, kind, storage, state,
                        content_md, source_json, last_used_at, use_count, rev,
                        created_at, updated_at
                 FROM memory_items
                 WHERE scope = 'workspace'
                   AND workspace_id = ?1
                   AND kind = 'rule'
                   AND storage = 'shared_agents_md'
                   AND state = 'active'
                 ORDER BY created_at ASC",
            )?;
            let mapped = stmt.query_map(params![workspace_id], map_memory_item)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };

        let existing_texts: Vec<&str> = existing.iter().map(|i| i.content_md.trim()).collect();
        let desired_refs: Vec<&str> = desired.iter().map(String::as_str).collect();
        if existing_texts == desired_refs {
            return Ok(false);
        }

        let now = now_ms();
        let source_json = serde_json::to_string(&MemorySource::Imported {
            path: "AGENTS.md".to_owned(),
        })?;
        let mut remaining_existing: Vec<MemoryItem> = existing;

        conn.execute("BEGIN IMMEDIATE", [])?;
        let tx_res: DbResult<()> = (|| {
            for bullet in &desired {
                if let Some(pos) = remaining_existing
                    .iter()
                    .position(|item| item.content_md.trim() == bullet.as_str())
                {
                    remaining_existing.remove(pos);
                } else {
                    let id = new_id("mem");
                    conn.execute(
                        "INSERT INTO memory_items (
                            id, scope, workspace_id, kind, storage, state,
                            content_md, source_json, last_used_at, use_count, rev,
                            created_at, updated_at
                         ) VALUES (?1, 'workspace', ?2, 'rule', 'shared_agents_md', 'active', ?3, ?4, NULL, 0, 1, ?5, ?5)",
                        params![id, workspace_id, bullet, source_json, now],
                    )?;
                    conn.execute(
                        "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                         VALUES (?1, 1, ?2, 'active', 'agents_md_sync', ?3)",
                        params![id, bullet, now],
                    )?;
                }
            }
            for removed in remaining_existing {
                let next_rev = removed.rev + 1;
                conn.execute(
                    "UPDATE memory_items SET state = 'archived', rev = ?1, updated_at = ?2 WHERE id = ?3",
                    params![i64::from(next_rev), now, removed.id],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, ?2, ?3, 'archived', 'agents_md_sync', ?4)",
                    params![removed.id, i64::from(next_rev), removed.content_md, now],
                )?;
            }
            Ok(())
        })();
        match tx_res {
            Ok(()) => {
                conn.execute("COMMIT", [])?;
                Ok(true)
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    /// List active `SharedAgentsMd` rules for a workspace in deterministic order (used when writing AGENTS.md).
    pub fn list_shared_agents_md_rules(&self, workspace_id: &str) -> DbResult<Vec<MemoryItem>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, scope, workspace_id, kind, storage, state,
                    content_md, source_json, last_used_at, use_count, rev,
                    created_at, updated_at
             FROM memory_items
             WHERE scope = 'workspace'
               AND workspace_id = ?1
               AND kind = 'rule'
               AND storage = 'shared_agents_md'
               AND state = 'active'
             ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![workspace_id], map_memory_item)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -----------------------------------------------------------------------
    // Legacy `rule.*` compatibility shims backed by `memory_items`
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_rule(
        &self,
        id: Option<&str>,
        scope: RuleScope,
        scope_id: Option<&str>,
        category: RuleCategory,
        title: &str,
        content_md: &str,
        pinned: bool,
        source_run_id: Option<&str>,
    ) -> DbResult<RuleMemory> {
        let t = title.trim();
        let c = content_md.trim();
        let body = if !t.is_empty() && !c.is_empty() && !c.starts_with(t) {
            format!("{t}: {c}")
        } else if !c.is_empty() {
            c.to_owned()
        } else {
            t.to_owned()
        };
        let (mem_scope, workspace_id) = match scope {
            RuleScope::Global => (MemoryScope::Personal, None),
            RuleScope::Project | RuleScope::Thread => {
                let resolved_ws = {
                    let conn = self.lock()?;
                    let default_ws: Option<String> = conn
                        .query_row(
                            "SELECT id FROM workspaces ORDER BY created_at ASC LIMIT 1",
                            [],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Self::resolve_legacy_workspace_id(&conn, scope_id, default_ws.as_deref())?
                };
                match resolved_ws {
                    Some(ws) => (MemoryScope::Workspace, Some(ws)),
                    None => (MemoryScope::Personal, None),
                }
            }
        };
        let kind = if category == RuleCategory::Instruction {
            MemoryKind::Rule
        } else {
            MemoryKind::Memory
        };
        let source = match source_run_id {
            Some(rid) => MemorySource::AgentSuggested {
                agent_id: String::new(),
                run_id: rid.to_owned(),
                thread_id: String::new(),
            },
            None => MemorySource::Manual,
        };
        let item = self.upsert_memory_item(
            &MemoryUpsertParams {
                id: id.map(str::to_owned),
                scope: mem_scope,
                workspace_id,
                kind,
                storage: Some(MemoryStorage::Local),
                content_md: body,
                source: Some(source),
            },
            "legacy_rule_rpc",
        )?;
        let mut legacy = memory_item_to_legacy_rule(&item);
        legacy.category = category;
        legacy.pinned = pinned;
        if let Some(run_id) = source_run_id {
            legacy.source_run_id = Some(run_id.to_owned());
        }
        Ok(legacy)
    }

    pub fn list_rules(
        &self,
        scope: Option<RuleScope>,
        scope_id: Option<&str>,
    ) -> DbResult<Vec<RuleMemory>> {
        let mem_scope = scope.map(|s| match s {
            RuleScope::Global => MemoryScope::Personal,
            RuleScope::Project | RuleScope::Thread => MemoryScope::Workspace,
        });
        let resolved_ws = if let Some(sid) = scope_id.map(str::trim).filter(|s| !s.is_empty()) {
            let conn = self.lock()?;
            Self::resolve_legacy_workspace_id(&conn, Some(sid), None)?.or_else(|| Some(sid.to_owned()))
        } else {
            None
        };
        let items = self.list_memory_items(&MemoryListParams {
            scope: mem_scope,
            workspace_id: resolved_ws,
            kind: None,
            state: Some(MemoryState::Active),
            query: None,
        })?;
        Ok(items.iter().map(memory_item_to_legacy_rule).collect())
    }

    pub fn delete_rule(&self, rule_id: &str) -> DbResult<bool> {
        Ok(self.delete_memory_item(rule_id, "legacy_rule_rpc")?.is_some())
    }

    // -----------------------------------------------------------------------
    // Native Bindings & Workflow Definitions
    // -----------------------------------------------------------------------

    pub fn upsert_native_binding(
        &self,
        thread_id: &str,
        agent_id: &str,
        native_session_id: &str,
        cwd: &str,
        metadata_json: &str,
    ) -> DbResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO native_bindings (id, thread_id, agent_id, native_session_id, cwd, metadata_json, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(thread_id, agent_id) DO UPDATE SET
                native_session_id = excluded.native_session_id,
                cwd = excluded.cwd,
                metadata_json = excluded.metadata_json,
                last_used_at = excluded.last_used_at",
            params![
                new_id("bind"),
                thread_id,
                agent_id,
                native_session_id,
                cwd,
                metadata_json,
                now_ms(),
            ],
        )?;
        Ok(())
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
        let conn = self.lock()?;
        let binding = conn
            .query_row(
                "SELECT native_session_id, metadata_json FROM native_bindings WHERE thread_id = ?1 AND agent_id = ?2",
                params![thread_id, agent_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(binding)
    }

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
        let conn = self.lock()?;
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
    }

    pub fn list_workflows(&self) -> DbResult<Vec<WorkflowRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, workspace_id, name, description, yaml_source,
                    schedule_cron, schedule_enabled, next_run_at, created_at, updated_at
             FROM workflow_defs ORDER BY updated_at DESC",
        )?;
        let rows = stmt
            .query_map([], map_workflow)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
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

    // -----------------------------------------------------------------------
    // MCP Audit Logs
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn insert_mcp_audit_log(
        &self,
        server_id: &str,
        server_name: &str,
        tool_name: &str,
        namespaced_name: &str,
        workspace_id: Option<&str>,
        thread_id: Option<&str>,
        run_id: Option<&str>,
        node_id: Option<&str>,
        agent_id: Option<&str>,
        approval_policy: McpApprovalPolicy,
        approval_outcome: &str,
        attention_item_id: Option<&str>,
        arguments_json: &str,
        is_error: bool,
        error_message: Option<&str>,
        duration_ms: u64,
    ) -> DbResult<McpAuditLogEntry> {
        let conn = self.lock()?;
        let id = new_id("mcpa");
        let created_at = now_ms();
        let policy_str = enum_to_str(&approval_policy)?;
        conn.execute(
            "INSERT INTO mcp_audit_logs (
                id, server_id, server_name, tool_name, namespaced_name,
                workspace_id, thread_id, run_id, node_id, agent_id,
                approval_policy, approval_outcome, attention_item_id,
                arguments_json, is_error, error_message, duration_ms, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                id,
                server_id,
                server_name,
                tool_name,
                namespaced_name,
                workspace_id,
                thread_id,
                run_id,
                node_id,
                agent_id,
                policy_str,
                approval_outcome,
                attention_item_id,
                arguments_json,
                i64::from(is_error),
                error_message,
                i64::try_from(duration_ms).unwrap_or(i64::MAX),
                created_at
            ],
        )?;
        Ok(McpAuditLogEntry {
            id,
            server_id: server_id.to_owned(),
            server_name: server_name.to_owned(),
            tool_name: tool_name.to_owned(),
            namespaced_name: namespaced_name.to_owned(),
            workspace_id: workspace_id.map(str::to_owned),
            thread_id: thread_id.map(str::to_owned),
            run_id: run_id.map(str::to_owned),
            node_id: node_id.map(str::to_owned),
            agent_id: agent_id.map(str::to_owned),
            approval_policy,
            approval_outcome: approval_outcome.to_owned(),
            attention_item_id: attention_item_id.map(str::to_owned),
            arguments_json: arguments_json.to_owned(),
            is_error,
            error_message: error_message.map(str::to_owned),
            duration_ms,
            created_at,
        })
    }

    pub fn list_mcp_audit_logs(
        &self,
        server_id: Option<&str>,
        workspace_id: Option<&str>,
        run_id: Option<&str>,
        limit: u32,
    ) -> DbResult<Vec<McpAuditLogEntry>> {
        let conn = self.lock()?;
        let cap = i64::from(limit.clamp(1, 500));
        let mut stmt = conn.prepare(
            "SELECT id, server_id, server_name, tool_name, namespaced_name,
                    workspace_id, thread_id, run_id, node_id, agent_id,
                    approval_policy, approval_outcome, attention_item_id,
                    arguments_json, is_error, error_message, duration_ms, created_at
             FROM mcp_audit_logs
             WHERE (?1 IS NULL OR server_id = ?1)
               AND (?2 IS NULL OR workspace_id = ?2)
               AND (?3 IS NULL OR run_id = ?3)
             ORDER BY created_at DESC
             LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(params![server_id, workspace_id, run_id, cap], |row| {
                let policy_raw: String = row.get(10)?;
                let is_err: i64 = row.get(14)?;
                let dur: i64 = row.get(16)?;
                Ok(McpAuditLogEntry {
                    id: row.get(0)?,
                    server_id: row.get(1)?,
                    server_name: row.get(2)?,
                    tool_name: row.get(3)?,
                    namespaced_name: row.get(4)?,
                    workspace_id: row.get(5)?,
                    thread_id: row.get(6)?,
                    run_id: row.get(7)?,
                    node_id: row.get(8)?,
                    agent_id: row.get(9)?,
                    approval_policy: str_to_enum(&policy_raw)?,
                    approval_outcome: row.get(11)?,
                    attention_item_id: row.get(12)?,
                    arguments_json: row.get(13)?,
                    is_error: is_err != 0,
                    error_message: row.get(15)?,
                    duration_ms: u64::try_from(dur.max(0)).unwrap_or(0),
                    created_at: row.get(17)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

// ---------------------------------------------------------------------------
// Internal helpers & row mappers
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4().simple())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn enum_to_str<T: Serialize>(value: &T) -> DbResult<String> {
    let serialized = serde_json::to_string(value)?;
    Ok(serialized.trim_matches('"').to_owned())
}

fn str_to_enum<T: for<'de> Deserialize<'de>>(raw: &str) -> rusqlite::Result<T> {
    let quoted = serde_json::to_string(raw)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    serde_json::from_str(&quoted).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })
}

fn map_workspace(row: &Row<'_>) -> rusqlite::Result<Workspace> {
    let mode: String = row.get(3)?;
    let isolation: String = row.get(4)?;
    Ok(Workspace {
        id: row.get(0)?,
        name: row.get(1)?,
        root_path: row.get(2)?,
        mode: str_to_enum(&mode)?,
        default_isolation: str_to_enum(&isolation)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn map_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        path: row.get(3)?,
        git_remote: row.get(4)?,
        default_branch: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn map_thread(row: &Row<'_>) -> rusqlite::Result<Thread> {
    let mode: String = row.get(4)?;
    let pinned: i64 = row.get(5)?;
    let archived: i64 = row.get(6)?;
    Ok(Thread {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        project_id: row.get(2)?,
        title: row.get(3)?,
        mode: str_to_enum(&mode)?,
        pinned: pinned != 0,
        archived: archived != 0,
        active_run_id: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn map_run(row: &Row<'_>) -> rusqlite::Result<Run> {
    let shape: String = row.get(2)?;
    let status: String = row.get(3)?;
    let isolation: String = row.get(4)?;
    Ok(Run {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        shape: str_to_enum(&shape)?,
        status: str_to_enum(&status)?,
        isolation_mode: str_to_enum(&isolation)?,
        prompt: row.get(5)?,
        primary_agent_id: row.get(6)?,
        workflow_def_id: row.get(7)?,
        base_snapshot_id: row.get(8)?,
        summary_md: row.get(9)?,
        error_code: row.get(10)?,
        error_detail: row.get(11)?,
        started_at: row.get(12)?,
        finished_at: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn map_run_node(row: &Row<'_>) -> rusqlite::Result<RunNode> {
    let kind: String = row.get(3)?;
    let status: String = row.get(7)?;
    let deps_json: String = row.get(8)?;
    let deps: Vec<String> = serde_json::from_str(&deps_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, Box::new(err))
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
        deps,
        worktree_path: row.get(9)?,
        input_text: row.get(10)?,
        output_md: row.get(11)?,
        exit_code: row.get(12)?,
        tokens_in: row.get(13)?,
        tokens_out: row.get(14)?,
        cost_usd: row.get(15)?,
        error_code: row.get(16)?,
        started_at: row.get(17)?,
        finished_at: row.get(18)?,
    })
}

fn map_message(row: &Row<'_>) -> rusqlite::Result<Message> {
    let role: String = row.get(4)?;
    Ok(Message {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        run_id: row.get(2)?,
        node_id: row.get(3)?,
        role: str_to_enum(&role)?,
        agent_id: row.get(5)?,
        content_md: row.get(6)?,
        tag: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn map_patch(row: &Row<'_>) -> rusqlite::Result<Patch> {
    let files_json: String = row.get(10)?;
    let verification: String = row.get(11)?;
    let apply_status: String = row.get(13)?;
    let files_changed: Vec<PatchFileSummary> =
        serde_json::from_str(&files_json).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                10,
                rusqlite::types::Type::Text,
                Box::new(err),
            )
        })?;
    Ok(Patch {
        id: row.get(0)?,
        run_id: row.get(1)?,
        node_id: row.get(2)?,
        thread_id: row.get(3)?,
        title: row.get(4)?,
        summary: row.get(5)?,
        base_ref: row.get(6)?,
        target_branch: row.get(7)?,
        worktree_path: row.get(8)?,
        diff_blob_hash: row.get(9)?,
        files_changed,
        verification_status: str_to_enum(&verification)?,
        verification_log: row.get(12)?,
        apply_status: str_to_enum(&apply_status)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn get_attention_item_conn(conn: &Connection, item_id: &str) -> DbResult<AttentionItem> {
    let mut item = conn
        .query_row(
            "SELECT id, kind, blocking, status, version,
                    workspace_id, workspace_name, thread_id, thread_title,
                    run_id, node_id, agent_id, slot_key, slot_label, group_key,
                    title, question, consequence, evidence_json, options_json,
                    original_input, summary_json, summary_state, summary_error,
                    decision_json, decided_by, delivery_state, delivery_error,
                    resolver_ref, expire_reason, read_at, created_at, updated_at
             FROM attention_items WHERE id = ?1",
            params![item_id],
            map_attention_item,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("attention_item {item_id}")))?;
    item.messages = list_attention_messages_conn(conn, &item.id)?;
    Ok(item)
}

fn list_attention_messages_conn(
    conn: &Connection,
    item_id: &str,
) -> DbResult<Vec<AttentionMessage>> {
    let mut stmt = conn.prepare(
        "SELECT id, item_id, question, responder_agent_id, responder_slot_key,
                mode, status, answer_md, bypass_run_id, client_request_id,
                created_at, answered_at
         FROM attention_messages
         WHERE item_id = ?1
         ORDER BY created_at ASC, rowid ASC",
    )?;
    let rows = stmt
        .query_map(params![item_id], map_attention_message)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn get_attention_message_conn(
    conn: &Connection,
    message_id: &str,
) -> DbResult<AttentionMessage> {
    conn.query_row(
        "SELECT id, item_id, question, responder_agent_id, responder_slot_key,
                mode, status, answer_md, bypass_run_id, client_request_id,
                created_at, answered_at
         FROM attention_messages WHERE id = ?1",
        params![message_id],
        map_attention_message,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound(format!("attention_message {message_id}")))
}

fn map_attention_message(row: &Row<'_>) -> rusqlite::Result<AttentionMessage> {
    let mode: String = row.get(5)?;
    let status: String = row.get(6)?;
    Ok(AttentionMessage {
        id: row.get(0)?,
        item_id: row.get(1)?,
        question: row.get(2)?,
        responder_agent_id: row.get(3)?,
        responder_slot_key: row.get(4)?,
        mode: str_to_enum(&mode)?,
        status: str_to_enum(&status)?,
        answer_md: row.get(7)?,
        bypass_run_id: row.get(8)?,
        client_request_id: row.get(9)?,
        created_at: row.get(10)?,
        answered_at: row.get(11)?,
    })
}

fn map_attention_item(row: &Row<'_>) -> rusqlite::Result<AttentionItem> {
    let kind: String = row.get(1)?;
    let blocking: i64 = row.get(2)?;
    let status: String = row.get(3)?;
    let options_json: String = row.get(19)?;
    let summary_json: Option<String> = row.get(21)?;
    let summary_state: String = row.get(22)?;
    let decision_json: Option<String> = row.get(24)?;
    let delivery_state: String = row.get(26)?;
    let options: Vec<AttentionOption> = serde_json::from_str(&options_json).unwrap_or_default();
    let summary: Option<AttentionSummary> = summary_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let decision: Option<AttentionDecision> = decision_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    Ok(AttentionItem {
        id: row.get(0)?,
        kind: str_to_enum(&kind)?,
        blocking: blocking != 0,
        status: str_to_enum(&status)?,
        version: row.get(4)?,
        workspace_id: row.get(5)?,
        workspace_name: row.get(6)?,
        thread_id: row.get(7)?,
        thread_title: row.get(8)?,
        run_id: row.get(9)?,
        node_id: row.get(10)?,
        agent_id: row.get(11)?,
        slot_key: row.get(12)?,
        slot_label: row.get(13)?,
        group_key: row.get(14)?,
        title: row.get(15)?,
        question: row.get(16)?,
        consequence: row.get(17)?,
        evidence_json: row.get(18)?,
        options,
        original_input: row.get(20)?,
        summary,
        summary_state: str_to_enum(&summary_state)?,
        summary_error: row.get(23)?,
        decision,
        decided_by: row.get(25)?,
        delivery_state: str_to_enum(&delivery_state)?,
        delivery_error: row.get(27)?,
        resolver_ref: row.get(28)?,
        expire_reason: row.get(29)?,
        read_at: row.get(30)?,
        created_at: row.get(31)?,
        updated_at: row.get(32)?,
        messages: Vec::new(),
    })
}

fn get_memory_item_conn(conn: &Connection, id: &str) -> DbResult<MemoryItem> {
    conn.query_row(
        "SELECT id, scope, workspace_id, kind, storage, state,
                content_md, source_json, last_used_at, use_count, rev,
                created_at, updated_at
         FROM memory_items WHERE id = ?1",
        params![id],
        map_memory_item,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound(format!("memory_item {id}")))
}

fn list_memory_revisions_conn(conn: &Connection, memory_id: &str) -> DbResult<Vec<MemoryRevision>> {
    let mut stmt = conn.prepare(
        "SELECT seq, memory_id, rev, content_md, state, changed_by, created_at
         FROM memory_revisions
         WHERE memory_id = ?1
         ORDER BY seq DESC",
    )?;
    let rows = stmt
        .query_map(params![memory_id], |row| {
            let rev: i64 = row.get(2)?;
            let state: String = row.get(4)?;
            Ok(MemoryRevision {
                seq: row.get(0)?,
                memory_id: row.get(1)?,
                rev: u32::try_from(rev).unwrap_or(1),
                content_md: row.get(3)?,
                state: str_to_enum(&state)?,
                changed_by: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn map_memory_item(row: &Row<'_>) -> rusqlite::Result<MemoryItem> {
    let scope: String = row.get(1)?;
    let kind: String = row.get(3)?;
    let storage: String = row.get(4)?;
    let state: String = row.get(5)?;
    let source_json: String = row.get(7)?;
    let use_count: i64 = row.get(9)?;
    let rev: i64 = row.get(10)?;
    let source: MemorySource = serde_json::from_str(&source_json).unwrap_or(MemorySource::Manual);
    Ok(MemoryItem {
        id: row.get(0)?,
        scope: str_to_enum(&scope)?,
        workspace_id: row.get(2)?,
        kind: str_to_enum(&kind)?,
        storage: str_to_enum(&storage)?,
        state: str_to_enum(&state)?,
        content_md: row.get(6)?,
        source,
        last_used_at: row.get(8)?,
        use_count: u32::try_from(use_count).unwrap_or(0),
        rev: u32::try_from(rev).unwrap_or(1),
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn memory_item_to_legacy_rule(item: &MemoryItem) -> RuleMemory {
    let scope = match item.scope {
        MemoryScope::Personal => RuleScope::Global,
        MemoryScope::Workspace => RuleScope::Project,
    };
    let category = match item.kind {
        MemoryKind::Rule => RuleCategory::Instruction,
        MemoryKind::Memory => RuleCategory::Preference,
    };
    let title: String = item.content_md.chars().take(48).collect();
    RuleMemory {
        id: item.id.clone(),
        scope,
        scope_id: item.workspace_id.clone(),
        category,
        title,
        content_md: item.content_md.clone(),
        pinned: item.kind == MemoryKind::Rule,
        source_run_id: match &item.source {
            MemorySource::AgentSuggested { run_id, .. } => Some(run_id.clone()),
            _ => None,
        },
        created_at: item.created_at,
        updated_at: item.updated_at,
    }
}

fn normalize_memory_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Conservative token estimator covering mixed ASCII + CJK text (~3 chars/token + bullet overhead).
pub fn estimate_memory_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    (chars / 3) + 8
}

/// Extract sanitized ASCII words and CJK bigrams for bilingual recall.
fn extract_relevance_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_run: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if buf.len() >= 2 {
            let lower = buf.to_lowercase();
            if !is_stopword(&lower) && !out.contains(&lower) {
                out.push(lower);
            }
        }
        buf.clear();
    };
    let flush_cjk = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.len() == 1 {
            let s = run[0].to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        } else if run.len() >= 2 {
            for w in run.windows(2) {
                let s: String = w.iter().collect();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        run.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '/' {
            flush_cjk(&mut cjk_run, &mut terms);
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut terms);
            cjk_run.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut terms);
            flush_cjk(&mut cjk_run, &mut terms);
        }
    }
    flush_ascii(&mut ascii_buf, &mut terms);
    flush_cjk(&mut cjk_run, &mut terms);
    terms.truncate(32);
    terms
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        "the"
            | "and"
            | "for"
            | "with"
            | "this"
            | "that"
            | "from"
            | "have"
            | "will"
            | "should"
            | "please"
            | "help"
            | "make"
    )
}

fn compute_lexical_overlap(terms: &[String], content: &str) -> f64 {
    if terms.is_empty() {
        return 0.0;
    }
    let lower = content.to_lowercase();
    let mut score = 0.0;
    for term in terms {
        if lower.contains(term.as_str()) {
            score += if term.is_ascii() && term.len() >= 4 {
                2.0
            } else {
                1.2
            };
        }
    }
    score
}

fn search_memory_fts_ids(conn: &Connection, raw_query: &str) -> std::collections::HashMap<String, f64> {
    let mut scores = std::collections::HashMap::new();
    let tokens: Vec<String> = raw_query
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(str::trim)
        .filter(|s| s.chars().count() >= 2)
        .take(16)
        .map(|s| format!("\"{}\"", s.replace('"', "")))
        .collect();
    if tokens.is_empty() {
        return scores;
    }
    let fts_expr = tokens.join(" OR ");
    let Ok(mut stmt) = conn.prepare(
        "SELECT memory_id, bm25(memory_items_fts) AS rank
         FROM memory_items_fts
         WHERE memory_items_fts MATCH ?1
         ORDER BY rank ASC
         LIMIT 64",
    ) else {
        return scores;
    };
    if let Ok(rows) = stmt.query_map(params![fts_expr], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
    }) {
        for (id, bm25) in rows.flatten() {
            let boost = (3.0 / (1.0 + bm25.abs().min(50.0) * 0.1)) + 1.0;
            scores.insert(id, boost);
        }
    }
    scores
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
