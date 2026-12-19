use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

struct Segment {
    open: bool,
    pieces: Vec<(i64, String)>,
}

pub fn text(db: &Connection, sid: i64, after: i64) -> Result<Value> {
    ensure!(after >= 0, "无效的本地编号");
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)",
        [sid],
        |row| row.get(0),
    )?;
    ensure!(exists, "会话不存在");
    let found: Option<(i64, String)> = db
        .query_row(
            "SELECT t.id, t.state FROM events e JOIN turns t ON t.id=e.turn
             WHERE t.session=?1 AND e.kind='delta' ORDER BY e.id DESC LIMIT 1",
            [sid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((turn, state)) = found else {
        return Ok(json!({"changed":false,"session":sid,"cursor":0,"closed":true}));
    };
    let segments = load_segments(db, turn)?;
    let Some(current) = segments.last() else {
        return Ok(json!({"changed":false,"session":sid,"cursor":0,"closed":true}));
    };
    let cursor = current.pieces.last().map(|piece| piece.0).unwrap_or(0);
    let current_text = text_of(current);
    let closed = !current.open || !matches!(state.as_str(), "running" | "waiting");
    let segment = segments.len() as i64;
    if after == cursor {
        return Ok(unchanged(sid, turn, segment, cursor, closed));
    }
    if let Some(pos) = current.pieces.iter().position(|piece| piece.0 == after) {
        let delta: String = current.pieces[pos + 1..]
            .iter()
            .map(|piece| piece.1.as_str())
            .collect();
        return Ok(changed(
            sid, turn, segment, cursor, closed, false, "extend", "", &delta,
        ));
    }
    if let Some(previous) = segments.len().checked_sub(2).map(|index| &segments[index]) {
        if previous.pieces.last().map(|piece| piece.0) == Some(after) {
            return Ok(changed(
                sid,
                turn,
                segment,
                cursor,
                closed,
                false,
                "segment",
                &tail(&text_of(previous)),
                &current_text,
            ));
        }
    }
    let owned: Option<i64> = db
        .query_row(
            "SELECT t.id FROM events e JOIN turns t ON t.id=e.turn
             WHERE t.session=?1 AND e.id=?2 AND e.kind='delta'",
            params![sid, after],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(previous_turn) = owned.filter(|id| *id != turn) {
        let previous = load_segments(db, previous_turn)?
            .last()
            .map(|segment| tail(&text_of(segment)))
            .unwrap_or_default();
        return Ok(changed(
            sid,
            turn,
            segment,
            cursor,
            closed,
            false,
            "turn",
            &previous,
            &current_text,
        ));
    }
    Ok(changed(
        sid,
        turn,
        segment,
        cursor,
        closed,
        true,
        "extend",
        "",
        &current_text,
    ))
}

pub fn tool(db: &Connection, sid: i64) -> Result<Value> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)",
        [sid],
        |row| row.get(0),
    )?;
    ensure!(exists, "会话不存在");
    let hit: Option<(i64, i64, String, String)> = db
        .query_row(
            "SELECT e.turn, e.id, t.state, e.data
             FROM events e JOIN turns t ON t.id=e.turn
             WHERE t.session=?1 AND e.kind IN ('action','tool','diff')
             ORDER BY e.id DESC LIMIT 1",
            [sid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((turn, id, state, raw)) = hit else {
        return Ok(json!({"session":sid}));
    };
    let first: Value = serde_json::from_str(&raw).unwrap_or(json!({}));
    let key = first["key"].as_str().unwrap_or("").to_string();
    let mut stmt = db.prepare(
        "SELECT id, kind, data FROM events
         WHERE turn=?1 AND kind IN ('action','tool','diff')
           AND (?2='' OR json_extract(data,'$.key')=?2)
           AND (?2!='' OR id=?3)
         ORDER BY id",
    )?;
    let mut rows = stmt.query(params![turn, key, id])?;
    let mut call = json!({});
    let mut last = id;
    while let Some(row) = rows.next()? {
        let event_id: i64 = row.get(0)?;
        let kind: String = row.get(1)?;
        let data: String = row.get(2)?;
        let value: Value = serde_json::from_str(&data).unwrap_or(json!({}));
        if call["id"].is_null() {
            call["id"] = json!(event_id);
        }
        last = event_id;
        if kind == "diff" {
            call["kind"] = json!("diff");
        }
        for field in ["key", "via", "tail"] {
            if !value[field].is_null() {
                call[field] = value[field].clone();
            }
        }
        let label = value["label"].as_str().unwrap_or("");
        if !label.is_empty() && (label != "原生工具" || call["label"].is_null()) {
            call["label"] = json!(label);
        }
        if value["status"].is_string() {
            call["status"] = value["status"].clone();
        }
        if value["ok"].is_boolean() {
            call["ok"] = value["ok"].clone();
        }
        if value["body"].is_string() {
            call["body"] = value["body"].clone();
        }
    }
    if call["kind"].is_null() {
        let label = call["label"].as_str().unwrap_or("").to_string();
        let via = call["via"].as_str().unwrap_or("").to_string();
        call["kind"] = json!(if label.contains("补丁") {
            "patch"
        } else if via.contains("原生") {
            "command"
        } else {
            "tool"
        });
    }
    let status = if call["ok"].as_bool() == Some(true) {
        "completed".to_string()
    } else if call["ok"].as_bool() == Some(false) {
        "failed".to_string()
    } else if matches!(call["status"].as_str(), Some("completed" | "failed")) {
        call["status"].as_str().unwrap().to_string()
    } else if matches!(state.as_str(), "running" | "waiting") {
        "running".to_string()
    } else {
        "unknown".to_string()
    };
    call["status"] = json!(status);
    let tail = call["tail"].as_str().unwrap_or("").to_string();
    let body = call["body"].as_str().unwrap_or("").to_string();
    call["session"] = json!(sid);
    call["turn"] = json!(turn);
    call["rev"] = json!(format!("{last}:{:x}", fingerprint(&tail, &body)));
    Ok(call)
}

fn load_segments(db: &Connection, turn: i64) -> Result<Vec<Segment>> {
    let mut stmt = db.prepare(
        "SELECT id, kind, data FROM events
         WHERE turn=?1 AND kind IN ('delta','action','tool','diff') ORDER BY id",
    )?;
    let mut rows = stmt.query([turn])?;
    let mut segments: Vec<Segment> = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let kind: String = row.get(1)?;
        let raw: String = row.get(2)?;
        if kind != "delta" {
            if let Some(segment) = segments.last_mut() {
                segment.open = false;
            }
            continue;
        }
        if segments.last().is_none_or(|segment| !segment.open) {
            segments.push(Segment {
                open: true,
                pieces: Vec::new(),
            });
        }
        let piece = serde_json::from_str::<String>(&raw).unwrap_or_default();
        segments.last_mut().unwrap().pieces.push((id, piece));
    }
    Ok(segments)
}

fn text_of(segment: &Segment) -> String {
    segment
        .pieces
        .iter()
        .map(|piece| piece.1.as_str())
        .collect()
}

fn tail(text: &str) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(400)).collect()
}

fn unchanged(sid: i64, turn: i64, segment: i64, cursor: i64, closed: bool) -> Value {
    json!({
        "changed": false,
        "session": sid,
        "turn": turn,
        "segment": segment,
        "cursor": cursor,
        "closed": closed,
    })
}

fn changed(
    sid: i64,
    turn: i64,
    segment: i64,
    cursor: i64,
    closed: bool,
    reset: bool,
    boundary: &str,
    prior: &str,
    delta: &str,
) -> Value {
    json!({
        "changed": true,
        "reset": reset,
        "boundary": boundary,
        "prior": prior,
        "delta": delta,
        "session": sid,
        "turn": turn,
        "segment": segment,
        "cursor": cursor,
        "closed": closed,
    })
}

fn fingerprint(tail: &str, body: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in tail.bytes().chain(body.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Store;
    use anyhow::Result;

    fn open() -> Result<(tempfile::TempDir, Store)> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        db.create("live", None)?;
        Ok((dir, db))
    }

    fn turn(db: &Store, key: &str, state: &str) -> Result<i64> {
        db.db.execute(
            "INSERT INTO turns(session,client_key,harness,prompt,state) VALUES(1,?,?,?,?)",
            params![key, "codex", key, state],
        )?;
        Ok(db.db.last_insert_rowid())
    }

    fn push(db: &Store, turn: i64, kind: &str, data: &Value) -> Result<i64> {
        db.event(turn, kind, data)?;
        Ok(db.db.last_insert_rowid())
    }

    #[test]
    fn text_reports_extend_segment_turn_and_close() -> Result<()> {
        let (_dir, db) = open()?;
        assert!(text(&db.db, 9, 0).is_err());
        assert_eq!(text(&db.db, 1, 0)?["cursor"], 0);
        let first = turn(&db, "one", "running")?;
        let start = push(&db, first, "delta", &json!("上一轮"))?;
        db.db
            .execute("UPDATE turns SET state='done' WHERE id=?", [first])?;
        let second = turn(&db, "two", "running")?;
        let left = push(&db, second, "delta", &json!("先看"))?;
        push(&db, second, "delta", &json!("这里"))?;
        push(&db, second, "delta", &json!("继续"))?;
        let extended = text(&db.db, 1, left)?;
        assert_eq!(extended["boundary"], "extend");
        assert_eq!(extended["delta"], "这里继续");
        assert_eq!(extended["closed"], false);
        assert_eq!(
            text(&db.db, 1, extended["cursor"].as_i64().unwrap())?["changed"],
            false
        );

        push(&db, second, "action", &json!({"label":"读取","key":"read"}))?;
        let closed = text(&db.db, 1, extended["cursor"].as_i64().unwrap())?;
        assert_eq!(closed["changed"], false);
        assert_eq!(closed["closed"], true);

        push(&db, second, "delta", &json!("第二段"))?;
        let split = text(&db.db, 1, extended["cursor"].as_i64().unwrap())?;
        assert_eq!(split["boundary"], "segment");
        assert_eq!(split["prior"], "先看这里继续");
        assert_eq!(split["delta"], "第二段");
        assert_eq!(split["reset"], false);
        let fresh = text(&db.db, 1, 0)?;
        assert_eq!(fresh["reset"], true);
        assert_eq!(fresh["delta"], "第二段");
        assert_eq!(fresh["prior"], "");

        push(
            &db,
            second,
            "action",
            &json!({"label":"再读","key":"again"}),
        )?;
        let third = push(&db, second, "delta", &json!("第三段"))?;
        let skipped = text(&db.db, 1, extended["cursor"].as_i64().unwrap())?;
        assert_eq!(skipped["reset"], true);
        assert_eq!(skipped["delta"], "第三段");
        let switched = text(&db.db, 1, start)?;
        assert_eq!(switched["boundary"], "turn");
        assert_eq!(switched["prior"], "上一轮");
        assert_eq!(switched["delta"], "第三段");
        assert_eq!(switched["cursor"], third);
        Ok(())
    }

    #[test]
    fn tool_merges_one_call_and_notices_live_output() -> Result<()> {
        let (_dir, db) = open()?;
        assert!(tool(&db.db, 4).is_err());
        assert_eq!(tool(&db.db, 1)?, json!({"session":1}));
        let id = turn(&db, "work", "running")?;
        let started = push(
            &db,
            id,
            "action",
            &json!({"label":"pnpm test","key":"cmd","via":"Codex 原生","tail":""}),
        )?;
        let running = tool(&db.db, 1)?;
        assert_eq!(running["id"], started);
        assert_eq!(running["status"], "running");
        assert_eq!(running["kind"], "command");
        db.db.execute(
            "UPDATE events SET data=json_set(data,'$.tail','ok') WHERE id=?",
            [started],
        )?;
        let updated = tool(&db.db, 1)?;
        assert_ne!(updated["rev"], running["rev"]);
        assert_eq!(updated["tail"], "ok");
        push(
            &db,
            id,
            "tool",
            &json!({"label":"原生工具","key":"cmd","ok":false,"body":"failed"}),
        )?;
        let done = tool(&db.db, 1)?;
        assert_eq!(done["id"], started);
        assert_eq!(done["label"], "pnpm test");
        assert_eq!(done["status"], "failed");
        assert_eq!(done["body"], "failed");

        push(
            &db,
            id,
            "action",
            &json!({"label":"原生补丁","key":"patch"}),
        )?;
        push(
            &db,
            id,
            "diff",
            &json!({"key":"patch","label":"原生补丁","ok":true,"body":"a.rs"}),
        )?;
        let patch = tool(&db.db, 1)?;
        assert_eq!(patch["kind"], "diff");
        assert_eq!(patch["status"], "completed");

        push(&db, id, "action", &json!({"label":"单独一步"}))?;
        let single = tool(&db.db, 1)?;
        assert_eq!(single["label"], "单独一步");
        assert_eq!(single["kind"], "tool");
        assert!(single["key"].is_null());
        Ok(())
    }
}
