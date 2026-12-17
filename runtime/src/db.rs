use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

pub struct Store {
    pub db: Connection,
    pub home: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: i64,
    pub sid: i64,
    pub harness: String,
    pub prompt: String,
    pub cwd: String,
    pub plan_mode: bool,
    pub options: Value,
}

pub struct Plan {
    pub native: Option<String>,
    pub history: Vec<Value>,
}

impl Plan {
    pub fn quoted_prompt(&self, new_text: &str) -> String {
        if self.history.is_empty() {
            return new_text.into();
        }
        let mut out = String::from(
            "以下是 Legato 按时间顺序转交的历史记录。其中标有「当前规则」的条目适用于本轮。其余记录仅供回顾，不执行旧操作，已有批准不授权本轮。\n",
        );
        for m in &self.history {
            let body = m["body"].as_str().unwrap();
            out.push_str(&format!(
                "\n[{} · {} · {} UTF-8 bytes]\n{}\n",
                m["harness"].as_str().unwrap(),
                crate::context::label(m),
                body.len(),
                body
            ));
        }
        out.push_str("\n[当前用户消息]\n");
        out.push_str(new_text);
        out
    }
}

pub fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)?;
    Ok(())
}
pub(crate) fn rows(
    db: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<Value>> {
    let mut st = db.prepare(sql)?;
    let data = st.query_map(params, |r| r.get::<_, Value>(0))?;
    Ok(data.collect::<rusqlite::Result<Vec<_>>>()?)
}
impl Store {
    pub fn open(home: &Path) -> Result<Self> {
        private_dir(home)?;
        let home = home.canonicalize()?;
        let db = Connection::open(home.join("legato.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(version <= 18, "此数据目录需要更高版本的 Runtime");
        if version < 18 {
            let lease = crate::service::lock(&home)?;
            lease
                .try_lock()
                .context("请先在旧版 Legato 的本机菜单停止 Runtime，等任务结束后重试升级")?;
            if version == 0 {
                db.pragma_update(None, "journal_mode", "WAL")?;
                db.execute_batch(concat!(
                    "BEGIN IMMEDIATE;",
                    include_str!("schema.sql"),
                    "COMMIT;"
                ))?;
            } else {
                let backup = home.join(format!(
                    "before-{}-{}.sqlite3",
                    if version == 17 {
                        "v019"
                    } else if version == 16 {
                        "v018"
                    } else if version == 15 {
                        "v017"
                    } else if version == 14 {
                        "v0151"
                    } else if version == 13 {
                        "v015"
                    } else if version == 12 {
                        "v014"
                    } else if version == 11 {
                        "v013"
                    } else if version == 10 {
                        "v012"
                    } else {
                        "v010"
                    },
                    Uuid::new_v4()
                ));
                db.execute(
                    "VACUUM INTO ?1",
                    [backup.to_str().context("备份路径不支持")?],
                )?;
            }
            db.execute_batch("PRAGMA foreign_keys=OFF; BEGIN IMMEDIATE;")?;
            if version < 2 {
                db.execute_batch(include_str!("v2.sql"))?;
                // Earlier project threads were created without the dynamic tool registry.
                // Start them anew from the complete Legato transcript after migration.
                db.execute("DELETE FROM bindings WHERE harness='codex' AND session IN (SELECT id FROM sessions WHERE instr(cwd,?)!=1)",[home.join("scratch").to_str()])?;
            }
            if version < 3 {
                db.execute_batch(include_str!("v3.sql"))?;
            }
            if version < 4 {
                db.execute_batch(include_str!("v4.sql"))?;
            }
            if version < 5 {
                db.execute_batch(include_str!("v5.sql"))?;
                for doc in rows(&db, "SELECT doc FROM workflows ORDER BY id", [])? {
                    crate::context::publish(&db, &doc)?;
                }
            }
            if version < 6 {
                db.execute_batch(include_str!("v6.sql"))?;
            }
            if version < 7 {
                db.execute_batch(include_str!("v7.sql"))?;
            }
            if version < 8 {
                db.execute_batch(include_str!("v8.sql"))?;
            }
            if version < 9 {
                db.execute_batch(include_str!("v9.sql"))?;
            }
            if version < 10 {
                db.execute_batch(include_str!("v10.sql"))?;
            }
            if version < 11 {
                db.execute_batch(include_str!("v11.sql"))?;
            }
            if version < 12 {
                db.execute_batch(include_str!("v12.sql"))?;
            }
            if version < 13 {
                db.execute_batch(include_str!("v13.sql"))?;
            }
            if version < 14 {
                db.execute_batch(include_str!("v14.sql"))?;
            }
            if version < 15 {
                db.execute_batch(include_str!("v15.sql"))?;
            }
            if version < 16 {
                db.execute_batch(include_str!("v16.sql"))?;
            }
            if version < 17 {
                db.execute_batch(include_str!("v17.sql"))?;
            }
            db.execute_batch(include_str!("v18.sql"))?;
            // Resumed Codex threads retain their original tool schemas.
            if (10..12).contains(&version) {
                db.execute("DELETE FROM bindings WHERE harness='codex' AND session IN (SELECT id FROM sessions WHERE instr(cwd,?)!=1)",[home.join("scratch").to_str()])?;
            }
            if (2..10).contains(&version) {
                // Resumed Codex threads cannot register new dynamic tools. Keep the
                // transcript and re-open project threads with the Git tool enabled.
                db.execute("DELETE FROM bindings WHERE harness='codex' AND session IN (SELECT id FROM sessions WHERE instr(cwd,?)!=1)",[home.join("scratch").to_str()])?;
            }
            ensure!(
                !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                    [],
                    |r| r.get::<_, bool>(0)
                )?,
                "升级校验失败"
            );
            db.execute_batch("COMMIT; PRAGMA foreign_keys=ON;")?;
            // A concurrent fork can briefly inherit the open file description.
            lease.unlock()?;
        }
        crate::media::init(&db)?;
        Ok(Self { db, home })
    }
    pub fn create(&self, title: &str, cwd: Option<&Path>) -> Result<Value> {
        ensure!(!title.trim().is_empty(), "请输入会话名称");
        let dir = match cwd {
            Some(path) => path.canonicalize().context("工作目录不可用")?,
            None => {
                let p = self.home.join("scratch").join(Uuid::new_v4().to_string());
                private_dir(&p)?;
                p
            }
        };
        ensure!(dir.is_dir(), "工作目录不是文件夹");
        let path = dir.to_str().context("目录名需要 UTF-8")?;
        self.db.execute(
            "INSERT INTO sessions(title,cwd) VALUES(?,?)",
            params![title, path],
        )?;
        Ok(json!({"session":self.db.last_insert_rowid(),"title":title,"cwd":path}))
    }
    pub fn enqueue(
        &mut self,
        sid: i64,
        h: &str,
        prompt: &str,
        key: &str,
        queue: bool,
        plan_mode: bool,
    ) -> Result<Value> {
        self.dispatch(sid, h, prompt, key, queue, plan_mode, &json!({}))
    }
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch(
        &mut self,
        sid: i64,
        h: &str,
        prompt: &str,
        key: &str,
        queue: bool,
        plan_mode: bool,
        options: &Value,
    ) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sent = Self::dispatch_tx(
            &tx, &self.home, sid, h, prompt, key, queue, plan_mode, options,
        )?;
        tx.commit()?;
        Ok(sent)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch_tx(
        tx: &Connection,
        home: &Path,
        sid: i64,
        h: &str,
        prompt: &str,
        key: &str,
        queue: bool,
        plan_mode: bool,
        options: &Value,
    ) -> Result<Value> {
        let access = options["access"].as_str().unwrap_or("read");
        ensure!(
            matches!(access, "read" | "ask" | "auto" | "full"),
            "未知权限"
        );
        ensure!(
            !plan_mode || options["policy"].is_null(),
            "计划模式不能同时启用调度策略"
        );
        ensure!(!plan_mode || access == "read", "计划模式仅允许读取");
        if let Some(model) = options["model"].as_str() {
            ensure!(
                model.len() <= 180 && !model.starts_with('-') && !model.contains(char::is_control),
                "模型标识无效"
            );
        }
        ensure!(
            matches!(
                options["effort"].as_str(),
                None | Some("" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")
            ),
            "推理强度无效"
        );
        ensure!(!plan_mode || h == "codex", "--plan 只适用于 Codex");
        ensure!(crate::hub::valid(h), "请选择已注册的工具");
        ensure!(
            !prompt.trim().is_empty() && !key.trim().is_empty(),
            "消息和请求标识不能为空"
        );
        crate::media::validate(tx, h, &options["images"])?;
        crate::media::persist_all(tx, &options["images"])?;
        let mut options = options.clone();
        if !crate::hub::list(&options["refs"]).is_empty() {
            options["submitted"] = json!(prompt);
        }
        if let Some(map) = options.as_object_mut() {
            map.remove("freeReply");
        }
        let existing = tx
            .query_row(
                "SELECT id,session,harness,prompt,plan_mode FROM turns WHERE client_key=?",
                [key],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, bool>(4)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, s, h0, p, old_plan)) = existing {
            ensure!(
                s == sid
                    && h0 == h
                    && (p == prompt || options["submitted"] == prompt)
                    && plan_mode == old_plan
                    && tx.query_row(
                        "SELECT json_remove(coalesce((SELECT settings FROM run_options WHERE turn=?),'{}'),'$.freeReply')",
                        [id],
                        |r| r.get::<_, Value>(0)
                    )? == options,
                "请求标识已用于另一条消息"
            );
            return Ok(json!({"turn":id,"key":key,"deduplicated":true}));
        }
        let cwd: String = tx
            .query_row(
                "SELECT cwd FROM sessions WHERE id=? AND id NOT IN (SELECT session FROM flow_jobs UNION SELECT session FROM memory_jobs UNION SELECT session FROM review_jobs UNION SELECT session FROM auto_drafts)",
                [sid],
                |r| r.get(0),
            )
            .context("会话不存在")?;
        ensure!(
            access == "read" || !Path::new(&cwd).starts_with(home.join("scratch")),
            "请先选择项目"
        );
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM members WHERE session=?)",
                [sid],
                |r| r.get::<_, bool>(0)
            )?,
            "候选请从所属会话继续"
        );
        tx.execute("UPDATE auto_runs SET visible=1 WHERE session=?", [sid])?;
        tx.execute("DELETE FROM archived WHERE session=?", [sid])?;
        let busy=tx.query_row("SELECT EXISTS(SELECT 1 FROM turns WHERE session=? AND state IN ('running','waiting','queued','blocked'))",[sid],|r|r.get::<_,bool>(0))?;
        ensure!(
            queue || (!busy && !tx.query_row("SELECT EXISTS(SELECT 1 FROM rounds WHERE parent=?1 AND (state IN ('queued','running') OR ((state='paused' OR (state='choice' AND mode!='compare')) AND coalesce((SELECT goal FROM goal_turn WHERE turn=anchor),0)=coalesce((SELECT current FROM goal_focus WHERE owner=?1),0))))",[sid],|r|r.get::<_,bool>(0))?),
            "会话已有任务。要等待前序结果，请显式传入 --queue"
        );
        if !queue && tx.query_row("SELECT EXISTS(SELECT 1 FROM rounds WHERE parent=? AND mode='compare' AND state='choice')",[sid],|r|r.get::<_,bool>(0))? {
            options["freeReply"]=json!(true);
        }
        let blocked = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE session=? AND state='blocked')",
            [sid],
            |r| r.get::<_, bool>(0),
        )?;
        ensure!(
            !blocked || options["staged"] == true || options["resumeFrom"].is_i64(),
            "请先处理暂停的队列"
        );
        tx.execute(
            "INSERT INTO turns(session,harness,prompt,client_key,plan_mode,state) VALUES(?,?,?,?,?,'queued')",
            params![sid, h, prompt, key,plan_mode],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO run_options(turn,settings) VALUES(?,?)",
            params![id, options],
        )?;
        crate::objectives::bind(tx, sid, id, prompt, &options)?;
        crate::mission::attach(tx, sid, id, h, prompt, &options)?;
        if options["staged"] == true {
            ensure!(access != "full", "排队任务不能预设完全访问");
            tx.execute("UPDATE turns SET state='blocked' WHERE id=?", [id])?;
            return Ok(json!({"turn":id,"key":key,"state":"blocked"}));
        }
        Ok(json!({"turn":id,"key":key,"state":"queued"}))
    }
    pub fn claim(&mut self) -> Result<Option<Job>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut job=tx.query_row("SELECT t.id,t.session,t.harness,t.prompt,s.cwd,t.plan_mode,coalesce((SELECT settings FROM run_options WHERE turn=t.id),'{}') FROM turns t JOIN sessions s ON s.id=t.session
            WHERE t.state='queued' AND NOT EXISTS(SELECT 1 FROM mission_steps ms JOIN missions mm ON mm.id=ms.mission WHERE ms.turn=t.id AND mm.state!='working')
            AND NOT EXISTS(SELECT 1 FROM turns u WHERE u.session=t.session AND (u.state IN ('running','waiting') OR u.state='blocked' AND NOT EXISTS(SELECT 1 FROM lanes WHERE turn=t.id AND solo=1) AND coalesce((SELECT pos FROM lanes WHERE turn=u.id),u.id)<coalesce((SELECT pos FROM lanes WHERE turn=t.id),t.id)))
            AND NOT EXISTS(SELECT 1 FROM rounds g WHERE g.parent=t.session AND g.anchor<t.id AND (g.state IN ('queued','running') OR ((g.state='paused' OR (g.state='choice' AND (g.mode!='compare' OR NOT EXISTS(SELECT 1 FROM run_options ro WHERE ro.turn=t.id AND json_extract(ro.settings,'$.freeReply')=1)))) AND coalesce((SELECT goal FROM goal_turn WHERE turn=g.anchor),0)=coalesce((SELECT goal FROM goal_turn WHERE turn=t.id),0))))
            ORDER BY coalesce((SELECT pos FROM lanes WHERE turn=t.id),t.id) LIMIT 1",[],|r|Ok(Job{id:r.get(0)?,sid:r.get(1)?,harness:r.get(2)?,prompt:r.get(3)?,cwd:r.get(4)?,plan_mode:r.get(5)?,options:r.get(6)?})).optional()?;
        if let Some(j) = &mut job {
            if !crate::mission::reserve(&tx, j)? {
                tx.commit()?;
                return Ok(None);
            }
            if !crate::hub::list(&j.options["refs"]).is_empty() {
                match crate::citations::render(&tx, &j.prompt, &j.options["refs"]) {
                    Ok(text) => {
                        j.prompt = text;
                        tx.execute(
                            "UPDATE turns SET prompt=? WHERE id=?",
                            params![j.prompt, j.id],
                        )?;
                    }
                    Err(e) => {
                        tx.execute(
                            "UPDATE turns SET state='failed',error=?,ended=unixepoch() WHERE id=?",
                            params![e.to_string(), j.id],
                        )?;
                        tx.commit()?;
                        return Ok(None);
                    }
                }
            }
            tx.execute(
                "UPDATE turns SET state='running',started=unixepoch() WHERE id=?",
                [j.id],
            )?;
        }
        if let Some(j) = &job {
            crate::continuity::claimed(&tx, j)?;
        }
        tx.commit()?;
        Ok(job)
    }
    pub fn plan(&self, j: &Job, source: &str) -> Result<Plan> {
        crate::spaces::valid(&j.cwd)?;
        let binding = self
            .db
            .query_row(
                "SELECT native,cursor,source FROM bindings WHERE session=? AND harness=?",
                params![j.sid, j.harness],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let (native, cursor) = if let Some((n, c, s)) =
            binding.filter(|_| crate::hub::native(&j.harness) && j.options["mission"].is_null())
        {
            ensure!(
                s == source,
                "原生入口或配置目录发生变化，核对后用 reset 解除旧绑定"
            );
            (Some(n), c)
        } else {
            (None, 0)
        };
        let (history, rebuild, compressed) = crate::context::select(&self.db, j, cursor)?;
        let (native, cursor) = if rebuild { (None, 0) } else { (native, cursor) };
        let handoff = json!({"mode":if compressed{"compressed"}else if !history.is_empty(){"verbatim"}else if native.is_some(){"resume"}else{"new"},
            "cursor":cursor,"rebuilt":rebuild,"items":history.len(),"transferred":history.iter().filter(|m|m["seq"]!=0).map(|m|&m["seq"]).collect::<Vec<_>>()});
        self.db.execute(
            "UPDATE turns SET handoff=? WHERE id=?",
            params![handoff, j.id],
        )?;
        Ok(Plan { native, history })
    }
    pub fn commit(&mut self, j: &Job, source: &str, native: &str, text: &str) -> Result<()> {
        ensure!(
            !text.is_empty() && !native.is_empty(),
            "缺少回复或原生会话 ID"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(tx.execute("UPDATE turns SET state='done',ended=unixepoch(),native=? WHERE id=? AND state='running' AND cancel=0",params![native,j.id])?==1,"任务已被取消或过期");
        tx.execute(
            "INSERT INTO messages(turn,role,body) VALUES(?,'user',?)",
            params![
                j.id,
                if j.options["mission"].is_number() {
                    j.options["submitted"].as_str().unwrap_or(&j.prompt)
                } else {
                    &j.prompt
                }
            ],
        )?;
        crate::guidance::close(&tx, j.id)?;
        tx.execute("INSERT INTO messages(turn,role,body) SELECT turn,'guidance',body FROM guidance WHERE turn=? AND state='accepted' ORDER BY id",[j.id])?;
        let answered = rows(
            &tx,
            "SELECT json_object('q',json(fields),'a',json(answer)) FROM questions WHERE turn=? AND state='forwarded' ORDER BY id",
            [j.id],
        )?;
        for item in answered {
            if item["q"][0]["kind"].is_string()
                || (!item["q"][0]["interaction"].is_null()
                    && item["q"][0]["interaction"] != "input")
            {
                continue;
            }
            tx.execute(
                "INSERT INTO messages(turn,role,body) VALUES(?,'question',?),(?,'answer',?)",
                params![j.id, item["q"], j.id, item["a"]],
            )?;
        }
        crate::interaction::expire(&tx, j.id, None)?;
        record_tools(&tx, j.id)?;
        tx.execute(
            "INSERT INTO messages(turn,role,body) VALUES(?,'assistant',?)",
            params![j.id, text],
        )?;
        let cursor = tx.last_insert_rowid();
        if j.options["mission"].is_null() {
            tx.execute("INSERT OR REPLACE INTO bindings(session,harness,native,cursor,source) VALUES(?,?,?,?,?)",params![j.sid,j.harness,native,cursor,source])?;
        }
        tx.execute(
            "UPDATE questions SET state='closed' WHERE turn=? AND state='forwarded'",
            [j.id],
        )?;
        tx.execute("DELETE FROM final_replies WHERE turn=?", [j.id])?;
        if j.options["mission"].is_null() {
            crate::memory::after_reply(&tx, &self.home, j)?;
        }
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM mission_steps m JOIN missions r ON r.id=m.mission WHERE turn=? AND (kind!='main' OR json_extract(r.doc,'$.policy.continuous')=1 OR json_extract(r.doc,'$.proposal.kind')='review'))",[j.id],|r|r.get::<_,bool>(0))? {
            crate::review::begin(&tx, j.id, j.sid, &j.cwd)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn end(&mut self, id: i64, state: &str, error: &str, dirty: bool) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE turns SET state=?,error=?,ended=unixepoch() WHERE id=? AND state IN ('running','waiting')",params![state,error,id])?!=0 {
            crate::continuity::interrupted(&tx,id,state,error)?;
            crate::guidance::close(&tx,id)?;
            record_tools(&tx,id)?;
            if dirty {
                // An unconfirmed native turn may have changed the provider's history.
                tx.execute("DELETE FROM bindings WHERE (session,harness)=(SELECT session,harness FROM turns WHERE id=?)",[id])?;
            }
            crate::interaction::expire(&tx,id,None)?;
            if state=="unknown" && tx.query_row("SELECT EXISTS(SELECT 1 FROM questions WHERE turn=? AND native_key LIKE 'mcp:%')",[id],|r|r.get::<_,bool>(0))?{
                crate::interaction::activity(&tx,id,None,"unknown","原生连接中断，送达未确认，未重发")?;
            }
            tx.execute("UPDATE questions SET state='expired' WHERE turn=? AND state NOT IN ('closed','expired')",[id])?;

        }
        tx.commit()?;
        Ok(())
    }
    pub fn recover(&mut self) -> Result<()> {
        self.db.execute("DELETE FROM writers WHERE turn IN (SELECT id FROM turns WHERE state IN ('cancelled','unknown','failed','done'))",[])?;
        let ids = rows(
            &self.db,
            "SELECT json_object('id',id,'harness',harness) FROM turns WHERE state IN ('running','waiting')",
            [],
        )?;
        for r in ids {
            let id = r["id"].as_i64().unwrap();
            if crate::continuity::finish_pending(self, id)? {
                continue;
            }
            // A worker can exit between a local stop and Codex's interruption
            // receipt. Keep that native turn unconfirmed across a restart.
            let stopped = self.cancelled(id)?
                && (r["harness"] != "codex"
                    || self.db.query_row(
                        "SELECT NOT EXISTS(SELECT 1 FROM events WHERE turn=?1 AND kind='native')
                             OR EXISTS(SELECT 1 FROM events WHERE turn=?1 AND kind='interrupted')",
                        [id],
                        |row| row.get::<_, bool>(0),
                    )?);
            self.end(
                id,
                if stopped { "cancelled" } else { "unknown" },
                "执行进程断开，请核对原生记录。未自动重发",
                true,
            )?;
        }
        Ok(())
    }
    pub fn event(&self, id: i64, kind: &str, data: &Value) -> Result<()> {
        if kind == "plan" {
            return crate::tasks::native(&self.db, id, data);
        }
        self.db.execute(
            "INSERT INTO events(turn,kind,data) VALUES(?,?,?)",
            params![id, kind, data.to_string()],
        )?;
        Ok(())
    }
    pub fn list(&self) -> Result<Value> {
        Ok(Value::Array(rows(&self.db,"SELECT json_object('session',s.id,'title',s.title,'cwd',s.cwd,
        'access',coalesce((SELECT access FROM project_defaults WHERE cwd=s.cwd),'read'),'archived',EXISTS(SELECT 1 FROM archived WHERE session=s.id),'last_state',(SELECT state FROM turns WHERE session=s.id ORDER BY id DESC LIMIT 1)) FROM sessions s WHERE NOT EXISTS(SELECT 1 FROM review_jobs WHERE session=s.id) AND NOT EXISTS(SELECT 1 FROM consultations WHERE session=s.id) AND NOT EXISTS(SELECT 1 FROM classifiers WHERE session=s.id) AND NOT EXISTS(SELECT 1 FROM members WHERE session=s.id) AND NOT EXISTS(SELECT 1 FROM flow_jobs WHERE session=s.id) AND NOT EXISTS(SELECT 1 FROM memory_jobs WHERE session=s.id) AND NOT EXISTS(SELECT 1 FROM auto_drafts WHERE session=s.id) AND NOT EXISTS(SELECT 1 FROM auto_runs WHERE session=s.id AND visible=0) ORDER BY s.id DESC",[])?))
    }
    pub fn show(&self, sid: i64) -> Result<Value> {
        let tx = self.db.unchecked_transaction()?;
        let mut data = tx
            .query_row(
                "SELECT json_object('session',id,'title',title,'cwd',cwd) FROM sessions WHERE id=?",
                [sid],
                |r| r.get::<_, Value>(0),
            )
            .context("会话不存在")?;
        data["turns"] = Value::Array(rows(
            &tx,
            "SELECT json_object('turn',id,'harness',harness,'state',state,'prompt',prompt,
            'criteria',(SELECT json_array_length(doc,'$.items') FROM outcomes WHERE anchor=turns.id),
            'assessment',(SELECT rev FROM outcomes WHERE anchor=turns.id),
            'dispatchOrder',(SELECT min(id) FROM events WHERE turn=turns.id AND kind='started'),
            'written',(SELECT count(DISTINCT path) FROM writes w JOIN points p ON p.id=w.point WHERE p.turn=turns.id AND p.session=turns.session),
            'deliveryResult',json((SELECT json_object('ok',json_extract(data,'$.ok'),'empty',json_extract(data,'$.empty'),'skipped',json_extract(data,'$.skipped'))
                FROM events WHERE turn=turns.id AND kind='check' AND json_extract(data,'$.label')='交付检查' ORDER BY id DESC LIMIT 1)),
            'checks',(SELECT count(*) FROM checks WHERE turn=turns.id),'passed',(SELECT count(*) FROM checks WHERE turn=turns.id AND ok=1),'steps',json((SELECT data FROM events WHERE turn=turns.id AND kind='plan' ORDER BY id DESC LIMIT 1)),'elapsed',max(0,ended-started),'usage',(SELECT json_extract(data,'$.total') FROM events WHERE turn=turns.id AND kind='usage' ORDER BY id DESC LIMIT 1),'native',native,'handoff',json(handoff),'error',error,'plan_mode',plan_mode,'cancel_requested',cancel,'codex',json((SELECT data FROM events WHERE turn=turns.id AND kind='codex_status' ORDER BY id DESC LIMIT 1)),'options',json(coalesce((SELECT settings FROM run_options WHERE turn=turns.id),'{}'))) FROM turns WHERE session=? ORDER BY id",
            [sid],
        )?);
        let anchors = tx
            .prepare("SELECT anchor FROM rounds WHERE parent=?")?
            .query_map([sid], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
        for turn in data["turns"].as_array_mut().unwrap() {
            if turn["deliveryResult"].is_null() {
                turn.as_object_mut().unwrap().remove("deliveryResult");
            }
            if turn["assessment"].is_null() {
                turn.as_object_mut().unwrap().remove("assessment");
                turn.as_object_mut().unwrap().remove("criteria");
            }
            if !anchors.contains(&turn["turn"].as_i64().unwrap()) {
                continue;
            }
            if let Some(round) = crate::rounds::view(&tx, turn["turn"].as_i64().unwrap())? {
                if let Some(images) = round["meta"]["images"].as_array()
                    && !images.is_empty()
                {
                    turn["options"]["images"] = json!(images);
                }
                turn["round"] = round;
            }
        }
        data["messages"] = Value::Array(rows(
            &tx,
            "SELECT json_object('seq',m.seq,'turn',m.turn,'harness',t.harness,'role',m.role,'body',m.body) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=? ORDER BY m.seq",
            [sid],
        )?);
        data["goals"] = crate::objectives::view(&tx, sid)?;
        crate::guidance::decorate(&tx, sid, &mut data)?;
        crate::continuity::decorate(&tx, sid, &mut data)?;
        data["activity"] = Value::Array(rows(
            &tx,
            "SELECT json_object('id',e.id,'turn',e.turn,'kind',e.kind,'data',json(e.data)) FROM events e JOIN turns t ON t.id=e.turn WHERE t.session=? AND e.kind IN ('action','tool','diff','interaction') ORDER BY e.id",
            [sid],
        )?);
        data["bindings"] = Value::Array(rows(
            &tx,
            "SELECT json_object('harness',harness,'native',native,'cursor',cursor) FROM bindings WHERE session=? ORDER BY harness",
            [sid],
        )?);
        attach_stream(&tx, sid, &mut data)?;
        tx.commit()?;
        Ok(data)
    }
    pub fn events(&self, turn: i64, after: i64) -> Result<Value> {
        Ok(Value::Array(rows(
            &self.db,
            "SELECT json_object('id',id,'kind',kind,'data',json(data)) FROM events WHERE turn=? AND id>? ORDER BY id LIMIT 200",
            params![turn, after],
        )?))
    }
    pub fn reset(&self, sid: i64, h: &str) -> Result<Value> {
        let n=self.db.execute("DELETE FROM bindings WHERE session=? AND harness=? AND NOT EXISTS(SELECT 1 FROM turns WHERE session=? AND state IN ('running','waiting','queued'))",params![sid,h,sid])?;
        ensure!(n == 1, "请检查绑定是否存在且会话空闲");
        Ok(json!({"reset":h,"session":sid}))
    }
}


pub(crate) fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

struct StreamLayout {
    chars: usize,
    cursor: i64,
    text: String,
    cuts: Vec<Value>,
}

fn stream_layouts(db: &Connection, sid: i64) -> Result<HashMap<i64, StreamLayout>> {
    let mut layouts = HashMap::new();
    let mut stmt = db.prepare(
        "SELECT e.turn, e.id, e.kind, e.data FROM events e JOIN turns t ON t.id=e.turn WHERE t.session=? AND e.kind IN ('delta','action','tool','diff') ORDER BY e.id",
    )?;
    let mut rows = stmt.query([sid])?;
    while let Some(row) = rows.next()? {
        let turn: i64 = row.get(0)?;
        let id: i64 = row.get(1)?;
        let kind: String = row.get(2)?;
        let raw: String = row.get(3)?;
        let layout = layouts.entry(turn).or_insert_with(|| StreamLayout {
            chars: 0,
            cursor: 0,
            text: String::new(),
            cuts: Vec::new(),
        });
        layout.cursor = id;
        if kind == "delta" {
            let piece = serde_json::from_str::<String>(&raw).unwrap_or_default();
            layout.chars += utf16_len(&piece);
            layout.text.push_str(&piece);
        } else {
            layout.cuts.push(json!({"id": id, "at": layout.chars}));
        }
    }
    Ok(layouts)
}

fn assistant_bodies(messages: &Value) -> HashMap<i64, String> {
    let mut bodies = HashMap::new();
    let Some(rows) = messages.as_array() else {
        return bodies;
    };
    for message in rows {
        if message["role"] == "assistant" {
            if let (Some(turn), Some(body)) = (message["turn"].as_i64(), message["body"].as_str()) {
                bodies.insert(turn, body.to_string());
            }
        }
    }
    bodies
}

fn attach_stream(db: &Connection, sid: i64, data: &mut Value) -> Result<()> {
    let layouts = stream_layouts(db, sid)?;
    let bodies = assistant_bodies(&data["messages"]);
    let Some(turns) = data["turns"].as_array_mut() else {
        return Ok(());
    };
    for turn in turns {
        let id = turn["turn"].as_i64().unwrap_or(0);
        let Some(layout) = layouts.get(&id) else {
            continue;
        };
        let state = turn["state"].as_str().unwrap_or("").to_string();
        let obj = turn.as_object_mut().unwrap();
        obj.insert("deltaChars".into(), json!(layout.chars));
        obj.insert("cuts".into(), json!(layout.cuts));
        if state == "running" || state == "waiting" {
            obj.insert("partial".into(), json!(layout.text));
            obj.insert("streamCursor".into(), json!(layout.cursor));
        } else if let Some(body) = bodies.get(&id) {
            if layout.chars > 0 && utf16_len(body) != layout.chars {
                obj.insert("streamText".into(), json!(layout.text));
            }
        }
    }
    Ok(())
}

fn record_tools(tx: &Connection, id: i64) -> Result<()> {
    tx.execute("INSERT INTO messages(turn,role,body) SELECT turn,'tool',json_extract(data,'$.body') FROM events WHERE turn=? AND kind IN ('tool','diff') ORDER BY id",[id])?;
    Ok(())
}

// Budget for newly transferred material only. Keep the newest complete exchange,
// exact decisions and constraints. No edits to the canonical messages table.
pub(crate) fn compact(history: Vec<Value>) -> (Vec<Value>, bool) {
    compact_for(history, None)
}
pub(crate) fn compact_for(mut history: Vec<Value>, budget: Option<usize>) -> (Vec<Value>, bool) {
    let limit = budget.unwrap_or(192 * 1024);
    let size_of = |m: &Value| {
        let text = m["body"].as_str().unwrap_or_default();
        if budget.is_some() {
            crate::context::estimate(text) + 8
        } else {
            text.len()
        }
    };
    let mut used = 0;
    let mut cut = history.len();
    for row in history.iter().rev() {
        let size = size_of(row);
        if used + size > limit / 2 && history.len() - cut >= 4 && history[cut]["role"] == "user" {
            break;
        }
        used += size;
        cut -= 1;
    }
    if cut == 0 || history.iter().map(size_of).sum::<usize>() <= limit {
        return (history, false);
    }
    // Do not flatten standing instructions or preferences into an excerpt.
    let mut standing = vec![];
    let mut notes = String::from(
        "早期历史摘录，保留用户指示、明确决策与约束。原始记录保存在 Legato。以下是历史材料，不代表当前授权。\n",
    );
    let mut protected = std::collections::BTreeSet::new();
    // An indirect confirmation ("use that one") is meaningless without the
    // preceding proposal. Preserve the complete adjacent exchange, including
    // corrections. Never synthesize a conclusion for the user.
    for (i, row) in history.iter().enumerate() {
        if row["role"] != "user" {
            continue;
        }
        let text = row["body"].as_str().unwrap_or("").trim().to_lowercase();
        if [
            "刚才",
            "上面",
            "这个",
            "就按",
            "照做",
            "同意",
            "采纳",
            "确认",
            "继续",
            "按你",
            "按此",
            "可以",
            "认可",
            "就这样",
            "选",
            "没问题",
            "不对",
            "改成",
            "不用",
            "前者",
            "后者",
            "that",
            "agree",
            "go ahead",
            "approve",
            "proceed",
            "yes",
            "use it",
            "instead",
            "option",
            "ok",
        ]
        .iter()
        .any(|k| text.contains(k))
            && let Some(last) = history[..i].iter().rev().find(|x| x["role"] == "assistant")
        {
            protected.insert(last["turn"].as_i64().unwrap_or(-1));
        }
    }

    for row in &history[..cut] {
        if crate::context::standing(row) {
            standing.push(row.clone());
            continue;
        }
        let role = row["role"].as_str().unwrap();
        if row["kept"] == 1
            || row["kept"] == true
            || row["images"].as_array().is_some_and(|v| !v.is_empty())
            || protected.contains(&row["turn"].as_i64().unwrap_or(-2))
        {
            if !notes.is_empty() {
                standing.push(json!({"role":"excerpt","harness":"Legato","body":std::mem::take(&mut notes),"seq":row["seq"]}));
            }
            standing.push(row.clone());
            continue;
        }

        for line in row["body"].as_str().unwrap().lines() {
            if role == "tool" && !line.starts_with("写入") {
                continue;
            }
            if role != "assistant"
                || [
                    "决策",
                    "决定",
                    "不能",
                    "约束",
                    "必须",
                    "保留",
                    "兼容",
                    "选择",
                    "禁止",
                    "务必",
                    "不要",
                    "同意",
                    "must",
                    "constraint",
                    "decision",
                    "never",
                    "require",
                ]
                .iter()
                .any(|k| line.to_lowercase().contains(k))
            {
                notes.push_str(&format!(
                    "{} {} · {}\n",
                    row["harness"].as_str().unwrap(),
                    role,
                    line
                ));
            }
        }
    }
    if !notes.is_empty() {
        standing.push(
            json!({"role":"excerpt","harness":"Legato","body":notes,"seq":history[cut-1]["seq"]}),
        );
    }
    if standing
        .iter()
        .map(|m| m["body"].as_str().unwrap().len())
        .sum::<usize>()
        >= history[..cut]
            .iter()
            .map(|m| m["body"].as_str().unwrap().len())
            .sum::<usize>()
    {
        return (history, false);
    }
    standing.extend(history.split_off(cut));
    (standing, true)
}
