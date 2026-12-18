//! Legato overlays never rewrite another tool's files. Only user-confirmed
//! edits to our local copy can be rolled back.
use crate::{
    adapter::ContextRun,
    db::{Job, Store},
    hub::{self, list, s},
    transport::Process,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn inventory(root: &str) -> Vec<Value> {
    let mut found = vec![];
    let mut bases = vec![];
    if let Some(home) = std::env::var_os("HOME") {
        bases.push(("home", PathBuf::from(home)));
    }
    if !root.is_empty() {
        bases.push(("project", PathBuf::from(root)));
    }
    for (scope, dir) in bases {
        for (h, folder) in [
            ("codex", ".codex"),
            ("claude", ".claude"),
            ("共享", ".agents"),
            ("opencode", ".opencode"),
            ("opencode", ".config/opencode"),
            ("antigravity", ".gemini/antigravity"),
            ("kimi", ".kimi"),
            ("pi", ".pi/agent"),
            ("dsh", ".dsh"),
        ] {
            let parent = dir.join(folder);
            let skills = parent.join("skills");
            if parent.is_symlink() || skills.is_symlink() {
                continue;
            }
            if let Ok(items) = fs::read_dir(&skills) {
                for entry in items.flatten().take(128) {
                    let folder_path = entry.path();
                    let file = folder_path.join("SKILL.md");
                    if folder_path.is_symlink() || file.is_symlink() || !file.is_file() {
                        continue;
                    }
                    found.push(json!({"kind":"skill","name":entry.file_name().to_string_lossy(),"path":file,"origin":h,"scope":scope}))
                }
            }
        }
        for (h, rel) in [
            ("claude", ".claude.json"),
            ("claude", ".mcp.json"),
            ("codex", ".codex/config.toml"),
            ("antigravity", ".gemini/antigravity/mcp_config.json"),
            ("opencode", ".config/opencode/opencode.json"),
            ("opencode", "opencode.json"),
            ("kimi", ".kimi/mcp.json"),
            ("dsh", ".dsh/mcp.json"),
        ] {
            let file = dir.join(rel);
            if file.is_symlink()
                || !file.is_file()
                || file.metadata().is_ok_and(|m| m.len() > 2_097_152)
            {
                continue;
            }
            let Ok(body) = fs::read_to_string(&file) else {
                continue;
            };
            let doc: Value = if rel.ends_with(".toml") {
                let Ok(table) = body.parse::<toml::Table>() else {
                    continue;
                };
                serde_json::to_value(table).unwrap_or_default()
            } else {
                let Ok(v) = serde_json::from_str(&body) else {
                    continue;
                };
                v
            };
            let mut groups = vec![&doc];
            if rel == ".claude.json" && !root.is_empty() {
                groups.push(&doc["projects"][root]);
            }
            for cfg in groups {
                for key in ["mcpServers", "mcp", "mcp_servers"] {
                    let Some(map) = cfg[key].as_object() else {
                        continue;
                    };
                    for (name, entry) in map {
                        let on = if entry["disabled"] == true
                            || list(&cfg["disabledMcpServers"]).iter().any(|x| x == name)
                        {
                            Some(false)
                        } else {
                            entry["enabled"].as_bool()
                        };
                        // Only offer a prefilled local path when the launch is self-contained.
                        // Never copy environment values, URL parameters or arguments out of a native config.
                        let path = s(&entry["command"]);
                        let simple = Path::new(path).is_absolute()
                            && entry.as_object().is_some_and(|fields| {
                                fields.keys().all(|k| {
                                    matches!(
                                        k.as_str(),
                                        "type" | "command" | "enabled" | "disabled"
                                    )
                                })
                            });
                        found.push(json!({"name":name,"kind":"mcp","path":file,"origin":h,"enabled":on,"program":simple.then_some(path),"scope":scope}));
                    }
                }
            }
        }
    }
    found.sort_by_key(|v| format!("{}:{}", v["origin"], v["name"]));
    found
}
fn targets(db: &Connection, item: &Value) -> Result<()> {
    let selected = list(&item["targets"]);
    ensure!(!selected.is_empty(), "请选择至少一个执行者");
    for h in selected {
        hub::agent(db, s(h))?;
        ensure!(item["op"] != "mcp" || h != "pi", "Pi RPC 当前不支持 MCP");
    }
    Ok(())
}
fn title(x: &Value) -> Result<&str> {
    let name = s(x).trim();
    ensure!(
        !name.is_empty() && name.len() <= 100 && !name.contains(char::is_control),
        "请输入有效名称"
    );
    Ok(name)
}
fn plan(db: &Connection, root: &str, v: &Value) -> Result<(Value, Value)> {
    let before = hub::config(db, root)?;
    let mut doc = before["doc"].clone();
    let op = s(&v["op"]);
    let mut conflicts = vec![];
    let mut preview = json!({"rev":before["rev"],"scope":root,"op":op,"change":v});
    let key = match op {
        "skill" | "mcp" => "extensions",
        "profile" => "profiles",
        "rule" => "rules",
        "routing" | "undo" => "",
        _ => bail!("未知配置"),
    };
    if op == "undo" {
        doc = db
            .query_row(
                "SELECT previous FROM hub_config WHERE root=? AND previous IS NOT NULL",
                [root],
                |r| r.get(0),
            )
            .context("没有可撤销的修改")?;
        preview["restore"] = json!({"profiles":doc["profiles"],"rules":doc["rules"],"preferred":doc["preferred"],"fallback":doc["fallback"],"classifier":doc["classifier"],"extensions":list(&doc["extensions"]).iter().map(|x|json!({"name":x["name"],"kind":x["kind"],"on":x["on"],"targets":x["targets"]})).collect::<Vec<_>>()});
    } else if op == "routing" {
        for k in ["preferred", "classifier", "fallback"] {
            let id = s(&v[k]);
            if !id.is_empty() {
                hub::agent(db, id)?;
            }
            doc[k] = json!(id);
        }
        ensure!(
            s(&v["fallback"]).is_empty() || v["allowFallback"] == true,
            "备用执行者须单独授权"
        );
    } else {
        let name = title(&v["name"])?;
        if !root.is_empty() {
            let global = hub::config(db, "")?;
            preview["globalRev"] = global["rev"].clone();
            if list(&global["doc"][key])
                .iter()
                .any(|x| x["name"] == name && x["kind"] == op)
                && v["remove"] != true
                && v["toggle"] != true
            {
                conflicts.push(format!("该项目将优先使用本地的 {name}，全局配置保持不变"));
            }
        }
        let mut items = list(&doc[key]).to_vec();
        let pos = items
            .iter()
            .position(|x| x["name"] == name && x["kind"] == op);
        if let Some(i) = pos {
            let old = items.remove(i);
            preview["before"] = json!({"title":name,"on":old["on"],"targets":old["targets"],"target":old["target"],"path":old["path"]});
            if v["remove"] != true && v["toggle"] != true {
                conflicts.push(format!("替换已有配置 {name}"));
            }
            if v["toggle"] == true {
                let mut item = old;
                item["on"] = json!(item["on"] != true);
                preview["on"] = item["on"].clone();
                items.insert(i, item);
            }
        } else {
            ensure!(
                v["toggle"] != true && v["remove"] != true,
                "配置已经改变，请刷新"
            )
        }
        if v["remove"] != true && v["toggle"] != true {
            let mut item = json!({"kind":op,"name":name,"on":true});
            if key == "extensions" {
                targets(db, v)?;
                for native in inventory(root) {
                    if native["kind"] == op
                        && s(&native["name"]).eq_ignore_ascii_case(name)
                        && (native["origin"] == "共享"
                            || list(&v["targets"]).contains(&native["origin"]))
                    {
                        conflicts.push(format!("{} 的同名配置保留原件", s(&native["origin"])));
                    }
                }
                let path = Path::new(s(&v["path"]));
                ensure!(
                    path.is_absolute() && path.is_file(),
                    "请选择本机文件的绝对路径"
                );
                item["path"] = json!(path);
                item["targets"] = v["targets"].clone();
                preview["source"] = json!(hub::fingerprint(path, &v["args"]));
                if op == "skill" {
                    ensure!(
                        path.file_name().is_some_and(|n| n == "SKILL.md")
                            && path.metadata()?.len() <= 65536,
                        "请选择 64 KiB 以内的 SKILL.md"
                    );
                    let body = fs::read_to_string(path)?;
                    ensure!(!body.trim().is_empty(), "技能文件为空");
                    preview["skill"] = json!(body);
                    item["body"] = json!(body);
                } else {
                    ensure!(
                        name.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                        "MCP 名称仅允许英文字母、数字、下划线和短横线"
                    );
                    ensure!(
                        v["args"].is_array()
                            && list(&v["args"])
                                .iter()
                                .all(|a| a.is_string() && !s(a).contains('\0')),
                        "请按行填写参数"
                    );
                    item["args"] = v["args"].clone();
                    item["source"] = preview["source"].clone();
                }
            } else {
                hub::agent(db, s(&v["target"]))?;
                item["target"] = v["target"].clone();
                if op == "rule" {
                    item["keyword"] = json!(name);
                } else {
                    for field in ["prompt", "model", "effort"] {
                        item[field] = json!(s(&v[field]));
                    }
                    item["access"] = json!(if v["access"] == "ask" { "ask" } else { "read" });
                    item["only"] = v["only"].clone();
                    crate::rounds::validate(
                        &json!({"harness":v["target"],"access":item["access"],"model":item["model"],"effort":item["effort"]}),
                        true,
                    )?;
                }
            }
            items.insert(pos.unwrap_or(0), item);
        }
        doc[key] = json!(items);
    }
    preview["conflicts"] = json!(conflicts);
    ensure!(doc.to_string().len() <= 1_048_576, "该范围的配置超过 1 MiB");
    Ok((preview, doc))
}
fn skill_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') || ('\u{4e00}'..='\u{9fff}').contains(&c)
}
fn skill_name(value: &Value) -> Result<&str> {
    let name = s(value).trim();
    ensure!(
        !name.is_empty() && name.chars().count() <= 64 && name != "." && name != "..",
        "请输入有效技能名"
    );
    ensure!(
        name.chars().all(skill_char) && !name.contains('/') && !name.contains('\\'),
        "技能名不能包含空格或路径符号"
    );
    Ok(name)
}
fn skill_root(origin: &str) -> Result<&'static str> {
    match origin {
        "codex" => Ok(".codex"),
        "claude" => Ok(".claude"),
        "共享" => Ok(".agents"),
        "opencode" => Ok(".opencode"),
        "antigravity" => Ok(".gemini/antigravity"),
        "kimi" => Ok(".kimi"),
        "pi" => Ok(".pi/agent"),
        "dsh" => Ok(".dsh"),
        _ => bail!("这个执行者没有技能目录"),
    }
}
fn scope_base(root: &str) -> Result<PathBuf> {
    if root.is_empty() {
        let home = std::env::var_os("HOME").context("找不到用户目录")?;
        return Ok(PathBuf::from(home));
    }
    let path = PathBuf::from(root);
    ensure!(path.is_absolute() && path.is_dir(), "请选择项目目录");
    Ok(path)
}
fn loads_skill(harness: &str, origin: &str) -> bool {
    if harness == "pi" {
        return false;
    }
    if origin == "共享" {
        return matches!(harness, "codex" | "claude");
    }
    origin == harness
        && matches!(
            harness,
            "codex" | "claude" | "opencode" | "antigravity" | "kimi" | "dsh"
        )
}
pub(crate) fn skill_mentions(db: &Connection, root: &str, harnesses: &[String]) -> Vec<Value> {
    let mut holders: std::collections::BTreeMap<String, BTreeSet<String>> = std::collections::BTreeMap::new();
    let mut copies = BTreeSet::new();
    let mut enabled = BTreeSet::new();
    for item in inventory(root) {
        if item["kind"] != "skill" {
            continue;
        }
        let origin = s(&item["origin"]);
        let name = s(&item["name"]);
        for harness in harnesses {
            if origin == harness || origin == "共享" {
                holders.entry(name.to_string()).or_default().insert(harness.clone());
            }
        }
    }
    if let Ok(cfg) = hub::effective(db, root) {
        for item in list(&cfg["doc"]["extensions"]) {
            if item["kind"] != "skill" {
                continue;
            }
            let name = s(&item["name"]);
            let targets: Vec<_> = list(&item["targets"]).iter().map(s).collect();
            for harness in harnesses {
                if targets.iter().any(|target| target == harness) {
                    holders.entry(name.to_string()).or_default().insert(harness.clone());
                    copies.insert(name.to_string());
                    if item["on"] == true {
                        enabled.insert(name.to_string());
                    }
                }
            }
        }
    }
    holders
        .into_iter()
        .map(|(name, set)| {
            json!({"name":name,"holders":set.into_iter().collect::<Vec<_>>(),"copy":copies.contains(&name),"enabled":enabled.contains(&name)})
        })
        .collect()
}
fn skill_tokens(prompt: &str) -> Vec<String> {
    let mut names = vec![];
    let mut boundary = true;
    let mut chars = prompt.chars().peekable();
    while let Some(ch) = chars.next() {
        if boundary && ch == '$' {
            let mut name = String::new();
            while chars.peek().copied().is_some_and(skill_char) {
                name.push(chars.next().unwrap());
            }
            let name = name.trim_end_matches('.').to_string();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
            boundary = false;
            continue;
        }
        boundary = ch.is_whitespace();
    }
    names
}
fn skill_body(db: &Connection, job: &Job, name: &str) -> Result<Option<String>> {
    let mut native: Option<(u8, String, String)> = None;
    for item in inventory(&job.cwd) {
        if item["kind"] != "skill" || s(&item["name"]) != name {
            continue;
        }
        let origin = s(&item["origin"]).to_string();
        let own = origin == job.harness;
        let shared = origin == "共享";
        if !own && !shared {
            continue;
        }
        let rank = match (s(&item["scope"]), own) {
            ("project", true) => 0,
            ("home", true) => 1,
            ("project", false) => 2,
            _ => 3,
        };
        if native.as_ref().is_none_or(|best| rank < best.0) {
            native = Some((rank, origin, s(&item["path"]).to_string()));
        }
    }
    if let Some((_, origin, path)) = native {
        if loads_skill(&job.harness, &origin) {
            return Ok(None);
        }
        return Ok(Some(read_skill(Path::new(&path))?));
    }
    let cfg = hub::effective(db, &job.cwd)?;
    for item in list(&cfg["doc"]["extensions"]) {
        if item["kind"] == "skill"
            && s(&item["name"]) == name
            && list(&item["targets"]).iter().any(|target| s(target) == job.harness)
        {
            let body = s(&item["body"]).to_string();
            return Ok((!body.trim().is_empty()).then_some(body));
        }
    }
    Ok(None)
}
fn read_skill(path: &Path) -> Result<String> {
    ensure!(path.is_file() && !path.is_symlink(), "找不到技能文件");
    ensure!(path.metadata()?.len() <= 65536, "技能文件超过 64 KiB");
    let body = fs::read_to_string(path)?;
    ensure!(!body.trim().is_empty(), "技能文件为空");
    Ok(body)
}
fn skill_home(root: &str, origin: &str, name: &str) -> Result<PathBuf> {
    let mut cursor = scope_base(root)?.canonicalize().context("找不到技能范围")?;
    let rel = Path::new(skill_root(origin)?).join("skills").join(name);
    for part in rel.components() {
        let std::path::Component::Normal(bit) = part else {
            bail!("技能路径无效");
        };
        cursor.push(bit);
        ensure!(!cursor.is_symlink(), "不跟随链接修改技能目录");
    }
    Ok(cursor)
}
fn native_plan(root: &str, change: &Value) -> Result<Value> {
    let op = s(&change["op"]);
    let name = skill_name(&change["name"])?;
    let origin = s(&change["origin"]);
    let _ = skill_root(origin)?;
    if op == "remove-native" {
        let folder = skill_home(root, origin, name)?;
        let file = folder.join("SKILL.md");
        let given = PathBuf::from(s(&change["path"]));
        ensure!(
            given.is_absolute() && given.is_file() && !given.is_symlink(),
            "找不到技能文件"
        );
        ensure!(
            file.is_file() && !file.is_symlink() && given.canonicalize()? == file.canonicalize()?,
            "技能目录已变化，请刷新"
        );
        let listed = inventory(root).into_iter().any(|item| {
            item["kind"] == "skill" && s(&item["name"]) == name && s(&item["origin"]) == origin
        });
        ensure!(listed, "技能目录已变化，请刷新");
        return Ok(json!({"op":op,"rev":0,"scope":root,"change":change,"dest":folder,"conflicts":[format!("将删除目录 {}", folder.display())]}));
    }
    ensure!(op == "install-native", "未知技能操作");
    let source = PathBuf::from(s(&change["path"]));
    let body = read_skill(&source)?;
    ensure!(source.is_absolute() && source.file_name().is_some_and(|n| n == "SKILL.md"), "请选择 SKILL.md");
    let dest_dir = skill_home(root, origin, name)?;
    let dest = dest_dir.join("SKILL.md");
    ensure!(!dest.is_symlink(), "不跟随链接写入技能");
    let replacing = dest.is_file();
    let mut conflicts = vec![];
    if replacing {
        conflicts.push(format!("将替换已有技能 {}", dest.display()));
    }
    Ok(json!({"op":op,"rev":0,"scope":root,"change":change,"dest":dest,"conflicts":conflicts,"skill":body}))
}
fn native_apply(root: &str, change: &Value) -> Result<()> {
    let preview = native_plan(root, change)?;
    if s(&change["op"]) == "remove-native" {
        let folder = PathBuf::from(s(&preview["dest"]));
        fs::remove_dir_all(&folder).with_context(|| format!("无法删除 {}", folder.display()))?;
        return Ok(());
    }
    let dest = PathBuf::from(s(&preview["dest"]));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&dest, s(&preview["skill"])).with_context(|| format!("无法写入 {}", dest.display()))?;
    Ok(())
}

pub(crate) fn manage(store: &mut Store, v: &Value) -> Result<Value> {
    let root = hub::root(v)?;
    if v["action"] == "settings" {
        return Ok(
            json!({"native":inventory(&root),"config":hub::config(&store.db,&root)?,"effective":hub::effective(&store.db,&root)?}),
        );
    }
    ensure!(
        matches!(s(&v["action"]), "preview" | "apply"),
        "未知管理操作"
    );
    let native_op = s(&v["change"]["op"]);
    if matches!(native_op, "install-native" | "remove-native") {
        let preview = native_plan(&root, &v["change"])?;
        if v["action"] == "preview" {
            return Ok(preview);
        }
        ensure!(preview == v["preview"], "原配置或文件已更新，请重新预览");
        ensure!(v["confirm"] == true, "需要确认后才能修改技能目录");
        native_apply(&root, &v["change"])?;
        return Ok(json!({"ok":true}));
    }
    let db = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let change = &v["change"];
    let (preview, doc) = plan(&db, &root, change)?;
    if v["action"] == "preview" {
        return Ok(preview);
    }
    ensure!(preview == v["preview"], "原配置或文件已更新，请重新预览");
    ensure!(
        list(&preview["conflicts"]).is_empty() || v["confirm"] == true,
        "存在同名配置，需确认"
    );
    let initial = hub::config(&db, &root)?;
    db.execute("INSERT INTO hub_config VALUES (?,1,?,?) ON CONFLICT(root) DO UPDATE SET previous=CASE WHEN ? THEN NULL ELSE hub_config.doc END,rev=rev+1,doc=excluded.doc",params![root,doc,initial["doc"],change["op"]=="undo"])?;
    db.commit()?;
    Ok(json!({"ok":true}))
}
fn selected<'a>(config: &'a Value, j: &Job) -> Result<Vec<&'a Value>> {
    let mut active = vec![];
    let doc = &config["doc"];
    let mut only = None;
    if !s(&j.options["profile"]).is_empty() {
        let p = list(&doc["profiles"])
            .iter()
            .find(|p| p["name"] == j.options["profile"] && p["target"] == j.harness)
            .context("执行者配置已变更，请重新选择")?;
        only = p["only"].as_array();
        active.push(p);
    }
    for e in list(&doc["extensions"]) {
        if e["on"] == true
            && list(&e["targets"]).iter().any(|h| h == &j.harness)
            && only.is_none_or(|names| names.contains(&e["name"]))
        {
            active.push(e)
        }
    }
    Ok(active)
}
pub fn instructions(db: &Connection, j: &Job) -> Result<Vec<Value>> {
    let cfg = hub::effective(db, &j.cwd)?;
    let mut result = vec![];
    let mut attached = BTreeSet::new();
    for (i, e) in selected(&cfg, j)?.iter().enumerate() {
        let body = match s(&e["kind"]) {
            "profile" => s(&e["prompt"]).to_owned(),
            "skill" => s(&e["body"]).to_owned(),
            "mcp" if j.options["access"] == "ask" && hub::native(&j.harness) => format!(
                "用户启用的 MCP 服务 {}，使用 legato_mcp 列出工具或申请一次调用。",
                s(&e["name"])
            ),
            _ => continue,
        };
        if !body.is_empty() {
            if e["kind"] == "skill" {
                attached.insert(s(&e["name"]).to_string());
            }
            result.push(json!({"key":format!("m:hub-{}-{i}",j.harness),"rev":cfg["rev"],"harness":"Legato","role":"instruction","title":e["name"],"body":body,"seq":0}));
        }
    }
    for name in skill_tokens(&j.prompt) {
        if attached.contains(&name) {
            continue;
        }
        if let Some(body) = skill_body(db, j, &name)? {
            attached.insert(name.clone());
            result.push(json!({"key":format!("m:once-{}-{name}",j.harness),"rev":cfg["rev"],"harness":"Legato","role":"instruction","title":name,"body":body,"seq":0}));
        }
    }
    Ok(result)
}
pub fn servers(ctx: &ContextRun<'_>) -> Result<Vec<Value>> {
    if ctx.job.options["access"] != "ask"
        || ctx.job.options["classify"] == true
        || ctx.job.options["extract"] == true
    {
        return Ok(vec![]);
    }
    let cfg = hub::effective(&ctx.db.db, &ctx.job.cwd)?;
    let mut servers = vec![];
    for e in selected(&cfg, ctx.job)? {
        if e["kind"] != "mcp" {
            continue;
        }
        ensure!(
            hub::fingerprint(Path::new(s(&e["path"])), &e["args"]) == s(&e["source"]),
            "MCP 文件已改变，需重新预览并确认"
        );
        servers.push(json!({"name":e["name"],"command":e["path"],"args":e["args"],"env":[]}));
    }
    Ok(servers)
}
pub fn call(ctx: &mut ContextRun<'_>, args: &Value) -> Result<String> {
    let target = servers(ctx)?
        .into_iter()
        .find(|m| m["name"] == args["server"])
        .context("该服务未获授权")?;
    let mut cmd = std::process::Command::new(s(&target["command"]));
    cmd.args(list(&target["args"]).iter().map(s))
        .current_dir(&ctx.job.cwd);
    let tmp = tempfile::tempdir()?;
    let mut p = Process::start(
        crate::workspace::candidate_command(&tmp.path().canonicalize()?, cmd)?
            .current_dir(&ctx.job.cwd),
    )?;
    fn request(
        p: &mut Process,
        ctx: &mut ContextRun<'_>,
        id: i64,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        p.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            ctx.check()?;
            if let Some(m) = p.poll(Duration::from_millis(120))?
                && m["id"] == id
                && m.get("method").is_none()
            {
                ensure!(
                    m["error"].is_null() && m["result"]["isError"] != true,
                    "MCP 调用未完成"
                );
                return Ok(m["result"].clone());
            }
        }
        bail!("MCP 服务响应超时")
    }
    request(
        &mut p,
        ctx,
        1,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"legato","version":env!("CARGO_PKG_VERSION")}}),
    )?;
    p.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    let result = if s(&args["tool"]).is_empty() {
        request(&mut p, ctx, 2, "tools/list", json!({}))?
    } else {
        let input: Value = serde_json::from_str(s(&args["input"])).context("请输入 JSON 参数")?;
        ensure!(input.is_object(), "参数格式不正确");
        request(
            &mut p,
            ctx,
            2,
            "tools/call",
            json!({"name":args["tool"],"arguments":input}),
        )?
    };
    let body = result.to_string();
    ensure!(body.len() <= 196608, "服务响应过长");
    Ok(body)
}
