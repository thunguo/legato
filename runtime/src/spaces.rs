//! Each space owns its queue, configuration, workers and database. The original
//! directory stays in place so existing automation and scratch paths survive.
use crate::{
    db::{Store, rows},
    hub::{list, s},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) fn base(home: &Path) -> (&Path, &str) {
    if let Some(parent) = home.parent()
        && parent.ends_with("spaces")
        && let Some(id) = home.file_name().and_then(|x| x.to_str())
        && uuid::Uuid::parse_str(id).is_ok()
        && let Some(top) = parent.parent()
        && top.join("legato.sqlite3").is_file()
    {
        return (top, id);
    }
    (home, "default")
}
fn folder(top: &Path, id: &str) -> Result<PathBuf> {
    if id == "default" {
        return Ok(top.into());
    }
    ensure!(
        uuid::Uuid::parse_str(id)?.to_string() == id,
        "工作空间编号无效"
    );
    let dir = top.join("spaces").join(id);
    ensure!(
        !dir.is_symlink() && !dir.parent().unwrap().is_symlink(),
        "工作空间位置已改变"
    );
    Ok(dir)
}
pub(crate) fn home(db: &Connection) -> Result<PathBuf> {
    Ok(Path::new(db.path().context("无本地数据目录")?)
        .parent()
        .context("数据库位置错误")?
        .into())
}
fn read(dir: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        dir.join("legato.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}
fn all(top: &Path) -> Result<Vec<Value>> {
    rows(
        &read(top)?,
        "SELECT json_object('id',id,'name',name) FROM places ORDER BY rowid",
        [],
    )
}
pub fn selected(top: &Path) -> Result<Store> {
    let db = Store::open(top)?;
    let id: Option<String> = db
        .db
        .query_row("SELECT value FROM desk WHERE key='selected'", [], |r| {
            r.get(0)
        })
        .optional()?;
    if let Some(k) = id
        && k != "default"
    {
        let dir = folder(&db.home, &k)?;
        ensure!(dir.join("legato.sqlite3").is_file(), "工作空间不可用");
        return Store::open(&dir);
    }
    Ok(db)
}
fn prefs(db: &Connection, key: &str) -> Result<Value> {
    Ok(db
        .query_row("SELECT value FROM desk WHERE key=?", [key], |r| {
            r.get::<_, Value>(0)
        })
        .optional()?
        .unwrap_or_default())
}
pub fn roots(db: &Connection, sid: i64) -> Result<Vec<String>> {
    let mut stmt=db.prepare("SELECT cwd FROM sessions WHERE id=?1 UNION ALL SELECT cwd FROM projects WHERE session=?1 AND cwd!=(SELECT cwd FROM sessions WHERE id=?1) ORDER BY 1")?;
    let mut paths = stmt
        .query_map([sid], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !paths.is_empty() {
        let main: String =
            db.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
        paths.retain(|x| !Path::new(x).starts_with(home(db).unwrap_or_default().join("scratch")));
        paths.sort_by_key(|x| x != &main);
    }
    Ok(paths)
}
pub fn valid(path: &str) -> Result<&Path> {
    let p = Path::new(path);
    ensure!(
        p.is_absolute() && p.is_dir() && p.canonicalize()? == p,
        "目标项目不可用或位置已改变 · {path}"
    );
    Ok(p)
}
pub fn references(db: &Connection, sid: i64) -> Result<Vec<String>> {
    if crate::context::public(db, sid)? {
        return Ok(roots(db, sid)?.into_iter().skip(1).collect());
    }
    let job:Option<(i64,Value)>=db.query_row("SELECT w.owner, coalesce(json_extract(n.value,'$.references'),'[]') FROM flow_jobs j JOIN workflows w ON w.id=j.flow JOIN json_each(w.doc,'$.versions['||(j.version-1)||'].nodes') n WHERE j.session=? AND json_extract(n.value,'$.id')=j.node",[sid],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if let Some((owner, refs)) = job {
        let paths = roots(db, owner)?;
        return Ok(paths
            .into_iter()
            .filter(|p| list(&refs).iter().any(|r| r == p))
            .collect());
    }
    Ok(vec![])
}
pub fn project_items(db: &Connection, path: &str) -> Result<Vec<Value>> {
    let mut data = rows(
        db,
        "SELECT json_object('key','m:'||id,'rev',rev,'seq',0,'role',scope,'harness','Legato','body',body,'title',root,'id',id) FROM memories WHERE root=? AND scope IN ('instruction','project') AND state='active'",
        [path],
    )?;
    let p = valid(path)?;
    for name in ["AGENTS.md", "CLAUDE.md"] {
        if let Ok(Some(body)) = crate::workspace::files::read(p, name) {
            data.push(json!({"key":format!("m:ref-{path}/{name}"),"rev":crate::hub::fingerprint(&p.join(name),&Value::Null),"seq":0,"role":"instruction","harness":"Legato","title":format!("{path}/{name}"),"body":body}));
        }
    }
    Ok(data)
}
pub fn extras(db: &Connection, sid: i64, root: &str) -> Result<Vec<Value>> {
    let dir = home(db)?;
    let (top, id) = base(&dir);
    let mut out = vec![];
    for place in all(top)? {
        let other = s(&place["id"]);
        if other == id {
            continue;
        }
        let source = read(&folder(top, other)?)?;
        out.extend(rows(&source,"SELECT json_object('key','m:shared-'||?1||'-'||id,'rev',rev,'seq',0,'role','user','harness','Legato','title','个人偏好 · '||?2,'body',body) FROM memories JOIN shares ON memory=id WHERE space=?3 AND scope='user' AND state='active'",params![other,s(&place["name"]),id])?);
    }
    let projects = roots(db, sid)?;
    if projects.len() > 1 {
        for path in projects {
            out.push(json!({"key":format!("m:project-{path}"),"rev":1,"seq":0,"role":"instruction","harness":"Legato","title":"关联项目","body":format!("关联项目 {path}。当前工具目录 {root}。目录关联不代表写入授权。")}));
            let items = project_items(db, &path)?;
            out.extend(
                items
                    .into_iter()
                    .filter(|m| path != root || m["id"].is_null()),
            );
        }
    }
    Ok(out)
}
// Match the inbox grouping in ui/workbench.ts. A request waiting for a
// consultation stays visible, but is not a pending human decision.
fn decision_count(db: &Connection) -> rusqlite::Result<i64> {
    // Inactive workspaces are read-only here and can predate these tables.
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let mut extra = 0_i64;
    if version >= 13 {
        extra += db.query_row(
            "SELECT count(*) FROM interruptions WHERE resolved=0 AND suggested<>''",
            [],
            |r| r.get::<_, i64>(0),
        )?;
    }
    if version >= 17 {
        extra+=db.query_row("SELECT (SELECT count(*) FROM mandates WHERE state='pending')+(SELECT count(*) FROM missions WHERE state IN ('ask','triage','limited','blocked','paused','changed'))",[],|r|r.get::<_,i64>(0))?;
    }
    db.query_row(
        &format!("WITH requests(key) AS (
           SELECT CASE WHEN j.flow IS NOT NULL THEN 'workflow-'||j.flow||'-'||j.run
                       WHEN b.anchor IS NOT NULL THEN 'round-'||b.anchor ELSE 'ask-'||q.id END
           FROM questions q JOIN turns t ON q.turn=t.id
           LEFT JOIN members b ON b.session=t.session
           LEFT JOIN rounds g ON g.anchor=b.anchor
           LEFT JOIN flow_jobs j ON j.session=coalesce(g.parent,t.session)
           WHERE q.state='pending' AND t.state IN ('running','waiting') AND t.cancel=0
             AND NOT EXISTS (SELECT 1 FROM consultations c JOIN turns a ON a.id=c.turn
                             WHERE c.question=q.id AND a.state IN ('running','waiting','queued','blocked'))
           UNION
           SELECT 'workflow-'||w.id||'-'||json_extract(r.value,'$.id')
           FROM workflows w,json_each(w.doc,'$.runs') r,json_each(r.value,'$.steps') st
           WHERE w.active AND json_extract(r.value,'$.state') IN ('running','paused')
             AND json_extract(st.value,'$.state')='human'
             AND NOT coalesce(json_extract(st.value,'$.consult'),0)
         )
         SELECT (SELECT count(*) FROM requests)
              + (SELECT count(*) FROM memories WHERE state='pending')
              + (SELECT count(*) FROM rounds WHERE {})
              + (SELECT count(*) FROM reviews WHERE state='decision')", if version>=18 {crate::rounds::REQUIRED} else {"state IN ('choice','paused')"}),
        [],
        |r| Ok(r.get::<_,i64>(0)?+extra),
    )
}

#[test]
fn count_decisions_per_run_and_exclude_pending_consultations() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Store::open(tmp.path()).unwrap().db;
    db.execute_batch(
        "INSERT INTO sessions(id,title,cwd) VALUES(1,'parent','.'),(2,'job','.'),(3,'job','.'),(4,'ask','.');
         INSERT INTO workflows VALUES(1,1,'{\"runs\":[{\"id\":1,\"state\":\"running\",\"steps\":{}}]}',1);
         INSERT INTO flow_jobs VALUES(2,1,1,'a',1),(3,1,1,'b',1);
         INSERT INTO turns(id,session,client_key,harness,prompt,state) VALUES
          (1,2,'a','codex','a','waiting'),(2,3,'b','codex','b','waiting'),(3,4,'c','codex','c','queued');
         INSERT INTO questions(id,turn,native_key,fields,state) VALUES
          (1,1,'a','[]','pending'),(2,2,'b','[]','pending');",
    )
    .unwrap();
    assert_eq!(decision_count(&db).unwrap(), 1);
    db.execute("UPDATE questions SET state='submitted' WHERE id=1", [])
        .unwrap();
    assert_eq!(decision_count(&db).unwrap(), 1);
    db.execute("INSERT INTO consultations VALUES(4,2,3,'why')", [])
        .unwrap();
    assert_eq!(decision_count(&db).unwrap(), 0);
    db.execute("UPDATE turns SET state='done' WHERE id=3", [])
        .unwrap();
    assert_eq!(decision_count(&db).unwrap(), 1);
}

pub(crate) fn info(store: &Store, sid: i64) -> Result<Value> {
    let (top, id) = base(&store.home);
    let db = &store.db;
    let mut places = all(top)?;
    for place in &mut places {
        let dir = folder(top, s(&place["id"]))?;
        if let Ok(conn) = read(&dir) {
            let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            place["waiting"] = json!(if version >= 9 {
                decision_count(&conn)?
            } else {
                conn.query_row("SELECT (SELECT count(*) FROM questions WHERE state='pending')+(SELECT count(*) FROM memories WHERE state='pending')+(SELECT count(*) FROM rounds WHERE state IN ('choice','paused'))+(SELECT count(*) FROM workflows w,json_each(w.doc,'$.runs') r,json_each(r.value,'$.steps') st WHERE w.active AND json_extract(st.value,'$.state')='human')",[],|r|r.get::<_,i64>(0)).unwrap_or_default()
            });
            // An inactive space may still use the previous schema until selected.
            if place["id"] != id && place["waiting"] != 0 && version >= 9 {
                place["questions"] = Store {
                    db: conn,
                    home: dir,
                }
                .inbox()?;
            }
        }
    }
    let branches = rows(
        db,
        "SELECT json_object('session',session,'parent',parent,'seq',seq,'kind',kind,'point',point) FROM branches",
        [],
    )?;
    let links = rows(
        db,
        "SELECT json_object('session',session,'path',cwd) FROM projects",
        [],
    )?;
    let points = rows(
        db,
        "SELECT json_object('id',id,'title',title,'kind',kind,'at',at,'seq',seq,'skipped',skipped,'roots',json(roots),'files',(SELECT count(*) FROM recorded WHERE point=points.id)) FROM points WHERE session=? ORDER BY id DESC LIMIT 300",
        [sid],
    )?;
    let advice = rows(
        db,
        "SELECT json_object('question',question,'turn',c.turn,'ask',ask,'state',t.state,'text',coalesce((SELECT body FROM messages WHERE turn=c.turn AND role='assistant' LIMIT 1),t.error)) FROM consultations c JOIN turns t ON c.turn=t.id JOIN questions q ON q.id=question WHERE q.state='pending' ORDER BY c.turn",
        [],
    )?;
    Ok(
        json!({"id":id,"places":places,"projects":roots(db,sid)?,"links":links,"branches":branches,"points":points,"advice":advice,"prefs":prefs(db,"prefs")?}),
    )
}
fn title(v: &Value) -> Result<&str> {
    let x = s(&v["name"]).trim();
    ensure!(
        !x.is_empty() && x.chars().count() < 80 && !x.contains(char::is_control),
        "请输入有效名称"
    );
    Ok(x)
}
impl Store {
    pub fn desk(&mut self, v: &Value) -> Result<Value> {
        let sid = v["session"].as_i64().unwrap_or(0);
        let (top, id) = base(&self.home);
        let action = s(&v["action"]);
        match action {
            "info" => return info(self, sid),
            "answerSpace" => {
                let source = s(&v["source"]);
                ensure!(
                    source != id && all(top)?.iter().any(|p| p["id"] == source),
                    "审批来源已变化"
                );
                let dir = folder(top, source)?;
                ensure!(dir.join("legato.sqlite3").is_file(), "来源工作空间不可用");
                let mut original = Store::open(&dir)?;
                let q = v["id"].as_i64().context("缺少请求编号")?;
                ensure!(
                    list(&original.inbox()?)
                        .iter()
                        .any(|item| item["id"] == q && item["turn"] == v["turn"]),
                    "审批已失效"
                );
                return original.answer(q, s(&v["answer"]));
            }
            "newSession" => return self.create(title(v)?, v["path"].as_str().map(Path::new)),
            "createSpace" | "renameSpace" | "switch" => {
                let root = Connection::open(top.join("legato.sqlite3"))?;
                if action == "createSpace" {
                    let name = title(v)?;
                    ensure!(
                        !all(top)?.iter().any(|x| x["name"] == name),
                        "已有同名工作空间"
                    );
                    let new = uuid::Uuid::new_v4().to_string();
                    let dir = folder(top, &new)?;
                    Store::open(&dir)?;
                    root.execute("INSERT INTO places VALUES(?,?)", params![new, name])?;
                    return Ok(json!({"id":new}));
                }
                if action == "renameSpace" {
                    root.execute(
                        "UPDATE places SET name=? WHERE id=?",
                        params![title(v)?, id],
                    )?;
                } else {
                    let other = s(&v["id"]);
                    ensure!(all(top)?.iter().any(|x| x["id"] == other), "工作空间不存在");
                    let dir = folder(top, other)?;
                    ensure!(dir.join("legato.sqlite3").is_file(), "工作空间文件缺失");
                    let next = Store::open(&dir)?;
                    root.execute("INSERT OR REPLACE INTO desk VALUES('selected',?)", [other])?;
                    *self = next;
                }
            }
            "saveUI" | "prefs" => {
                let data = &v["value"];
                ensure!(
                    data.is_object() && data.to_string().len() <= 16 * 1024 * 1024,
                    "本地草稿超过限制"
                );
                if action == "saveUI" {
                    crate::media::save_drafts(&mut self.db, data)?;
                } else {
                    self.db.execute(
                        "INSERT OR REPLACE INTO desk VALUES(?,?)",
                        params![action, data],
                    )?;
                }
            }
            "loadUI" => {
                // A failed housekeeping pass must never be mistaken for a
                // missing draft. Leave the old rows intact and retry on open.
                if crate::media::collect_legacy(&mut self.db).is_err() {
                    eprintln!("下次打开工作空间时将重试清理未引用的图片");
                }
                return prefs(&self.db, "saveUI");
            }
            "share" => {
                let m = v["memory"].as_i64().context("请选择记忆")?;
                let targets = all(top)?;
                let tx = self.db.transaction()?;
                ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM memories WHERE id=? AND rev=? AND scope='user' AND state='active')",params![m,v["rev"]],|r|r.get::<_,bool>(0))?,"请选择已确认的个人记忆并核对版本");
                tx.execute("DELETE FROM shares WHERE memory=?", [m])?;
                for target in list(&v["spaces"]) {
                    ensure!(
                        target != id && targets.iter().any(|p| p["id"] == *target),
                        "请选择其他工作空间"
                    );
                    tx.execute("INSERT INTO shares VALUES(?,?)", params![m, s(target)])?;
                }
                tx.execute("UPDATE memories SET rev=rev+1 WHERE id=?", [m])?;
                tx.commit()?;
            }
            "link" | "unlink" | "primary" => {
                let path = s(&v["path"]);
                let tx = self.db.transaction()?;
                let main: String =
                    tx.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
                ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM turns WHERE session=?1 AND state IN ('queued','blocked','waiting','running') UNION ALL SELECT 1 FROM workflows WHERE owner=?1 AND active=1 UNION ALL SELECT 1 FROM rounds WHERE parent=?1 AND state IN ('queued','running','paused','choice'))",[sid],|r|r.get::<_,bool>(0))?,"等待当前任务结束后再调整项目");
                if action == "unlink" {
                    ensure!(path != main, "请先切换主要项目");
                    tx.execute(
                        "DELETE FROM projects WHERE session=? AND cwd=?",
                        params![sid, path],
                    )?;
                } else {
                    let p = valid(path)?;
                    ensure!(
                        !top.starts_with(p)
                            && (!p.starts_with(top) || p.starts_with(self.home.join("branches"))),
                        "请选择项目目录"
                    );
                    if action == "link" {
                        tx.execute(
                            "INSERT OR IGNORE INTO projects VALUES(?,?)",
                            params![sid, path],
                        )?;
                    }
                    if action == "primary"
                        || Path::new(&main).starts_with(self.home.join("scratch"))
                    {
                        ensure!(
                            roots(&tx, sid)?.iter().any(|x| x == path),
                            "目标项目尚未关联"
                        );
                        if !Path::new(&main).starts_with(self.home.join("scratch")) {
                            tx.execute(
                                "INSERT OR IGNORE INTO projects VALUES(?,?)",
                                params![sid, main],
                            )?;
                        }
                        tx.execute("UPDATE sessions SET cwd=? WHERE id=?", params![path, sid])?;
                        tx.execute(
                            "DELETE FROM projects WHERE session=? AND cwd=?",
                            params![sid, path],
                        )?;
                    }
                }
                tx.execute("DELETE FROM bindings WHERE session=?", [sid])?;
                tx.commit()?;
            }
            "search" => {
                let q = s(&v["query"]).trim();
                if q.is_empty() {
                    return Ok(json!([]));
                }
                return Ok(json!(rows(
                    &self.db,
                    "SELECT json_object('session',s.id,'title',s.title,'turn',(SELECT t.id FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=s.id AND instr(lower(body),lower(?1))>0 ORDER BY seq DESC LIMIT 1),'matches',json((SELECT json_group_array(turn) FROM (SELECT DISTINCT t.id AS turn FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=s.id AND instr(lower(body),lower(?1))>0 ORDER BY t.id DESC))),'text',coalesce((SELECT substr(body,max(1,instr(lower(body),lower(?1))-30),120) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=s.id AND instr(lower(body),lower(?1))>0 ORDER BY seq DESC LIMIT 1),s.cwd)) FROM sessions s WHERE (instr(lower(title),lower(?1)) OR instr(lower(cwd),lower(?1)) OR EXISTS(SELECT 1 FROM messages m JOIN turns t ON m.turn=t.id WHERE t.session=s.id AND instr(lower(body),lower(?1)))) AND id NOT IN (SELECT session FROM members UNION SELECT session FROM flow_jobs UNION SELECT session FROM memory_jobs UNION SELECT session FROM auto_drafts UNION SELECT session FROM classifiers UNION SELECT session FROM consultations) ORDER BY s.id DESC LIMIT 60",
                    [q]
                )?));
            }
            "consult" => {
                let q = v["question"].as_i64().context("请求已失效")?;
                let h = s(&v["harness"]);
                crate::hub::ready(&self.db, h)?;
                let ask = s(&v["text"]).trim();
                ensure!(!ask.is_empty(), "请输入追问内容");
                let dir = self
                    .home
                    .join("scratch")
                    .join(uuid::Uuid::new_v4().to_string());
                crate::db::private_dir(&dir)?;
                let tx = self.db.transaction()?;
                let prompt:String=tx.query_row("SELECT '审批仍在等待。只分析，不调用工具，不代表用户作决定。原任务：'||t.prompt||' 原申请：'||q.fields FROM questions q JOIN turns t ON t.id=q.turn WHERE q.id=? AND q.state='pending' AND coalesce(json_extract(q.fields,'$[0].interaction'),'input') NOT IN ('confirmation','form')",[q],|r|r.get(0)).context("请求已失效")?;
                tx.execute(
                    "INSERT INTO sessions(title,cwd) VALUES('审批追问',?)",
                    [dir.to_str()],
                )?;
                let session = tx.last_insert_rowid();
                let t = crate::rounds::enqueue(
                    &tx,
                    session,
                    &json!({"harness":h}),
                    &format!("{prompt}\n追问：{ask}"),
                )?;
                tx.execute("UPDATE run_options SET settings=json_set(settings,'$.classify',json('true')) WHERE turn=?",[t])?;
                tx.execute(
                    "INSERT INTO consultations VALUES(?,?,?,?)",
                    params![session, q, t, ask],
                )?;
                tx.commit()?;
            }
            "branch" | "checkpoint" | "preview" | "restore" => {
                return crate::timeline::action(self, v);
            }

            _ => bail!("未知工作空间操作"),
        }
        Ok(json!({"ok":true}))
    }
}
pub fn current(store: &Store) -> &str {
    base(&store.home).1
}
