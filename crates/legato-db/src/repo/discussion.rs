use legato_protocol::{
    ClaimsBoard, DecisionPacket, DiscussionRoom, DiscussionRoomStatus, RoomMessage,
    RoomReactionKind, RoomSenderKind,
};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

impl Store {
    #[allow(clippy::too_many_arguments)]
    pub fn create_discussion_room(
        &self,
        thread_id: &str,
        run_id: &str,
        moderator_agent_id: &str,
        participants: &[String],
        topic: &str,
        source_patch_id: Option<&str>,
        parked_compare_run_id: Option<&str>,
    ) -> DbResult<DiscussionRoom> {
        let now = now_ms();
        let room = DiscussionRoom {
            id: new_id("room"),
            thread_id: thread_id.to_owned(),
            run_id: run_id.to_owned(),
            moderator_agent_id: moderator_agent_id.to_owned(),
            participants: participants.to_vec(),
            topic: topic.to_owned(),
            source_patch_id: source_patch_id.map(str::to_owned),
            parked_compare_run_id: parked_compare_run_id.map(str::to_owned),
            claims_board: ClaimsBoard::default(),
            decision_packet: None,
            status: DiscussionRoomStatus::Running,
            round_count: 0,
            created_at: now,
            updated_at: now,
        };
        let participants_json = serde_json::to_string(&room.participants)?;
        let claims_json = serde_json::to_string(&room.claims_board)?;
        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO discussion_rooms (
                    id, thread_id, run_id, moderator_agent_id, participants_json, topic,
                    source_patch_id, parked_compare_run_id, claims_board_json, decision_packet_json,
                    status, round_count, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, 0, ?11, ?11)",
                params![
                    room.id,
                    room.thread_id,
                    room.run_id,
                    room.moderator_agent_id,
                    participants_json,
                    room.topic,
                    room.source_patch_id,
                    room.parked_compare_run_id,
                    claims_json,
                    enum_to_str(&room.status)?,
                    room.created_at,
                ],
            )?;
            Ok(room)
        })
    }

    pub fn get_discussion_room(&self, room_id: &str) -> DbResult<DiscussionRoom> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, thread_id, run_id, moderator_agent_id, participants_json, topic,
                        source_patch_id, parked_compare_run_id, claims_board_json,
                        decision_packet_json, status, round_count, created_at, updated_at
                 FROM discussion_rooms WHERE id = ?1",
                params![room_id],
                map_discussion_room,
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("discussion_room {room_id}")))
        })
    }

    pub fn get_discussion_room_by_run(&self, run_id: &str) -> DbResult<Option<DiscussionRoom>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, thread_id, run_id, moderator_agent_id, participants_json, topic,
                        source_patch_id, parked_compare_run_id, claims_board_json,
                        decision_packet_json, status, round_count, created_at, updated_at
                 FROM discussion_rooms WHERE run_id = ?1 LIMIT 1",
                params![run_id],
                map_discussion_room,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn list_discussion_rooms(&self, thread_id: &str) -> DbResult<Vec<DiscussionRoom>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, thread_id, run_id, moderator_agent_id, participants_json, topic,
                        source_patch_id, parked_compare_run_id, claims_board_json,
                        decision_packet_json, status, round_count, created_at, updated_at
                 FROM discussion_rooms
                 WHERE thread_id = ?1
                 ORDER BY updated_at DESC",
            )?;
            let rows = stmt
                .query_map(params![thread_id], map_discussion_room)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn update_discussion_room(
        &self,
        room_id: &str,
        participants: Option<&[String]>,
        claims_board: Option<&ClaimsBoard>,
        decision_packet: Option<&DecisionPacket>,
        status: Option<DiscussionRoomStatus>,
        round_count: Option<u32>,
    ) -> DbResult<DiscussionRoom> {
        let now = now_ms();
        let participants_json = participants.map(serde_json::to_string).transpose()?;
        let claims_json = claims_board.map(serde_json::to_string).transpose()?;
        let packet_json = decision_packet.map(serde_json::to_string).transpose()?;
        let status_str = status.map(|s| enum_to_str(&s)).transpose()?;
        let round_i64 = round_count.map(i64::from);

        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE discussion_rooms
                 SET participants_json = COALESCE(?1, participants_json),
                     claims_board_json = COALESCE(?2, claims_board_json),
                     decision_packet_json = COALESCE(?3, decision_packet_json),
                     status = COALESCE(?4, status),
                     round_count = COALESCE(?5, round_count),
                     updated_at = ?6
                 WHERE id = ?7",
                params![
                    participants_json,
                    claims_json,
                    packet_json,
                    status_str,
                    round_i64,
                    now,
                    room_id,
                ],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("discussion_room {room_id}")));
            }
            Ok(())
        })?;
        self.get_discussion_room(room_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_room_message(
        &self,
        room_id: &str,
        sender_kind: RoomSenderKind,
        agent_id: Option<&str>,
        reply_to_msg_id: Option<&str>,
        evidence_refs: &[String],
        reaction_kind: RoomReactionKind,
        content_md: &str,
    ) -> DbResult<RoomMessage> {
        let now = now_ms();
        let refs_json = serde_json::to_string(evidence_refs)?;
        self.with_write(|conn| {
            let seq: i64 = conn.query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM room_messages WHERE room_id = ?1",
                params![room_id],
                |row| row.get(0),
            )?;
            let msg = RoomMessage {
                id: new_id("rmsg"),
                room_id: room_id.to_owned(),
                seq,
                sender_kind,
                agent_id: agent_id.map(str::to_owned),
                reply_to_msg_id: reply_to_msg_id.map(str::to_owned),
                evidence_refs: evidence_refs.to_vec(),
                reaction_kind,
                content_md: content_md.to_owned(),
                created_at: now,
            };
            conn.execute(
                "INSERT INTO room_messages (
                    id, room_id, seq, sender_kind, agent_id, reply_to_msg_id,
                    evidence_refs_json, reaction_kind, content_md, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    msg.id,
                    msg.room_id,
                    msg.seq,
                    enum_to_str(&msg.sender_kind)?,
                    msg.agent_id,
                    msg.reply_to_msg_id,
                    refs_json,
                    enum_to_str(&msg.reaction_kind)?,
                    msg.content_md,
                    msg.created_at,
                ],
            )?;
            conn.execute(
                "UPDATE discussion_rooms SET updated_at = ?1 WHERE id = ?2",
                params![now, room_id],
            )?;
            Ok(msg)
        })
    }

    pub fn list_room_messages(&self, room_id: &str) -> DbResult<Vec<RoomMessage>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, room_id, seq, sender_kind, agent_id, reply_to_msg_id,
                        evidence_refs_json, reaction_kind, content_md, created_at
                 FROM room_messages
                 WHERE room_id = ?1
                 ORDER BY seq ASC",
            )?;
            let rows = stmt
                .query_map(params![room_id], map_room_message)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Startup reconciliation (G12): any `running` discussion room left over from a prior daemon
    /// process transitions cleanly to `awaiting_decision` so the user can resume or settle it.
    pub fn reconcile_interrupted_discussions(&self) -> DbResult<Vec<DiscussionRoom>> {
        self.with_write(|conn| {
            let now = now_ms();
            let ids: Vec<String> = {
                let mut stmt = conn.prepare(
                    "SELECT id FROM discussion_rooms WHERE status = 'running'",
                )?;
                let mapped = stmt.query_map([], |row| row.get::<_, String>(0))?;
                mapped.collect::<Result<Vec<_>, _>>()?
            };
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            conn.execute(
                "UPDATE discussion_rooms
                 SET status = 'awaiting_decision', updated_at = ?1
                 WHERE status = 'running'",
                params![now],
            )?;
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(room) = conn
                    .query_row(
                        "SELECT id, thread_id, run_id, moderator_agent_id, participants_json, topic,
                                source_patch_id, parked_compare_run_id, claims_board_json,
                                decision_packet_json, status, round_count, created_at, updated_at
                         FROM discussion_rooms WHERE id = ?1",
                        params![id],
                        map_discussion_room,
                    )
                    .optional()?
                {
                    out.push(room);
                }
            }
            Ok(out)
        })
    }
}

fn map_discussion_room(row: &Row<'_>) -> rusqlite::Result<DiscussionRoom> {
    let participants_json: String = row.get(4)?;
    let claims_json: String = row.get(8)?;
    let packet_json: Option<String> = row.get(9)?;
    let status_str: String = row.get(10)?;
    let round_i64: i64 = row.get(11)?;

    let participants: Vec<String> = serde_json::from_str(&participants_json).unwrap_or_default();
    let claims_board: ClaimsBoard = serde_json::from_str(&claims_json).unwrap_or_default();
    let decision_packet: Option<DecisionPacket> = packet_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok());

    Ok(DiscussionRoom {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        run_id: row.get(2)?,
        moderator_agent_id: row.get(3)?,
        participants,
        topic: row.get(5)?,
        source_patch_id: row.get(6)?,
        parked_compare_run_id: row.get(7)?,
        claims_board,
        decision_packet,
        status: str_to_enum(&status_str)?,
        round_count: u32::try_from(round_i64).unwrap_or(0),
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

fn map_room_message(row: &Row<'_>) -> rusqlite::Result<RoomMessage> {
    let sender_str: String = row.get(3)?;
    let refs_json: String = row.get(6)?;
    let reaction_str: String = row.get(7)?;
    let evidence_refs: Vec<String> = serde_json::from_str(&refs_json).unwrap_or_default();

    Ok(RoomMessage {
        id: row.get(0)?,
        room_id: row.get(1)?,
        seq: row.get(2)?,
        sender_kind: str_to_enum(&sender_str)?,
        agent_id: row.get(4)?,
        reply_to_msg_id: row.get(5)?,
        evidence_refs,
        reaction_kind: str_to_enum(&reaction_str)?,
        content_md: row.get(8)?,
        created_at: row.get(9)?,
    })
}
