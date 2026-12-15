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
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn inventory(root: &str) -> Vec<Value> {
    let mut found = vec![];
    let mut bases = vec![];
    if let Some(home) = std::env::var_os("HOME") {
        bases.push(PathBuf::from(home));
    }
    if !root.is_empty() {
        bases.push(PathBuf::from(root));
    }
    for dir in bases {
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
            if let Ok(items) = fs::read_dir(parent.join("skills")) {
                for entry in items.flatten().take(128) {
                    let file = entry.path().join("SKILL.md");
                    if file.is_file() {
                        found.push(json!({"kind":"skill","name":entry.file_name().to_string_lossy(),"path":file,"origin":h}))
                    }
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
                        found.push(json!({"name":name,"kind":"mcp","path":file,"origin":h,"enabled":on,"program":simple.then_some(path)}));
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
            result.push(json!({"key":format!("m:hub-{}-{i}",j.harness),"rev":cfg["rev"],"harness":"Legato","role":"instruction","title":e["name"],"body":body,"seq":0}));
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
