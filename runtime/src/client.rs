//! Local desktop client. The process holding worker.lock is the only executor.
use crate::{adapter, db::{self, Store}, default_home, service};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};
use uuid::Uuid;

pub struct Client {
    store: Store,
    probes: std::collections::HashMap<(PathBuf, String), crate::probe::Progress>,
    previous: Option<(i64, i64, bool, bool)>,
}

pub(crate) fn binary() -> Result<PathBuf> {
    if let Some(p) = env::var_os("LEGATO_RUNTIME") {
        let p = PathBuf::from(p);
        ensure!(
            p.is_absolute() && p.is_file(),
            "LEGATO_RUNTIME 必须指向可执行文件"
        );
        return Ok(p);
    }
    let name = if cfg!(windows) {
        "legato-runtime.exe"
    } else {
        "legato-runtime"
    };
    let exe = env::current_exe()?;
    let dir = exe.parent().context("应用目录不可用")?;
    let sibling = dir.join(name);
    if sibling.is_file() {
        return Ok(sibling);
    }
    if dir.ends_with("Contents/MacOS") {
        bail!("缺少内置 Runtime，请重新打包应用")
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [root.join("target/release").join(name), root.join(name)]
        .into_iter()
        .find(|p| p.is_file())
        .context("请先在 runtime 目录编译 legato-runtime")
}

fn start(db: &Store) -> Result<()> {
    let state = service::status(db, false)?;
    ensure!(state["draining"] != true, "服务正在停止，请稍后再试");
    if state["worker"] == true {
        return Ok(());
    }
    let mut cmd = Command::new(binary()?);
    cmd.arg("--home")
        .arg(&db.home)
        .arg("serve")
        .current_dir(&db.home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    // Reap on exit while the window is alive. Quitting the UI never kills the worker.
    let mut child = cmd.spawn().context("无法启动 Runtime")?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    for _ in 0..80 {
        thread::sleep(Duration::from_millis(40));
        let state = service::status(db, false)?;
        if state["worker"] == true && state["draining"] == false {
            return Ok(());
        }
    }
    bail!("未收到 Runtime 的启动确认，请检查本地目录与可执行文件")
}

fn bridge_file() -> Option<PathBuf> {
    if let Some(path) = env::var_os("LEGATO_BRIDGE") {
        return Some(path.into());
    }
    binary()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("bridge/claude.mjs")))
        .filter(|p| p.is_file())
        .or_else(|| adapter::bridge().ok())
}

pub(crate) fn tools() -> Value {
    let sdk = bridge_file()
        .filter(|p| p.is_file())
        .and_then(|p| {
            p.parent()
                .map(|d| d.join("node_modules/@anthropic-ai/claude-agent-sdk/package.json"))
        })
        .is_some_and(|p| p.is_file());
    json!({"codex":adapter::executable("codex").is_ok(),"claude":adapter::executable("claude").is_ok(),
        "node":adapter::executable("node").is_ok(),"sdk":sdk,"runtime":binary().is_ok()})
}

pub fn pick_folder() -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("/usr/bin/osascript")
            .args([
                "-e",
                r#"POSIX path of (choose folder with prompt "选择 Legato 项目目录")"#,
            ])
            .output()?;
        if !out.status.success() {
            if String::from_utf8_lossy(&out.stderr).contains("-128") {
                return Ok(Value::Null);
            }
            bail!("无法打开目录选择器")
        }
        let path =
            PathBuf::from(String::from_utf8(out.stdout)?.trim_end_matches('\n')).canonicalize()?;
        Ok(json!(path))
    }
    #[cfg(not(target_os = "macos"))]
    bail!("请在 macOS 上选择项目")
}

fn number(v: &Value, name: &str) -> Result<i64> {
    v[name]
        .as_i64()
        .filter(|n| *n >= 0)
        .context("无效的本地编号")
}
fn string<'a>(v: &'a Value, name: &str) -> Result<&'a str> {
    v[name].as_str().context("缺少文本参数")
}

impl Client {
    pub fn open() -> Result<Self> {
        Ok(Self {
            store: crate::spaces::selected(&default_home()?)?,
            previous: None,
            probes: Default::default(),
        })
    }
    fn snapshot(&mut self, sid: i64, force: bool) -> Result<Value> {
        let db = &self.store;
        let status = service::status(db, false)?;
        // Read the revision before the data, so a concurrent commit is never skipped.
        let revision: i64 = db.db.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        let stamp = (
            sid,
            revision,
            status["worker"] == true,
            status["draining"] == true,
        );
        let opened = crate::automation::desktop::opened(&db.home);
        if !force && opened.is_none() && self.previous == Some(stamp) {
            return Ok(Value::Null);
        }
        let mut sessions = db.list()?;
        let scratch = db.home.join("scratch");
        let mut active = Vec::new();
        let mut stmt=db.db.prepare("SELECT t.id,coalesce(rj.owner,z.owner,w.owner,g.parent,t.session),t.state,t.harness,m.slot,g.anchor,w.id,j.node,z.owner,CASE WHEN rj.turn IS NOT NULL THEN coalesce(rj.review,-rj.turn) END,
            CASE WHEN t.state IN ('queued','blocked') THEN substr(t.prompt,1,88) END,
            EXISTS(SELECT 1 FROM run_options o WHERE o.turn=t.id AND json_extract(o.settings,'$.staged')=1),oj.kind,oj.anchor
            FROM turns t LEFT JOIN outcome_jobs oj ON oj.turn=t.id LEFT JOIN members m ON m.session=t.session LEFT JOIN rounds g ON g.anchor=m.anchor LEFT JOIN flow_jobs j ON j.session=coalesce(g.parent,t.session) LEFT JOIN workflows w ON w.id=j.flow LEFT JOIN review_jobs rj ON rj.session=t.session LEFT JOIN memory_jobs z ON z.session=t.session WHERE t.state IN ('queued','running','waiting','blocked') ORDER BY t.state IN ('running','waiting') DESC,coalesce((SELECT pos FROM lanes WHERE turn=t.id),t.id)")?;
        for row in stmt.query_map([], |r|Ok(json!({"turn":r.get::<_,i64>(0)?,"session":r.get::<_,i64>(1)?,"state":r.get::<_,String>(2)?,"harness":r.get::<_,String>(3)?,"slot":r.get::<_,Option<i64>>(4)?,"anchor":r.get::<_,Option<i64>>(5)?,"flow":r.get::<_,Option<i64>>(6)?,"node":r.get::<_,Option<String>>(7)?,"review":r.get::<_,Option<i64>>(9)?,"extract":r.get::<_,Option<i64>>(8)?.is_some(),"preview":r.get::<_,Option<String>>(10)?,"staged":r.get::<_,bool>(11)?,"outcome":r.get::<_,Option<String>>(12)?,"task":r.get::<_,Option<i64>>(13)?})))?{
            active.push(row?);
        }
        for session in sessions.as_array_mut().unwrap() {
            if Path::new(session["cwd"].as_str().unwrap()).starts_with(&scratch) {
                session["cwd"] = Value::Null;
            }
        }
        let mut view = Value::Null;
        if sid > 0 {
            view = db.show(sid)?;
        }
        if sid > 0
            && !sessions
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["session"] == sid)
            && db.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM auto_runs WHERE session=?)",
                [sid],
                |r| r.get::<_, bool>(0),
            )?
        {
            let mut v = json!({"session":sid,"title":view["title"],"cwd":view["cwd"],"hidden":true,"access":"read"});
            if Path::new(v["cwd"].as_str().unwrap_or_default()).starts_with(&scratch) {
                v["cwd"] = Value::Null;
            }
            sessions.as_array_mut().unwrap().push(v);
        }
        let data = json!({"coordination":crate::mission::view(&db.db,sid)?, "rescues":crate::continuity::pending(&db.db)?,"reviews":crate::review::snapshot(&db.db,sid)?,"desk":crate::spaces::info(db,sid)?,"opened":opened,"automation":crate::automation::snapshot(&db.db)?,"pendingMemory":crate::memory::pending(&db.db)?,"work":db.flows(sid)?,"sessions":sessions,"current":view,"active":active,"inbox":db.inbox()?,"decisions":db.pending_rounds()?,
            "worker":stamp.2,"draining":stamp.3,"tools":crate::hub::tools(&db.db)?,"hub":crate::hub::registry(&db.db)?});
        self.previous = Some(stamp);
        Ok(data)
    }
    fn handle(&mut self, v: &Value) -> Result<Value> {
        let op = string(v, "op")?;
        if let Some(space) = v["_space"].as_str() {
            ensure!(
                space == crate::spaces::current(&self.store),
                "工作空间已切换，请重新打开操作"
            );
        }
        if op == "checkAgent" {
            let id = string(v, "id")?.to_owned();
            let key = (self.store.home.clone(), id.clone());
            if let Some(job) = self.probes.get(&key) {
                let state = job.read();
                if state["state"] == "checking" || v["poll"] == true {
                    if state["state"] != "checking" {
                        self.probes.remove(&key);
                    }
                    return Ok(state);
                }
            }
            ensure!(v["poll"] != true, "检查已结束，请重新检查");
            crate::hub::agent(&self.store.db, &id)?;
            self.probes
                .retain(|_, job| job.read()["state"] == "checking");
            let job = crate::probe::Progress::start(&self.store, id)?;
            let state = job.read();
            self.probes.insert(key, job);
            return Ok(state);
        }
        if matches!(op, "send" | "flow" | "mission")
            && (v["policy"]["continuous"] == true
                || op == "send"
                || op == "mission" && v["action"] != "pulse")
        {
            self.store.db.execute(
                "INSERT OR REPLACE INTO mission_clients VALUES('desktop',unixepoch())",
                [],
            )?;
        }
        if op == "mission" {
            if matches!(
                v["action"].as_str(),
                Some(
                    "approve"
                        | "resume"
                        | "retry"
                        | "extend"
                        | "clarify"
                        | "repair"
                        | "recover"
                        | "signDelivery"
                )
            ) {
                start(&self.store)?;
            }
            if v["action"] != "pulse" {
                self.previous = None;
            }
            return crate::mission::action(&mut self.store, v);
        }
        if op == "goal" {
            self.previous = None;
            return crate::objectives::action(&mut self.store, v);
        }
        if op == "grants" {
            return crate::execution::manage(&self.store, v);
        }
        if op == "changes" {
            self.previous = None;
            return crate::changes::action(&mut self.store, v);
        }
        if op == "pty" {
            return crate::terminal::handle(&self.store, v);
        }
        if op == "tail" {
            let sid = number(v, "session")?;
            let turn = number(v, "turn")?;
            let cursor = number(v, "cursor")?;
            let state: Option<String> = self
                .store
                .db
                .query_row(
                    "SELECT state FROM turns WHERE id=? AND session=?",
                    params![turn, sid],
                    |r| r.get(0),
                )
                .optional()?;
            let mut text = String::new();
            let mut marks = Vec::new();
            let mut next = cursor;
            if state.is_some() {
                let mut stmt = self.store.db.prepare(
                    "SELECT id, kind, data FROM events WHERE turn=? AND id>? AND kind IN ('delta','action','tool','diff') ORDER BY id",
                )?;
                let mut rows = stmt.query(params![turn, cursor])?;
                while let Some(row) = rows.next()? {
                    let id: i64 = row.get(0)?;
                    let kind: String = row.get(1)?;
                    let raw: String = row.get(2)?;
                    next = id;
                    if kind == "delta" {
                        if let Ok(piece) = serde_json::from_str::<String>(&raw) {
                            text.push_str(&piece);
                        }
                    } else if let Ok(data) = serde_json::from_str::<Value>(&raw) {
                        marks.push(json!({"id":id,"kind":kind,"at":db::utf16_len(&text),"data":data}));
                    }
                }
            }
            return Ok(json!({"state":state,"cursor":next,"text":text,"marks":marks}));
        }
        if op == "snapshot" {
            return self.snapshot(number(v, "session")?, v["force"] == true);
        }
        // SQLite data_version only changes for commits from other connections.
        if !(matches!(
            op,
            "meter" | "media" | "receipt" | "read" | "ide" | "files" | "cite"
        ) || (op == "outcome"
            && matches!(v["action"].as_str(), Some("view" | "history" | "summary")))
            || (op == "desk"
                && matches!(
                    v["action"].as_str(),
                    Some("saveUI" | "loadUI" | "info" | "preview" | "search")
                ))
            || (op == "hub"
                && matches!(
                    v["action"].as_str(),
                    Some("list" | "recommend" | "settings" | "classified" | "preview" | "choices")
                ))
            || (op == "auto"
                && matches!(
                    v["action"].as_str(),
                    Some("history" | "detail" | "proposal" | "list")
                ))
            || (op == "memory" && v["action"] == "list"))
        {
            self.previous = None;
        }
        let db = &mut self.store;
        if op == "outcome" {
            let result = crate::outcomes::action(db, v)?;
            if result["queued"] == true {
                start(db)?;
            }
            return Ok(result);
        }
        if op == "review" {
            if v["action"] == "continue" {
                start(db)?;
            }
            return db.review(v);
        }
        if op == "cite" {
            return db.cite(v);
        }
        let mut enriched;
        let v = if !crate::hub::list(&v["refs"]).is_empty()
            && matches!(op, "send" | "flow" | "round")
        {
            let full = crate::citations::render(&db.db, string(v, "text")?, &v["refs"])?;
            enriched = v.clone();
            if op != "send" {
                enriched["text"] = json!(full);
            }
            &enriched
        } else {
            v
        };
        match op {
            "storage" => crate::storage::inspect(db, v["clean"] == true),
            "continuity" => {
                let action = string(v, "action")?;
                let launch = matches!(action, "one" | "all" | "side" | "resume");
                if launch {
                    let status = service::status(db, false)?;
                    ensure!(status["draining"] != true, "服务正在停止，请稍后再试");
                    if status["worker"] != true {
                        let sid = number(v, "session")?;
                        let unrelated:bool=db.db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM turns WHERE state='queued' AND (session<>? OR ?))",
                            rusqlite::params![sid,action=="side"], |r|r.get(0))?;
                        ensure!(!unrelated, "另有待执行任务，请先在本机菜单核对并启动服务");
                        binary()?;
                    }
                }
                // Validate the queue/evidence token before waking a stopped worker.
                let result = crate::continuity::control(db, v)?;
                if launch {
                    start(db).context(
                        "已保存到队列，本机服务未能启动。请从本机菜单启动，无需重复提交",
                    )?;
                }
                Ok(result)
            }
            "media" => crate::media::load(&db.db, v),
            "meter" => crate::context::meter(db, v),
            "keep" => {
                let sid = number(v, "session")?;
                let tid = number(v, "turn")?;
                ensure!(crate::context::public(&db.db,sid)? && db.db.query_row("SELECT EXISTS(SELECT 1 FROM turns WHERE id=? AND session=? AND state='done')",rusqlite::params![tid,sid],|r|r.get::<_,bool>(0))?,"无法固定这一轮");
                if v["keep"] == true {
                    db.db
                        .execute("INSERT OR IGNORE INTO kept VALUES(?)", [tid])?;
                } else {
                    db.db.execute("DELETE FROM kept WHERE turn=?", [tid])?;
                }
                Ok(Value::Null)
            }
            "steer" => db.steer(
                number(v, "session")?,
                number(v, "turn")?,
                string(v, "text")?,
            ),
            "desk" => {
                if v["action"] == "consult" {
                    start(db)?;
                }
                db.desk(v)
            }
            "hub" => {
                if v["action"] == "classify" {
                    start(db)?;
                }
                db.hub(v)
            }
            "auto" => {
                if matches!(
                    v["action"].as_str(),
                    Some("run" | "resume" | "resumeAll" | "plan" | "compose")
                ) || (v["action"] == "save" && v["enabled"] == true)
                {
                    start(db)?;
                }
                db.automation(v)
            }
            "memory" => {
                if v["action"] == "extract" {
                    start(db)?;
                }
                db.memory(v)
            }
            "receipt" => db.receipt(number(v, "turn")?),
            "flow" => {
                if matches!(
                    v["action"].as_str(),
                    Some(
                        "plan"
                            | "run"
                            | "resume"
                            | "retry"
                            | "restart"
                            | "apply"
                            | "reply"
                            | "consult"
                    )
                ) {
                    start(db)?;
                }
                db.flow(v)
            }
            "round" => {
                let action = string(v, "action")?;
                if matches!(
                    action,
                    "follow" | "fuse" | "review" | "invite" | "intervene" | "resume"
                ) {
                    start(db)?;
                }
                db.round_action(number(v, "anchor")?, v)
            }
            "rename" => {
                let title = string(v, "title")?.trim();
                ensure!(
                    !title.is_empty() && title.chars().count() <= 100,
                    "名称需要 1 到 100 个字符"
                );
                ensure!(
                    db.db.execute(
                        "UPDATE sessions SET title=? WHERE id=?",
                        rusqlite::params![title, number(v, "session")?]
                    )? == 1,
                    "找不到会话"
                );
                Ok(json!(true))
            }
            "archive" => {
                let sid = number(v, "session")?;
                if v["archive"] == true {
                    ensure!(db.db.execute("INSERT OR IGNORE INTO archived SELECT id FROM sessions WHERE id=? AND NOT EXISTS(SELECT 1 FROM workflows WHERE owner=sessions.id AND active=1) AND NOT EXISTS(SELECT 1 FROM turns WHERE session=sessions.id AND state IN ('queued','waiting','running','blocked'))",[sid])?==1,"请先结束会话中的任务");
                } else {
                    db.db
                        .execute("DELETE FROM archived WHERE session=?", [sid])?;
                }
                Ok(json!(true))
            }
            "models" => {
                let h = string(v, "harness")?;
                if crate::hub::native(h) {
                    crate::catalog::models(h, &db.home)
                } else {
                    Ok(crate::hub::ready(&db.db, h)?["cap"]["models"].clone())
                }
            }
            "git" | "forge" | "ide" | "defaults" | "files" | "read" | "save" | "status"
            | "terminal" => {
                let sid = number(v, "session")?;
                let root = if let Some(requested) = v["root"].as_str() {
                    ensure!(
                        if sid > 0 {
                            crate::spaces::roots(&db.db, sid)?
                                .iter()
                                .any(|x| x == requested)
                        } else {
                            v["cwd"] == requested
                        },
                        "文件不属于当前会话的项目"
                    );
                    PathBuf::from(requested)
                } else if sid > 0 {
                    PathBuf::from(db.db.query_row(
                        "SELECT cwd FROM sessions WHERE id=?",
                        [sid],
                        |r| r.get::<_, String>(0),
                    )?)
                } else {
                    PathBuf::from(string(v, "cwd")?)
                };
                ensure!(
                    root.is_absolute()
                        && root.is_dir()
                        && root.canonicalize()? == root
                        && !root.starts_with(db.home.join("scratch")),
                    "请选择项目文件夹"
                );
                match op {
                    "defaults" => {
                        if let Some(access) = v["access"].as_str() {
                            ensure!(
                                matches!(access, "read" | "ask" | "auto"),
                                "不能保存完全访问"
                            );
                            db.db.execute(
                                "INSERT OR REPLACE INTO project_defaults(cwd,access) VALUES(?,?)",
                                rusqlite::params![root.to_str(), access],
                            )?;
                        }
                        Ok(json!(db.db.query_row("SELECT coalesce((SELECT access FROM project_defaults WHERE cwd=?),'read')",[root.to_str()],|r|r.get::<_,String>(0))?))
                    }
                    "git" => crate::delivery::handle(db, &root, sid, v),
                    "forge" => crate::forge::handle(db, &root, sid, v),
                    "ide" => crate::editor::open(&root, v),
                    "read" if v["version"].is_number() => {
                        let body = crate::workspace::read(&root, string(v, "path")?)?;
                        let old: String = db.db.query_row(
                            "SELECT body FROM versions WHERE id=?",
                            [number(v, "version")?],
                            |r| r.get(0),
                        )?;
                        ensure!(
                            body == old,
                            "文件版本已变更，旧行号可能已失效。请从文件列表打开最新内容"
                        );
                        Ok(json!(body))
                    }
                    "files" => Ok(json!(crate::workspace::list(&root, string(v, "path")?)?)),
                    "read" => Ok(json!(crate::workspace::read(&root, string(v, "path")?)?)),
                    "save" => crate::workspace::manual(
                        &root,
                        string(v, "path")?,
                        string(v, "before")?,
                        string(v, "text")?,
                    ),
                    "terminal" => crate::workspace::terminal(&root),
                    _ => Ok(json!(crate::workspace::git_status(&root)?)),
                }
            }
            "start" => {
                start(db)?;
                service::status(db, false)
            }
            "stop" => service::status(db, true),
            "send" => {
                let mut sid = number(v, "session")?;
                let h = string(v, "harness")?;
                let text = string(v, "text")?;
                ensure!(!text.trim().is_empty(), "请输入内容");
                ensure!(crate::hub::valid(h), "请选择可用的工具");
                let plan = v["plan"] == true;
                ensure!(!plan || h == "codex", "只有 Codex 支持计划模式");
                let tools = crate::hub::tools(&db.db)?;
                ensure!(tools[h] == true, "本机未找到对应 CLI");
                if h == "claude" {
                    ensure!(
                        tools["node"] == true && tools["sdk"] == true,
                        "需要 Node.js 与 Claude Agent SDK"
                    )
                }
                if sid == 0
                    && let Some(path) = v["cwd"].as_str()
                {
                    ensure!(
                        Path::new(path).is_absolute() && Path::new(path).is_dir(),
                        "项目目录已不可用"
                    )
                }
                if !v["team"].is_array() {
                    crate::media::validate(&db.db, h, &v["images"])?;
                }
                if v["stage"] != true && service::status(db, false)?["worker"] != true {
                    let queued: bool = db.db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM turns WHERE state='queued')",
                        [],
                        |r| r.get(0),
                    )?;
                    ensure!(!queued, "已有待执行任务，请先在本机菜单中启动服务");
                }
                if v["stage"] != true {
                    start(db)?;
                } else {
                    ensure!(
                        !v["team"].is_array() && !v["edit"].is_object(),
                        "仅可安排单条普通消息"
                    );
                }
                if sid == 0 {
                    let title = text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(40)
                        .collect::<String>();
                    sid = db.create(&title, v["cwd"].as_str().map(Path::new))?["session"]
                        .as_i64()
                        .unwrap();
                }
                if v["team"].is_array() {
                    return db.launch_round(sid, v);
                }
                let settings = json!({"modelSelected":v["model"].is_string() && v["effort"].is_string(),"goal":v["goal"],"policy":v["policy"],"issueRef":v["issueRef"],"staged":v["stage"]==true,"window":v["window"],"images":v["images"],"terminal":v["terminal"],"refs":v["refs"],"profile":v["profile"],"route":v["route"],"exclude":v["exclude"],"access":v["access"].as_str().unwrap_or("read"),"model":v["model"],"effort":v["effort"]});
                if v["edit"].is_object() {
                    return crate::timeline::edit(db, v, sid, &settings);
                }
                let sent = db.dispatch(
                    sid,
                    h,
                    text,
                    &Uuid::new_v4().to_string(),
                    v["queue"] == true || v["stage"] == true,
                    plan,
                    &settings,
                )?;
                Ok(json!({"session":sid,"turn":sent["turn"]}))
            }
            "answer" => db.answer(number(v, "id")?, string(v, "answer")?),
            "cancel" => db.cancel(number(v, "id")?),
            "release" => db.release(number(v, "session")?),
            _ => bail!("无法识别的客户端操作"),
        }
    }
    pub fn request(&mut self, raw: &str) -> String {
        match serde_json::from_str::<Value>(raw)
            .map_err(Into::into)
            .and_then(|v| self.handle(&v))
        {
            Ok(data) => json!({"data":data}).to_string(),
            Err(e) => json!({"error":e.to_string()}).to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn desktop_observes_external_commits_and_closes_answer_once() -> Result<()> {
        let tmp = tempdir()?;
        let mut ui = Client {
            store: Store::open(tmp.path())?,
            previous: None,
            probes: Default::default(),
        };
        let mut worker = Store::open(tmp.path())?;
        let first = ui.snapshot(0, false)?;
        assert_eq!(first["sessions"], json!([]));
        assert!(ui.snapshot(0, false)?.is_null());
        worker.create("测试", None)?;
        worker.enqueue(1, "codex", "版本", "a", false, true)?;
        let job = worker.claim()?.unwrap();
        worker.event(job.id, "delta", &json!("需要"))?;
        worker.event(job.id, "delta", &json!("确认"))?;
        let next = ui.snapshot(1, false)?;
        assert_eq!(next["sessions"][0]["cwd"], Value::Null);
        assert_eq!(next["current"]["turns"][0]["partial"], "需要确认");
        assert!(ui.snapshot(1, false)?.is_null());
        let cursor = &next["current"]["turns"][0]["streamCursor"];
        worker.event(job.id, "delta", &json!("这项"))?;
        let incremental =
            ui.handle(&json!({"op":"tail","session":1,"turn":job.id,"cursor":cursor}))?;
        assert_eq!(incremental["text"], "这项");
        let wrong = ui.handle(&json!({"op":"tail","session":2,"turn":job.id,"cursor":0}))?;
        assert!(wrong["state"].is_null());
        assert_eq!(wrong["text"], "");
        assert_eq!(wrong["cursor"], 0);
        assert_eq!(
            ui.handle(
                &json!({"op":"tail","session":1,"turn":job.id,"cursor":incremental["cursor"]})
            )?["text"],
            ""
        );
        worker.ask(
            job.id,
            "q",
            &[json!({"id":"v","question":"版本？","free":true})],
        )?;
        let inbox = ui.snapshot(1, false)?;
        assert_eq!(inbox["inbox"][0]["turn"], job.id);
        let answer = json!({"op":"answer","id":1,"answer":"v1"});
        ui.handle(&answer)?;
        assert!(ui.handle(&answer).is_err());
        assert_eq!(ui.snapshot(1, false)?["inbox"], json!([]));
        worker.forwarded(job.id, 1)?;
        worker.commit(&job, "test", "id", "继续兼容")?;
        let done = ui.snapshot(1, false)?;
        assert_eq!(done["current"]["messages"][3]["body"], "继续兼容");
        assert_eq!(done["active"], json!([]));
        assert!(done["current"]["turns"][0].get("partial").is_none());
        Ok(())
    }

    #[test]
    fn tail_marks_the_delta_offset_where_a_tool_ran() -> Result<()> {
        let tmp = tempdir()?;
        let mut ui = Client {
            store: Store::open(tmp.path())?,
            previous: None,
            probes: Default::default(),
        };
        let mut worker = Store::open(tmp.path())?;
        worker.create("测试", None)?;
        worker.enqueue(1, "codex", "读取", "a", false, true)?;
        let job = worker.claim()?.unwrap();
        worker.event(job.id, "delta", &json!("先看"))?;
        worker.event(job.id, "action", &json!({"label":"读取文件","key":"a"}))?;
        worker.event(job.id, "delta", &json!("文件"))?;
        let snap = ui.snapshot(1, true)?;
        let turn = &snap["current"]["turns"][0];
        assert_eq!(turn["partial"], "先看文件");
        assert_eq!(turn["deltaChars"], 4);
        assert_eq!(turn["cuts"][0]["at"], 2);
        let cursor = turn["streamCursor"].as_i64().unwrap();
        worker.event(
            job.id,
            "tool",
            &json!({"label":"读取文件","key":"a","ok":true,"body":"ok"}),
        )?;
        let tail = ui.handle(&json!({"op":"tail","session":1,"turn":job.id,"cursor":cursor}))?;
        assert_eq!(tail["text"], "");
        assert_eq!(tail["marks"][0]["kind"], "tool");
        assert_eq!(tail["marks"][0]["at"], 0);
        assert!(tail["cursor"].as_i64().unwrap() > cursor);
        Ok(())
    }

    #[test]
    fn queue_confirmation_does_not_wake_unrelated_jobs() -> Result<()> {
        let tmp = tempdir()?;
        let mut ui = Client {
            store: Store::open(tmp.path())?,
            previous: None,
            probes: Default::default(),
        };
        ui.store.create("local", None)?;
        ui.store.create("other", None)?;
        ui.store.dispatch(
            1,
            "codex",
            "planned",
            "a",
            true,
            false,
            &json!({"staged":true}),
        )?;
        let mut call =
            json!({"op":"continuity","session":1,"action":"all","turn":1,"token":"outdated"});
        assert!(ui.handle(&call).is_err());
        assert_eq!(service::status(&ui.store, false)?["worker"], false);
        call["token"] = ui.store.show(1)?["queue"]["token"].clone();
        ui.store.enqueue(2, "claude", "other", "b", false, false)?;
        assert!(ui.handle(&call).is_err());
        assert_eq!(service::status(&ui.store, false)?["worker"], false);
        assert_eq!(ui.store.show(1)?["turns"][0]["state"], "blocked");
        assert_eq!(ui.store.show(2)?["turns"][0]["state"], "queued");
        Ok(())
    }

    #[test]
    fn reject_invalid_dispatch_before_launch() -> Result<()> {
        let tmp = tempdir()?;
        let mut ui = Client {
            store: Store::open(tmp.path())?,
            previous: None,
            probes: Default::default(),
        };
        for v in [
            json!({"op":"send","text":" ","session":0,"harness":"codex"}),
            json!({"op":"send","text":"hi","session":0,"harness":"unknown"}),
            json!({"op":"send","text":"hi","session":0,"harness":"claude","plan":true}),
            json!({"op":"unknown"}),
        ] {
            assert!(ui.handle(&v).is_err());
        }
        assert_eq!(ui.store.list()?, json!([]));
        assert_eq!(service::status(&ui.store, false)?["worker"], false);
        Ok(())
    }
}
