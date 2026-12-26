use legato_protocol::{
    AgentSelection, DrawingOptions, EntityReference, QueuedMessageStatus, QueuedThreadMessage,
};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

impl Store {
    pub fn enqueue_thread_message(
        &self,
        thread_id: &str,
        prompt: &str,
        agents: &[AgentSelection],
        references: &[EntityReference],
    ) -> DbResult<QueuedThreadMessage> {
        self.enqueue_composer_message(thread_id, prompt, None, agents, references, false, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_composer_message(
        &self,
        thread_id: &str,
        prompt: &str,
        user_input: Option<&str>,
        agents: &[AgentSelection],
        references: &[EntityReference],
        board_enabled: bool,
        drawing: Option<DrawingOptions>,
    ) -> DbResult<QueuedThreadMessage> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return Err(DbError::Invalid("queued message cannot be empty".into()));
        }
        let now = now_ms();
        let item = QueuedThreadMessage {
            id: new_id("qmsg"),
            board_enabled,
            drawing,
            user_input: user_input.map(str::to_owned),
            thread_id: thread_id.to_owned(),
            prompt: trimmed.to_owned(),
            agents: agents.to_vec(),
            references: references.to_vec(),
            status: QueuedMessageStatus::Queued,
            created_at: now,
            updated_at: now,
        };
        let agents_json = serde_json::to_string(&item.agents)?;
        let refs_json = serde_json::to_string(&item.references)?;
        self.with_write(|conn| {
            let next_order: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM thread_message_queue WHERE thread_id = ?1 AND status = 'queued'",
                    params![item.thread_id],
                    |row| row.get(0),
                )
                .unwrap_or(1);
            conn.execute(
                "INSERT INTO thread_message_queue (
                    id, thread_id, prompt, agents_json, references_json, status, sort_order, created_at, updated_at, user_input, board_enabled, drawing_options_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10, ?11)",
                params![
                    item.id,
                    item.thread_id,
                    item.prompt,
                    agents_json,
                    refs_json,
                    enum_to_str(&item.status)?,
                    next_order,
                    item.created_at,
                    item.user_input,
                    item.board_enabled,
                    item.drawing.as_ref().map(serde_json::to_string).transpose()?,
                ],
            )?;
            Ok(item)
        })
    }

    pub fn get_queued_thread_message(&self, id: &str) -> DbResult<QueuedThreadMessage> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, thread_id, prompt, agents_json, references_json, status, created_at, updated_at, user_input, board_enabled, drawing_options_json
                 FROM thread_message_queue WHERE id = ?1",
                params![id],
                map_queued_message,
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("queued_thread_message {id}")))
        })
    }

    pub fn list_queued_thread_messages(
        &self,
        thread_id: &str,
    ) -> DbResult<Vec<QueuedThreadMessage>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, thread_id, prompt, agents_json, references_json, status, created_at, updated_at, user_input, board_enabled, drawing_options_json
                 FROM thread_message_queue
                 WHERE thread_id = ?1 AND status = 'queued'
                 ORDER BY sort_order ASC, created_at ASC",
            )?;
            let rows = stmt
                .query_map(params![thread_id], map_queued_message)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn update_queued_thread_message(
        &self,
        id: &str,
        prompt: Option<&str>,
        status: Option<QueuedMessageStatus>,
    ) -> DbResult<QueuedThreadMessage> {
        let now = now_ms();
        let status_str = status.map(|s| enum_to_str(&s)).transpose()?;
        let clean_prompt = prompt.map(str::trim).filter(|s| !s.is_empty());
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE thread_message_queue
                 SET prompt = COALESCE(?1, prompt),
                     user_input = CASE WHEN ?1 IS NULL OR ?1 = prompt THEN user_input
                                       WHEN user_input IS NOT NULL AND prompt = user_input THEN ?1
                                       ELSE NULL END,
                     status = COALESCE(?2, status),
                     updated_at = ?3
                 WHERE id = ?4",
                params![clean_prompt, status_str, now, id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("queued_thread_message {id}")));
            }
            Ok(())
        })?;
        self.get_queued_thread_message(id)
    }

    pub fn delete_queued_thread_message(&self, id: &str) -> DbResult<Option<String>> {
        self.with_write(|conn| {
            let thread_id: Option<String> = conn
                .query_row(
                    "SELECT thread_id FROM thread_message_queue WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()?;
            if thread_id.is_some() {
                conn.execute(
                    "DELETE FROM thread_message_queue WHERE id = ?1",
                    params![id],
                )?;
            }
            Ok(thread_id)
        })
    }

    /// Persist explicit user drag/reorder order for queued messages of a thread.
    pub fn reorder_thread_queue(
        &self,
        thread_id: &str,
        ordered_ids: &[String],
    ) -> DbResult<Vec<QueuedThreadMessage>> {
        let now = now_ms();
        self.with_write(|conn| {
            for (idx, id) in ordered_ids.iter().enumerate() {
                let order_val = i64::try_from(idx + 1).unwrap_or(i64::MAX);
                conn.execute(
                    "UPDATE thread_message_queue
                     SET sort_order = ?1, updated_at = ?2
                     WHERE id = ?3 AND thread_id = ?4 AND status = 'queued'",
                    params![order_val, now, id, thread_id],
                )?;
            }
            Ok(())
        })?;
        self.list_queued_thread_messages(thread_id)
    }

    /// Atomically pop the oldest queued message for a thread and mark it `dispatched`.
    pub fn pop_next_queued_thread_message(
        &self,
        thread_id: &str,
    ) -> DbResult<Option<QueuedThreadMessage>> {
        self.with_write(|conn| {
            let next = conn
                .query_row(
                    "SELECT id, thread_id, prompt, agents_json, references_json, status, created_at, updated_at, user_input, board_enabled, drawing_options_json
                     FROM thread_message_queue
                     WHERE thread_id = ?1 AND status = 'queued'
                     ORDER BY sort_order ASC, created_at ASC
                     LIMIT 1",
                    params![thread_id],
                    map_queued_message,
                )
                .optional()?;
            let Some(mut item) = next else {
                return Ok(None);
            };
            let now = now_ms();
            conn.execute(
                "UPDATE thread_message_queue SET status = 'dispatched', updated_at = ?1 WHERE id = ?2",
                params![now, item.id],
            )?;
            item.status = QueuedMessageStatus::Dispatched;
            item.updated_at = now;
            Ok(Some(item))
        })
    }
}

fn map_queued_message(row: &Row<'_>) -> rusqlite::Result<QueuedThreadMessage> {
    let agents_json: String = row.get(3)?;
    let refs_json: String = row.get(4)?;
    let status_str: String = row.get(5)?;
    let agents: Vec<AgentSelection> = serde_json::from_str(&agents_json).unwrap_or_default();
    let references: Vec<EntityReference> = serde_json::from_str(&refs_json).unwrap_or_default();

    Ok(QueuedThreadMessage {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        prompt: row.get(2)?,
        agents,
        references,
        status: str_to_enum(&status_str)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        user_input: row.get(8)?,
        board_enabled: row.get(9)?,
        drawing: row
            .get::<_, Option<String>>(10)?
            .map(|v| {
                serde_json::from_str(&v).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(
                        10,
                        rusqlite::types::Type::Text,
                        Box::new(err),
                    )
                })
            })
            .transpose()?,
    })
}
