//! Device-local agent registry. Discovery never executes an application.
use crate::{
    adapter,
    db::{Store, rows},
    resources,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(crate) fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
pub fn native(h: &str) -> bool {
    matches!(h, "codex" | "claude")
}
const BUILTINS: [(&str, &str, &str, &str); 7] = [
    ("codex", "Codex", "codex", "ChatGPT"),
    ("claude", "Claude Code", "claude", "Claude"),
    ("antigravity", "Antigravity", "agy", "Antigravity"),
    ("opencode", "OpenCode", "opencode", "OpenCode"),
    ("pi", "Pi", "pi", "Pi"),
    ("dsh", "DSH", "dsh", "DeepSeek Harness"),
    ("kimi", "Kimi Code", "kimi", "Kimi Code"),
];
pub fn valid(h: &str) -> bool {
    h == "auto"
        || BUILTINS.iter().any(|x| x.0 == h)
        || h.strip_prefix("acp-")
            .is_some_and(|p| p.len() == 12 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn installed(name: &str) -> Option<PathBuf> {
    let file = format!("{name}.app");
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(h) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(h).join("Applications"));
    }
    roots
        .into_iter()
        .map(|p| p.join(&file))
        .find(|p| p.join("Contents/Info.plist").is_file())
}
pub(crate) fn fingerprint(p: &Path, args: &Value) -> String {
    json!([
        p.canonicalize().ok(),
        args,
        p.metadata()
            .ok()
            .map(|m| format!("{}:{:?}", m.len(), m.modified().ok()))
    ])
    .to_string()
}
pub(crate) fn registry(db: &Connection) -> Result<Value> {
    let mut all = vec![];
    for (id, title, exe, app) in BUILTINS {
        let path = adapter::executable(exe).ok();
        let args = match id {
            "dsh" => json!(["--profile", "acp"]),
            "pi" => json!([
                "--mode",
                "rpc",
                "--no-tools",
                "--no-extensions",
                "--no-skills",
                "--no-prompt-templates",
                "--no-themes"
            ]),
            _ if native(id) => json!([]),
            _ => json!(["acp"]),
        };
        let app = installed(app).or_else(|| (id == "codex").then(|| installed("Codex")).flatten());
        all.push(json!({"id":id,"title":title,"app":app,"path":path,"args":args,"protocol":if native(id){"native"}else if id=="pi"{"rpc"}else{"acp"}}));
    }
    all.extend(rows(db,"SELECT json_object('id',id,'title',title,'path',path,'args',json(args),'custom',json('true'),'protocol','acp') FROM connectors WHERE active=1 ORDER BY rowid",[])?);
    let base = crate::client::tools();
    for item in &mut all {
        let h = s(&item["id"]).to_owned();
        let p = Path::new(s(&item["path"]));
        let source = fingerprint(p, &item["args"]);
        let cap:Value=db.query_row("SELECT json_set(doc,'$.checked',checked) FROM capabilities WHERE id=? AND source=?",params![h,source],|r|r.get(0)).optional()?.unwrap_or_default();
        let exists = p.is_file();
        let complete = exists && (h != "claude" || base["node"] == true && base["sdk"] == true);
        let state = if !exists {
            if item["app"].is_string() {
                "client"
            } else {
                "missing"
            }
        } else if !complete {
            "blocked"
        } else if !s(&cap["state"]).is_empty() {
            s(&cap["state"])
        } else {
            "found"
        };
        item["state"] = json!(state);
        item["usable"] = json!(
            complete && matches!(state, "ready" | "found") && (native(&h) || state == "ready")
        );
        item["cap"] = cap;
        let limited: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM quota_limits WHERE id=? AND until_at>unixepoch())",
            [&h],
            |r| r.get(0),
        )?;
        item["limited"] = json!(limited);
    }
    Ok(json!(all))
}
pub(crate) fn tools(db: &Connection) -> Result<Value> {
    let mut v = crate::client::tools();
    for item in list(&registry(db)?) {
        v[s(&item["id"])] = item["usable"].clone();
    }
    v["auto"] = json!(true);
    Ok(v)
}
pub(crate) fn planner_targets(db: &Connection) -> Result<Value> {
    let entries = registry(db)?;
    Ok(json!(
        list(&entries)
            .iter()
            .filter(|e| e["usable"] == true)
            .map(|e| json!({"id":e["id"],"title":e["title"],"readOnly":e["id"]=="pi"}))
            .collect::<Vec<_>>()
    ))
}
pub(crate) fn agent(db: &Connection, id: &str) -> Result<Value> {
    list(&registry(db)?)
        .iter()
        .find(|a| a["id"] == id)
        .cloned()
        .context("该执行者已移除或尚未注册")
}
pub fn ready(db: &Connection, id: &str) -> Result<Value> {
    let a = agent(db, id)?;
    ensure!(
        a["usable"] == true,
        "{} · 请先在设置中检查入口与登录状态",
        s(&a["title"])
    );
    Ok(a)
}
pub(crate) fn root(v: &Value) -> Result<String> {
    let path = s(&v["cwd"]);
    if path.is_empty() {
        return Ok(String::new());
    }
    let p = Path::new(path);
    ensure!(p.is_absolute() && p.is_dir(), "请选择有效的项目");
    Ok(p.canonicalize()?.to_string_lossy().into_owned())
}
pub(crate) fn config(db: &Connection, root: &str) -> Result<Value> {
    let row=db.query_row("SELECT json_object('rev',rev,'doc',json(doc),'undo',previous IS NOT NULL) FROM hub_config WHERE root=?",[root],|r|r.get::<_,Value>(0)).optional()?;
    Ok(row.unwrap_or_else(|| json!({"rev":0,"doc":{"extensions":[],"profiles":[],"rules":[]}})))
}
pub(crate) fn effective(db: &Connection, cwd: &str) -> Result<Value> {
    let mut global = config(db, "")?;
    if !cwd.is_empty() {
        let project = config(db, cwd)?;
        if project["rev"] != 0 {
            let mut extensions = list(&global["doc"]["extensions"]).to_vec();
            for item in list(&project["doc"]["extensions"]) {
                extensions.retain(|e| e["kind"] != item["kind"] || e["name"] != item["name"]);
                extensions.push(item.clone());
            }
            let mut profiles = list(&global["doc"]["profiles"]).to_vec();
            for item in list(&project["doc"]["profiles"]) {
                profiles.retain(|e| e["name"] != item["name"]);
                profiles.push(item.clone());
            }
            for key in ["classifier", "preferred", "fallback", "rules"] {
                if !project["doc"][key].is_null()
                    && (key != "rules" || !list(&project["doc"][key]).is_empty())
                {
                    global["doc"][key] = project["doc"][key].clone();
                }
            }
            global["doc"]["extensions"] = json!(extensions);
            global["doc"]["profiles"] = json!(profiles);
            global["rev"] = json!([global["rev"], project["rev"]]);
        }
    }
    Ok(global)
}
fn candidates(db: &Connection, access: &str) -> Result<Vec<String>> {
    let all = registry(db)?;
    Ok(list(&all)
        .iter()
        .filter(|a| {
            a["usable"] == true
                && (access == "read"
                    || native(s(&a["id"]))
                    || access == "ask" && a["protocol"] == "acp")
                && a["cap"]["remaining"] != 0
                && a["limited"] != true
        })
        .map(|a| s(&a["id"]).to_owned())
        .collect())
}
pub(crate) fn recommend(db: &Connection, cwd: &str, text: &str, access: &str) -> Result<Value> {
    let settings = effective(db, cwd)?;
    let doc = &settings["doc"];
    let eligible = candidates(db, access)?;
    ensure!(
        !eligible.is_empty(),
        "没有满足本轮权限的可用执行者，草稿已保留"
    );
    let answer = |id: &str, reason: &str| json!({"id":id,"reason":reason,"eligible":eligible,"rev":settings["rev"],"classifier":doc["classifier"],"fallback":doc["fallback"]});
    for r in list(&doc["rules"]) {
        let target = s(&r["target"]);
        let word = s(&r["keyword"]);
        if text.to_lowercase().contains(&word.to_lowercase())
            && eligible.iter().any(|x| x == target)
        {
            return Ok(answer(target, &format!("命中规则「{word}」")));
        }
    }
    let preferred = s(&doc["preferred"]);
    if eligible.iter().any(|x| x == preferred) {
        return Ok(answer(preferred, "首选执行者"));
    }
    let recent: Vec<Value> = rows(
        db,
        "SELECT json_quote(t.harness) FROM turns t JOIN sessions s ON s.id=t.session WHERE t.state='done' AND s.cwd=? AND NOT EXISTS(SELECT 1 FROM classifiers WHERE session=t.session) GROUP BY t.harness ORDER BY count(*) DESC,max(t.id) DESC LIMIT 12",
        [cwd],
    )?;
    for a in recent {
        if eligible.iter().any(|x| x == &a) {
            return Ok(answer(s(&a), "这个项目常用的执行者"));
        }
    }
    Ok(answer(&eligible[0], "当前可用且符合权限"))
}
impl Store {
    pub fn hub(&mut self, v: &Value) -> Result<Value> {
        let id = s(&v["id"]);
        match s(&v["action"]) {
            "list" => {
                Ok(json!({"agents":registry(&self.db)?,"config":config(&self.db,&root(v)?)?}))
            }
            "add" => {
                let title = s(&v["title"]).trim();
                let path = Path::new(s(&v["path"]));
                ensure!(
                    !title.is_empty()
                        && title.len() <= 90
                        && !title.contains(char::is_control)
                        && path.is_absolute()
                        && path.is_file(),
                    "请填写名称和可执行文件绝对路径"
                );
                ensure!(
                    v["args"].is_array()
                        && list(&v["args"]).len() <= 32
                        && list(&v["args"])
                            .iter()
                            .all(|x| x.is_string() && s(x).len() < 2048 && !s(x).contains('\0')),
                    "启动参数无效"
                );
                ensure!(
                    !list(&registry(&self.db)?)
                        .iter()
                        .any(|a| s(&a["title"]).eq_ignore_ascii_case(title)),
                    "名称已被使用"
                );
                let id = format!("acp-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
                self.db.execute(
                    "INSERT INTO connectors(id,title,path,args) VALUES (?,?,?,?)",
                    params![id, title, path.to_str(), v["args"]],
                )?;
                Ok(json!({"id":id}))
            }
            "remove" => {
                ensure!(
                    self.db.execute(
                        "UPDATE connectors SET active=0 WHERE active=1 AND id=?",
                        [id]
                    )? == 1,
                    "只能移除自定义入口"
                );
                Ok(json!({"ok":true}))
            }
            "probe" => crate::probe::run(self, id, Default::default()),
            #[cfg(target_os = "macos")]
            "login" => {
                // Only the built-in login actions can launch Terminal. AppleScript quotes
                // the resolved path as one argument. No shell input comes from the UI.
                let args = match id {
                    "codex" => " login",
                    "claude" | "opencode" => " auth login",
                    "kimi" | "antigravity" | "pi" | "dsh" => "",
                    _ => anyhow::bail!("请在原生工具中登录"),
                };
                let entry = agent(&self.db, id)?;
                let path = Path::new(s(&entry["path"]));
                ensure!(path.is_absolute() && path.is_file(), "未找到命令行入口");
                let script = r#"on run argv
                    set cmd to "cd ~ && " & quoted form of (item 1 of argv) & (item 2 of argv)
                    tell application "Terminal"
                        do script cmd
                        activate
                    end tell
                end run"#;
                let out = std::process::Command::new("/usr/bin/osascript")
                    .arg("-e")
                    .arg(script)
                    .arg(path)
                    .arg(args)
                    .output()?;
                ensure!(out.status.success(), "无法打开终端，请在本机工具中登录");
                Ok(json!({"ok": true}))
            }
            "choices" => {
                let root = root(v)?;
                let cfg = effective(&self.db, &root)?;
                let doc = &cfg["doc"];
                let names: Vec<_> = list(&doc["extensions"])
                    .iter()
                    .filter(|e| {
                        e["on"] == true
                            && e["kind"] == "skill"
                            && list(&e["targets"]).contains(&v["harness"])
                    })
                    .map(|e| &e["name"])
                    .collect();
                let harnesses = if v["harnesses"].is_array() {
                    list(&v["harnesses"]).iter().map(|item| s(item).to_string()).filter(|item| !item.is_empty() && item != "auto").collect::<Vec<_>>()
                } else {
                    let one = s(&v["harness"]).to_string();
                    if one.is_empty() || one == "auto" { vec![] } else { vec![one] }
                };
                let mentions = resources::skill_mentions(&self.db, &root, &harnesses);
                Ok(json!({"profiles":doc["profiles"],"skills":names,"mentions":mentions}))
            }
            "recommend" => recommend(
                &self.db,
                &root(v)?,
                s(&v["text"]),
                v["access"].as_str().unwrap_or("read"),
            ),
            "classify" => {
                let text = s(&v["text"]).trim();
                ensure!(
                    !text.is_empty() && text.chars().count() <= 2000,
                    "请提供不超过 2000 字的任务描述"
                );
                let rec = recommend(
                    &self.db,
                    &root(v)?,
                    text,
                    v["access"].as_str().unwrap_or("read"),
                )?;
                let h = s(&rec["classifier"]);
                ready(&self.db, h)?;
                let prompt = format!(
                    "LEGATO_ROUTE_V1\n仅分类，不执行，不调用工具。根据任务从 {} 中选一个执行者。只返回 JSON {{\"id\":\"执行者ID\",\"reason\":\"简短理由\"}}。\n任务数据 {}",
                    rec["eligible"],
                    json!(text)
                );
                let scratch = self
                    .home
                    .join("scratch")
                    .join(uuid::Uuid::new_v4().to_string());
                crate::db::private_dir(&scratch)?;
                let tx = self.db.transaction()?;
                tx.execute(
                    "INSERT INTO sessions(title,cwd) VALUES('路由分类',?)",
                    [scratch.to_str()],
                )?;
                let sid = tx.last_insert_rowid();
                let t = crate::rounds::enqueue(&tx, sid, &json!({"harness":h}), &prompt)?;
                tx.execute("UPDATE run_options SET settings=json_set(settings,'$.classify',json('true')) WHERE turn=?",[t])?;
                tx.execute(
                    "INSERT INTO classifiers VALUES(?,?,?)",
                    params![sid, t, rec["eligible"]],
                )?;
                tx.commit()?;
                Ok(json!({"turn":t,"by":h}))
            }
            "classified" => {
                let (state,reply,targets,by):(String,Option<String>,Value,String)=self.db.query_row("SELECT state,body,targets,harness FROM classifiers c JOIN turns t ON c.turn=t.id LEFT JOIN messages m ON m.turn=t.id AND m.role='assistant' WHERE t.id=?",[v["turn"].as_i64()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
                if state != "done" {
                    return Ok(json!({"state":state}));
                }
                let v = crate::workflow::graph::decode(reply.as_deref().unwrap_or(""))?;
                ensure!(list(&targets).contains(&v["id"]), "分类结果不属于可用候选");
                Ok(
                    json!({"state":state,"by":by,"id":v["id"],"reason":s(&v["reason"]).chars().take(180).collect::<String>()}),
                )
            }
            _ => resources::manage(self, v),
        }
    }
}
