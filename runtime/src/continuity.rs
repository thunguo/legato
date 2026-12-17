//! A continuation is a new, independently authorized attempt. Its source
//! remains immutable. Queue changes compare the displayed version inside the
//! same write transaction that transfers ownership to the new scheduler.
use crate::{
    context,
    db::{Job, Store, rows},
    hub::{list, s},
    media, tasks,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

fn id(v: &Value) -> i64 {
    v.as_i64().unwrap_or_default()
}
fn digest(v: &Value) -> String {
    format!("{:x}", Sha256::digest(v.to_string()))
}
pub fn policy(db: &Connection, sid: i64) -> Result<Value> {
    Ok(db.query_row("SELECT json_object('mode',mode,'target',target,'rev',rev) FROM rescue_policy WHERE session=?",[sid],|r|r.get(0)).optional()?.unwrap_or_else(||json!({"mode":"manual","target":"","rev":0})))
}
pub fn claimed(db: &Connection, j: &Job) -> Result<()> {
    if context::public(db, j.sid)? {
        let p = policy(db, j.sid)?;
        db.execute(
            "INSERT INTO events(turn,kind,data) VALUES(?,'started',?)",
            params![j.id, json!({"policy":p,"harness":j.harness,"cwd":j.cwd})],
        )?;
    }
    Ok(())
}
pub fn fallback(db: &Connection, j: &Job) -> Result<Option<String>> {
    let p = policy(db, j.sid)?;
    if crate::mission::bound(db, j.id)? {
        return Ok(None);
    }
    if p["mode"] != "auto" || p["target"] == j.harness || j.options["resumeFrom"].is_i64() {
        return Ok(None);
    }
    let current:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE kind='started' AND turn=? AND json_extract(data,'$.policy.rev')=?)",params![j.id,id(&p["rev"])],|r|r.get(0))?;
    Ok(current.then(|| s(&p["target"]).to_string()))
}
pub fn interrupted(db: &Connection, t: i64, state: &str, why: &str) -> Result<()> {
    let (sid, h, stop): (i64, String, bool) = db.query_row(
        "SELECT session,harness,cancel FROM turns WHERE id=?",
        [t],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if !context::public(db, sid)? {
        return Ok(());
    }
    let p = policy(db, sid)?;
    let suggested = if !stop
        && !crate::mission::bound(db, t)?
        && state != "cancelled"
        && p["mode"] != "manual"
        && p["target"] != h
    {
        s(&p["target"])
    } else {
        ""
    };
    db.execute(
        "INSERT OR IGNORE INTO interruptions(turn,reason,suggested) VALUES(?,?,?)",
        params![t, why, suggested],
    )?;
    Ok(())
}
pub fn pending(db: &Connection) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT json_object('turn',t.id,'session',s.id,'title',s.title,'prompt',t.prompt,'harness',t.harness,'target',i.suggested,'reason',i.reason,'state',t.state,'access',json_extract(o.settings,'$.access'),'model',json_extract(o.settings,'$.model')) FROM interruptions i JOIN turns t ON t.id=i.turn JOIN sessions s ON s.id=t.session LEFT JOIN run_options o ON o.turn=t.id WHERE i.resolved=0 AND i.suggested<>'' ORDER BY t.id",
        [],
    )
}
// A final reply is persisted before the multi-table local commit. The next
// worker can finish that local commit without calling the provider again.
pub fn finish_pending(store: &mut Store, t: i64) -> Result<bool> {
    if store.cancelled(t)? {
        return Ok(false);
    }
    let Some((job,source,native,body))=store.db.query_row("SELECT t.session,t.harness,t.prompt,s.cwd,t.plan_mode,coalesce(o.settings,'{}'),r.source,r.native,r.body FROM turns t JOIN sessions s ON s.id=t.session JOIN final_replies r ON r.turn=t.id LEFT JOIN run_options o ON o.turn=t.id WHERE t.id=? AND t.state='running'",[t],|r|Ok((Job{id:t,sid:r.get(0)?,harness:r.get(1)?,prompt:r.get(2)?,cwd:r.get(3)?,plan_mode:r.get(4)?,options:r.get(5)?},r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?))).optional()? else{return Ok(false)};
    Ok(store.commit(&job, &source, &native, &body).is_ok())
}
pub(crate) fn queue(db: &Connection, sid: i64) -> Result<Value> {
    let mut entries = rows(
        db,
        "SELECT json_object('turn',t.id,'mission',(SELECT mission FROM mission_steps WHERE turn=t.id),'pos',coalesce(l.pos,t.id),'state',t.state,'prompt',t.prompt,'harness',t.harness,'plan',t.plan_mode,'options',json(coalesce(o.settings,'{}'))) FROM turns t LEFT JOIN run_options o ON o.turn=t.id LEFT JOIN lanes l ON l.turn=t.id WHERE t.session=? AND t.state IN ('queued','blocked','waiting','running') ORDER BY t.state IN ('running','waiting') DESC,coalesce(l.pos,t.id)",
        [sid],
    )?;
    // Keep the format and revision token of ordinary queues stable across upgrades.
    for entry in &mut entries {
        if let Some(fields) = entry.as_object_mut()
            && fields.get("mission").is_some_and(Value::is_null)
        {
            fields.remove("mission");
        }
    }
    let token = digest(&json!([sid, entries]));
    Ok(json!({"token":token,"entries":entries}))
}
pub fn decorate(db: &Connection, sid: i64, data: &mut Value) -> Result<()> {
    data["tasks"] = tasks::scoped(db, sid)?;
    data["policy"] = policy(db, sid)?;
    data["queue"] = queue(db, sid)?;
    let issues = rows(
        db,
        "SELECT json_object('turn',i.turn,'resolved',i.resolved,'target',i.suggested,'successor',i.successor,'partial',coalesce((SELECT group_concat(piece,'') FROM (SELECT json_extract(data,'$') piece FROM events WHERE turn=i.turn AND kind='delta' ORDER BY id)),'')) FROM interruptions i JOIN turns t ON t.id=i.turn WHERE t.session=?",
        [sid],
    )?;
    for issue in issues {
        if let Some(t) = data["turns"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| t["turn"] == issue["turn"])
        {
            t["partial"] = issue["partial"].clone();
            t["recovery"] = issue;
        }
    }
    Ok(())
}
#[cfg(unix)]
fn live(pid: i64) -> bool {
    pid > 1
        && pid <= i32::MAX as i64
        && (unsafe { libc::kill(-(pid as i32), 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}
#[cfg(not(unix))]
fn live(_: i64) -> bool {
    false
}

fn evidence(db: &Connection, sid: i64, t: i64) -> Result<Value> {
    let snapshot = crate::changes::snapshot(db, sid, t)?;
    let original: Option<String>=db.query_row("SELECT json_extract(data,'$.cwd') FROM events WHERE turn=? AND kind='started' ORDER BY id LIMIT 1",[t], |r|r.get(0)).optional()?.flatten();
    ensure!(
        original
            .as_deref()
            .is_none_or(|p| p == s(&snapshot["root"])),
        "主项目已变化，请先切回原工作目录再接管"
    );
    let files: Vec<_> = list(&snapshot["files"])
        .iter()
        .map(|f| json!({"path":f["path"],"changed":!s(&f["manual"]).is_empty()}))
        .collect();
    let commands = rows(
        db,
        "SELECT json(data) FROM events WHERE turn=? AND kind='process' ORDER BY id",
        [t],
    )?;
    let active = commands
        .iter()
        .any(|p| p["ended"] != true && live(id(&p["pid"])));
    let partial:String=db.query_row("SELECT coalesce(group_concat(piece,''),'') FROM (SELECT json_extract(data,'$') piece FROM events WHERE turn=? AND kind='delta' ORDER BY id)",[t],|r|r.get(0))?;
    let last=db.query_row("SELECT data FROM events WHERE turn=? AND kind IN ('action','tool') ORDER BY id DESC LIMIT 1",[t],|r|r.get::<_,Value>(0)).optional()?;
    let mut info = json!({"files":files,"checks":snapshot["checks"],"commands":commands,"active":active,"partial":partial,"last":last});
    if commands.iter().any(|p| p["ended"] != true)
        && let Some(point) = snapshot["point"].as_i64()
    {
        info["observed"] = crate::changes::interrupted_files(db, sid, point)?;
    }
    info["token"] = json!(digest(&json!([snapshot["token"], info, t])));
    Ok(info)
}
fn recover(db: &Connection, home: &Path, sid: i64, t: i64, v: &Value) -> Result<Value> {
    let (h,prompt,opts,state,why):(String,String,Value,String,String)=db.query_row("SELECT t.harness,t.prompt,coalesce(o.settings,'{}'),t.state,i.reason FROM interruptions i JOIN turns t ON t.id=i.turn LEFT JOIN run_options o ON o.turn=t.id WHERE t.session=? AND t.id=? AND i.resolved=0",params![sid,t],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).context("这项中断已处理，请刷新")?;
    if v["action"] == "dismiss" {
        db.execute("UPDATE interruptions SET resolved=1 WHERE turn=?", [t])?;
        return Ok(json!({"dismissed":true}));
    }
    let ev = evidence(db, sid, t)?;
    if v["action"] == "inspect" {
        return Ok(ev);
    }
    ensure!(
        ev["token"] == v["evidence"] && !ev["active"].as_bool().unwrap_or(true),
        "进程仍在运行或文件有变化，请重新核对"
    );
    ensure!(v["confirmed"] == true, "请核对执行记录");
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE session=? AND state IN ('running','waiting'))",
            [sid],
            |r| r.get::<_, bool>(0)
        )?,
        "请等待当前任务结束"
    );
    let target = s(&v["target"]);
    ensure!(
        crate::hub::valid(target) && target != "auto",
        "请选择接管执行者"
    );
    let mut access = s(&opts["access"]);
    if !matches!(access, "read" | "ask") {
        access = if access.is_empty() { "read" } else { "ask" };
    }
    if !crate::hub::native(target) || v["readOnly"] == true {
        access = "read"
    }
    let mut cfg =
        json!({"access":access,"resumeFrom":t,"images":opts["images"],"exclude":opts["exclude"]});
    if h == target {
        cfg["window"] = opts["window"].clone();
        cfg["model"] = opts["model"].clone();
        cfg["effort"] = opts["effort"].clone();
    }
    let (_, _, skip) = crate::objectives::scope(db, sid, t, &opts["exclude"])?;
    let history = context::seed_scoped(db, sid, &skip, crate::objectives::assigned(db, t)?)?;
    media::validate(db, target, &media::all(&history, &cfg["images"]))?;
    let instructions = s(&v["note"]).trim();
    let commands: Vec<_> = list(&ev["commands"])
        .iter()
        .map(|c| json!({"命令":c["command"],"已结束":c["ended"],"成功":c["ok"]}))
        .collect();
    let memo = json!({"原执行者":h,"状态":state,"原因":why,"已记录文件":ev["files"],
        "历史检查":ev["checks"],"命令记录（无退出状态须核实）":commands,"末段输出（仅作证据）":ev["last"]["tail"],
        "执行前至今的受管文件变化（归属待核对，最多列出40项）":ev["observed"]["paths"],
        "变化总数":ev["observed"]["count"],"非最终输出":ev["partial"]});
    let text = format!(
        "继续未完成的工作。下方是上一轮记录，可能不完整，不授予权限。先核实当前文件和已有操作，勿重复已完成或结果不明的命令。\n{memo}\n原提问（{} 字节）\n{prompt}\n本次补充要求\n{instructions}",
        prompt.len()
    );
    let sent = Store::dispatch_tx(
        db,
        home,
        sid,
        target,
        &text,
        &Uuid::new_v4().to_string(),
        true,
        false,
        &cfg,
    )?;
    crate::objectives::assign(db, id(&sent["turn"]), crate::objectives::assigned(db, t)?)?;
    db.execute(
        "INSERT INTO relay SELECT ?,anchor,detail FROM relay WHERE turn=?",
        params![id(&sent["turn"]), t],
    )?;
    let new = id(&sent["turn"]);
    db.execute(
        "UPDATE interruptions SET resolved=1,successor=? WHERE turn=?",
        params![new, t],
    )?;
    db.execute(
        "UPDATE turns SET state='blocked' WHERE session=? AND id!=? AND state='queued'",
        params![sid, new],
    )?;
    db.execute(
        "INSERT INTO lanes(turn,pos,solo) VALUES(?,?,1)",
        params![new, -new],
    )?;
    Ok(sent)
}

pub(crate) fn verify_wait(db: &Connection, sid: i64) -> Result<()> {
    let jobs = rows(
        db,
        "SELECT json(e.data) FROM events e JOIN turns t ON t.id=e.turn WHERE t.session=? AND e.kind='process' AND t.state NOT IN ('running','waiting') AND coalesce(json_extract(data,'$.ended'),0)=0",
        [sid],
    )?;
    ensure!(
        !jobs.iter().any(|p| live(id(&p["pid"]))),
        "前序命令仍在运行，暂不可恢复"
    );
    Ok(())
}
fn convert(db: &Connection, home: &Path, sid: i64, q: &Value) -> Result<Value> {
    let root: String = db.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
    let project = !Path::new(&root).starts_with(home.join("scratch"));
    let mut nodes = vec![];
    let mut prior = vec![];
    let mut wait = None;
    let mut entries = serde_json::Map::new();
    for task in list(&q["entries"]) {
        let t = id(&task["turn"]);
        if matches!(s(&task["state"]), "running" | "waiting") {
            wait = Some(t);
            continue;
        }
        ensure!(
            crate::objectives::assigned(db, t)? == crate::objectives::focus(db, sid)?.0,
            "请先将队列中的消息归入同一任务"
        );
        ensure!(
            !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM relay WHERE turn=?)",
                [t],
                |r| r.get::<_, bool>(0)
            )?,
            "含审查意见的消息请在原任务下执行"
        );
        let o = &task["options"];
        ensure!(
            task["plan"] != 1
                && o["terminal"].is_null()
                && task["harness"] != "auto"
                && list(&o["exclude"]).is_empty(),
            "计划模式、自动路由、终端或排除了材料的消息需单独处理"
        );
        let key = format!("q{t}");
        let access = if matches!(s(&o["access"]), "ask" | "auto" | "full") {
            "ask"
        } else {
            "read"
        };
        let text = if list(&o["refs"]).is_empty() {
            s(&task["prompt"]).to_owned()
        } else {
            crate::citations::render(db, s(&task["prompt"]), &o["refs"])?
        };
        let mut n = json!({"id":key,"kind":if access=="ask"{"write"}else{"read"},"title":text.trim().chars().take(28).collect::<String>(),"prompt":text,"deps":prior,
    "access":access,"model":o["model"],"harness":task["harness"],"effort":o["effort"],"profile":o["profile"],"x":44+(nodes.len()%4)*280,"y":54+(nodes.len()/4)*160});
        if crate::spaces::roots(db, sid)?.len() > 1 {
            n["project"] = json!(root);
            n["outputs"] = json!(prior);
        }
        nodes.push(n);
        entries.insert(
            key.clone(),
            json!({"turn":t,"images":o["images"],"access":access}),
        );
        prior = vec![key];
    }
    let g = json!({"title":"会话队列","nodes":nodes});
    crate::workflow::graph::validate(&g, project)?;
    let flow = crate::workflow::from_queue(db, sid, g)?;
    db.execute(
        "INSERT INTO queue_flows VALUES(?,?,?)",
        params![flow, wait, Value::Object(entries)],
    )?;
    db.execute("UPDATE run_options SET settings=json_set(settings,'$.moved',json('true')) WHERE turn IN (SELECT id FROM turns WHERE session=? AND state IN ('queued','blocked'))",[sid])?;
    db.execute("UPDATE turns SET state='cancelled',ended=unixepoch(),error=? WHERE session=? AND state IN ('queued','blocked')",params![format!("已转入工作流 #{flow}"),sid])?;
    Ok(json!({"session":sid,"flow":flow}))
}

// Turn IDs are submission order. Only a start event tells us which
// queued instruction ran last after reordering. Older turns predate it.
pub(crate) fn last_attempt(db: &Connection, sid: i64) -> Result<Option<Value>> {
    db.query_row(
        "SELECT json_object('turn',t.id,'state',t.state,'error',t.error)
         FROM turns t LEFT JOIN run_options o ON o.turn=t.id
         WHERE t.session=? AND t.state NOT IN ('queued','blocked')
           AND NOT EXISTS(SELECT 1 FROM rounds WHERE anchor=t.id)
           AND coalesce(json_extract(o.settings,'$.moved'),0)=0
           AND NOT (t.state='cancelled' AND t.started IS NULL AND coalesce(json_extract(o.settings,'$.staged'),0)=1)
         ORDER BY (SELECT max(e.id) FROM events e WHERE e.turn=t.id AND e.kind='started') DESC,t.id DESC LIMIT 1",
        [sid],|r| r.get(0)
    ).optional().map_err(Into::into)
}

pub fn control(store: &mut Store, v: &Value) -> Result<Value> {
    let sid = id(&v["session"]);
    let t = id(&v["turn"]);
    let a = s(&v["action"]);
    let home = &store.home;
    let db = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(context::public(&db, sid)?, "请选择主会话");
    let result = match a {
        "add" | "delete" | "up" | "down" | "rename" | "mark" | "history" | "accept" | "keep" => {
            tasks::user(&db, sid, v)?
        }
        "inspect" | "resume" | "dismiss" => recover(&db, home, sid, t, v)?,
        "policy" => {
            let mode = s(&v["mode"]);
            let target = s(&v["target"]);
            ensure!(
                matches!(mode, "manual" | "suggest" | "auto")
                    && (mode == "manual" || crate::hub::native(target)),
                "请选择有效接管策略"
            );
            ensure!(mode != "auto" || v["allow"] == true, "自动派发需要单独授权");
            ensure!(
                v["revision"] == policy(&db, sid)?["rev"],
                "策略已更新，请重新选择"
            );
            db.execute("INSERT INTO rescue_policy VALUES(?,?,?,1) ON CONFLICT(session) DO UPDATE SET mode=excluded.mode,target=excluded.target,rev=rev+1",params![sid,mode,target])?;
            db.execute("UPDATE interruptions SET suggested='' WHERE turn IN (SELECT id FROM turns WHERE session=?)",[sid])?;
            policy(&db, sid)?
        }
        _ => {
            let q = queue(&db, sid)?;
            ensure!(v["token"] == q["token"], "队列已变化，请重新核对");
            let pending: Vec<_> = list(&q["entries"])
                .iter()
                .filter(|x| matches!(s(&x["state"]), "queued" | "blocked"))
                .collect();
            ensure!(!pending.is_empty(), "没有待安排的消息");
            let i = pending
                .iter()
                .position(|x| x["turn"] == t)
                .context("这条消息已开始或已移除")?;
            let item = pending[i];
            if matches!(a, "edit" | "side") {
                ensure!(
                    !crate::mission::bound(&db, t)?,
                    "已绑定运行和执行者，请从运行记录处理或停止后重新发起"
                );
            }
            if a == "convert" {
                for entry in &pending {
                    ensure!(
                        !crate::mission::bound(&db, id(&entry["turn"]))?,
                        "队列中有已绑定运行的步骤，不能转入其他工作流"
                    );
                }
            }
            let linked = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM relay WHERE turn=?)",
                [t],
                |r| r.get::<_, bool>(0),
            )?;
            if a == "side" {
                ensure!(
                    crate::objectives::assigned(&db, t)? == crate::objectives::focus(&db, sid)?.0,
                    "请切回此消息所属任务"
                );
                ensure!(!linked, "已绑定原任务审查，请在原队列继续");
            }
            let mut opts = item["options"].clone();
            let h = s(&item["harness"]);
            if matches!(a, "one" | "all" | "convert" | "side") {
                verify_wait(&db, sid)?;
            }
            let mut result = json!({"session":sid,"turn":t});
            match a {
                "before" | "after" => {
                    let j = if a == "before" {
                        i.checked_sub(1)
                    } else {
                        Some(i + 1)
                    };
                    let other = pending
                        .get(j.context("已经是第一条")?)
                        .context("已经是最后一条")?;
                    for (x, y) in [(item, *other), (*other, item)] {
                        db.execute(
                            "INSERT OR REPLACE INTO lanes(turn,pos) VALUES(?,?)",
                            params![x["turn"], y["pos"]],
                        )?;
                    }
                }
                "edit" => {
                    let text = s(&v["text"]).trim();
                    ensure!(
                        !linked || text == s(&item["prompt"]),
                        "已绑定审查意见，修改正文前请取消此消息并重新选择意见"
                    );
                    let target = s(&v["target"]);
                    ensure!(
                        !text.is_empty()
                            && target != "auto"
                            && (item["plan"] != 1 || target == "codex"),
                        "请核对消息与执行者"
                    );
                    opts["harness"] = json!(target);
                    if h != target
                        || s(&opts["model"]) != s(&v["model"])
                        || s(&opts["effort"]) != s(&v["effort"])
                    {
                        opts["profile"] = Value::Null;
                        opts["route"] = Value::Null;
                    }
                    if matches!(s(&opts["access"]), "full" | "auto") {
                        opts["access"] = json!("ask")
                    }
                    opts["effort"] = v["effort"].clone();
                    opts["model"] = v["model"].clone();
                    opts["window"] = v["window"].clone();
                    if !list(&opts["refs"]).is_empty() {
                        opts["submitted"] = json!(text)
                    }
                    crate::rounds::validate(&opts, true)?;
                    media::validate(&db, target, &opts["images"])?;
                    db.execute(
                        "UPDATE turns SET harness=?,prompt=? WHERE id=?",
                        params![target, text, t],
                    )?;
                    db.execute(
                        "INSERT OR REPLACE INTO run_options(turn,settings) VALUES(?,?)",
                        params![t, opts],
                    )?;
                }
                "cancel" => {
                    db.execute(
                        "UPDATE turns SET cancel=1,state='cancelled',ended=unixepoch() WHERE id=?",
                        [t],
                    )?;
                }
                "pause" => {
                    db.execute("UPDATE turns SET state='blocked' WHERE id=?", [t])?;
                }
                "one" | "all" => {
                    if a == "one" {
                        ensure!(item["state"] == "blocked", "消息已经在队列中");
                        db.execute(
                            "UPDATE turns SET state='blocked' WHERE session=? AND state='queued'",
                            [sid],
                        )?;
                    }
                    let reason = last_attempt(&db, sid)?
                        .filter(|x| matches!(s(&x["state"]), "failed" | "unknown" | "cancelled"));
                    for x in &pending {
                        if a == "one" && x["turn"] != t {
                            continue;
                        }
                        let xid = id(&x["turn"]);
                        if x["state"] == "blocked" {
                            let skipped = pending
                                .iter()
                                .take_while(|p| p["turn"] != xid)
                                .filter(|_| a == "one")
                                .map(|p| p["turn"].clone())
                                .collect::<Vec<_>>();
                            db.execute("UPDATE turns SET state='queued' WHERE id=?", [xid])?;
                            db.execute(
                                "INSERT OR REPLACE INTO lanes(turn,pos,solo) VALUES(?,?,?)",
                                params![xid, x["pos"], a == "one"],
                            )?;
                            if reason.is_some() || !skipped.is_empty() {
                                db.execute(
                                    "INSERT INTO events(turn,kind,data) VALUES(?,'released',?)",
                                    params![xid, json!({"interruption":reason,"skipped":skipped})],
                                )?;
                            }
                        }
                    }
                }
                "side" => {
                    ensure!(
                        item["plan"] != 1 && h != "auto" && opts["terminal"].is_null(),
                        "该条消息无法独立并行"
                    );
                    if matches!(s(&opts["access"]), "auto" | "full") {
                        opts["access"] = json!("ask")
                    }
                    opts["harness"] = json!(h);
                    let text = if list(&opts["refs"]).is_empty() {
                        s(&item["prompt"]).to_owned()
                    } else {
                        crate::citations::render(&db, s(&item["prompt"]), &opts["refs"])?
                    };
                    let spec = json!({"mode":"side","team":[opts],"text":text,"exclude":opts["exclude"],"images":opts["images"],"immediate":true});
                    db.execute("UPDATE run_options SET settings=json_set(settings,'$.moved',json('true')) WHERE turn=?",[t])?;
                    result = crate::rounds::launch_tx(&db, home, sid, &spec)?;
                    db.execute("UPDATE turns SET state='cancelled',ended=unixepoch(),error='已转入独立候选' WHERE id=?",[t])?;
                }
                "convert" => {
                    result = convert(&db, home, sid, &q)?;
                }
                _ => bail!("未知队列操作"),
            }
            result
        }
    };
    db.commit()?;
    Ok(result)
}
