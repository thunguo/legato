use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use legato_protocol::{
    Approval, ApprovalKind, ApprovalStatus, ErrorCode, IsolationMode, Message, MessageRole,
    MessageSearchHit, NodeKind, NodeStatus, Patch, PatchApplyStatus, PatchFileSummary, Project,
    ReviewComment, RpcError, RuleCategory, RuleMemory, RuleScope, Run, RunNode, RunShape,
    RunStatus, SnapshotSummary, Thread, VerificationStatus, WorkflowRecord, Workspace,
    WorkspaceMode,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

const SCHEMA_SQL: &str = include_str!("schema.sql");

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
}

impl From<DbError> for RpcError {
    fn from(value: DbError) -> Self {
        match value {
            DbError::NotFound(msg) => RpcError::new(ErrorCode::NotFound, msg),
            DbError::ApprovalAlreadyResolved(id) => {
                RpcError::new(ErrorCode::ApprovalAlreadyResolved, id)
            }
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
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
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
            created_at: now,
        };
        conn.execute(
            "INSERT INTO messages (id, thread_id, run_id, node_id, role, agent_id, content_md, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                msg.id,
                msg.thread_id,
                msg.run_id,
                msg.node_id,
                enum_to_str(&msg.role)?,
                msg.agent_id,
                msg.content_md,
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
            "SELECT id, thread_id, run_id, node_id, role, agent_id, content_md, created_at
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
                 WHERE thread_id = ?1 AND role = 'assistant' AND agent_id IS NOT NULL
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
    // Approvals (Unified Inbox — Idempotent State Transition)
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn create_approval(
        &self,
        run_id: &str,
        node_id: Option<&str>,
        thread_id: &str,
        kind: ApprovalKind,
        title: &str,
        summary: &str,
        workspace_label: &str,
        payload_json: &str,
    ) -> DbResult<Approval> {
        let conn = self.lock()?;
        let approval = Approval {
            id: new_id("appr"),
            run_id: run_id.to_owned(),
            node_id: node_id.map(str::to_owned),
            thread_id: thread_id.to_owned(),
            kind,
            title: title.to_owned(),
            summary: summary.to_owned(),
            workspace_label: workspace_label.to_owned(),
            payload_json: payload_json.to_owned(),
            status: ApprovalStatus::Pending,
            decision_json: None,
            decided_by: None,
            created_at: now_ms(),
            resolved_at: None,
        };
        conn.execute(
            "INSERT INTO approvals (
                id, run_id, node_id, thread_id, kind, title, summary,
                workspace_label, payload_json, status, decision_json,
                decided_by, created_at, resolved_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, NULL, ?11, NULL)",
            params![
                approval.id,
                approval.run_id,
                approval.node_id,
                approval.thread_id,
                enum_to_str(&approval.kind)?,
                approval.title,
                approval.summary,
                approval.workspace_label,
                approval.payload_json,
                enum_to_str(&approval.status)?,
                approval.created_at,
            ],
        )?;
        Ok(approval)
    }

    pub fn get_approval(&self, approval_id: &str) -> DbResult<Approval> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, run_id, node_id, thread_id, kind, title, summary,
                    workspace_label, payload_json, status, decision_json,
                    decided_by, created_at, resolved_at
             FROM approvals WHERE id = ?1",
            params![approval_id],
            map_approval,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("approval {approval_id}")))
    }

    pub fn list_approvals(
        &self,
        status: Option<ApprovalStatus>,
        thread_id: Option<&str>,
    ) -> DbResult<Vec<Approval>> {
        let conn = self.lock()?;
        let status_str = status.map(|s| enum_to_str(&s)).transpose()?;
        let mut stmt = conn.prepare(
            "SELECT id, run_id, node_id, thread_id, kind, title, summary,
                    workspace_label, payload_json, status, decision_json,
                    decided_by, created_at, resolved_at
             FROM approvals
             WHERE (?1 IS NULL OR status = ?1)
               AND (?2 IS NULL OR thread_id = ?2)
             ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map(params![status_str, thread_id], map_approval)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn count_pending_approvals(&self) -> DbResult<usize> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM approvals WHERE status = 'pending'",
            [],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Resolve a pending approval once; subsequent attempts return `ApprovalAlreadyResolved`.
    pub fn resolve_approval(
        &self,
        approval_id: &str,
        approve: bool,
        decision_json: &str,
        decided_by: &str,
    ) -> DbResult<Approval> {
        let conn = self.lock()?;
        let existing_status: Option<String> = conn
            .query_row(
                "SELECT status FROM approvals WHERE id = ?1",
                params![approval_id],
                |row| row.get(0),
            )
            .optional()?;
        match existing_status.as_deref() {
            None => return Err(DbError::NotFound(format!("approval {approval_id}"))),
            Some("pending") => {}
            Some(_) => return Err(DbError::ApprovalAlreadyResolved(approval_id.to_owned())),
        }

        let next_status = if approve {
            ApprovalStatus::Approved
        } else {
            ApprovalStatus::Rejected
        };
        let now = now_ms();
        conn.execute(
            "UPDATE approvals
             SET status = ?1, decision_json = ?2, decided_by = ?3, resolved_at = ?4
             WHERE id = ?5 AND status = 'pending'",
            params![
                enum_to_str(&next_status)?,
                decision_json,
                decided_by,
                now,
                approval_id,
            ],
        )?;
        drop(conn);
        self.get_approval(approval_id)
    }

    // -----------------------------------------------------------------------
    // Rules & Memory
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
        let conn = self.lock()?;
        let now = now_ms();
        let rule_id = id.map(str::to_owned).unwrap_or_else(|| new_id("rule"));
        conn.execute(
            "INSERT INTO rules_memory (id, scope, scope_id, category, title, content_md, pinned, source_run_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
             ON CONFLICT(id) DO UPDATE SET
                scope = excluded.scope,
                scope_id = excluded.scope_id,
                category = excluded.category,
                title = excluded.title,
                content_md = excluded.content_md,
                pinned = excluded.pinned,
                updated_at = excluded.updated_at",
            params![
                rule_id,
                enum_to_str(&scope)?,
                scope_id,
                enum_to_str(&category)?,
                title,
                content_md,
                i64::from(pinned),
                source_run_id,
                now,
            ],
        )?;
        let rule = conn.query_row(
            "SELECT id, scope, scope_id, category, title, content_md, pinned, source_run_id, created_at, updated_at
             FROM rules_memory WHERE id = ?1",
            params![rule_id],
            map_rule,
        )?;
        Ok(rule)
    }

    pub fn list_rules(
        &self,
        scope: Option<RuleScope>,
        scope_id: Option<&str>,
    ) -> DbResult<Vec<RuleMemory>> {
        let conn = self.lock()?;
        let scope_str = scope.map(|s| enum_to_str(&s)).transpose()?;
        let mut stmt = conn.prepare(
            "SELECT id, scope, scope_id, category, title, content_md, pinned, source_run_id, created_at, updated_at
             FROM rules_memory
             WHERE (?1 IS NULL OR scope = ?1)
               AND (?2 IS NULL OR scope_id = ?2)
             ORDER BY pinned DESC, updated_at DESC",
        )?;
        let rows = stmt
            .query_map(params![scope_str, scope_id], map_rule)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_rule(&self, rule_id: &str) -> DbResult<bool> {
        let conn = self.lock()?;
        let deleted = conn.execute("DELETE FROM rules_memory WHERE id = ?1", params![rule_id])?;
        Ok(deleted > 0)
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
        created_at: row.get(7)?,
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

fn map_approval(row: &Row<'_>) -> rusqlite::Result<Approval> {
    let kind: String = row.get(4)?;
    let status: String = row.get(9)?;
    Ok(Approval {
        id: row.get(0)?,
        run_id: row.get(1)?,
        node_id: row.get(2)?,
        thread_id: row.get(3)?,
        kind: str_to_enum(&kind)?,
        title: row.get(5)?,
        summary: row.get(6)?,
        workspace_label: row.get(7)?,
        payload_json: row.get(8)?,
        status: str_to_enum(&status)?,
        decision_json: row.get(10)?,
        decided_by: row.get(11)?,
        created_at: row.get(12)?,
        resolved_at: row.get(13)?,
    })
}

fn map_rule(row: &Row<'_>) -> rusqlite::Result<RuleMemory> {
    let scope: String = row.get(1)?;
    let category: String = row.get(3)?;
    let pinned: i64 = row.get(6)?;
    Ok(RuleMemory {
        id: row.get(0)?,
        scope: str_to_enum(&scope)?,
        scope_id: row.get(2)?,
        category: str_to_enum(&category)?,
        title: row.get(4)?,
        content_md: row.get(5)?,
        pinned: pinned != 0,
        source_run_id: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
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
