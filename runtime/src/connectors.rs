//! ACP and Pi use fresh processes and receive the exact selected transcript.
// A native id alone never implies that a previous agent can resume a thread.
use crate::{
    adapter::{Adapter, ContextRun, Reply},
    db::Plan,
    hub::{list, s},
    probe::{Report, model},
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
    let (mut cmd, scratch) = controlled(entry, cwd)?;
    Ok(Link {
        p: Process::start(&mut cmd)?,
        _scratch: scratch,
    })
}
fn controlled(entry: &Value, cwd: &Path) -> Result<(Command, tempfile::TempDir)> {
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
    Ok((cmd, scratch))
}
// Standalone CLI report, available with Google sign-in on agy >= 1.5.22.
// Never fall back to a prompt or the interactive /usage UI.
fn agy_usage(entry: &Value, cwd: &Path) -> Result<Value> {
    let usage = json!({"id":"antigravity","path":entry["path"],"args":["usage","--json"]});
    let (mut cmd, _scratch) = controlled(&usage, cwd)?;
    cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .env("BROWSER", "/usr/bin/false");
    crate::quota::command_json(&mut cmd, Duration::from_secs(5))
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
fn model_option(source: &Value) -> Option<&Value> {
    list(&source["configOptions"])
        .iter()
        .find(|v| v["category"] == "model" || v["id"] == "model")
}

fn effort_option(source: &Value) -> Option<&Value> {
    list(&source["configOptions"]).iter().find(|v| {
        !s(&v["id"]).is_empty()
            && (v["category"] == "thought_level"
                || matches!(s(&v["id"]), "thought_level" | "reasoning_effort" | "effort"))
    })
}

fn options(option: &Value) -> impl Iterator<Item = &Value> {
    list(&option["options"]).iter().flat_map(|g| {
        if g["options"].is_array() {
            list(&g["options"])
        } else {
            std::slice::from_ref(g)
        }
    })
}

fn current_model(session: &Value) -> &str {
    model_option(session)
        .and_then(|opt| opt["currentValue"].as_str())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| s(&session["models"]["currentModelId"]))
}

fn declared_levels(model: &Value) -> Option<&Vec<Value>> {
    model["supportedReasoningEfforts"]
        .as_array()
        .or_else(|| model["supportedEffortLevels"].as_array())
}

fn allows_level(model: &Value, level: &str) -> bool {
    declared_levels(model).is_none_or(|levels| {
        levels
            .iter()
            .any(|v| v == level || v["reasoningEffort"] == level)
    })
}

fn acp_models(session: &Value) -> Vec<Value> {
    let opt = model_option(session).unwrap_or(&Value::Null);
    let current = current_model(session);
    let available = list(&session["models"]["availableModels"]);
    let mut rows = Vec::new();
    // Some servers return the same model in both representations. Keep its
    // metadata and associate only the active model with session-wide levels.
    for (raw, id) in available
        .iter()
        .map(|v| (v, &v["modelId"]))
        .chain(options(opt).map(|v| (v, &v["value"])))
    {
        if s(id).is_empty() || rows.iter().any(|v: &Value| v["id"] == *id) {
            continue;
        }
        let variant = options(opt).find(|v| v["value"] == *id).unwrap_or(raw);
        let active = if current.is_empty() {
            raw["isDefault"] == true
        } else {
            id == current
        };
        let per_model = effort_option(variant).or_else(|| effort_option(raw));
        let session_effort = effort_option(session).filter(|_| active);
        let option = per_model.or(session_effort);
        // A session-wide control may list more choices than this model accepts.
        // A model switch can also return a new control with different choices.
        let levels = if let Some(opt) = option {
            json!(
                options(opt)
                    .map(|v| s(&v["value"]))
                    .filter(|v| allows_level(variant, v) && allows_level(raw, v))
                    .collect::<Vec<_>>()
            )
        } else if !active
            && !opt.is_null()
            && let Some(levels) = declared_levels(variant).or_else(|| declared_levels(raw))
        {
            json!(levels)
        } else {
            json!([])
        };
        let title = if raw["name"].is_string() {
            &raw["name"]
        } else {
            &variant["name"]
        };
        let mut row = model(raw, id.clone(), title, levels);
        row["isDefault"] = json!(active);
        if let Some(opt) = option
            && list(&row["levels"]).contains(&opt["currentValue"])
        {
            row["defaultEffort"] = opt["currentValue"].clone();
        }
        rows.push(row);
    }
    rows
}

fn effort_config<'a>(
    session: &'a Value,
    updated: &'a Value,
    model: &str,
    level: &str,
) -> Result<&'a str> {
    let id = if model.is_empty() {
        current_model(session)
    } else {
        model
    };
    let variant = model_option(session).and_then(|o| options(o).find(|v| v["value"] == id));
    let raw = list(&session["models"]["availableModels"])
        .iter()
        .find(|m| m["modelId"] == id);
    let opt = if updated["configOptions"].is_array() {
        effort_option(updated)
    } else {
        variant
            .and_then(effort_option)
            .or_else(|| raw.and_then(effort_option))
            .or_else(|| effort_option(session))
    }
    .context("执行者没有提供推理强度设置，请重新检查连接")?;
    ensure!(
        options(opt).any(|v| v["value"] == level)
            && variant.is_none_or(|v| allows_level(v, level))
            && raw.is_none_or(|v| allows_level(v, level)),
        "当前模型不支持所选推理强度，请重新选择"
    );
    Ok(s(&opt["id"]))
}

pub(crate) fn probe(entry: &Value, report: &mut Report) -> Result<Value> {
    let pi = entry["protocol"] == "rpc";
    let command = if entry["custom"] == true {
        "自定义 ACP 入口".into()
    } else {
        format!(
            "{} {}",
            Path::new(s(&entry["path"]))
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default(),
            list(&entry["args"])
                .iter()
                .map(s)
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    report.begin("service", command);
    let dir = tempfile::tempdir()?;
    let cwd = dir.path().canonicalize()?;
    let mut link = start(entry, &cwd)?;
    let p = &mut link.p;
    report.pass(
        "",
        json!({"stdin":"open","stdout":"open"}),
        "已启动本机进程，输入输出管道已打开",
    );
    if pi {
        report.begin("state", "get_state");
        let state = pi_cmd(p, "get_state", json!({}))?;
        report.pass(
            "",
            json!({"id":"get_state","success":true}),
            "已匹配 Pi RPC 响应",
        );
        report.begin("available", "get_available_models");
        let result = pi_cmd(p, "get_available_models", json!({}))?;
        let rows = list(&result["models"]);
        report.evidence(json!({"success":true,"count":rows.len()}));
        ensure!(!rows.is_empty(), "未返回可用模型");
        report.pass(
            "",
            json!({"success":true,"count":rows.len()}),
            "已读取服务商模型列表",
        );
        report.begin("models", "data.models[] → provider / id");
        let mut models: Vec<Value> = rows
            .iter()
            .filter(|m| !s(&m["id"]).is_empty() && !s(&m["provider"]).is_empty())
            .map(|m| {
                let mut row = model(
                    m,
                    json!(format!("{}/{}", s(&m["provider"]), s(&m["id"]))),
                    &m["name"],
                    json!([]),
                );
                row["isDefault"] = json!(
                    m["provider"] == state["model"]["provider"] && m["id"] == state["model"]["id"]
                );
                row
            })
            .collect();
        report.catalog(&mut models, false)?;
        let mut cap = json!({"state":"ready","models":models,"protocol":"rpc"});
        drop(link);
        crate::quota::external(&mut cap, "pi", &state["model"]);
        return Ok(cap);
    }
    report.begin("acp", "initialize  { protocolVersion: 1 }");
    let data = init(p, false)?;
    if entry["id"] == "dsh" {
        let name = s(&data["agentInfo"]["name"]).to_lowercase();
        ensure!(
            name.contains("deepseek") || name.contains("dsh"),
            "当前 dsh 入口未识别为 DeepSeek Harness"
        );
    }
    let version = s(&data["agentInfo"]["version"]);
    report.pass(
        version,
        json!({"id":1,"protocolVersion":1,"version":version}),
        "已匹配响应编号，双方均支持 ACP 1",
    );
    let mut cap = json!({"state":"ready","protocol":"acp","version":version,"name":data["agentInfo"]["name"],"load":data["agentCapabilities"]["loadSession"]});
    report.begin("session", "session/new  { mcpServers: [] }");
    let sess = new_session(p, &cwd, &[])?;
    report.pass(
        "",
        json!({"id":2,"sessionIdPresent":true}),
        "已创建空白会话，已收到会话编号",
    );
    report.begin("models", "session/new → availableModels / configOptions");
    if let Some(option) = model_option(&sess) {
        cap["modelOption"] = option["id"].clone();
    }
    let mut models = acp_models(&sess);
    // ACP permits a server to offer a single default without publishing a catalog.
    report.catalog(&mut models, true)?;
    cap["models"] = json!(models);
    drop(link);
    if entry["id"] == "antigravity" {
        if let Ok(report) = agy_usage(entry, &cwd) {
            crate::quota::antigravity(&mut cap, &report)
        }
    } else {
        crate::quota::external(&mut cap, s(&entry["id"]), &Value::Null);
    }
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
        let updated = if model.is_empty() {
            Value::Null
        } else if let Some(option) = model_option(&session) {
            rpc(
                p,
                3,
                "session/set_config_option",
                json!({"sessionId":sid,"configId":option["id"],"value":model}),
            )?
        } else {
            rpc(
                p,
                3,
                "session/set_model",
                json!({"sessionId":sid,"modelId":model}),
            )?
        };
        let effort = s(&ctx.job.options["effort"]);
        if !effort.is_empty() {
            // Model switches may replace the entire set of configuration options.
            let option = effort_config(&session, &updated, model, effort)?;
            rpc(
                p,
                5,
                "session/set_config_option",
                json!({"sessionId":sid,"configId":option,"value":effort}),
            )?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_session_levels_cannot_widen_an_inherited_models_capabilities() {
        let mut session = json!({
            "models":{"currentModelId":"a","availableModels":[
                {"modelId":"a","supportedReasoningEfforts":[{"reasoningEffort":"high"}]},
                {"modelId":"b","supportedEffortLevels":[]}
            ]},
            "configOptions":[{"id":"effort","options":[{"value":"high"},{"value":"xhigh"}]}]
        });
        assert_eq!(acp_models(&session)[0]["levels"], json!(["high"]));
        assert!(effort_config(&session, &Value::Null, "", "xhigh").is_err());
        assert!(effort_config(&session, &session, "b", "high").is_err());
        assert_eq!(
            effort_config(&session, &Value::Null, "", "high").unwrap(),
            "effort"
        );
        session["configOptions"] = json!([]);
        assert_eq!(acp_models(&session)[0]["levels"], json!([]));
    }

    #[test]
    fn acp_effort_is_scoped_to_the_model_and_checked_after_switching() {
        let session = json!({
            "models":{"availableModels":[{"modelId":"a","name":"A"},{"modelId":"b","name":"B"}]},
            "configOptions":[
                {"category":"model","id":"engine","currentValue":"a","options":[
                    {"options":[{"value":"a"},{"value":"b","supportedEffortLevels":["high","xhigh"]},{"value":"c"}]}
                ]},
                {"category":"thought_level","id":"thinking","currentValue":"high","options":[{"value":"low"},{"value":"high"}]}
            ]
        });
        let rows = acp_models(&session);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["defaultEffort"], "high");
        assert_eq!(rows[0]["levels"], json!(["low", "high"]));
        assert_eq!(rows[1]["levels"], json!(["high", "xhigh"]));
        assert_eq!(rows[2]["levels"], json!([]));
        let updated = json!({"configOptions":[{"id":"effort","options":[{"value":"xhigh"}]}]});
        assert_eq!(
            effort_config(&session, &updated, "b", "xhigh").unwrap(),
            "effort"
        );
        assert!(effort_config(&session, &updated, "b", "high").is_err());
        assert!(effort_config(&session, &Value::Null, "a", "xhigh").is_err());
    }
}
