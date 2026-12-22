use legato_protocol::{
    AttentionAskMode, AttentionAskParams, AttentionAskStatus, AttentionAxisState,
    AttentionDecision, AttentionItem, AttentionKind, AttentionLane, AttentionListParams,
    AttentionMessage, AttentionOption, AttentionResolveParams, AttentionStatus, AttentionSummary,
    AttentionSummaryState, NoteDeliveryMode,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;
use crate::types::{AttentionOutboxEntry, BeginResolveOutcome, CreateAskOutcome, NewAttentionItem};

impl Store {
    pub fn create_attention_item(&self, input: NewAttentionItem) -> DbResult<AttentionItem> {
        self.with_write(|conn| {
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
            let axis_state = derive_initial_axis_state(&input);
            let axis_state_str = axis_state.map(|a| enum_to_str(&a)).transpose()?;
            conn.execute(
                "INSERT INTO attention_items (
                    id, kind, blocking, status, version,
                    workspace_id, workspace_name, thread_id, thread_title,
                    run_id, node_id, agent_id, slot_key, slot_label, group_key,
                    title, question, consequence, evidence_json, options_json,
                    original_input, summary_json, summary_state, summary_error,
                    decision_json, decided_by, delivery_state, delivery_error,
                    resolver_ref, expire_reason, last_client_request_id, read_at,
                    seen_at, axis_state, run_duration_ms, tool_calls_count,
                    created_at, updated_at
                 ) VALUES (
                    ?1, ?2, ?3, ?4, 1,
                    ?5, ?6, ?7, ?8,
                    ?9, ?10, ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17, ?18, ?19,
                    ?20, ?21, ?22, NULL,
                    NULL, NULL, 'none', NULL,
                    ?23, NULL, NULL, NULL,
                    NULL, ?24, NULL, NULL,
                    ?25, ?25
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
                    axis_state_str,
                    now,
                ],
            )?;
            get_attention_item_conn(conn, &id)
        })
    }

    pub fn get_attention_item(&self, item_id: &str) -> DbResult<AttentionItem> {
        self.with_read(|conn| get_attention_item_conn(conn, item_id))
    }

    pub fn list_attention_items(
        &self,
        params_in: &AttentionListParams,
    ) -> DbResult<Vec<AttentionItem>> {
        self.with_read(|conn| {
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
                        resolver_ref, expire_reason, read_at, created_at, updated_at,
                        seen_at, axis_state, run_duration_ms, tool_calls_count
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
                item.messages = list_attention_messages_conn(conn, &item.id)?;
            }
            Ok(items)
        })
    }

    pub fn count_actionable_attention(&self) -> DbResult<usize> {
        self.with_read(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM attention_items
                 WHERE blocking = 1 AND status IN ('pending', 'needs_redo', 'asking')",
                [],
                |row| row.get(0),
            )?;
            Ok(usize::try_from(count).unwrap_or(0))
        })
    }

    pub fn count_unread_activity(&self) -> DbResult<usize> {
        self.with_read(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM attention_items
                 WHERE blocking = 0 AND status = 'unread'",
                [],
                |row| row.get(0),
            )?;
            Ok(usize::try_from(count).unwrap_or(0))
        })
    }

    /// Atomically validate idempotency (`client_request_id`) and optimistic concurrency
    /// (`expected_version`), persist the user's explicit decision into `attention_items`,
    /// and enqueue a durable outbox record in `attention_outbox`.
    pub fn begin_attention_resolve(
        &self,
        p: &AttentionResolveParams,
        note_delivery: NoteDeliveryMode,
    ) -> DbResult<BeginResolveOutcome> {
        self.with_write(|conn| {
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
                let item = get_attention_item_conn(conn, &existing_item_id)?;
                return Ok(BeginResolveOutcome::IdempotentReplay {
                    item,
                    outbox_id,
                    outbox_status,
                });
            }

            // 2. Load current item & enforce optimistic version + resolvable state.
            let current = get_attention_item_conn(conn, &p.item_id)?;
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
                command_override: p
                    .command_override
                    .clone()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty()),
                exit_plan_action: p.exit_plan_action,
            };
            let decision_json = serde_json::to_string(&decision)?;
            let next_version = current.version + 1;
            let outbox_id = new_id("outbox");
            let now = now_ms();
            let decided_by = p.decided_by.as_deref().unwrap_or("user");

            let tx_res = crate::tx::tx_immediate(conn, |conn| {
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
            });
            if tx_res.is_err() {
                let latest = get_attention_item_conn(conn, &p.item_id)?;
                return Ok(BeginResolveOutcome::Conflict {
                    latest_item: latest,
                });
            }
            let updated = get_attention_item_conn(conn, &p.item_id)?;
            Ok(BeginResolveOutcome::Accepted {
                item: updated,
                outbox_id,
                decision,
            })
        })
    }

    /// Mark an outbox delivery acknowledged by the target resolver and transition item -> `resolved`.
    pub fn mark_outbox_delivered(&self, outbox_id: &str, item_id: &str) -> DbResult<AttentionItem> {
        self.with_write(|conn| {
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
            get_attention_item_conn(conn, item_id)
        })
    }

    /// Record a delivery error while keeping the outbox row retryable with the same `client_request_id`.
    pub fn mark_outbox_failed(
        &self,
        outbox_id: &str,
        item_id: &str,
        error: &str,
    ) -> DbResult<AttentionItem> {
        self.with_write(|conn| {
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
            get_attention_item_conn(conn, item_id)
        })
    }

    /// Update the persisted `note_delivery` mode on an item's decision after delivery finishes.
    pub fn update_decision_note_delivery(
        &self,
        item_id: &str,
        note_delivery: NoteDeliveryMode,
    ) -> DbResult<AttentionItem> {
        self.with_write(|conn| {
            let item = get_attention_item_conn(conn, item_id)?;
            if let Some(mut dec) = item.decision {
                dec.note_delivery = note_delivery;
                let json = serde_json::to_string(&dec)?;
                conn.execute(
                    "UPDATE attention_items SET decision_json = ?1, updated_at = ?2 WHERE id = ?3",
                    params![json, now_ms(), item_id],
                )?;
            }
            get_attention_item_conn(conn, item_id)
        })
    }

    pub fn list_pending_outbox(&self) -> DbResult<Vec<AttentionOutboxEntry>> {
        self.with_read(|conn| {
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
        })
    }

    /// Atomically create a follow-up ask record (`bypass` or `queued`) with idempotency & version check.
    pub fn create_attention_ask(
        &self,
        p: &AttentionAskParams,
        responder_agent_id: Option<&str>,
        responder_slot_key: Option<&str>,
        mode: AttentionAskMode,
    ) -> DbResult<CreateAskOutcome> {
        self.with_write(|conn| {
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
                let item = get_attention_item_conn(conn, &p.item_id)?;
                return Ok(CreateAskOutcome::IdempotentReplay {
                    item,
                    message: existing_msg,
                });
            }

            let current = get_attention_item_conn(conn, &p.item_id)?;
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
            let item = get_attention_item_conn(conn, &p.item_id)?;
            let msg = get_attention_message_conn(conn, &msg_id)?;
            Ok(CreateAskOutcome::Created { item, message: msg })
        })
    }

    pub fn complete_attention_ask(
        &self,
        message_id: &str,
        status: AttentionAskStatus,
        answer_md: Option<&str>,
        bypass_run_id: Option<&str>,
    ) -> DbResult<(AttentionItem, AttentionMessage)> {
        self.with_write(|conn| {
            let now = now_ms();
            let existing = get_attention_message_conn(conn, message_id)?;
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
            let item = get_attention_item_conn(conn, &existing.item_id)?;
            let msg = get_attention_message_conn(conn, message_id)?;
            Ok((item, msg))
        })
    }

    pub fn list_queued_asks_for_thread(&self, thread_id: &str) -> DbResult<Vec<AttentionMessage>> {
        self.with_read(|conn| {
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
        })
    }

    pub fn update_attention_summary(
        &self,
        item_id: &str,
        state: AttentionSummaryState,
        summary: Option<&AttentionSummary>,
        error: Option<&str>,
    ) -> DbResult<AttentionItem> {
        self.with_write(|conn| {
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
            get_attention_item_conn(conn, item_id)
        })
    }

    pub fn mark_attention_read(&self, item_ids: &[String]) -> DbResult<(usize, usize)> {
        self.with_write(|conn| {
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
        })
    }

    /// Mark blocking items as `seen` (RankSeen demotion) without perturbing `updated_at`.
    pub fn mark_attention_seen(&self, item_ids: &[String]) -> DbResult<usize> {
        self.with_write(|conn| {
            let now = now_ms();
            let mut updated = 0usize;
            for id in item_ids {
                let changed = conn.execute(
                    "UPDATE attention_items
                     SET seen_at = COALESCE(seen_at, ?1)
                     WHERE id = ?2 AND seen_at IS NULL",
                    params![now, id],
                )?;
                updated += changed;
            }
            Ok(updated)
        })
    }

    /// Attach three-axis status and run telemetry (`run_duration_ms`, `tool_calls_count`)
    /// used by the 5-Gate anti-interruption notification stack and honest UI badges.
    pub fn update_attention_telemetry(
        &self,
        item_id: &str,
        axis_state: Option<AttentionAxisState>,
        run_duration_ms: Option<u64>,
        tool_calls_count: Option<u32>,
    ) -> DbResult<AttentionItem> {
        let axis_str = axis_state.map(|a| enum_to_str(&a)).transpose()?;
        let dur_i = run_duration_ms.map(|v| i64::try_from(v).unwrap_or(i64::MAX));
        let tools_i = tool_calls_count.map(i64::from);
        self.with_write(|conn| {
            conn.execute(
                "UPDATE attention_items
                 SET axis_state = COALESCE(?1, axis_state),
                     run_duration_ms = COALESCE(?2, run_duration_ms),
                     tool_calls_count = COALESCE(?3, tool_calls_count)
                 WHERE id = ?4",
                params![axis_str, dur_i, tools_i, item_id],
            )?;
            get_attention_item_conn(conn, item_id)
        })
    }

    pub fn expire_attention_item(&self, item_id: &str, reason: &str) -> DbResult<AttentionItem> {
        self.with_write(|conn| {
            let now = now_ms();
            conn.execute(
                "UPDATE attention_items
                 SET status = 'expired', expire_reason = ?1, version = version + 1, updated_at = ?2
                 WHERE id = ?3 AND blocking = 1 AND status NOT IN ('resolved', 'expired')",
                params![reason, now, item_id],
            )?;
            get_attention_item_conn(conn, item_id)
        })
    }

    pub fn mark_attention_needs_redo(
        &self,
        item_id: &str,
        reason: &str,
    ) -> DbResult<AttentionItem> {
        self.with_write(|conn| {
            let now = now_ms();
            conn.execute(
                "UPDATE attention_items
                 SET status = 'needs_redo', expire_reason = ?1, version = version + 1, updated_at = ?2
                 WHERE id = ?3 AND blocking = 1 AND status NOT IN ('resolved', 'expired')",
                params![reason, now, item_id],
            )?;
            get_attention_item_conn(conn, item_id)
        })
    }

    pub fn list_non_terminal_blocking_attention(&self) -> DbResult<Vec<AttentionItem>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, kind, blocking, status, version,
                        workspace_id, workspace_name, thread_id, thread_title,
                        run_id, node_id, agent_id, slot_key, slot_label, group_key,
                        title, question, consequence, evidence_json, options_json,
                        original_input, summary_json, summary_state, summary_error,
                        decision_json, decided_by, delivery_state, delivery_error,
                        resolver_ref, expire_reason, read_at, created_at, updated_at,
                        seen_at, axis_state, run_duration_ms, tool_calls_count
                 FROM attention_items
                 WHERE blocking = 1 AND status NOT IN ('resolved', 'expired')
                 ORDER BY created_at ASC",
            )?;
            let mut items = stmt
                .query_map([], map_attention_item)?
                .collect::<Result<Vec<_>, _>>()?;
            for item in &mut items {
                item.messages = list_attention_messages_conn(conn, &item.id)?;
            }
            Ok(items)
        })
    }

    pub fn list_pending_similar_attention(
        &self,
        thread_id: &str,
        kind: AttentionKind,
        exclude_id: &str,
    ) -> DbResult<Vec<AttentionItem>> {
        self.with_read(|conn| {
            let kind_str = enum_to_str(&kind)?;
            let mut stmt = conn.prepare(
                "SELECT id, kind, blocking, status, version,
                        workspace_id, workspace_name, thread_id, thread_title,
                        run_id, node_id, agent_id, slot_key, slot_label, group_key,
                        title, question, consequence, evidence_json, options_json,
                        original_input, summary_json, summary_state, summary_error,
                        decision_json, decided_by, delivery_state, delivery_error,
                        resolver_ref, expire_reason, read_at, created_at, updated_at,
                        seen_at, axis_state, run_duration_ms, tool_calls_count
                 FROM attention_items
                 WHERE thread_id = ?1 AND kind = ?2 AND id != ?3
                   AND blocking = 1 AND status IN ('pending', 'needs_redo')
                 ORDER BY created_at ASC",
            )?;
            let mut items = stmt
                .query_map(params![thread_id, kind_str, exclude_id], map_attention_item)?
                .collect::<Result<Vec<_>, _>>()?;
            for item in &mut items {
                item.messages = list_attention_messages_conn(conn, &item.id)?;
            }
            Ok(items)
        })
    }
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
                    resolver_ref, expire_reason, read_at, created_at, updated_at,
                    seen_at, axis_state, run_duration_ms, tool_calls_count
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

fn get_attention_message_conn(conn: &Connection, message_id: &str) -> DbResult<AttentionMessage> {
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
    let seen_at: Option<i64> = row.get(33)?;
    let axis_state_str: Option<String> = row.get(34)?;
    let axis_state: Option<AttentionAxisState> = axis_state_str
        .as_deref()
        .and_then(|s| str_to_enum(s).ok());
    let run_duration_ms: Option<u64> = row
        .get::<_, Option<i64>>(35)?
        .and_then(|v| u64::try_from(v).ok());
    let tool_calls_count: Option<u32> = row
        .get::<_, Option<i64>>(36)?
        .and_then(|v| u32::try_from(v).ok());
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
        seen_at,
        axis_state,
        run_duration_ms,
        tool_calls_count,
        created_at: row.get(31)?,
        updated_at: row.get(32)?,
        messages: Vec::new(),
    })
}

fn derive_initial_axis_state(input: &NewAttentionItem) -> Option<AttentionAxisState> {
    let lower_ev = input.evidence_json.to_ascii_lowercase();
    let lower_title = input.title.to_ascii_lowercase();
    if lower_ev.contains("rate_limit")
        || lower_ev.contains("quota")
        || lower_ev.contains("limit_reached")
        || lower_title.contains("限额")
        || lower_title.contains("rate limit")
    {
        return Some(AttentionAxisState::LimitReached);
    }
    match input.kind {
        AttentionKind::CandidatePick => Some(AttentionAxisState::AwaitingReview),
        AttentionKind::Permission
        | AttentionKind::Question
        | AttentionKind::HumanGate
        | AttentionKind::FailoverOffer
        | AttentionKind::McpToolApproval
        | AttentionKind::McpElicitation
        | AttentionKind::McpSampling => Some(AttentionAxisState::InputRequired),
        AttentionKind::RunCompleted => Some(AttentionAxisState::AwaitingReview),
        AttentionKind::RunInterrupted | AttentionKind::RunFailed | AttentionKind::HandoffDone => Some(AttentionAxisState::Unknown),
    }
}
