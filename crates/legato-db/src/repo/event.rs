use legato_protocol::{EventsReplayResult, PushEvent, SequencedPushEvent};
use rusqlite::{Connection, OptionalExtension, params};

use crate::codec::now_ms;
use crate::error::DbResult;
use crate::pool::Store;

const MAX_RETAINED_PUSH_EVENTS: i64 = 10_000;

impl Store {
    pub fn append_event(
        &self,
        run_id: &str,
        node_id: Option<&str>,
        thread_id: &str,
        event_type: &str,
        payload_json: &str,
    ) -> DbResult<i64> {
        self.with_write(|conn| {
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
        })
    }

    /// Return the highest persisted sequence number in `events` (0 if empty).
    pub fn max_event_seq(&self) -> DbResult<u64> {
        self.with_read(|conn| {
            let max_seq: Option<i64> =
                conn.query_row("SELECT MAX(seq) FROM events", [], |row| row.get(0))?;
            Ok(max_seq.and_then(|v| u64::try_from(v).ok()).unwrap_or(0))
        })
    }

    /// Persist a durable `PushEvent` with a monotonic database-backed sequence number for `events.replay`.
    pub fn persist_push_event(
        &self,
        run_id: Option<&str>,
        node_id: Option<&str>,
        thread_id: Option<&str>,
        event: &PushEvent,
    ) -> DbResult<u64> {
        self.with_write(|conn| Self::insert_push(conn, run_id, node_id, thread_id, event))
    }

    /// Atomically append a run/goal event and the latest unpublished ledger, if any.
    /// Using the revision instead of wall time handles delayed or duplicate notifications.
    pub fn persist_status_with_ledger(
        &self,
        run_id: Option<&str>,
        thread_id: &str,
        event: &PushEvent,
    ) -> DbResult<(u64, Option<(u64, PushEvent)>)> {
        self.with_write_tx(|conn| {
            let seq = Self::insert_push(conn, run_id, None, Some(thread_id), event)?;
            let pending: Option<i64> = conn
                .query_row(
                    "DELETE FROM pending_ledger_updates WHERE thread_id=?1 RETURNING rev",
                    [thread_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(rev) = pending
                && let Some(ledger) = Self::latest_ledger(conn, thread_id)?
                && ledger.rev == rev
                && ledger.source_run_id.is_none()
            {
                let update = PushEvent::ThreadLedgerUpdated(ledger);
                let next = Self::insert_push(conn, None, None, Some(thread_id), &update)?;
                return Ok((seq, Some((next, update))));
            }
            Ok((seq, None))
        })
    }

    fn insert_push(
        conn: &Connection,
        run_id: Option<&str>,
        node_id: Option<&str>,
        thread_id: Option<&str>,
        event: &PushEvent,
    ) -> DbResult<u64> {
        let payload = serde_json::to_string(event)?;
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
    pub fn replay_push_events(&self, since_seq: u64, limit: usize) -> DbResult<EventsReplayResult> {
        self.with_read(|conn| {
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
        })
    }
}
