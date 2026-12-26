use crate::{DbResult, Store, codec::now_ms};
use legato_protocol::PushEvent;
use rusqlite::{OptionalExtension, params};

#[derive(Debug)]
pub struct BoardRecord {
    pub revision: u64,
    pub last_event_seq: u64,
    pub snapshot_json: String,
}

#[derive(Debug)]
pub struct BoardHistory {
    pub through: u64,
    pub partial: bool,
    pub events: Vec<PushEvent>,
}

impl Store {
    pub fn load_board(&self, run: &str) -> DbResult<Option<BoardRecord>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT revision,last_event_seq,snapshot_json FROM run_boards WHERE run_id=?1",
                [run],
                |r| {
                    Ok(BoardRecord {
                        revision: r.get(0)?,
                        last_event_seq: r.get(1)?,
                        snapshot_json: r.get(2)?,
                    })
                },
            )
            .optional()?)
        })
    }

    pub fn save_board(&self, run: &str, b: &BoardRecord) -> DbResult<()> {
        self.save_board_snapshot(run, b, None)
    }

    /// A stale drawing reply must not replace the current scene, even if the run
    /// was cancelled or retried while the scene was being validated.
    pub fn save_board_snapshot(
        &self,
        run: &str,
        b: &BoardRecord,
        writer: Option<(&str, i64, bool)>,
    ) -> DbResult<()> {
        self.with_write(|c| {
            let written = c.execute(
                "INSERT INTO run_boards(run_id,revision,last_event_seq,snapshot_json,updated_at)
                 SELECT ?1,?2,?3,?4,?5 FROM runs r WHERE r.id=?1
                 AND (?6 IS NULL OR (r.shape='single' AND r.primary_agent_id='codex'
                   AND EXISTS(SELECT 1 FROM run_boards b WHERE b.run_id=r.id AND b.revision=?2-1
                     AND json_extract(b.snapshot_json,'$.board_enabled')=1
                     AND json_extract(b.snapshot_json,'$.drawing_state')=iif(?8,'finalizing','active'))
                   AND EXISTS(SELECT 1 FROM run_nodes n WHERE n.id=?6 AND n.run_id=r.id
                     AND n.kind='agent' AND n.agent_id='codex' AND n.node_key='answer'
                     AND n.attempt_epoch=?7 AND (
                       (?8 AND r.status IN ('succeeded','failed') AND n.status!='cancelled')
                       OR (NOT ?8 AND r.status='running' AND n.status='running')))))
                 ON CONFLICT(run_id) DO UPDATE SET revision=excluded.revision,
                 last_event_seq=excluded.last_event_seq,snapshot_json=excluded.snapshot_json,
                 updated_at=excluded.updated_at
                 WHERE excluded.revision>=revision AND excluded.last_event_seq>=last_event_seq",
                params![run, b.revision, b.last_event_seq, b.snapshot_json, now_ms(), writer.map(|w| w.0), writer.map(|w| w.1),writer.map(|w|w.2)],
            )?;
            if written == 0
                && !c.query_row("SELECT EXISTS(SELECT 1 FROM runs WHERE id=?)", [run], |r| {
                    r.get::<_, bool>(0)
                })?
            {
                return Err(crate::DbError::NotFound(run.into()));
            }
            if written == 0 && writer.is_some() {
                return Err(crate::DbError::Conflict("stale board writer".into()));
            }
            Ok(())
        })
    }

    pub fn unfinished_boards(&self) -> DbResult<Vec<String>> {
        self.with_read(|c| {
            let mut s = c.prepare(
                "SELECT b.run_id FROM run_boards b JOIN runs r ON b.run_id=r.id
                WHERE r.status NOT IN ('failed','succeeded','cancelled')
                OR json_extract(b.snapshot_json,'$.status') IS NOT r.status
                OR json_extract(b.snapshot_json,'$.drawing_state')='finalizing'",
            )?;
            Ok(s.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
        })
    }

    pub fn previous_board_answer(&self, run: &str) -> DbResult<Option<String>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT substr(m.content_md,1,2400) FROM messages m
             JOIN runs r ON r.id=m.run_id JOIN runs current ON current.id=?1
             WHERE m.thread_id=current.thread_id AND m.role='assistant' AND m.tag IS NULL
               AND r.rowid<current.rowid
             ORDER BY m.created_at DESC,m.rowid DESC LIMIT 1",
                [run],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    pub fn board_inputs(&self, run: &str) -> DbResult<(Option<String>, Option<String>)> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT user_input, latest_live_input FROM messages
            WHERE preview_run_id=? AND role='user' AND tag IS NULL ORDER BY rowid DESC LIMIT 1",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default())
        })
    }

    /// A global sequence gap may contain other runs. Always page in source order.
    pub fn board_history(&self, run: &str, after: u64, through: u64) -> DbResult<BoardHistory> {
        self.with_read(|c| {
            let oldest: u64 = c.query_row(
                "SELECT COALESCE(MIN(seq),0) FROM events WHERE event_type='push_event'",
                [],
                |r| r.get(0),
            )?;
            let mut s = c.prepare(
                "SELECT seq,payload_json FROM events WHERE run_id=?1 AND event_type='push_event'
                AND seq>?2 AND seq<=?3 ORDER BY seq LIMIT 128",
            )?;
            let mut events = Vec::new();
            let mut high = after;
            let mut partial = after.saturating_add(1) < oldest;
            let mut rows = s.query(params![run, after, through])?;
            while let Some(r) = rows.next()? {
                high = r.get(0)?;
                match serde_json::from_str::<PushEvent>(&r.get::<_, String>(1)?) {
                    Ok(event) => events.push(event),
                    Err(_) => partial = true,
                }
            }
            Ok(BoardHistory {
                through: if high == after { through } else { high },
                partial,
                events,
            })
        })
    }

    pub fn board_attention_ids(&self, run: &str) -> DbResult<Vec<String>> {
        self.with_read(|c| {
            let mut s = c.prepare(
                "SELECT id FROM attention_items WHERE run_id=? AND blocking=1 ORDER BY created_at",
            )?;
            Ok(s.query_map([run], |r| r.get(0))?
                .collect::<Result<_, _>>()?)
        })
    }
}

#[test]
fn snapshots_are_monotonic_and_deleted_with_their_run() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let ws = db.create_workspace("test", "/tmp", Default::default(), Default::default())?;
    let t = db.create_thread(&ws.id, None, "board", ws.mode)?;
    let run = || {
        db.create_run(
            &t.id,
            legato_protocol::RunShape::Single,
            Default::default(),
            "test",
            None,
            None,
        )
    };
    let a = run()?.id;
    let b = run()?.id;
    let mut snapshot = BoardRecord {
        revision: 3,
        last_event_seq: 7,
        snapshot_json: "{}".into(),
    };
    db.save_board(&a, &snapshot)?;
    db.save_board(&b, &snapshot)?;
    snapshot.revision = 1;
    db.save_board(&b, &snapshot)?;
    db.with_write(|c| {
        c.execute("DELETE FROM runs WHERE id=?", [&a])?;
        Ok(())
    })?;
    assert!(db.load_board(&a)?.is_none());
    assert!(matches!(
        db.save_board(&a, &snapshot),
        Err(crate::DbError::NotFound(_))
    ));
    assert_eq!(db.load_board(&b)?.map(|s| s.revision), Some(3));
    Ok(())
}

#[test]
fn older_database_retains_the_original_goal_and_migrates_idempotently() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let ws = db.create_workspace("test", "/tmp", Default::default(), Default::default())?;
    let t = db.create_thread(&ws.id, None, "board", ws.mode)?;
    let r = db.create_run(
        &t.id,
        legato_protocol::RunShape::Single,
        Default::default(),
        "assembled",
        None,
        None,
    )?;
    db.append_run_prompt(&t.id, &r.id, "assembled", Some("original"))?;
    db.set_thread_active_run(&t.id, Some(&r.id))?;
    db.with_write(|conn| {
        conn.execute_batch(
            "DROP TABLE run_boards; ALTER TABLE messages DROP COLUMN latest_live_input;",
        )?;
        crate::migrations::initialize_schema(conn)?;
        crate::migrations::initialize_schema(conn)
    })?;
    assert!(db.load_board(&r.id)?.is_none());
    assert_eq!(db.board_inputs(&r.id)?, (Some("original".into()), None));
    db.record_live_input(&r.id, "first")?;
    db.record_live_input(&r.id, "second")?;
    assert_eq!(
        db.board_inputs(&r.id)?,
        (Some("original".into()), Some("second".into()))
    );
    Ok(())
}
