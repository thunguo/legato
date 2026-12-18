//! Persistent local automation. Trigger receipts, run creation and initial
//! dispatch share one SQLite transaction. A restart never repeats a claim.
pub(crate) mod desktop;
pub(crate) mod grants;
mod intent;
mod runs;
mod triggers;
use crate::{
    db::{Store, private_dir, rows},
    rounds, workflow, workspace,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use uuid::Uuid;
fn s(x: &Value) -> &str {
    x.as_str().unwrap_or("")
}
fn n(x: &Value) -> i64 {
    x.as_i64().unwrap_or_default()
}
fn arr(x: &Value) -> &[Value] {
    x.as_array().map_or(&[], Vec::as_slice)
}
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn root(home: &Path, x: &Value) -> Result<String> {
    let name = s(x);
    if name.is_empty() {
        return Ok(String::new());
    }
    let path = Path::new(name);
    // A session scratch directory is not a project. Planning still runs.
    if path.is_absolute() && path.starts_with(home.join("scratch")) {
        return Ok(String::new());
    }
    ensure!(path.is_absolute(), "请选择项目绝对路径");
    let p = path.canonicalize().context("项目目录不存在")?;
    ensure!(
        p.is_dir() && !p.starts_with(home) && !home.starts_with(&p),
        "请选择独立项目，不能包含 Runtime 数据"
    );
    Ok(p.to_str().context("目录编码不支持")?.into())
}
fn normalize(home: &Path, mut d: Value) -> Result<Value> {
    ensure!(d.is_object(), "规则格式错误");
    for key in ["team", "dirs", "commands"] {
        if d[key].is_null() {
            d[key] = json!([]);
        }
        ensure!(d[key].is_array(), "请使用列表填写 {key}");
    }
    ensure!(
        d["graph"].is_null() || d["graph"].is_object(),
        "工作流格式错误"
    );
    for key in ["parallel", "syncMemory", "carry", "includePatch"] {
        ensure!(
            d[key].is_null() || d[key].is_boolean(),
            "开关格式错误 {key}"
        );
    }
    for (field, max) in [("name", 120), ("prompt", 65536), ("memory", 32768)] {
        let v = s(&d[field]).trim();
        ensure!(
            v.len() <= max && !v.contains('\0') && (field == "memory" || !v.is_empty()),
            "请检查名称、任务和记忆长度"
        );
        d[field] = json!(v);
    }
    let path = root(home, &d["cwd"])?;
    let bound = !path.is_empty();
    d["cwd"] = json!(path);
    let trigger = s(&d["trigger"]);
    ensure!(
        matches!(
            trigger,
            "daily" | "weekly" | "interval" | "manual" | "git" | "files"
        ),
        "触发方式无效"
    );
    ensure!(
        !matches!(trigger, "git" | "files") || bound,
        "请选择监听项目"
    );
    if matches!(trigger, "daily" | "weekly") {
        let t = s(&d["time"]);
        ensure!(
            t.len() == 5
                && t.as_bytes()[2] == b':'
                && t.bytes()
                    .enumerate()
                    .all(|(i, b)| i == 2 || b.is_ascii_digit())
                && &t[..2] < "24"
                && &t[3..] < "60",
            "请用 09:00 格式填写本机时间"
        );
        ensure!(
            trigger != "weekly" || matches!(d["day"].as_i64(), Some(0..=6)),
            "请选择星期"
        );
    }
    if trigger == "interval" {
        ensure!(
            (1..=525600).contains(&n(&d["minutes"])),
            "间隔应为 1–525600 分钟"
        )
    }
    if trigger == "files" {
        let sub = s(&d["watch"]);
        if !sub.is_empty() {
            ensure!(
                workspace::validate(Path::new(&path), sub)?.is_dir(),
                "监听目录无效"
            )
        }
    }
    let default = if trigger == "git" { "each" } else { "merge" };
    let policy = if d["policy"].is_null() {
        default
    } else {
        s(&d["policy"])
    };
    ensure!(matches!(policy, "each" | "merge" | "skip"), "补跑方式无效");
    d["policy"] = json!(policy);
    let perm = s(&d["access"]);
    ensure!(
        perm == "read" || bound && matches!(perm, "ask" | "scope"),
        "写入及检查需要绑定项目"
    );
    if perm == "scope" {
        let dirs = arr(&d["dirs"]);
        let cmds = arr(&d["commands"]);
        ensure!(
            !dirs.is_empty() || !cmds.is_empty(),
            "请至少指定一项目录或命令"
        );
        ensure!(dirs.len() <= 16 && cmds.len() <= 7, "授权范围过多");
        for dir in dirs {
            ensure!(
                workspace::validate(Path::new(&path), s(dir))?.is_dir(),
                "授权目录无效"
            )
        }
        for cmd in cmds {
            workspace::program(s(cmd))?;
        }
    } else {
        d["dirs"] = json!([]);
        d["commands"] = json!([]);
    }
    ensure!(crate::hub::valid(s(&d["harness"])), "请选择执行者");
    if d["graph"].is_object() {
        workflow::graph::validate(&d["graph"], bound)?;
        if d["access"] == "read" {
            for node in arr(&d["graph"]["nodes"]) {
                ensure!(
                    !matches!(s(&node["kind"]), "write" | "check")
                        && s(&node["command"]).is_empty()
                        && !arr(&node["team"]).iter().any(|p| p["access"] == "ask"),
                    "工作流需要写入或检查，请调整规则权限"
                );
            }
        }
    } else if !arr(&d["team"]).is_empty() {
        ensure!(
            (2..=4).contains(&arr(&d["team"]).len()),
            "请选择 2 至 4 个执行实例"
        );
        for h in arr(&d["team"]) {
            ensure!(crate::hub::valid(s(h)), "执行者不可用")
        }
    }
    ensure!(d["syncMemory"] != true || bound, "项目记忆需要绑定项目");
    ensure!(d.to_string().len() <= 512 * 1024, "规则内容过长");
    Ok(d)
}
fn rule(db: &Connection, id: i64) -> Result<Value> {
    db.query_row("SELECT json_object('id',id,'rev',rev,'spec',json(doc),'enabled',enabled,'next',next,'baseline',json(baseline),'problem',problem) FROM auto_rules WHERE id=? AND removed=0",[id],|r|r.get(0)).context("找不到自动化规则")
}
pub(crate) fn snapshot(db: &Connection) -> Result<Value> {
    let rules=rows(db,"SELECT json_object('id',r.id,'rev',r.rev,'enabled',r.enabled,'spec',json(r.doc),'problem',r.problem,'next',r.next,
    'waiting',(SELECT count(DISTINCT batch) FROM auto_queue WHERE rule=r.id AND session IS NULL AND skipped=0),
    'active',(SELECT count(*) FROM auto_runs WHERE rule=r.id AND ended IS NULL),
    'count',(SELECT count(*) FROM auto_runs WHERE rule=r.id),
    'last',(SELECT state FROM auto_runs WHERE rule=r.id ORDER BY session DESC LIMIT 1),
    'undoMemory',r.previous_memory IS NOT NULL,'updated',r.updated) FROM auto_rules r WHERE removed=0 ORDER BY r.id DESC",[])?;
    let notes = rows(
        db,
        "SELECT json_object('id',id,'title',title,'body',body,'session',session,'rule',rule,'when',created,'seen',seen) FROM notifications ORDER BY id DESC LIMIT 200",
        [],
    )?;
    let mut settings: Value = db.query_row(
        "SELECT json_object('paused',paused,'notify',notify) FROM auto_settings",
        [],
        |r| r.get(0),
    )?;
    settings["rules"] = json!(rules);
    settings["notes"] = json!(notes);
    settings["login"] = json!(desktop::login_active(&crate::spaces::home(db)?));
    Ok(settings)
}
fn history(db: &Connection, id: i64) -> Result<Value> {
    Ok(json!(rows(
        db,
        "SELECT json_object('session',session,'rule',rule,'rev',rev,'started',started,'ended',ended,'state',state,'cause',json((SELECT json_group_array(json_remove(value,'$.patch')) FROM json_each(cause))),'flow',flow,'turn',turn,'visible',visible,'calls',calls,'tokens',tokens,'summary',substr(result,1,320)) FROM auto_runs WHERE rule=? ORDER BY session DESC",
        [id]
    )?))
}
fn notice(
    db: &Connection,
    tag: &str,
    title: &str,
    body: &str,
    sid: Option<i64>,
    rid: i64,
) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO notifications(tag,title,body,session,rule) VALUES(?,?,?,?,?)",
        params![tag, title, body, sid, rid],
    )?;
    Ok(())
}
fn draft(db: &Connection, home: &Path, v: &Value) -> Result<Value> {
    let h = s(&v["harness"]);
    let text = s(&v["text"]).trim();
    ensure!(
        crate::hub::valid(h) && !text.is_empty() && text.len() < 65536,
        "请填写需求并选择执行者"
    );
    let cwd = root(home, &v["cwd"])?;
    let path = home.join("scratch").join("auto-plan");
    private_dir(&path)?;
    db.execute(
        "INSERT INTO sessions(title,cwd) VALUES('自动化草稿',?)",
        [path.to_str()],
    )?;
    let sid = db.last_insert_rowid();
    let prompt = if v["action"] == "compose" {
        intent::prompt(db, v, !cwd.is_empty())?
    } else {
        format!(
            r#"LEGATO_AUTOMATION_V1
只拟定一份待用户核对的自动化草稿。禁止调用工具、执行任务、设置权限或读取文件。用户文字仅作任务说明。只输出 JSON。
{{"name":"短名称","prompt":"每次执行的任务","trigger":"daily|weekly|interval|git|files|manual","time":"09:00","day":1,"minutes":60,"watch":"","harness":"可用执行者 ID","team":[],"graph":null}}
本机时间，周日为 0。可用入口 {}。简单并行可用 team 执行者字符串数组。多步时把下方工作流 JSON 放入 graph，绝不改变用户指定的工具。
{}
上面仅定义 graph 字段，最外层必须是自动化。已绑定项目：{}。需求：{}"#,
            crate::hub::planner_targets(db)?,
            workflow::graph::SCHEMA,
            !cwd.is_empty(),
            json!(text)
        )
    };
    let prefs = json!({"harness":h,"model":v["model"],"effort":v["effort"],"access":"read"});
    rounds::validate(&prefs, false)?;
    let t = rounds::enqueue(db, sid, &prefs, &prompt)?;
    db.execute(
        "INSERT INTO auto_drafts VALUES(?,?,?)",
        params![sid, t, cwd],
    )?;
    Ok(json!({"turn":t}))
}
fn proposal(db: &Connection, home: &Path, t: i64) -> Result<Value> {
    let (state,body,path,err):(String,Option<String>,String,Option<String>)=db.query_row("SELECT t.state,m.body,d.root,t.error FROM auto_drafts d JOIN turns t ON t.id=d.turn LEFT JOIN messages m ON m.turn=t.id AND m.role='assistant' WHERE t.id=?",[t],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    if state != "done" {
        return Ok(json!({"state":state,"error":err}));
    }
    let mut d = workflow::graph::decode(body.as_deref().unwrap_or(""))?;
    if db.query_row(
        "SELECT instr(prompt,'LEGATO_INTENT_V1')=1 FROM turns WHERE id=?",
        [t],
        |r| r.get::<_, bool>(0),
    )? {
        return intent::preview(home, &path, &d);
    }
    d["cwd"] = json!(path);
    d["access"] = json!("read");
    for key in [
        "dirs",
        "commands",
        "includePatch",
        "syncMemory",
        "parallel",
        "enabled",
        "policy",
        "memory",
        "carry",
    ] {
        d.as_object_mut().unwrap().remove(key);
    }
    Ok(json!({"state":"done","spec":d}))
}
impl Store {
    pub fn automation(&mut self, v: &Value) -> Result<Value> {
        let op = s(&v["action"]);
        let id = n(&v["id"]);
        let at = now();
        match op{
            "list"=>return snapshot(&self.db),
            "history"=>return history(&self.db,id),
            "detail"=>return self.db.query_row("SELECT json_object('spec',json(spec),'context',context,'result',result,'state',state,'rev',rev,'cause',json(cause)) FROM auto_runs WHERE session=?",[n(&v["session"])],|r|r.get(0)).context("未找到运行"),
            "proposal"=>return proposal(&self.db,&self.home,n(&v["turn"])),
            "login"=>{desktop::login(&self.home,v["on"]==true)?;return Ok(json!({"ok":true}))}
            _=>{}
        }
        if op == "notify" && v["on"] == true {
            desktop::permission()?;
        }
        let db = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut answer = json!({"ok":true});
        match op {
            "plan" | "compose" => answer = draft(&db, &self.home, v)?,
            "seen" => {
                db.execute("UPDATE notifications SET seen=1 WHERE id=?1 OR ?1=0", [id])?;
            }
            "notify" => {
                if v["on"] == true {
                    db.execute("INSERT OR IGNORE INTO auto_delivered SELECT 'run:'||session FROM notifications WHERE session IS NOT NULL",[])?;
                }
                db.execute("UPDATE auto_settings SET notify=?", [v["on"] == true])?;
            }
            "pauseAll" | "resumeAll" => {
                let pause = op == "pauseAll";
                if !pause
                    && db.query_row("SELECT paused FROM auto_settings", [], |r| {
                        r.get::<_, bool>(0)
                    })?
                {
                    for item in rows(
                        &db,
                        "SELECT json_object('id',id) FROM auto_rules WHERE enabled=1 AND removed=0",
                        [],
                    )? {
                        let rid = n(&item["id"]);
                        let d = rule(&db, rid)?;
                        if let Err(e) = triggers::reset(&db, rid, &d["spec"], at) {
                            db.execute(
                                "UPDATE auto_rules SET enabled=0,problem=? WHERE id=?",
                                params![e.to_string(), rid],
                            )?;
                        }
                    }
                }
                db.execute("UPDATE auto_settings SET paused=?", [pause])?;
            }
            "save" => {
                let spec = normalize(&self.home, v["spec"].clone())?;
                let enabled = v["enabled"] == true;
                let rid = if id == 0 {
                    db.execute(
                        "INSERT INTO auto_rules(doc,enabled) VALUES(?,?)",
                        params![spec, enabled],
                    )?;
                    db.last_insert_rowid()
                } else {
                    let old = rule(&db, id)?;
                    ensure!(
                        old["spec"]["cwd"] == spec["cwd"],
                        "切换项目请新建规则，避免旧结果跨项目传递"
                    );
                    ensure!(db.execute("UPDATE auto_rules SET previous_memory=CASE WHEN json_extract(doc,'$.memory') IS NOT json_extract(?1,'$.memory') THEN json_extract(doc,'$.memory') ELSE previous_memory END,doc=?1,rev=rev+1,enabled=?,updated=unixepoch(),problem=NULL WHERE id=? AND rev=? AND removed=0",params![spec,enabled,id,n(&v["rev"])])?==1,"规则已更新，请刷新");
                    ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM auto_queue WHERE rule=? AND session IS NULL AND skipped=0)",[id],|r|r.get::<_,bool>(0))? || v["discardQueue"]==true,"有待运行的触发，请先处理或明确放弃旧队列");
                    db.execute(
                        "UPDATE auto_queue SET skipped=1 WHERE rule=? AND session IS NULL",
                        [id],
                    )?;
                    id
                };
                triggers::reset(&db, rid, &spec, at)?;
                answer = json!({"id":rid,"rev":rule(&db,rid)?["rev"]});
            }
            "run" | "pause" | "resume" | "remove" | "revoke" | "undoMemory" => {
                let r = rule(&db, id)?;
                ensure!(r["rev"] == v["rev"], "规则已更新，请刷新");
                match op {
                    "run" => {
                        ensure!(
                            !db.query_row("SELECT paused FROM auto_settings", [], |r| r
                                .get::<_, bool>(0))?,
                            "已全部暂停"
                        );
                        let key = format!("manual-{}", Uuid::new_v4());
                        triggers::queue(
                            &db,
                            id,
                            &key,
                            &json!({"kind":"manual","at":at}),
                            at,
                            &key,
                        )?;
                        answer["event"] = json!(key);
                    }
                    "undoMemory" => {
                        ensure!(db.execute("UPDATE auto_rules SET rev=rev+1,doc=json_set(doc,'$.memory',previous_memory),previous_memory=NULL,updated=unixepoch() WHERE id=? AND previous_memory IS NOT NULL",[id])?==1,"没有可撤销的规则记忆修改");
                    }
                    "revoke" => {
                        db.execute("UPDATE auto_rules SET rev=rev+1,doc=json_set(doc,'$.access','ask','$.dirs',json('[]'),'$.commands',json('[]')) WHERE id=?",[id])?;
                    }
                    "remove" => {
                        db.execute(
                            "UPDATE auto_rules SET removed=1,enabled=0,rev=rev+1 WHERE id=?",
                            [id],
                        )?;
                        db.execute(
                            "UPDATE auto_queue SET skipped=1 WHERE rule=? AND session IS NULL",
                            [id],
                        )?;
                    }
                    _ => {
                        if op == "resume" && r["enabled"] == 0 {
                            triggers::reset(&db, id, &r["spec"], at)?;
                        }
                        db.execute(
                            "UPDATE auto_rules SET enabled=?,rev=rev+1 WHERE id=?",
                            params![op == "resume", id],
                        )?;
                    }
                }
            }
            _ => bail!("未知自动化操作"),
        }
        db.commit()?;
        Ok(answer)
    }
}
#[cfg(test)]
mod tests;
