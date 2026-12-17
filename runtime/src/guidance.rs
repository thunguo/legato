//! A supplementary instruction is never a new job. Only a matching, acknowledged
//! turn/steer becomes part of the committed transcript.
use crate::db::{Store, rows};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

impl Store {
    pub fn steer(&self, sid: i64, turn: i64, body: &str) -> Result<Value> {
        ensure!(
            !body.trim().is_empty() && body.len() <= 64 * 1024,
            "请用 64 KiB 以内的纯文字补充本轮"
        );
        ensure!(crate::context::public(&self.db, sid)?, "仅支持主会话");
        let n=self.db.execute("INSERT OR IGNORE INTO guidance(turn,body,state)
          SELECT id,?3,'queued' FROM turns WHERE id=?2 AND session=?1 AND state='running' AND cancel=0
          AND coalesce((SELECT goal FROM goal_turn WHERE turn=?2),0)=coalesce((SELECT current FROM goal_focus WHERE owner=?1),0)
          AND harness='codex' AND EXISTS(SELECT 1 FROM events WHERE turn=?2 AND kind='steer_ready')
          AND id NOT IN (SELECT anchor FROM rounds)",params![sid,turn,body])?;
        ensure!(n == 1, "本轮已结束、正在等待或已有补充待确认。草稿已保留。");
        Ok(json!({"id":self.db.last_insert_rowid(),"turn":turn}))
    }
}

pub(crate) fn take(
    db: &Connection,
    turn: i64,
    native: &str,
    expected: &str,
) -> Result<Option<Value>> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM guidance WHERE turn=? AND state='queued')",
        [turn],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let pending=db.query_row("UPDATE guidance SET state='sent' WHERE turn=? AND state='queued' AND EXISTS(SELECT 1 FROM turns t WHERE t.id=guidance.turn AND t.state='running' AND t.cancel=0) RETURNING id,body",[turn],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?;
    Ok(pending.map(|(id,body)|json!({"jsonrpc":"2.0","id":format!("guide-{id}"),"method":"turn/steer","params":{"threadId":native,"expectedTurnId":expected,"input":[{"type":"text","text":body}]}})))
}
pub(crate) fn acknowledge(db: &Connection, turn: i64, expected: &str, msg: &Value) -> Result<bool> {
    if msg.get("method").is_some() {
        return Ok(false);
    }
    let Some(id) = msg["id"]
        .as_str()
        .and_then(|s| s.strip_prefix("guide-"))
        .and_then(|s| s.parse::<i64>().ok())
    else {
        return Ok(false);
    };
    let state = if !msg["error"].is_null() {
        "rejected"
    } else if msg["result"]["turnId"] == expected {
        "accepted"
    } else {
        "unknown"
    };
    db.execute(
        "UPDATE guidance SET state=? WHERE id=? AND turn=? AND state='sent'",
        params![state, id, turn],
    )?;
    Ok(true)
}
pub(crate) fn close(db: &Connection, id: i64) -> Result<()> {
    db.execute("UPDATE guidance SET state=CASE state WHEN 'sent' THEN 'unknown' ELSE 'expired' END WHERE turn=? AND state IN ('queued','sent')",[id])?;
    Ok(())
}
pub(crate) fn decorate(db: &Connection, sid: i64, data: &mut Value) -> Result<()> {
    data["guidance"] = json!(rows(
        db,
        "SELECT json_object('id',g.id,'turn',g.turn,'body',g.body,'state',g.state) FROM guidance g JOIN turns t ON t.id=g.turn WHERE t.session=? ORDER BY g.id",
        [sid]
    )?);
    data["versions"] = json!(rows(
        db,
        "WITH groups AS (SELECT original FROM revisions r JOIN turns t ON t.id=r.turn WHERE t.session=?1 UNION SELECT original FROM revisions r JOIN turns t ON t.id=r.original WHERE t.session=?1), variants AS (SELECT original,original AS turn FROM groups UNION SELECT original,turn FROM revisions WHERE original IN groups) SELECT json_object('original',v.original,'turn',v.turn,'session',t.session) FROM variants v JOIN turns t ON t.id=v.turn ORDER BY v.turn",
        [sid]
    )?);
    data["kept"] = json!(
        rows(
            db,
            "SELECT json_array(k.turn) FROM kept k JOIN turns t ON t.id=k.turn WHERE t.session=?",
            [sid]
        )?
        .iter()
        .map(|v| v[0].clone())
        .collect::<Vec<_>>()
    );
    data["capacities"] = json!(rows(
        db,
        "WITH records AS (SELECT t.harness AS h,coalesce(json_extract(o.settings,'$.model'),'') AS model,e.data,row_number() OVER (PARTITION BY t.harness,coalesce(json_extract(o.settings,'$.model'),'') ORDER BY e.id DESC) AS n FROM turns t JOIN events e ON e.turn=t.id LEFT JOIN run_options o ON o.turn=t.id WHERE t.session=? AND e.kind='usage') SELECT json_object('harness',h,'model',model,'usage',json(data)) FROM records WHERE n=1",
        [sid]
    )?);
    for t in data["turns"]
        .as_array_mut()
        .context("缺少会话记录")?
        .iter_mut()
        .filter(|t| t["state"] == "running" && t["harness"] == "codex")
    {
        t["steer"] = json!(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE turn=? AND kind='steer_ready')",
            [t["turn"].as_i64()],
            |r| r.get::<_, bool>(0)
        )?);
    }
    Ok(())
}
