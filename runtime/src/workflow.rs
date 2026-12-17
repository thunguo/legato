//! Session-owned, versioned workflows. The scheduler and all user actions use
//! the same SQLite writer transaction. No network operation runs in it.
pub(crate) mod graph;
mod schedule;
mod writes;
use crate::{
    db::{Store, rows},
    rounds,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;
pub(crate) use writes::{check_selection, exclusive, merge_ticket, post_check};
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn id(v: &Value) -> i64 {
    v.as_i64().unwrap_or_default()
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn push(v: &mut Value, x: Value) {
    v.as_array_mut().unwrap().push(x)
}
fn ix(v: &Value) -> Result<usize> {
    v.as_u64()
        .and_then(|n| n.checked_sub(1))
        .map(|n| n as usize)
        .context("没有选定版本或运行")
}
fn head(f: &Value) -> &Value {
    arr(&f["versions"]).last().unwrap_or(&Value::Null)
}
fn valid_project(db: &Connection, home: &Path, owner: i64) -> Result<bool> {
    Ok(!Path::new(&cwd(db, owner)?).starts_with(home.join("scratch")))
}
fn cwd(db: &Connection, owner: i64) -> Result<String> {
    db.query_row("SELECT cwd FROM sessions WHERE id=? AND id NOT IN(SELECT session FROM flow_jobs UNION SELECT session FROM members UNION SELECT session FROM memory_jobs UNION SELECT session FROM review_jobs UNION SELECT session FROM auto_drafts)",[owner],|r|r.get(0)).context("请选择主会话")
}
pub(crate) fn owner(db: &Connection, session: i64) -> Result<Option<(i64, i64)>> {
    Ok(db.query_row("SELECT w.owner,w.id FROM flow_jobs j JOIN workflows w ON w.id=j.flow WHERE j.session=?",[session],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
}
fn save(db: &Connection, f: &mut Value) -> Result<()> {
    crate::context::publish(db, f)?;
    let active = !f["planning"].is_null()
        || arr(&f["runs"])
            .iter()
            .any(|r| matches!(s(&r["state"]), "running" | "paused"));
    f["rev"] = json!(id(&f["rev"]) + 1);
    db.execute(
        "UPDATE workflows SET doc=?,active=? WHERE id=?",
        params![&*f, active, f["id"]],
    )?;
    Ok(())
}
fn log(db: &Connection, fid: i64, r: &Value, key: &str, detail: &Value) -> Result<()> {
    db.execute(
        "INSERT INTO flow_log(flow,run,version,node,detail) VALUES(?,?,?,?,?)",
        params![fid, id(&r["id"]), id(&r["version"]), key, detail],
    )?;
    Ok(())
}
fn child(db: &Connection, f: &Value, run: &Value, key: &str, label: &str) -> Result<i64> {
    let root = cwd(db, id(&f["session"]))?;
    db.execute(
        "INSERT INTO sessions(title,cwd) VALUES(?,?)",
        params![format!("{} · {label}", s(&f["title"])), root],
    )?;
    let sid = db.last_insert_rowid();
    db.execute(
        "INSERT INTO flow_jobs VALUES(?,?,?,?,?)",
        params![sid, f["id"], id(&run["id"]), key, id(&run["version"])],
    )?;
    Ok(sid)
}
fn set_graph(f: &mut Value, g: Value) {
    f["title"] = g["title"].clone();
    push(&mut f["versions"], g);
    f["proposal"] = Value::Null;
    f["error"] = Value::Null;
}
fn start_run(db: &Connection, f: &mut Value, from: Option<(usize, &str)>) -> Result<()> {
    let next = arr(&f["runs"]).len() + 1;
    let predecessor: Option<String> = db
        .query_row(
            // Conversion can happen either before or after the predecessor
            // loses its receipt. In the latter case the graph has only an anchor.
            "SELECT t.state FROM queue_flows q JOIN turns t ON t.id=coalesce(q.wait_for,?1)
             WHERE q.flow=?2 AND t.session=?3 AND NOT EXISTS(
                SELECT 1 FROM run_options o WHERE o.turn=t.id AND
                  (json_extract(o.settings,'$.moved')=1 OR
                   (t.started IS NULL AND t.state='cancelled' AND json_extract(o.settings,'$.staged')=1)))",
            params![id(&f["after"]),id(&f["id"]),id(&f["session"])],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(state) = predecessor.as_deref() {
        ensure!(
            !matches!(state, "running" | "waiting"),
            "请等待原会话正在执行的步骤结束"
        );
        crate::continuity::verify_wait(db, id(&f["session"]))?;
    }
    let (version, seed, mut steps) = if let Some((i, key)) = from {
        let old = &f["runs"][i];
        let g = &f["versions"][ix(&old["version"])?];
        ensure!(
            arr(&g["nodes"]).iter().any(|n| n["id"] == key),
            "节点不存在"
        );
        let mut steps = old["steps"].clone();
        for k in graph::impact(g, g, key) {
            steps.as_object_mut().unwrap().remove(&k);
        }
        // Unfinished siblings in a stopped run have no live owner. Mark
        // them skipped here, without redispatching any cancelled writes.
        for n in arr(&g["nodes"]) {
            let k = s(&n["id"]);
            if old["steps"][k]["state"] == "stopped" && !steps[k].is_null() {
                steps[k]["state"] = json!("skipped");
            }
        }
        (id(&old["version"]), old["seed"].clone(), steps)
    } else {
        (
            arr(&f["versions"]).len() as i64,
            crate::objectives::flow_seed(db, f, &f["initialExclude"])?,
            json!({}),
        )
    };
    ensure!(version > 0, "请先保存图");
    for x in steps.as_object_mut().unwrap().values_mut() {
        x["reused"] = json!(true);
    }
    let r = json!({"id":next,"version":version,"unverified":predecessor.is_some_and(|state|state!="done"),"seed":seed,"excluded":f["initialExclude"],"steps":steps,"state":"running","from":from.map(|(i,_)|i+1)});
    log(
        db,
        id(&f["id"]),
        &r,
        "",
        &json!({"state":"running","from":r["from"]}),
    )?;
    f["initialExclude"] = Value::Null;
    push(&mut f["runs"], r);
    Ok(())
}

pub(crate) fn from_queue(db: &Connection, sid: i64, g: Value) -> Result<i64> {
    db.execute("INSERT INTO workflows(owner,doc) VALUES(?,'{}')", [sid])?;
    let fid = db.last_insert_rowid();
    let after = crate::continuity::last_attempt(db, sid)?.map_or(0, |a| id(&a["turn"]));
    let mut f = json!({"id":fid,"session":sid,"after":after,"title":g["title"],"versions":[g],"runs":[],"requests":[],"rev":0});
    save(db, &mut f)?;
    Ok(fid)
}
pub(crate) fn automatic(db: &Connection, sid: i64, g: &Value, goal: &str) -> Result<i64> {
    db.execute("INSERT INTO workflows(owner,doc) VALUES(?,'{}')", [sid])?;
    let fid = db.last_insert_rowid();
    let mut f = json!({"id":fid,"session":sid,"after":0,"title":g["title"],"versions":[g],"runs":[],"requests":[{"text":goal}],"rev":0});
    start_run(db, &mut f, None)?;
    save(db, &mut f)?;
    Ok(fid)
}
fn plan(db: &Connection, f: &mut Value, v: &Value, project: bool) -> Result<()> {
    ensure!(f["planning"].is_null(), "正在拟图");
    let task = s(&v["text"]).trim();
    ensure!(!task.is_empty(), "请描述目标");
    let prefs =
        json!({"harness":v["harness"],"model":v["model"],"effort":v["effort"],"access":"read"});
    rounds::validate(&prefs, project)?;
    let base = arr(&f["versions"]).len();
    ensure!(id(&v["base"]) == base as i64, "图已更新，请重新打开最新版");
    let sid = child(db, f, &Value::Null, "", "拟图")?;
    let context = crate::objectives::flow_seed(db, f, &v["exclude"])?;
    if base == 0 {
        f["initialExclude"] = v["exclude"].clone();
    }
    let prior = if f["proposal"].is_object() {
        &f["proposal"]
    } else {
        head(f)
    };
    let projects = crate::spaces::roots(db, id(&f["session"]))?;
    let prompt = format!(
        "{}\n工作区已绑定：{project}。项目路径 {projects:?}。多项目时为每个执行节点设置 project 为目标绝对路径，outputs 仅列出需要接收最终答复的直接前序 ID。依赖不传日志。避免复制私有材料。可用入口：{}。\n会话材料：{}\n当前图：{}\n已有要求：{}\n本次要求：{}",
        graph::SCHEMA,
        crate::hub::planner_targets(db)?,
        context,
        prior,
        f["requests"],
        task
    );
    let t = rounds::enqueue(db, sid, &prefs, &prompt)?;
    push(
        &mut f["requests"],
        json!({"text":task,"harness":prefs["harness"],"base":base,"turn":t}),
    );
    f["planning"] = json!({"turn":t,"base":base});
    f["error"] = Value::Null;
    Ok(())
}

fn current(db: &Connection, fid: i64) -> Result<Value> {
    db.query_row("SELECT doc FROM workflows WHERE id=?", [fid], |r| r.get(0))
        .context("工作流不存在")
}
pub(crate) fn mission_control(db: &Connection, fid: i64, run: i64, op: &str) -> Result<()> {
    let mut f = current(db, fid)?;
    let i = ix(&json!(run))?;
    let mut r = f["runs"][i].clone();
    if matches!(s(&r["state"]), "running" | "paused") {
        schedule::control(db, &f, &mut r, &json!({"action":op}))?;
        f["runs"][i] = r;
        save(db, &mut f)?;
    }
    Ok(())
}
fn revision(f: &Value, v: &Value) -> Result<()> {
    ensure!(
        v["rev"] == f["rev"],
        "运行或图版本有变化，请核对最新状态再操作"
    );
    Ok(())
}

impl Store {
    pub fn flows(&self, sid: i64) -> Result<Value> {
        let db = &self.db;
        let mut items = rows(
            db,
            "SELECT doc FROM workflows WHERE owner=? OR active=1 ORDER BY id DESC",
            [sid],
        )?;
        let mut inbox = vec![];
        let mut running = vec![];
        for f in &mut items {
            let fid = id(&f["id"]);
            let mine = id(&f["session"]) == sid;
            let mut live = false;
            let (session, title, rev) =
                (f["session"].clone(), f["title"].clone(), f["rev"].clone());
            for r in f["runs"].as_array_mut().unwrap() {
                r.as_object_mut().unwrap().remove("seed");
                let active = matches!(s(&r["state"]), "running" | "paused");
                live |= active;
                let rid = id(&r["id"]);
                let version = r["version"].clone();
                for (k, st) in r["steps"].as_object_mut().unwrap() {
                    if active && st["state"] == "human" {
                        inbox.push(json!({"flow":fid,"session":session,"title":title,"run":rid,"version":version,"node":k,"rev":rev,"step":st}));
                    }
                    if mine
                        && st["state"] == "active"
                        && st["anchor"].is_null()
                        && let Some(t) = st["turn"].as_i64()
                    {
                        st["progress"]=db.query_row(
                            "SELECT json_object('label',(SELECT json_extract(data,'$.label') FROM events WHERE turn=?1 AND kind IN ('action','tool','diff') ORDER BY id DESC LIMIT 1),'text',(SELECT substr(group_concat(piece,''),-4000) FROM (SELECT json_extract(data,'$') AS piece FROM events WHERE turn=?1 AND kind='delta' ORDER BY id)))",
                            [t], |row|row.get(0))?;
                    }
                    if mine && let Some(a) = st["anchor"].as_i64() {
                        st["group"] = rounds::view(db, a)?.unwrap_or_default();
                        st["group"]["session"] = session.clone();
                        st["group"]["flow"] = json!(fid);
                    }
                }
            }
            if live || !f["planning"].is_null() {
                let paused = live
                    && f["planning"].is_null()
                    && !crate::hub::list(&f["runs"])
                        .iter()
                        .any(|r| r["state"] == "running");
                running.push(
                    json!({"session":f["session"],"flow":fid,"title":f["title"],"paused":paused}),
                );
            }
            if mine {
                f["events"] = json!(rows(
                    db,
                    "SELECT json_object('id',id,'run',run,'version',version,'node',node,'at',at,'detail',json(detail)) FROM flow_log WHERE flow=? ORDER BY id DESC",
                    [fid]
                )?);
            }
        }
        items.retain(|f| id(&f["session"]) == sid);
        let templates = rows(
            db,
            "SELECT json_object('id',id,'title',title,'graph',json(graph)) FROM flow_templates ORDER BY id DESC",
            [],
        )?;
        Ok(json!({"items":items,"inbox":inbox,"running":running,"templates":templates}))
    }

    pub fn flow(&mut self, v: &Value) -> Result<Value> {
        let op = s(&v["action"]);
        let mut sid = id(&v["session"]);
        let mut fid = id(&v["flow"]);
        if op == "validate" {
            let project = if sid > 0 {
                valid_project(&self.db, &self.home, sid)?
            } else {
                v["cwd"].is_string()
            };
            graph::validate(&v["graph"], project)?;
            graph::available(&self.db, &v["graph"])?;
            return Ok(json!({"valid":true}));
        }
        ensure!(
            matches!(
                op,
                "plan"
                    | "save"
                    | "drop"
                    | "run"
                    | "pause"
                    | "stop"
                    | "retry"
                    | "restart"
                    | "resume"
                    | "reply"
                    | "consult"
                    | "template"
                    | "preview"
                    | "apply"
                    | "cancelPlan"
            ),
            "未知工作流操作"
        );
        if sid == 0 && fid == 0 && matches!(op, "plan" | "save") {
            let title = if op == "plan" {
                s(&v["text"])
            } else {
                s(&v["graph"]["title"])
            };
            if op == "save" {
                graph::validate(&v["graph"], v["cwd"].is_string())?;
            }
            sid = id(&self.create(
                &title.chars().take(42).collect::<String>(),
                v["cwd"].as_str().map(Path::new),
            )?["session"]);
        }
        let db = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let project = valid_project(&db, &self.home, sid)?;
        let mut f = if fid == 0 && matches!(op, "plan" | "save") {
            db.execute("INSERT INTO workflows(owner,doc) VALUES(?,'{}')", [sid])?;
            fid = db.last_insert_rowid();
            let after = crate::continuity::last_attempt(&db, sid)?.map_or(0, |a| id(&a["turn"]));
            json!({"id":fid,"session":sid,"after":after,"title":"新工作流","versions":[],"runs":[],"requests":[],"rev":0})
        } else {
            current(&db, fid)?
        };
        ensure!(id(&f["session"]) == sid, "工作流与会话不匹配");
        let mut response = json!({"session":sid,"flow":fid});
        match op {
            "plan" => plan(&db, &mut f, v, project)?,
            "cancelPlan" => {
                let t = f["planning"]["turn"].as_i64().context("当前没有拟图任务")?;
                ensure!(v["turn"] == t, "拟图任务已变化");
                schedule::cancel_turn(&db, t)?;
                f["planning"] = Value::Null;
            }
            "save" | "drop" => {
                ensure!(
                    id(&v["base"]) == arr(&f["versions"]).len() as i64,
                    "新版本已保存，请核对差异"
                );
                if op == "save" {
                    graph::validate(&v["graph"], project)?;
                    set_graph(&mut f, v["graph"].clone());
                } else {
                    revision(&f, v)?;
                    f["proposal"] = Value::Null;
                    f["error"] = Value::Null;
                }
            }
            "template" => {
                let title = s(&v["title"]).trim();
                ensure!(
                    !title.is_empty() && title.chars().count() <= 72,
                    "请填写通用模板名称"
                );
                let g = &f["versions"][ix(&v["version"])?];
                graph::validate(g, project)?;
                db.execute(
                    "INSERT INTO flow_templates(title,graph) VALUES(?,?)",
                    params![title, graph::template(g, title)],
                )?;
            }
            "run" => {
                revision(&f, v)?;
                graph::validate(head(&f), project)?;
                graph::available(&db, head(&f))?;
                start_run(&db, &mut f, None)?;
                crate::mission::attach_flow(&db, &f, v)?;
            }
            "restart" => {
                revision(&f, v)?;
                let i = ix(&v["run"])?;
                ensure!(
                    matches!(
                        s(&f["runs"][i]["state"]),
                        "done" | "failed" | "stopped" | "attention"
                    ),
                    "请先结束原运行"
                );
                graph::available(&db, &f["versions"][ix(&f["runs"][i]["version"])?])?;
                start_run(&db, &mut f, Some((i, s(&v["node"]))))?;
            }
            _ => {
                revision(&f, v)?;
                let i = ix(&v["run"])?;
                let mut r = f["runs"][i].clone();
                ensure!(r.is_object(), "运行不存在");
                if op == "preview" {
                    response["preview"] = schedule::preview(&db, &f, &r)?;
                    response["rev"] = f["rev"].clone();
                    return Ok(response);
                }
                if op == "apply" {
                    graph::available(&db, head(&f))?;
                }
                crate::mission::flow_control(&db, fid, id(&v["run"]), op)?;
                schedule::control(&db, &f, &mut r, v)?;
                log(
                    &db,
                    fid,
                    &r,
                    s(&v["node"]),
                    &json!({"action":op,"title":r["steps"][s(&v["node"])]["title"],"state":r["state"],"text":v["text"],"pass":v["pass"],"impact":v["preview"]}),
                )?;
                f["runs"][i] = r;
            }
        }
        if op == "plan" {
            db.execute("UPDATE auto_runs SET visible=1 WHERE session=?", [sid])?;
        }
        save(&db, &mut f)?;
        db.execute("DELETE FROM archived WHERE session=?", [sid])?;
        response["rev"] = f["rev"].clone();
        db.commit()?;
        Ok(response)
    }
    pub(crate) fn advance_workflows(&mut self) -> Result<()> {
        let ids = rows(
            &self.db,
            "SELECT json_object('id',id) FROM workflows WHERE active=1 ORDER BY id",
            [],
        )?;
        for item in ids {
            let fid = id(&item["id"]);
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut f = current(&tx, fid)?;
            let old = f.clone();
            if let Err(err) = schedule::tick(&tx, &self.home, &mut f) {
                tx.rollback()?;
                let mut bad = old;
                bad["error"] = json!(err.to_string());
                self.db.execute("UPDATE workflows SET doc=?,active=0 WHERE id=? AND json_extract(doc,'$.rev')=?",params![bad,fid,bad["rev"]])?;
                continue;
            }
            if old != f {
                save(&tx, &mut f)?;
            }
            tx.commit()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
