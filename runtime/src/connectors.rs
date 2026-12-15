//! ACP and Pi use fresh processes and receive the exact selected transcript.
// A native id alone never implies that a previous agent can resume a thread.
use crate::{
    adapter::{Adapter, ContextRun, Reply},
    db::Plan,
    hub::{list, s},
    transport::Process,
    workspace,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
pub struct External(pub Value);
struct Link {
    p: Process,
    _scratch: tempfile::TempDir,
}
fn start(entry: &Value, cwd: &Path) -> Result<Link> {
    let scratch = tempfile::tempdir()?;
    let tmp = scratch.path().canonicalize()?;
    let path = Path::new(s(&entry["path"]));
    ensure!(path.is_absolute() && path.is_file(), "没有可调用的入口");
    ensure!(cfg!(target_os = "macos"), "当前平台没有受控的本地运行环境");
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    // Allow only session scratch space and each known CLI's own state directories.
    let mut roots = vec![tmp.clone()];
    if let Some(home) = std::env::var_os("HOME") {
        let dirs: &[&str] = match s(&entry["id"]) {
            "antigravity" => &[
                ".gemini/antigravity-cli",
                ".gemini/antigravity",
                "Library/Caches/antigravity",
            ],
            "kimi" => &[".kimi"],
            "pi" => &[".pi/agent"],
            "opencode" => &[
                ".local/share/opencode",
                ".local/state/opencode",
                ".cache/opencode",
                ".config/opencode",
            ],
            "dsh" => &[".dsh", ".deepseek"],
            _ => &[],
        };
        for rel in dirs {
            let dir = Path::new(&home).join(rel);
            if dir.ancestors().all(|p| !p.is_symlink())
                && !cwd.starts_with(&dir)
                && !dir.starts_with(cwd)
            {
                roots.push(dir);
            }
        }
    }
    let mut policy = String::from(
        "(version 1)(allow default)(deny file-write*)(allow file-write* (literal \"/dev/null\")",
    );
    for (i, root) in roots.iter().enumerate() {
        cmd.arg("-D").arg(format!("AREA{i}={}", root.display()));
        policy.push_str(&format!(" (subpath (param \"AREA{i}\"))"));
    }
    policy.push(')');
    if std::env::var_os("LEGATO_LOOPBACK_ONLY").is_some() {
        policy.push_str(r#"(deny network*)(allow network-bind network-inbound (local tcp "localhost:*"))(allow network-outbound (remote tcp "localhost:*"))(deny process-exec (literal "/usr/bin/security"))"#);
    }
    cmd.arg("-p")
        .arg(policy)
        .arg(path)
        .args(list(&entry["args"]).iter().map(s))
        .current_dir(cwd)
        .env("TMPDIR", &tmp)
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .env("NO_COLOR", "1")
        .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
        .env_remove("LEGATO_HOME")
        .env_remove("LEGATO_RUNTIME")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH");
    let mut dirs = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect::<Vec<_>>();
    dirs.extend([
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
        "/usr/bin".into(),
    ]);
    cmd.env("PATH", std::env::join_paths(dirs)?);
    Ok(Link {
        p: Process::start(&mut cmd)?,
        _scratch: scratch,
    })
}
fn rpc(p: &mut Process, id: i64, method: &str, params: Value) -> Result<Value> {
    p.send(json!({"jsonrpc":"2.0","method":method,"id":id,"params":params}))?;
    let deadline =
        Instant::now() + Duration::from_secs(if method == "session/new" { 60 } else { 15 });
    loop {
        let m = p
            .poll(deadline.saturating_duration_since(Instant::now()))?
            .context("协议握手超时")?;
        if m["method"].is_string() {
            if !m["id"].is_null() {
                reject(p, &m["id"])?;
            }
        } else if m["id"] == id {
            if !m["error"].is_null() {
                let reason = m["error"].to_string().to_lowercase();
                if m["error"]["code"] == -32000
                    || ["auth", "login", "sign in", "credential", "登录", "api key"]
                        .iter()
                        .any(|x| reason.contains(x))
                {
                    bail!("请在本机原生工具完成登录")
                }
                bail!("执行者拒绝 {method}，请检查版本或本机配置")
            }
            return Ok(m["result"].clone());
        }
        ensure!(Instant::now() < deadline, "协议握手超时")
    }
}
fn reject(p: &mut Process, id: &Value) -> Result<()> {
    p.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client operation"}}))
}
fn init(p: &mut Process, write: bool) -> Result<Value> {
    let r = rpc(
        p,
        1,
        "initialize",
        json!({"protocolVersion":1,"clientInfo":{"name":"legato","version":env!("CARGO_PKG_VERSION")},"clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":write},"terminal":false}}),
    )?;
    ensure!(r["protocolVersion"] == 1, "不兼容的 ACP 版本");
    Ok(r)
}
fn new_session(p: &mut Process, cwd: &Path, servers: &[Value]) -> Result<Value> {
    let v = rpc(p, 2, "session/new", json!({"cwd":cwd,"mcpServers":servers}))?;
    ensure!(!s(&v["sessionId"]).is_empty(), "缺少 ACP 会话标识");
    Ok(v)
}
fn pi_cmd(p: &mut Process, cmd: &str, mut v: Value) -> Result<Value> {
    v["id"] = json!(cmd);
    v["type"] = json!(cmd);
    p.send(v)?;
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let m = p
            .poll(end.saturating_duration_since(Instant::now()))?
            .context("Pi RPC 超时")?;
        if m["id"] == cmd {
            ensure!(m["success"] == true, "Pi 无法处理 {cmd}");
            return Ok(m["data"].clone());
        }
        ensure!(Instant::now() < end, "Pi RPC 超时");
    }
}
pub fn probe(entry: &Value) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    let cwd = dir.path().canonicalize()?;
    let mut link = start(entry, &cwd)?;
    let p = &mut link.p;
    if entry["protocol"] == "rpc" {
        pi_cmd(p, "get_state", json!({}))?;
        let result = pi_cmd(p, "get_available_models", json!({}))?;
        let models:Vec<Value>=list(&result["models"]).iter().map(|m|json!({"id":format!("{}/{}",s(&m["provider"]),s(&m["id"])),"title":m["name"],"levels":[]})).collect();
        return Ok(
            json!({"state":if models.is_empty(){"login"}else{"ready"},"models":models,"protocol":"rpc"}),
        );
    }
    let data = init(p, false)?;
    if entry["id"] == "dsh" {
        let name = s(&data["agentInfo"]["name"]).to_lowercase();
        ensure!(
            name.contains("deepseek") || name.contains("dsh"),
            "请确认 dsh 入口属于 DeepSeek Harness"
        );
    }
    let mut cap = json!({"state":"ready","protocol":"acp","version":data["agentInfo"]["version"],"name":data["agentInfo"]["name"],"load":data["agentCapabilities"]["loadSession"],"models":[]});
    let sess = match new_session(p, &cwd, &[]) {
        Ok(x) => x,
        Err(e) => {
            cap["state"] = json!(if e.to_string().contains("登录") {
                "login"
            } else {
                "blocked"
            });
            cap["reason"] = json!(e.to_string());
            return Ok(cap);
        }
    };
    let mut models: Vec<Value> = list(&sess["models"]["availableModels"])
        .iter()
        .map(|m| json!({"id":m["modelId"],"title":m["name"],"levels":[]}))
        .collect();
    if let Some(option) = list(&sess["configOptions"])
        .iter()
        .find(|m| m["category"] == "model" || m["id"] == "model")
    {
        cap["modelOption"] = option["id"].clone();
        for val in list(&option["options"]) {
            if val["value"].is_string() && !models.iter().any(|m| m["id"] == val["value"]) {
                models.push(json!({"id":val["value"],"title":val["name"],"levels":[]}))
            }
        }
    }
    cap["models"] = json!(models);
    Ok(cap)
}
impl Adapter for External {
    fn source(&self) -> Result<String> {
        Ok(crate::hub::fingerprint(
            Path::new(s(&self.0["path"])),
            &self.0["args"],
        ))
    }
    fn run(&self, ctx: &mut ContextRun<'_>, plan: &Plan) -> Result<Reply> {
        let root = Path::new(&ctx.job.cwd);
        let mut link = start(&self.0, root)?;
        let p = &mut link.p;
        let model = s(&ctx.job.options["model"]);
        let query = plan.quoted_prompt(&ctx.job.prompt);
        ctx.check()?;
        if self.0["protocol"] == "rpc" {
            return pi(p, ctx, &query, model);
        }
        let write = ctx.job.options["access"] == "ask"
            && !ctx.job.plan_mode
            && !root.starts_with(ctx.db.home.join("scratch"));
        init(p, write)?;
        let servers = crate::resources::servers(ctx)?;
        let session = new_session(p, root, &servers)?;
        let sid = &session["sessionId"];
        if !model.is_empty() {
            if let Some(option) = list(&session["configOptions"])
                .iter()
                .find(|v| v["category"] == "model" || v["id"] == "model")
            {
                rpc(
                    p,
                    3,
                    "session/set_config_option",
                    json!({"sessionId":sid,"configId":option["id"],"value":model}),
                )?;
            } else {
                rpc(
                    p,
                    3,
                    "session/set_model",
                    json!({"sessionId":sid,"modelId":model}),
                )?;
            }
        }
        ctx.check()?;
        ctx.event("native", sid)?;
        ctx.sent = true;
        p.send(json!({"jsonrpc":"2.0","id":4,"method":"session/prompt","params":{"sessionId":sid,"prompt":[{"type":"text","text":query}]}}))?;
        let mut body = String::new();
        loop {
            let msg = match ctx.receive(p) {
                Ok(m) => m,
                Err(e) => {
                    let _=p.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
                    return Err(e);
                }
            };
            let params = &msg["params"];
            if msg.get("method").is_none() && msg["id"] == 4 {
                if !msg["error"].is_null() {
                    let err = msg["error"].to_string().to_lowercase();
                    ctx.terminal_error = true;
                    if err.contains("quota") || err.contains("rate_limit") {
                        bail!("执行者额度受限")
                    }
                    bail!("执行者拒绝了本轮请求，请检查登录与模型")
                }
                let result = &msg["result"];
                ensure!(
                    result["stopReason"] == "end_turn",
                    "执行未正常结束，请核对原生记录"
                );
                if let Some(n) = result["usage"]["totalTokens"].as_i64() {
                    ctx.event("usage", &json!({"total":n}))?;
                }
                ensure!(!body.trim().is_empty(), "执行者没有返回可读内容");
                return Ok(Reply {
                    native: s(sid).into(),
                    text: body,
                });
            }
            if params["sessionId"] != *sid {
                if !msg["id"].is_null() {
                    reject(p, &msg["id"])?
                }
                continue;
            }
            match s(&msg["method"]) {
                "session/update" => {
                    let update = &params["update"];
                    match s(&update["sessionUpdate"]){
        "agent_message_chunk" if update["content"]["type"]=="text"=>{
         let text=s(&update["content"]["text"]);body.push_str(text);
         ensure!(body.len()<=4*1024*1024,"回复过长");
         ctx.event("delta",&json!(text))?;
        }
        "tool_call"|"tool_call_update"=>ctx.event("action",&json!({"label":update["title"].as_str().unwrap_or("原生工具"),"key":update["toolCallId"],"status":update["status"]}))?,
        "usage_update"=>ctx.event("context_usage",&json!({"used":update["used"],"limit":update["size"]}))?,
        _=>{}
       }
                }
                "session/request_permission" => {
                    let req = &msg["id"];
                    let call = &params["toolCall"];
                    let deny = json!({"outcome":"cancelled"});
                    let option = list(&params["options"])
                        .iter()
                        .find(|v| v["kind"] == "allow_once" && v["optionId"].is_string());
                    if let Some(opt) = option.filter(|_| {
                        matches!(s(&call["kind"]), "read" | "search" | "think")
                            && ctx.job.options["classify"] != true
                    }) {
                        let fields = json!({"id":"decision","question":format!("允许在本轮使用一次读取工具「{}」？",s(&call["title"])),"options":[{"label":"批准"},{"label":"拒绝"}],"multi":false,"free":false,"kind":"read","cwd":root});
                        ctx.respond(p,&req.to_string(),&[fields],|a|json!({"jsonrpc":"2.0","id":req,"result":{"outcome":if a["decision"][0]=="批准"{json!({"outcome":"selected","optionId":opt["optionId"]})}else{deny}}}))?;
                    } else {
                        p.send(json!({"jsonrpc":"2.0","id":req,"result":{"outcome":deny}}))?;
                    }
                }
                "fs/read_text_file" | "fs/write_text_file" => {
                    let f = Path::new(s(&params["path"]));
                    let rel = f
                        .strip_prefix(root)
                        .ok()
                        .and_then(Path::to_str)
                        .unwrap_or("");
                    let result = if msg["method"] == "fs/read_text_file" {
                        workspace::execute(
                            ctx,
                            p,
                            &msg["id"].to_string(),
                            "legato_read",
                            &json!({"path":rel}),
                        )
                    } else if write && params["content"].is_string() {
                        let old = workspace::read(root, rel).unwrap_or_default();
                        workspace::execute(
                            ctx,
                            p,
                            &msg["id"].to_string(),
                            "legato_edit",
                            &json!({"path":rel,"old":old,"new":params["content"]}),
                        )
                    } else {
                        Err(anyhow::anyhow!("仅允许读取"))
                    };
                    let mut reply = json!({"jsonrpc":"2.0","id":msg["id"]});
                    if let Ok(v) = result
                        && v["ok"] == true
                    {
                        reply["result"] = if msg["method"] == "fs/read_text_file" {
                            json!({"content":v["text"]})
                        } else {
                            json!({})
                        }
                    } else {
                        reply["error"] =
                            json!({"code":-32001,"message":"File operation denied or unavailable"})
                    }
                    p.send(reply)?;
                }
                _ => {
                    if !msg["id"].is_null() {
                        reject(p, &msg["id"])?
                    }
                }
            }
        }
    }
}
fn pi(p: &mut Process, ctx: &mut ContextRun<'_>, text: &str, model: &str) -> Result<Reply> {
    let state = pi_cmd(p, "get_state", json!({}))?;
    if !model.is_empty() {
        let (provider, id) = model.split_once('/').context("Pi 模型缺少 provider")?;
        pi_cmd(p, "set_model", json!({"provider":provider,"modelId":id}))?;
    }
    ctx.check()?;
    ctx.sent = true;
    p.send(json!({"id":"turn","type":"prompt","message":text}))?;
    let mut body = String::new();
    loop {
        let msg = match ctx.receive(p) {
            Ok(m) => m,
            Err(e) => {
                let _ = p.send(json!({"type":"abort"}));
                return Err(e);
            }
        };
        match s(&msg["type"]) {
            "response" if msg["success"] == false => {
                ctx.terminal_error = true;
                bail!("Pi 拒绝请求，请检查登录和模型")
            }
            "message_update" if msg["assistantMessageEvent"]["type"] == "text_delta" => {
                let delta = &msg["assistantMessageEvent"]["delta"];
                body.push_str(s(delta));
                ctx.event("delta", delta)?;
            }
            "message_end" if msg["message"]["role"] == "assistant" => {
                let m = &msg["message"];
                if matches!(s(&m["stopReason"]), "error" | "aborted") {
                    ctx.terminal_error = true;
                    bail!("Pi 推理失败或已取消")
                }
                if let Some(n) = m["usage"]["totalTokens"].as_i64() {
                    ctx.event("usage", &json!({"total":n}))?
                }
                if body.is_empty() {
                    for c in list(&m["content"]) {
                        if c["type"] == "text" {
                            body.push_str(s(&c["text"]))
                        }
                    }
                }
            }
            "agent_end" => {
                ensure!(!body.is_empty(), "Pi 没有返回文本");
                return Ok(Reply {
                    native: state["sessionId"].as_str().unwrap_or("pi-rpc").into(),
                    text: body,
                });
            }
            _ => {}
        }
    }
}
