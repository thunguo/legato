use legato_protocol::{
    Message, MessageRole, MessageSearchHit, Thread, ThreadPreview, TitleSource, WorkspaceMode,
};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;
use crate::types::CasOutcome;

const THREAD_SELECT_COLS: &str = "id, workspace_id, project_id, title, mode, pinned, archived, active_run_id, active_run_epoch, created_at, updated_at, title_source";

pub(super) fn claim_thread_active_run(
    conn: &rusqlite::Connection,
    thread_id: &str,
    run_id: &str,
) -> DbResult<CasOutcome<Thread>> {
    let now = now_ms();
    let update_sql = format!(
        "UPDATE threads
         SET active_run_id = ?1,
             active_run_epoch = active_run_epoch + 1,
             updated_at = ?2
         WHERE id = ?3 AND active_run_id IS NULL
         RETURNING {THREAD_SELECT_COLS}"
    );
    if let Some(updated) = conn
        .query_row(&update_sql, params![run_id, now, thread_id], map_thread)
        .optional()?
    {
        return Ok(CasOutcome::Applied(updated));
    }
    let cur_sql = format!("SELECT {THREAD_SELECT_COLS} FROM threads WHERE id = ?1");
    let cur = conn
        .query_row(&cur_sql, params![thread_id], map_thread)
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("thread {thread_id}")))?;
    Ok(CasOutcome::Stale {
        current_epoch: cur.active_run_epoch,
        current_status: cur.active_run_id.unwrap_or_else(|| "idle".to_owned()),
    })
}

impl Store {
    pub fn create_thread(
        &self,
        workspace_id: &str,
        project_id: Option<&str>,
        title: &str,
        mode: WorkspaceMode,
    ) -> DbResult<Thread> {
        self.create_thread_with_source(workspace_id, project_id, title, mode, TitleSource::Manual)
    }

    pub fn create_thread_with_source(
        &self,
        workspace_id: &str,
        project_id: Option<&str>,
        title: &str,
        mode: WorkspaceMode,
        title_source: TitleSource,
    ) -> DbResult<Thread> {
        self.with_write(|conn| {
            let now = now_ms();
            let thread = Thread {
                id: new_id("thr"),
                workspace_id: workspace_id.to_owned(),
                project_id: project_id.map(str::to_owned),
                title: title.to_owned(),
                title_source,
                mode,
                pinned: false,
                archived: false,
                active_run_id: None,
                active_run_epoch: 0,
                created_at: now,
                updated_at: now,
            };
            conn.execute(
                "INSERT INTO threads (id, workspace_id, project_id, title, mode, pinned, archived, active_run_id, active_run_epoch, created_at, updated_at, title_source)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, NULL, 0, ?6, ?7, ?8)",
                params![
                    thread.id,
                    thread.workspace_id,
                    thread.project_id,
                    thread.title,
                    enum_to_str(&thread.mode)?,
                    thread.created_at,
                    thread.updated_at,
                    enum_to_str(&thread.title_source)?,
                ],
            )?;
            Ok(thread)
        })
    }

    /// Compare and update in a single statement. A late AI response must never
    /// replace a manual title, even when the user kept the exact placeholder text.
    /// Title changes do not count as new activity in the sidebar.
    pub fn update_thread_title(
        &self,
        thread_id: &str,
        title: &str,
        source: TitleSource,
    ) -> DbResult<Option<Thread>> {
        if source == TitleSource::Placeholder {
            return Err(DbError::Invalid("cannot restore a placeholder".into()));
        }
        self.with_write(|conn| {
            Ok(conn
                .query_row(
                    "UPDATE threads SET title = ?1, title_source = ?2
                 WHERE id = ?3 AND (?2 = 'manual' OR title_source = 'placeholder')
                 RETURNING id, workspace_id, project_id, title, mode, pinned, archived,
                           active_run_id, active_run_epoch, created_at, updated_at, title_source",
                    params![title, enum_to_str(&source)?, thread_id],
                    map_thread,
                )
                .optional()?)
        })
    }

    pub fn get_thread(&self, thread_id: &str) -> DbResult<Thread> {
        self.with_read(|conn| {
            let sql = format!("SELECT {THREAD_SELECT_COLS} FROM threads WHERE id = ?1");
            conn.query_row(&sql, params![thread_id], map_thread)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("thread {thread_id}")))
        })
    }

    pub fn list_threads(
        &self,
        workspace_id: Option<&str>,
        include_archived: bool,
    ) -> DbResult<Vec<Thread>> {
        self.with_read(|conn| {
            let mut out = Vec::new();
            match (workspace_id, include_archived) {
                (Some(ws_id), true) => {
                    let sql = format!(
                        "SELECT {THREAD_SELECT_COLS} FROM threads WHERE workspace_id = ?1 ORDER BY pinned DESC, updated_at DESC"
                    );
                    let mut stmt = conn.prepare(&sql)?;
                    for row in stmt.query_map(params![ws_id], map_thread)? {
                        out.push(row?);
                    }
                }
                (Some(ws_id), false) => {
                    let sql = format!(
                        "SELECT {THREAD_SELECT_COLS} FROM threads WHERE workspace_id = ?1 AND archived = 0 ORDER BY pinned DESC, updated_at DESC"
                    );
                    let mut stmt = conn.prepare(&sql)?;
                    for row in stmt.query_map(params![ws_id], map_thread)? {
                        out.push(row?);
                    }
                }
                (None, true) => {
                    let sql = format!(
                        "SELECT {THREAD_SELECT_COLS} FROM threads ORDER BY pinned DESC, updated_at DESC"
                    );
                    let mut stmt = conn.prepare(&sql)?;
                    for row in stmt.query_map([], map_thread)? {
                        out.push(row?);
                    }
                }
                (None, false) => {
                    let sql = format!(
                        "SELECT {THREAD_SELECT_COLS} FROM threads WHERE archived = 0 ORDER BY pinned DESC, updated_at DESC"
                    );
                    let mut stmt = conn.prepare(&sql)?;
                    for row in stmt.query_map([], map_thread)? {
                        out.push(row?);
                    }
                }
            }
            Ok(out)
        })
    }

    pub fn set_thread_active_run(&self, thread_id: &str, run_id: Option<&str>) -> DbResult<Thread> {
        self.with_write(|conn| {
            let now = now_ms();
            let changed = conn.execute(
                "UPDATE threads
                 SET active_run_id = ?1,
                     active_run_epoch = active_run_epoch + 1,
                     updated_at = ?2
                 WHERE id = ?3",
                params![run_id, now, thread_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("thread {thread_id}")));
            }
            Ok(())
        })?;
        self.get_thread(thread_id)
    }

    /// Atomic CAS #1: claim exclusive active-run ownership on `thread_id` ONLY when no run
    /// currently owns the thread (`active_run_id IS NULL`), incrementing `active_run_epoch`.
    pub fn claim_thread_active_run(
        &self,
        thread_id: &str,
        run_id: &str,
    ) -> DbResult<CasOutcome<Thread>> {
        self.with_write_tx(|conn| claim_thread_active_run(conn, thread_id, run_id))
    }

    /// Fence a wake-up against cancellation and a newer queued generation in the same
    /// transaction as the normal thread claim. None means the waiter is obsolete.
    pub fn claim_queued_run(
        &self,
        thread_id: &str,
        run_id: &str,
        expected_epoch: i64,
    ) -> DbResult<Option<CasOutcome<Thread>>> {
        self.with_write_tx(|conn| {
            let current: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE id = ?1 AND thread_id = ?2
                 AND status = 'queued' AND run_epoch = ?3)",
                params![run_id, thread_id, expected_epoch],
                |row| row.get(0),
            )?;
            if !current {
                return Ok(None);
            }
            claim_thread_active_run(conn, thread_id, run_id).map(Some)
        })
    }

    /// Atomic CAS #2: release `active_run_id` ONLY if it still equals `expected_run_id`,
    /// guaranteeing a late-finishing old run can NEVER clobber a newer active run.
    pub fn clear_thread_active_run_if(
        &self,
        thread_id: &str,
        expected_run_id: &str,
    ) -> DbResult<CasOutcome<Thread>> {
        self.with_write_tx(|conn| {
            let now = now_ms();
            let update_sql = format!(
                "UPDATE threads
                 SET active_run_id = NULL,
                     active_run_epoch = active_run_epoch + 1,
                     updated_at = ?1
                 WHERE id = ?2 AND active_run_id = ?3
                 RETURNING {THREAD_SELECT_COLS}"
            );
            if let Some(updated) = conn
                .query_row(
                    &update_sql,
                    params![now, thread_id, expected_run_id],
                    map_thread,
                )
                .optional()?
            {
                return Ok(CasOutcome::Applied(updated));
            }
            let cur_sql = format!("SELECT {THREAD_SELECT_COLS} FROM threads WHERE id = ?1");
            let cur = conn
                .query_row(&cur_sql, params![thread_id], map_thread)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("thread {thread_id}")))?;
            Ok(CasOutcome::Stale {
                current_epoch: cur.active_run_epoch,
                current_status: cur.active_run_id.unwrap_or_else(|| "idle".to_owned()),
            })
        })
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
        self.insert_message(
            thread_id, run_id, node_id, role, agent_id, content_md, tag, None,
        )
        .map(|(message, _)| message)
    }

    /// Only the first committed user message may trigger background title generation.
    pub fn append_user_prompt(&self, thread_id: &str, prompt: &str) -> DbResult<(Message, bool)> {
        self.insert_message(
            thread_id,
            None,
            None,
            MessageRole::User,
            None,
            prompt,
            None,
            None,
        )
    }

    pub fn append_run_prompt(
        &self,
        thread_id: &str,
        run_id: &str,
        prompt: &str,
        input: Option<&str>,
    ) -> DbResult<(Message, bool)> {
        self.insert_message(
            thread_id,
            None,
            None,
            MessageRole::User,
            None,
            prompt,
            None,
            Some((run_id, input)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_message(
        &self,
        thread_id: &str,
        run_id: Option<&str>,
        node_id: Option<&str>,
        role: MessageRole,
        agent_id: Option<&str>,
        content_md: &str,
        tag: Option<&str>,
        preview: Option<(&str, Option<&str>)>,
    ) -> DbResult<(Message, bool)> {
        // The user's prompt belongs to the thread. messages.run_id is reserved for
        // the execution's own messages (notably the single compare_pending entry).
        let (preview_run_id, user_input) = preview
            .map(|(id, input)| (Some(id), input))
            .unwrap_or_default();
        self.with_write_tx(|conn| {
            let first_user = role == MessageRole::User && conn.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM messages WHERE thread_id = ?1 AND role = 'user')",
                [thread_id],
                |row| row.get::<_, bool>(0),
            )?;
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
                "INSERT INTO messages (id, thread_id, run_id, node_id, role, agent_id, content_md, tag, created_at, user_input, preview_run_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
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
                    user_input,
                    preview_run_id,
                ],
            )?;
            conn.execute(
                "UPDATE threads SET updated_at = ?1 WHERE id = ?2",
                params![now, thread_id],
            )?;
            Ok((msg, first_user))
        })
    }

    /// A live steer is already effective. Keep the transcript intact and change only
    /// the preview input. Queued commands take this path only when actually dispatched.
    pub fn record_live_input(&self, run_id: &str, input: &str) -> DbResult<Option<String>> {
        self.with_write_tx(|conn| {
            let id: Option<String> = conn
                .query_row(
                    "UPDATE messages SET latest_live_input=?2 WHERE rowid=(
                    SELECT m.rowid FROM threads t JOIN messages m ON t.id=m.thread_id
                    WHERE t.active_run_id=?1 AND m.preview_run_id=?1 AND m.role='user' AND m.tag IS NULL
                    ORDER BY m.created_at DESC,m.rowid DESC LIMIT 1
                ) RETURNING thread_id",
                    params![run_id, input],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(tid) = &id {
                conn.execute(
                    "UPDATE threads SET updated_at=?1 WHERE id=?2",
                    params![now_ms(), tid],
                )?;
            }
            Ok(id)
        })
    }

    /// A missing filter is for the daemon's active-run bootstrap only. Never hydrate
    /// transcript content, assembled prompts or complete run snapshots here.
    pub fn thread_previews(&self, ids: Option<&[String]>) -> DbResult<Vec<ThreadPreview>> {
        let filter = ids.map(serde_json::to_string).transpose()?;
        self.with_read(|conn|{
            let mut stmt=conn.prepare(
                "SELECT t.id, r.id, COALESCE(r.run_epoch,0), COALESCE(m.latest_live_input,m.user_input),
                        CASE WHEN r.status NOT IN ('succeeded','failed') OR s.is_final THEN s.summary END,
                        COALESCE(r.status,'succeeded'), COALESCE(json_extract(e.payload_json,'$.data.agent_id'),r.primary_agent_id),
                        -- Daemon bootstrap feeds the stage model. Only UI previews need tool titles.
                        COALESCE(CASE WHEN ?1 IS NOT NULL THEN json_extract(e.payload_json,'$.data.tool_title') END,
                                 json_extract(e.payload_json,'$.data.label')), a.question, a.created_at,
                        COALESCE(r.started_at,r.created_at), r.finished_at, t.updated_at,
                        json_extract(e.payload_json,'$.data.path'), json_extract(e.payload_json,'$.data.command')
                 FROM threads t
                 JOIN messages m ON m.rowid=(
                     SELECT rowid FROM messages WHERE thread_id=t.id AND role='user' AND tag IS NULL
                     ORDER BY created_at DESC,rowid DESC LIMIT 1)
                 LEFT JOIN runs r ON r.thread_id=t.id AND r.id=COALESCE(t.active_run_id, m.preview_run_id, m.run_id, (
                     SELECT id FROM runs WHERE thread_id=t.id AND created_at<=m.created_at
                     ORDER BY created_at DESC,rowid DESC LIMIT 1))
                 LEFT JOIN thread_stage_summaries s ON s.thread_id=t.id AND s.run_id=r.id
                 LEFT JOIN attention_items a ON a.id=(
                     SELECT id FROM attention_items WHERE thread_id=t.id AND (run_id=r.id OR run_id IS NULL)
                     AND blocking=1 AND status IN ('pending','asking','needs_redo')
                     ORDER BY created_at LIMIT 1)
                 LEFT JOIN events e ON e.seq=CASE WHEN r.status='running' THEN (
                     SELECT seq FROM events WHERE run_id=r.id AND event_type='push_event'
                     AND json_extract(payload_json,'$.event')='run_activity'
                     AND json_extract(payload_json,'$.data.kind') IN ('tool_started','file_changed','plan_updated','tool_finished')
                     ORDER BY seq DESC LIMIT 1) END
                 WHERE t.id IN (
                     SELECT value FROM json_each(?1)
                     UNION ALL SELECT id FROM threads
                         WHERE ?1 IS NULL AND active_run_id IS NOT NULL AND archived=0)"
            )?;
            let rows = stmt.query_map([filter], |row| {
                let action: Option<String> = row.get(7)?;
                let path: Option<String> = row.get(13)?;
                let command: Option<String> = row.get(14)?;
                let target = path.as_deref().and_then(|v|v.rsplit(['/', '\\']).next())
                    .or_else(||command.as_deref()?.split_whitespace().next()
                        .filter(|name| name.chars().all(|c|c.is_ascii_alphanumeric() || "-_.".contains(c))));
                let current_action = action.map(|label|match target {
                    Some(name) if !label.contains(name) => format!("{label} · {name}"),
                    _ => label,
                });
                Ok(ThreadPreview {
                    thread_id: row.get(0)?,
                    run_id: row.get(1)?,
                    run_epoch: row.get(2)?,
                    last_user_message: row.get(3)?,
                    stage_summary: row.get(4)?,
                    status: str_to_enum(&row.get::<_, String>(5)?)?,
                    agent_id: row.get(6)?,
                    current_action,
                    waiting_question: row.get(8)?,
                    waiting_since: row.get(9)?,
                    started_at: row.get(10)?,
                    finished_at: row.get(11)?,
                    updated_at: row.get(12)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>,_>>()?)
        })
    }

    /// Compare against the latest effective turn in the same statement as the write.
    /// A finished run normally no longer owns threads.active_run_id.
    pub fn update_stage_summary(
        &self,
        thread_id: &str,
        run_id: &str,
        epoch: i64,
        summary: &str,
        is_final: bool,
    ) -> DbResult<bool> {
        self.with_write(|conn|Ok(conn.execute(
            "INSERT INTO thread_stage_summaries (thread_id,run_id,summary,is_final,updated_at)
             SELECT t.id,r.id,?4,?5,?6 FROM threads t JOIN runs r ON r.thread_id=t.id
             WHERE t.id=?1 AND r.id=?2 AND r.run_epoch=?3 AND (t.active_run_id IS NULL OR t.active_run_id=r.id)
               AND r.id=(SELECT preview_run_id FROM messages WHERE thread_id=t.id AND role='user' AND tag IS NULL
                         ORDER BY created_at DESC,rowid DESC LIMIT 1)
               AND ((?5 AND r.status IN ('succeeded','failed')) OR (NOT ?5 AND r.status='running'))
             ON CONFLICT(thread_id) DO UPDATE SET run_id=excluded.run_id,summary=excluded.summary,
                 is_final=excluded.is_final,updated_at=excluded.updated_at
             WHERE thread_stage_summaries.run_id<>excluded.run_id OR
                  ((NOT thread_stage_summaries.is_final OR excluded.is_final) AND
                  (thread_stage_summaries.summary<>excluded.summary OR thread_stage_summaries.is_final<>excluded.is_final))",
            params![thread_id,run_id,epoch,summary,is_final,now_ms()])?==1))
    }

    pub fn list_messages(&self, thread_id: &str) -> DbResult<Vec<Message>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, thread_id, run_id, node_id, role, agent_id, content_md, tag, created_at
                 FROM messages WHERE thread_id = ?1 ORDER BY created_at ASC, rowid ASC",
            )?;
            let rows = stmt
                .query_map(params![thread_id], map_message)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn last_assistant_agent(&self, thread_id: &str) -> DbResult<Option<String>> {
        self.with_read(|conn| {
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
        })
    }

    /// Full-text search across thread messages using SQLite FTS5 with CJK substring fallback.
    pub fn search_messages(&self, query: &str, limit: u32) -> DbResult<Vec<MessageSearchHit>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let capped_limit = i64::from(limit.clamp(1, 100));
        self.with_read(|conn| {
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
        })
    }

    /// Remove messages created at or after `target_run_id`'s creation timestamp (for `CodeAndChat` rollback).
    pub fn delete_messages_from_run(&self, thread_id: &str, target_run_id: &str) -> DbResult<usize> {
        self.with_write(|conn| {
            let run_created: Option<i64> = conn
                .query_row(
                    "SELECT created_at FROM runs WHERE id = ?1 AND thread_id = ?2",
                    params![target_run_id, thread_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(ts) = run_created else {
                return Err(DbError::NotFound(format!("run {target_run_id}")));
            };
            let removed = conn.execute(
                "DELETE FROM messages
                 WHERE thread_id = ?1
                   AND (run_id = ?2 OR created_at >= ?3)",
                params![thread_id, target_run_id, ts],
            )?;
            Ok(removed)
        })
    }

    /// Fork a new thread copying messages and the latest `ThreadLedger` up to (inclusive of) `target_run_id` (D13).
    pub fn fork_thread_up_to_run(
        &self,
        source_thread_id: &str,
        target_run_id: &str,
        new_title: Option<&str>,
    ) -> DbResult<Thread> {
        let source = self.get_thread(source_thread_id)?;
        let title = new_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} (Fork)", source.title));
        let forked = self.create_thread(
            &source.workspace_id,
            source.project_id.as_deref(),
            &title,
            source.mode,
        )?;
        let cutoff_ts: i64 = self.with_read(|conn| {
            conn.query_row(
                "SELECT COALESCE(finished_at, updated_at, created_at) FROM runs WHERE id = ?1 AND thread_id = ?2",
                params![target_run_id, source_thread_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("run {target_run_id}")))
        })?;
        let msgs = self.list_messages(source_thread_id)?;
        for m in msgs {
            if m.created_at <= cutoff_ts || m.run_id.as_deref() == Some(target_run_id) {
                let _ = self.append_tagged_message(
                    &forked.id,
                    None,
                    None,
                    m.role,
                    m.agent_id.as_deref(),
                    &m.content_md,
                    m.tag.as_deref(),
                );
            }
        }
        // Copy ledger up to this run as rev 1 on the forked thread.
        let ledgers = self.list_thread_ledgers(source_thread_id)?;
        if let Some(mut snap) = ledgers
            .into_iter()
            .rfind(|l| l.created_at <= cutoff_ts || l.source_run_id.as_deref() == Some(target_run_id))
        {
            snap.thread_id = forked.id.clone();
            // No run or session goal is waiting on the new thread.
            snap.blocked_reason = None;
            snap.rev = 1;
            snap.parent_rev = None;
            let _ = self.insert_thread_ledger(&snap);
        }
        Ok(forked)
    }

    // -----------------------------------------------------------------------
    // Runs, Run Nodes, Events & Snapshots
    // -----------------------------------------------------------------------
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
        active_run_epoch: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        title_source: str_to_enum(&row.get::<_, String>(11)?)?,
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
