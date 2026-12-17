//! A session checklist is a versioned projection. Native plans remain in events.
use crate::{
    db::rows,
    hub::{list, s},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

// Checklist updates are session events, including in scratch sessions. Keep
// them separate from project operations and their approval / history records.
pub(crate) fn report(ctx: &crate::adapter::ContextRun<'_>, args: &Value) -> Result<Value> {
    ensure!(
        crate::context::public(&ctx.db.db, ctx.job.sid)?
            && ctx.job.options["extract"] != true
            && ctx.job.options["classify"] != true,
        "仅主会话可报告清单进度"
    );
    let input = args["steps"].as_str().unwrap_or_default();
    if input.len() > 128 * 1024 {
        return Ok(json!({"ok":false,"text":"清单过长"}));
    }
    let steps = serde_json::from_str::<Value>(input).unwrap_or(Value::Null);
    let list = list(&steps);
    if list.is_empty()
        || list.len() > 200
        || list.iter().any(|x| {
            s(&x["step"]).trim().is_empty()
                || s(&x["step"]).chars().count() > 500
                || !matches!(s(&x["status"]), "pending" | "inProgress" | "completed")
        })
    {
        return Ok(json!({"ok":false,"text":"需要 step 和 status 的 JSON 数组"}));
    }
    ctx.event("plan", &steps)?;
    Ok(json!({"ok":true,"text":"进度已记录。与用户编辑冲突的状态由用户确认。"}))
}

pub fn current(db: &Connection, sid: i64) -> Result<Value> {
    Ok(db
        .query_row(
            "SELECT json_object('rev',rev,'items',json(items)) FROM task_lists WHERE session=?",
            [sid],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| json!({"rev":0,"items":[]})))
}
fn save(db: &Connection, sid: i64, items: &Value, source: &str, turn: i64) -> Result<()> {
    ensure!(
        list(items).len() <= 200 && items.to_string().len() <= 256 * 1024,
        "清单过长，请精简后保存"
    );
    db.execute("INSERT INTO task_lists VALUES(?,1,?) ON CONFLICT(session) DO UPDATE SET rev=rev+1,items=excluded.items",params![sid,items])?;
    // A plan produced during a turn must not leak into a branch before its first message.
    db.execute("INSERT INTO task_history(session,rev,at_seq,source,origin,items) SELECT session,rev,coalesce((SELECT max(seq) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=?1),0)+EXISTS(SELECT 1 FROM turns WHERE session=?1 AND state IN ('running','waiting')),?2,?3,items FROM task_lists WHERE session=?1",params![sid,source,turn])?;
    Ok(())
}
// A plan item follows its originating turn, even after regrouping.
// User-authored checklist entries without an origin remain session-level.
fn visible(item: &Value, skip: &Value) -> bool {
    item["turn"]
        .as_i64()
        .is_none_or(|t| !list(skip).contains(&json!(format!("t:{t}"))))
}
fn filter(items: &mut Value, skip: &Value) {
    if let Some(items) = items.as_array_mut() {
        items.retain(|item| visible(item, skip));
        for item in items {
            if !visible(&item["suggestion"], skip) {
                item.as_object_mut().unwrap().remove("suggestion");
            }
        }
    }
}
pub fn scoped(db: &Connection, sid: i64) -> Result<Value> {
    let mut doc = current(db, sid)?;
    let (_, _, skip) = crate::objectives::scope(db, sid, 0, &Value::Null)?;
    filter(&mut doc["items"], &skip);
    Ok(doc)
}
pub fn fork(
    db: &Connection,
    from: i64,
    to: i64,
    cut: i64,
    skip: &Value,
    keys: &std::collections::HashMap<String, String>,
) -> Result<()> {
    if let Some(mut items) = db
        .query_row(
            "SELECT items FROM task_history WHERE session=? AND at_seq<=? ORDER BY id DESC LIMIT 1",
            params![from, cut],
            |r| r.get::<_, Value>(0),
        )
        .optional()?
    {
        filter(&mut items, skip);
        for item in items.as_array_mut().unwrap() {
            for key in ["turn", "suggestion"] {
                let val = if key == "turn" {
                    &mut item["turn"]
                } else if item["suggestion"].is_object() {
                    &mut item["suggestion"]["turn"]
                } else {
                    continue;
                };
                if let Some(t) = val.as_i64() {
                    *val = json!(
                        keys.get(&format!("t:{t}"))
                            .and_then(|k| k.strip_prefix("t:")?.parse::<i64>().ok())
                    );
                }
            }
        }
        save(db, to, &items, "分叉快照", 0)?;
    }
    Ok(())
}
pub fn user(db: &Connection, sid: i64, v: &Value) -> Result<Value> {
    let mut doc = current(db, sid)?;
    if v["action"] == "history" {
        let (_, _, skip) = crate::objectives::scope(db, sid, 0, &Value::Null)?;
        let mut snapshots = rows(
            db,
            "SELECT json_object('rev',rev,'source',source,'turn',origin,'created',created,'items',json(items)) FROM task_history WHERE session=? AND origin NOT IN (SELECT substr(value,3)+0 FROM json_each(?) WHERE value LIKE 't:%') ORDER BY id DESC LIMIT 40",
            params![sid, skip],
        )?;
        for snap in &mut snapshots {
            filter(&mut snap["items"], &skip);
        }
        return Ok(json!(snapshots));
    }
    ensure!(
        v["revision"] == doc["rev"],
        "清单刚刚更新，请核对最新内容后再保存"
    );
    let items = doc["items"].as_array_mut().unwrap();
    let name = s(&v["title"]).trim();
    let title = || -> Result<String> {
        ensure!(
            (1..=500).contains(&name.chars().count()),
            "请输入 1–500 字的任务"
        );
        Ok(name.into())
    };
    if v["action"] == "add" {
        items.push(json!({"id":Uuid::new_v4().to_string(),"step":title()?,"status":"pending","source":"我","edited":true}));
    } else {
        let (_, _, skip) = crate::objectives::scope(db, sid, 0, &Value::Null)?;
        let i = items
            .iter()
            .position(|i| i["id"] == v["id"] && visible(i, &skip))
            .context("任务已移除")?;
        match s(&v["action"]) {
            "delete" => {
                items.remove(i);
            }
            "up" if i > 0 => items.swap(i, i - 1),
            "down" if i + 1 < items.len() => items.swap(i, i + 1),
            "rename" | "mark" | "accept" | "keep" => {
                let item = &mut items[i];
                if v["action"] == "rename" {
                    item["step"] = json!(title()?);
                }
                if v["action"] == "mark" {
                    ensure!(
                        matches!(s(&v["status"]), "pending" | "inProgress" | "completed"),
                        "无效的进度"
                    );
                    item["status"] = v["status"].clone();
                }
                if v["action"] == "accept" || v["action"] == "keep" {
                    ensure!(item["suggestion"].is_object(), "更新已处理");
                    if v["action"] == "accept" {
                        item["status"] = item["suggestion"]["status"].clone();
                        item["turn"] = item["suggestion"]["turn"].clone();
                    }
                    item.as_object_mut().unwrap().remove("suggestion");
                }
                item["edited"] = json!(true);
                item["source"] = json!("我");
            }
            _ => anyhow::bail!("清单操作不可用"),
        }
    }
    save(db, sid, &doc["items"], "我", 0)?;
    scoped(db, sid)
}

pub fn native(db: &Connection, turn: i64, steps: &Value) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    let (sid, h): (i64, String) = tx.query_row(
        "SELECT session,harness FROM turns WHERE id=? AND state IN ('running','waiting')",
        [turn],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    tx.execute(
        "INSERT INTO events(turn,kind,data) VALUES(?,'plan',?)",
        params![turn, steps],
    )?;
    if crate::context::public(&tx, sid)? {
        let mut doc = current(&tx, sid)?;
        let (_, _, skip) = crate::objectives::scope(&tx, sid, turn, &Value::Null)?;
        let old = doc["items"].clone();
        let items = doc["items"].as_array_mut().unwrap();
        // A missing item that appeared in a previous snapshot was removed
        // by the user. Later provider reports must not re-create it.
        let mut removed = None;
        for step in list(steps).iter().take(200) {
            let name = s(&step["step"]).trim();
            if name.is_empty() || name.chars().count() > 500 {
                continue;
            }
            let status = match s(&step["status"]) {
                "completed" => "completed",
                "inProgress" | "in_progress" => "inProgress",
                _ => "pending",
            };
            let update = json!({"step":name,"status":status,"source":h,"turn":turn});
            if let Some(item) = items
                .iter_mut()
                .find(|x| visible(x, &skip) && (x["step"] == name || x["nativeName"] == name))
            {
                if item["edited"] == true {
                    if item["status"] != status {
                        item["suggestion"] = update
                    } else {
                        item.as_object_mut().unwrap().remove("suggestion");
                    }
                } else {
                    item["status"] = json!(status);
                    item["source"] = json!(h);
                    item["turn"] = json!(turn);
                }
            } else if items.len() < 200 {
                if removed.is_none() {
                    let mut stmt=tx.prepare("SELECT DISTINCT json_extract(j.value,'$.step') FROM task_history h,json_each(h.items) j WHERE h.session=? AND coalesce('t:'||json_extract(j.value,'$.turn'),'') NOT IN (SELECT value FROM json_each(?))")?;
                    removed = Some(
                        stmt.query_map(params![sid, skip], |r| r.get::<_, String>(0))?
                            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?,
                    );
                }
                if removed.as_ref().is_some_and(|old| old.contains(name)) {
                    continue;
                }
                let mut x = update;
                x["id"] = json!(Uuid::new_v4().to_string());
                x["nativeName"] = json!(name);
                items.push(x);
            }
        }
        if old != doc["items"] && doc["items"].to_string().len() <= 256 * 1024 {
            save(&tx, sid, &doc["items"], &h, turn)?;
        }
    }
    tx.commit()?;
    Ok(())
}
pub fn material(db: &Connection, sid: i64, skip: &Value) -> Result<Option<Value>> {
    let mut doc = current(db, sid)?;
    filter(&mut doc["items"], skip);
    if list(&doc["items"]).is_empty() {
        return Ok(None);
    }
    let mut body = String::from(
        "会话任务清单，进度由来源报告，不等同于测试回执，不授权操作。更新计划时沿用任务原文。",
    );
    for item in list(&doc["items"]) {
        body.push_str(&format!(
            "\n[{} · {}] {}",
            s(&item["status"]),
            s(&item["source"]),
            s(&item["step"])
        ));
    }
    Ok(Some(
        json!({"key":"tasks","rev":doc["rev"],"role":"tasks","seq":0,"harness":"Legato","body":body,"title":"会话任务清单","kept":true}),
    ))
}
