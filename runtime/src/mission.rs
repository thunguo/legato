//! One durable policy for a public turn or a graph run. Only the scheduler
//! creates the next turn. Tool calls may propose work, never grant access.
use crate::{
    adapter::ContextRun,
    context,
    db::{Job, Store, rows},
    hub::{self, list, s},
    mandates,
    objectives::{self, n},
    timeline, workflow,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
pub(crate) mod delivery;
mod schedule;
pub(crate) use schedule::{advance, authorize, can_schedule, guard, permitted, reserve};

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn policy(input: &Value, lead: &str) -> Result<Value> {
    let mut p = json!({"depth":"","profileRoot":"","profileRev":0,"inherit":true,"checks":[],"parallel":false,"mode":"suggest","continuous":false,"rounds":6,"minutes":30,"calls":6,"fixes":0,"independent":false,"background":false,"allowed":["codex","claude"],"reviewer":"","access":"read","path":"","command":""});
    if let Some(map) = input.as_object() {
        for (k, v) in map {
            ensure!(!p[k].is_null(), "未知的执行策略设置");
            p[k] = v.clone();
        }
    } else {
        ensure!(input.is_null(), "执行策略格式错误");
    }
    ensure!(
        matches!(s(&p["mode"]), "manual" | "suggest" | "auto"),
        "调度方式无效"
    );
    for (key, min, max) in [
        ("rounds", 1, 100),
        ("minutes", 1, 1440),
        ("calls", 1, 100),
        ("fixes", 0, 10),
    ] {
        ensure!(
            (min..=max).contains(&p[key].as_i64().unwrap_or(-1)),
            "请检查上限 {key}（{min}–{max}）"
        );
    }
    for key in ["continuous", "independent", "background"] {
        ensure!(p[key].is_boolean(), "执行策略开关无效");
    }
    delivery::validate(&mut p)?;
    let allowed = list(&p["allowed"]);
    ensure!(
        allowed.contains(&json!(lead)) && allowed.iter().all(|h| hub::native(s(h))),
        "请选择已允许的 Codex 或 Claude Code"
    );
    ensure!(
        matches!(s(&p["access"]), "ask" | "read"),
        "自主执行只能选择只读或询问"
    );
    let path = s(&p["path"]);
    ensure!(
        p["path"].is_string()
            && path.len() <= 512
            && !path.contains(['\\', ':'])
            && (path.is_empty() || path.split('/').all(|k| !matches!(k, "" | "." | ".."))),
        "请使用项目相对目录"
    );
    let command = s(&p["command"]);
    ensure!(
        p["command"].is_string()
            && (command.is_empty()
                || !list(&p["checks"]).is_empty()
                || workflow::graph::valid_command(command)),
        "请选择允许的项目检查"
    );
    let reviewer = s(&p["reviewer"]);
    ensure!(
        reviewer.is_empty() || (reviewer != lead && allowed.contains(&json!(reviewer))),
        "独立审查需要另一位已允许的执行者"
    );
    ensure!(
        p["allowed"].is_array() && p["reviewer"].is_string(),
        "执行者设置无效"
    );
    ensure!(
        !(p["continuous"] == true && matches!(s(&p["depth"]), "chat" | "execute")),
        "执行深度冲突"
    );
    if p["continuous"] != true {
        p["checks"] = json!([]);
        p["independent"] = json!(false);
        p["command"] = json!("");
        p["fixes"] = json!(0);
        p["access"] = json!("read");
    }
    Ok(p)
}

fn load(db: &Connection, id: i64) -> Result<Value> {
    Ok(db.query_row("SELECT json_set(doc,'$.id',id,'$.session',owner,'$.state',state,'$.rev',revision,'$.goal',goal,'$.flow',flow,'$.run',run,'$.origin',origin) FROM missions WHERE id=?",[id],|r|r.get(0))?)
}
fn save(db: &Connection, m: &Value) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE missions SET doc=?,state=?,revision=revision+1 WHERE id=? AND revision=?",
            params![m, s(&m["state"]), n(&m["id"]), n(&m["rev"])]
        )? == 1,
        "运行状态已改变，请刷新"
    );
    Ok(())
}
fn state(m: &mut Value, status: &str, reason: &str) {
    m["state"] = json!(status);
    m["reason"] = json!(reason);
}
fn trace(m: &mut Value, description: &str) {
    m["log"]
        .as_array_mut()
        .unwrap()
        .push(json!({"time":now(),"text":description}));
}
fn begin(db: &Connection, sid: i64, goal: i64, lead: &str, p: &Value, src: &Value) -> Result<i64> {
    let root: String = db.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
    let records = mandates::materials(db, sid, goal, &src["exclude"])?;
    let decisions = records.iter().map(|v| v["rev"].clone()).collect::<Vec<_>>();
    let d = json!({"policy":p,"lead":lead,"title":src["title"],"root":root,"exclude":src["exclude"],"decisions":decisions,"used":0,"calls":0,"fixes":0,"log":[],"phase":if src["flow"].is_number(){"flow"}else{"main"},"turn":src["turn"],"deadline":now()+60*n(&p["minutes"]),"reason":"正在执行"});
    db.execute(
        "INSERT INTO missions(owner,goal,origin,flow,run,state,doc) VALUES(?,?,?,?,?,'working',?)",
        params![
            sid,
            goal,
            src["turn"].as_i64(),
            src["flow"].as_i64(),
            src["run"].as_i64(),
            d
        ],
    )?;
    let id = db.last_insert_rowid();
    if let Some(turn) = src["turn"].as_i64() {
        db.execute("INSERT INTO mission_steps(turn,mission,kind,claimed) SELECT id,?,'main',state='running' FROM turns WHERE id=?",params![id,turn])?;
        db.execute("UPDATE missions SET doc=json_set(doc,'$.used',1,'$.calls',1) WHERE id=? AND EXISTS(SELECT 1 FROM mission_steps WHERE mission=? AND claimed=1)",params![id,id])?;
    }
    Ok(id)
}
pub(crate) fn attach(
    db: &Connection,
    sid: i64,
    t: i64,
    h: &str,
    text: &str,
    opts: &Value,
) -> Result<()> {
    if opts["policy"].is_null() {
        return Ok(());
    }
    ensure!(!opts["route"].is_object(), "本次调度需要明确的主执行者");
    let access = opts["access"].as_str().unwrap_or("read");
    ensure!(matches!(access, "read" | "ask"), "调度仅支持只读或询问权限");
    let mut requested = opts["policy"].clone();
    if let Some(map) = requested.as_object_mut() {
        map.entry("access").or_insert_with(|| json!(access));
    }
    let p = delivery::resolve(db, sid, &requested, h)?;
    ensure!(
        p["depth"] != "chat" || access == "read",
        "对话深度只允许读取"
    );
    if p["continuous"] == true {
        ensure!(
            context::public(db, sid)?
                && opts["staged"] != true
                && opts["terminal"].is_null()
                && opts["resumeFrom"].is_null(),
            "自主执行需要主会话单人只读或询问模式"
        );
        ensure!(
            p["access"] == access,
            "本轮权限与自主执行范围不一致，请统一选择只读或询问"
        );
        let g = objectives::assigned(db, t)?;
        begin(
            db,
            sid,
            g,
            h,
            &p,
            &json!({"turn":t,"title":text.chars().take(240).collect::<String>(),"exclude":opts["exclude"]}),
        )?;
    }
    Ok(())
}
pub(crate) fn attach_flow(db: &Connection, f: &Value, v: &Value) -> Result<()> {
    ensure!(v["policy"]["depth"] != "chat", "对话模式只能讨论计划");
    if v["policy"]["continuous"] != true && v["policy"]["depth"] != "deliver" {
        return Ok(());
    }
    let lead = s(&v["lead"]);
    let sid = n(&f["session"]);
    let p = delivery::resolve(db, sid, &v["policy"], lead)?;
    let run = list(&f["runs"]).last().context("未创建运行")?;
    let goal = db
        .query_row(
            "SELECT goal FROM goal_flow WHERE flow=?",
            [n(&f["id"])],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or_default();
    let graph = &f["versions"][n(&run["version"]) as usize - 1];
    for node in list(&graph["nodes"]) {
        if node["kind"] == "human" {
            continue;
        }
        if node["kind"] == "check" {
            ensure!(
                node["command"] == p["command"]
                    || list(&p["checks"])
                        .iter()
                        .any(|r| r["line"] == node["command"]
                            && s(&r["dir"]).is_empty()
                            && s(&r["env"]).is_empty()),
                "工作流检查与本次允许的命令不一致"
            );
            continue;
        }
        ensure!(
            node["kind"] != "compare",
            "竞争候选需要人工采纳，请在普通工作流中运行"
        );
        ensure!(
            list(&p["allowed"]).contains(&node["harness"]),
            "节点执行者不在授权范围内"
        );
        ensure!(
            node["kind"] != "write" || p["access"] == "ask",
            "写入节点需要询问权限"
        );
    }
    begin(
        db,
        sid,
        goal,
        lead,
        &p,
        &json!({"flow":f["id"],"run":run["id"],"title":f["title"],"exclude":run["excluded"]}),
    )?;
    Ok(())
}

// A ticket fixes both the recipient and the authority of a scheduler step.
// Generic retry, rerouting and queue conversion cannot issue a new ticket.
pub(crate) fn bound(db: &Connection, turn: i64) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM mission_steps WHERE turn=?1 UNION ALL SELECT 1 FROM run_options WHERE turn=?1 AND json_type(settings,'$.policy')='object')",[turn],|row|row.get(0))?)
}
pub(crate) fn tools_allowed(db: &Connection, t: i64) -> Result<bool> {
    Ok(!db.query_row(
        "SELECT EXISTS(SELECT 1 FROM mission_steps WHERE turn=? AND kind!='main')",
        [t],
        |r| r.get::<_, bool>(0),
    )?)
}
fn propose(db: &Connection, j: &Job, args: &Value) -> Result<Value> {
    let kind = s(&args["kind"]);
    let task = s(&args["task"]).trim();
    let target = s(&args["target"]);
    ensure!(
        matches!(kind, "review" | "consult") && !task.is_empty() && task.len() <= 4096,
        "委派需要明确的审查或咨询内容"
    );
    ensure!(
        target.is_empty() || hub::native(target),
        "该执行者不支持受控委派"
    );
    ensure!(j.options["policy"]["depth"] != "chat", "讨论计划不会派发");
    let p = policy(&j.options["policy"], &j.harness)?;
    let goal = objectives::assigned(db, j.id)?;
    let id = if let Some(mid) = db
        .query_row("SELECT id FROM missions WHERE origin=?", [j.id], |r| {
            r.get(0)
        })
        .optional()?
    {
        mid
    } else {
        begin(
            db,
            j.sid,
            goal,
            &j.harness,
            &p,
            &json!({"title":j.prompt.chars().take(240).collect::<String>(),"turn":j.id,"exclude":j.options["exclude"]}),
        )?
    };
    let mut m = load(db, id)?;
    ensure!(
        m["state"] == "working" && m["proposal"].is_null(),
        "本轮已提出委派或已暂停"
    );
    m["proposal"] = json!({"target":target,"kind":kind,"task":task,"reason":s(&args["reason"]).chars().take(400).collect::<String>()});
    trace(&mut m, "主执行者提出委派");
    save(db, &m)?;
    Ok(
        json!({"mission":id,"status":"proposal recorded, not dispatched. Finish this response. Legato will check user consent and limits."}),
    )
}
fn progress(db: &Connection, j: &Job, args: &Value) -> Result<Value> {
    let id: i64 = db
        .query_row(
            "SELECT mission FROM mission_steps WHERE turn=? AND kind IN ('main','continue')",
            [j.id],
            |r| r.get(0),
        )
        .context("只有当前自主执行的主执行者可以报告进度")?;
    let mut m = load(db, id)?;
    ensure!(
        m["state"] == "working" && m["turn"] == j.id && m["policy"]["continuous"] == true,
        "此任务不可追加"
    );
    let status = s(&args["status"]);
    let detail = s(&args["detail"]).trim();
    ensure!(
        matches!(status, "continue" | "done" | "blocked")
            && !detail.is_empty()
            && detail.len() <= 4096,
        "需要进度说明或下一步"
    );
    m["report"] = json!({"status":status,"detail":detail});
    save(db, &m)?;
    Ok(json!({"status":"recorded, no further action authorized yet"}))
}
pub fn tool(ctx: &mut ContextRun<'_>, key: &str, name: &str, args: &Value) -> Result<Value> {
    ctx.check()?;
    let j = ctx.job;
    let result = (|| -> Result<Value> {
        let tx = ctx
            .db
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            context::public(&tx, j.sid)?
                && (tools_allowed(&tx, j.id)? || name == "legato_progress")
                && !j.plan_mode
                && j.options["classify"] != true
                && j.options["extract"] != true,
            "仅限主会话"
        );
        let live:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM turns WHERE id=? AND session=? AND state='running' AND cancel=0)",params![j.id,j.sid],|r|r.get(0))?;
        ensure!(live, "本轮已停止");
        if let Some(saved) = tx
            .query_row(
                "SELECT result FROM mission_calls WHERE turn=? AND call=?",
                params![j.id, key],
                |r| r.get(0),
            )
            .optional()?
        {
            return Ok(saved);
        }
        let v = match name {
            "legato_task" => delivery::task(&tx, j, args)?,
            "legato_progress" => progress(&tx, j, args)?,
            "legato_delegate" => propose(&tx, j, args)?,
            "legato_decision" => mandates::propose(&tx, j, args)?,
            _ => bail!("未知工具"),
        };
        tx.execute(
            "INSERT INTO mission_calls VALUES(?,?,?)",
            params![j.id, key, v],
        )?;
        tx.commit()?;
        Ok(v)
    })();
    let (ok, text) = match result {
        Ok(v) => (true, v.to_string()),
        Err(e) => (false, e.to_string()),
    };
    ctx.event("tool",&json!({"label":match name{"legato_task"=>"任务与计划","legato_delegate"=>"提出委派","legato_progress"=>"执行进度",_=>"记录决定"},"ok":ok,"body":text}))?;
    Ok(json!({"ok":ok,"text":text}))
}

pub fn view(db: &Connection, sid: i64) -> Result<Value> {
    let goal = objectives::focus(db, sid)?.0;
    let records = mandates::visible(db, sid, goal, true)?;
    let pending = rows(
        db,
        "SELECT json_object('id',id,'session',owner,'goal',goal,'topic',topic,'body',body,'quote',quote,'confidence',confidence,'scope',CASE WHEN root='' THEN 'task' ELSE 'project' END,'previous',previous,'source',source) FROM mandates WHERE state='pending' ORDER BY id DESC",
        [],
    )?;
    let mut runs = rows(
        db,
        "SELECT json_set(json_remove(doc,'$.implementation','$.exclude','$.root'),'$.id',id,'$.state',state,'$.flow',flow,'$.run',run,'$.session',owner,'$.origin',origin,'$.rev',revision,'$.goal',goal) FROM missions WHERE state IN ('ask','triage','limited','blocked','changed','paused','working') OR id IN (SELECT id FROM missions WHERE owner=? AND goal=? ORDER BY id DESC LIMIT 30) ORDER BY id DESC",
        params![sid, goal],
    )?;
    // Only return metadata. The conversation owns text, commands and tool output.
    // Each ticket is unique, including retries by the same harness.
    let mut query = db.prepare(
        "SELECT json_object('turn',t.id,'harness',t.harness,'kind',s.kind,
            'state',t.state,'created',t.created,'start',t.started,'end',t.ended,
            'node',f.node,'claimed',s.claimed)
         FROM mission_steps s JOIN turns t ON t.id=s.turn
         LEFT JOIN flow_jobs f ON f.session=t.session
         WHERE s.mission=? ORDER BY s.turn",
    )?;
    for m in &mut runs {
        m["plan"] = db
            .query_row(
                "SELECT doc FROM delivery_plans WHERE turn=? AND goal=?",
                params![m["origin"], m["goal"]],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(Value::Null);
        let entries = query
            .query_map([n(&m["id"])], |row| row.get::<_, Value>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        m["steps"] = Value::Array(entries);
    }
    for m in runs.iter_mut().filter(|m| m["state"] == "ask") {
        m["shared"] = json!(rows(
            db,
            "SELECT json_object('id',d.id,'topic',d.topic,'body',d.body) FROM json_each(?1) v JOIN mandates d ON d.id=v.value WHERE d.state='active' ORDER BY d.id DESC",
            [&m["decisions"]]
        )?);
    }
    let plan:Option<Value>=db.query_row("SELECT json_set(doc,'$.turn',turn) FROM delivery_plans WHERE goal=? AND goal IN (SELECT id FROM goals WHERE owner=?) ORDER BY turn DESC LIMIT 1",params![goal,sid],|r|r.get(0)).optional()?;
    let criteria = delivery::criteria(db, sid, goal)?;
    Ok(json!({"runs":runs,"records":records,"pending":pending,"plan":plan,"criteria":criteria}))
}
pub(crate) fn flow_control(db: &Connection, flow: i64, run: i64, op: &str) -> Result<()> {
    let Some(id) = db
        .query_row(
            "SELECT id FROM missions WHERE flow=? AND run=?",
            params![flow, run],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(());
    };
    ensure!(
        !matches!(op, "apply" | "retry"),
        "此运行的权限与版本已锁定，请按新版本重新启动"
    );
    if matches!(op, "pause" | "resume" | "stop") {
        let mut m = load(db, id)?;
        schedule::change(db, &mut m, &json!({"action":op}))?;
        save(db, &m)?;
    }
    Ok(())
}
pub fn action(store: &mut Store, v: &Value) -> Result<Value> {
    let db = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sid = n(&v["session"]);
    let value = match s(&v["action"]) {
        "pulse" => {
            db.execute(
                "INSERT OR REPLACE INTO mission_clients VALUES('desktop',unixepoch())",
                [],
            )?;
            json!(true)
        }
        "profile" | "saveProfile" => delivery::settings(&db, sid, v)?,
        "list" => view(&db, sid)?,
        "record" | "edit" | "withdraw" | "confirm" | "reject" => mandates::act(&db, sid, v)?,
        _ => {
            let mut m = load(&db, n(&v["id"]))?;
            ensure!(
                m["session"] == sid && m["rev"] == v["rev"],
                "运行记录已变化，请刷新"
            );
            if let Some(flow) = m["flow"].as_i64()
                && matches!(s(&v["action"]), "stop" | "pause" | "resume")
            {
                workflow::mission_control(&db, flow, n(&m["run"]), s(&v["action"]))?;
            }
            if v["action"] == "previewRecovery" {
                let snapshot = schedule::preview(&db, &m)?;
                db.commit()?;
                return Ok(snapshot);
            }
            schedule::change(&db, &mut m, v)?;
            save(&db, &m)?;
            json!({"id":m["id"],"state":m["state"]})
        }
    };
    db.commit()?;
    Ok(value)
}

#[cfg(test)]
mod tests;
