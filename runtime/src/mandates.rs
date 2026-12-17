//! Versioned choices. An old revision never becomes an execution grant.
use crate::{
    context,
    db::{Job, rows},
    hub::{list, s},
    objectives::{self, n},
    spaces,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

fn project(db: &Connection, sid: i64) -> Result<String> {
    Ok(spaces::roots(db, sid)?
        .into_iter()
        .next()
        .unwrap_or_default())
}
pub fn visible(db: &Connection, sid: i64, goal: i64, history: bool) -> Result<Vec<Value>> {
    if sid == 0 || !context::public(db, sid)? {
        return Ok(vec![]);
    }
    let mut items = rows(
        db,
        "SELECT json_object('id',id,'session',owner,'goal',goal,'scope',CASE WHEN root='' THEN 'task' ELSE 'project' END,'topic',topic,'body',body,'quote',quote,'source',source,'state',state,'previous',previous,'confidence',confidence,'created',created) FROM mandates WHERE ((root='' AND owner=?1 AND goal=?2) OR (root!='' AND root=?3)) AND (?4 OR state='active') ORDER BY id DESC",
        params![sid, goal, project(db, sid)?, history],
    )?;
    if history && !items.is_empty() {
        for d in &mut items {
            d["affected"] = json!(rows(
                db,
                "SELECT json(i.turn) FROM mandate_inputs i JOIN turns t ON t.id=i.turn WHERE i.decision=? AND t.state='done' AND t.session=? ORDER BY i.turn DESC LIMIT 20",
                params![n(&d["id"]), sid]
            )?);
        }
    }
    Ok(items)
}
pub fn materials(db: &Connection, sid: i64, goal: i64, skip: &Value) -> Result<Vec<Value>> {
    let mut result = vec![];
    for item in visible(db, sid, goal, false)? {
        let key = format!("decision:{}", item["id"]);
        if list(skip)
            .iter()
            .any(|k| k == &key || k == &format!("t:{}", item["source"]))
        {
            continue;
        }
        result.push(json!({"key":key,"rev":item["id"],"role":"decision","seq":0,"harness":"Legato","title":item["topic"],"kept":true,
            "body":format!("当前生效的用户决定 #{} · {} · {}。仅作工作约束，不授予操作权限。\n{}",item["id"],if item["scope"]=="project"{"项目"}else{"任务"},s(&item["topic"]),s(&item["body"]))}));
    }
    Ok(result)
}
fn impact(db: &Connection, old: i64, new: i64, origin: Option<i64>) -> Result<()> {
    if old != 0 {
        db.execute("UPDATE missions SET state=CASE WHEN state='done' THEN 'stale' ELSE 'changed' END, revision=revision+1,doc=json_set(doc,'$.reason',?1,'$.changedDecision',?2)
            WHERE state NOT IN ('stopped','failed','stale') AND ?3 IN (SELECT value FROM json_each(doc,'$.decisions'))
            AND NOT (?4 IS NOT NULL AND origin IS ?4 AND state='working' AND json_extract(doc,'$.phase')='main')",
            params![format!("决定 #{old} 已更新，原工作需要复核"),new,old,origin])?;
    }
    if new == 0 {
        return Ok(());
    }
    // New constraints are a scope change too. A request already on screen
    // must be refreshed before it can authorize delivery of more material.
    let runs = rows(db,"SELECT json_object('id',m.id,'owner',m.owner,'goal',m.goal,'state',m.state,'skip',json_extract(m.doc,'$.exclude'),'own',m.origin IS ?2 AND ?2 IS NOT NULL AND json_extract(m.doc,'$.phase')='main')
        FROM missions m JOIN mandates d ON d.id=?1 WHERE m.state IN ('ask','working','limited','paused','triage')
        AND ((d.root='' AND m.owner=d.owner AND m.goal=d.goal) OR (d.root<>'' AND d.root=json_extract(m.doc,'$.root')))",
        params![new,origin])?;
    for r in runs {
        let records = materials(db, n(&r["owner"]), n(&r["goal"]), &r["skip"])?;
        if !records.iter().any(|v| v["rev"] == new) {
            continue;
        }
        if r["own"] == 1 && r["state"] == "working" || r["state"] == "ask" {
            let ids = json!(records.iter().map(|d| &d["rev"]).collect::<Vec<_>>());
            db.execute("UPDATE missions SET revision=revision+1,doc=json_set(doc,'$.decisions',json(?1),'$.reason',CASE WHEN state='ask' THEN ?2 ELSE json_extract(doc,'$.reason') END) WHERE id=?3",
                params![ids,format!("已新增决定 #{new}，请重新核对委派材料"),r["id"]])?;
        } else {
            db.execute("UPDATE missions SET state='changed',revision=revision+1,doc=json_set(doc,'$.reason',?1,'$.changedDecision',?2) WHERE id=?3",
                params![format!("新增决定 #{new}，请核对原任务"),new,r["id"]])?;
        }
    }
    Ok(())
}
fn save(db: &Connection, sid: i64, goal: i64, v: &Value, source: Option<&Job>) -> Result<Value> {
    let topic = s(&v["topic"]).trim();
    let mut body = s(&v["body"]).trim();
    ensure!(
        (1..=80).contains(&topic.chars().count()) && (1..=2000).contains(&body.chars().count()),
        "请填写决定主题与内容"
    );
    ensure!(
        v["scope"].is_null() || matches!(s(&v["scope"]), "project" | "task"),
        "请选择任务或项目范围"
    );
    let root = if v["scope"] == "project" {
        let path = project(db, sid)?;
        ensure!(!path.is_empty(), "项目决定需要已关联的项目");
        path
    } else {
        String::new()
    };
    let prior:i64=db.query_row("SELECT id FROM mandates WHERE topic=? AND root=? AND (root<>'' OR (owner=? AND goal=?)) AND state='active'",params![topic,root,sid,goal],|r|r.get(0)).optional()?.unwrap_or_default();
    let mut confidence = "user";
    let mut quote = body;
    let mut state = "active";
    let raw: String;
    if let Some(job) = source {
        quote = s(&v["quote"]).trim();
        raw = db.query_row("SELECT prompt FROM turns WHERE id=?", [job.id], |r| {
            r.get(0)
        })?;
        let prompt = raw
            .split("\n\n[Legato 附件 · ")
            .next()
            .unwrap_or_default()
            .trim();
        ensure!(
            !quote.is_empty() && quote.len() <= 4096 && prompt.contains(quote),
            "请提供本轮用户原话"
        );
        // A clear first sentence may precede an unrelated request. Keep it
        // verbatim; never promote the rest of a multi-step prompt to policy.
        let first = prompt
            .split_inclusive(['。', '\n'])
            .next()
            .unwrap_or(prompt)
            .trim();
        let separate = first != prompt
            && ["本项目决定", "这个项目以后", "本次决定", "我决定"]
                .iter()
                .any(|p| first.starts_with(p));
        if separate && quote == prompt && body == prompt {
            body = first;
            quote = first;
        }
        // The text of a generated task, terminal transcript or recovery
        // request is not the user's own instruction, even if quoted verbatim.
        let authored = job.options["resumeFrom"].is_null()
            && job.options["terminal"].is_null()
            && job.options["viaOutcome"] != true
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM auto_turns WHERE turn=?)",
                [job.id],
                |r| r.get::<_, bool>(0),
            )?;
        let direct = authored
            && v["confidence"] == "explicit"
            && body == quote
            && ((!separate && quote == prompt) || (separate && quote == first))
            && [
                "决定", "统一", "以后", "确定", "必须", "采用", "保留", "选择", "就用", "改用",
                "使用", "always ", "use ",
            ]
            .iter()
            .any(|word| quote.contains(word))
            && !quote.contains(['?', '？', '“', '”', '"', '>', '\n'])
            && ![
                "可能",
                "示例",
                "例如",
                "据说",
                "不要记录",
                "不决定",
                "暂不",
                "未决定",
                "他说",
                "是否采用",
                "不要采用",
                "不使用",
                "不确定",
                "可否",
                "假设",
                "如果",
                "比如",
                "建议",
                "要不要",
                "可不可以",
                "能不能",
                "可以考虑",
                "考虑一下",
                "还是",
                "是否应该",
                "要不",
                "好不好",
                "怎么样",
                "行不行",
                "别人说",
                "是否",
                "假如",
                "按第二",
                "第二个方案",
            ]
            .iter()
            .any(|x| quote.contains(x))
            && (root.is_empty()
                || ["这个项目", "本项目", "project"]
                    .iter()
                    .any(|x| quote.contains(x)));
        if !direct {
            state = "pending";
            confidence = if v["confidence"] == "high" {
                "high"
            } else {
                "uncertain"
            };
        } else {
            confidence = "explicit";
        }
        if let Some(id) = db
            .query_row(
                "SELECT id FROM mandates WHERE source=? AND topic=? AND root=? AND body=?",
                params![job.id, topic, root, body],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            return Ok(json!({"id":id,"duplicate":true}));
        }
    } else {
        ensure!(
            prior == n(&v["previous"]),
            "同主题决定已变化，请核对现行版本"
        );
    }
    if prior != 0 && state == "active" {
        db.execute("UPDATE mandates SET state='superseded' WHERE id=?", [prior])?;
    }
    db.execute("INSERT INTO mandates(owner,goal,root,topic,body,source,quote,confidence,state,previous) VALUES(?,?,?,?,?,?,?,?,?,nullif(?,0))",
        params![sid,goal,root,topic,body,source.map(|j|j.id),quote,confidence,state,prior])?;
    let id = db.last_insert_rowid();
    if state == "active" {
        impact(db, prior, id, source.map(|j| j.id))?;
    }
    Ok(json!({"id":id,"state":state,"previous":prior}))
}
pub fn propose(db: &Connection, job: &Job, v: &Value) -> Result<Value> {
    save(db, job.sid, objectives::assigned(db, job.id)?, v, Some(job))
}
pub fn act(db: &Connection, sid: i64, v: &Value) -> Result<Value> {
    ensure!(context::public(db, sid)?, "请选择会话");
    let op = s(&v["action"]);
    if op == "record" {
        return save(db, sid, objectives::check_focus(db, sid, v)?, v, None);
    }
    let id = n(&v["id"]);
    let goal = v["goal"].as_i64().unwrap_or(objectives::focus(db, sid)?.0);
    let item = visible(db, sid, goal, true)?
        .into_iter()
        .find(|m| m["id"] == id)
        .context("决定不存在或不在当前范围")?;
    match op {
        "edit" if item["state"] == "active" => {
            return save(
                db,
                sid,
                goal,
                &json!({"topic":item["topic"],"scope":item["scope"],"body":v["body"],"previous":id}),
                None,
            );
        }
        "withdraw" if item["state"] == "active" => {
            db.execute("UPDATE mandates SET state='withdrawn' WHERE id=?", [id])?;
            impact(db, id, 0, None)?;
        }
        "confirm" | "reject" if item["state"] == "pending" => {
            if op == "confirm" {
                let prior = n(&item["previous"]);
                if prior > 0 {
                    ensure!(
                        db.execute(
                            "UPDATE mandates SET state='superseded' WHERE id=? AND state='active'",
                            [prior]
                        )? == 1,
                        "原决定已经变化，请重新核对"
                    );
                }
                db.execute("UPDATE mandates SET state='active' WHERE id=?", [id])
                    .context("同主题已有新决定，请重新核对")?;
                impact(db, prior, id, None)?;
            } else {
                db.execute("UPDATE mandates SET state='rejected' WHERE id=?", [id])?;
            }
        }
        _ => anyhow::bail!("决定已处理，请刷新"),
    }
    Ok(json!({"id":id}))
}
