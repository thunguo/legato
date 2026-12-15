use crate::{
    adapter::{Adapter, ContextRun, Reply, source},
    db::Plan,
    transport::Process,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Command};

pub struct Codex {
    pub cli: PathBuf,
}

fn request(
    ctx: &mut ContextRun<'_>,
    p: &mut Process,
    id: i64,
    method: &str,
    params: Value,
) -> Result<Value> {
    p.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
    loop {
        let msg = ctx.receive(p)?;
        if msg.get("method").is_some() {
            if msg.get("id").is_some() {
                deny(p, &msg)?;
            }
            continue;
        }
        if msg["id"] != id {
            continue;
        }
        if msg.get("error").is_some_and(|e| !e.is_null()) {
            ctx.terminal_error = true;
            bail!("Codex 拒绝 {method}，请核对版本、原生会话或登录状态")
        }
        return msg.get("result").cloned().context("缺失 Codex 结果");
    }
}
fn deny(p: &mut Process, msg: &Value) -> Result<()> {
    let id = &msg["id"];
    let result=match msg["method"].as_str(){
        Some("item/commandExecution/requestApproval"|"item/fileChange/requestApproval")=>json!({"decision":"decline"}),
        Some("item/permissions/requestApproval")=>json!({"permissions":{},"scope":"turn"}),
        _=>return p.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Operation is unavailable"}})),
    };
    p.send(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn input(ctx: &mut ContextRun<'_>, p: &mut Process, msg: &Value) -> Result<()> {
    let id = &msg["id"];
    let fields:Vec<_>=msg["params"]["questions"].as_array().context("Codex 问题格式无效")?.iter()
        .map(|q|json!({"id":q["id"],"question":q["question"],"options":q["options"],"multi":false,"free":q["isOther"]==true})).collect();
    ctx.respond(p, &id.to_string(), &fields, |answer| {
        let mut answers = json!({});
        for f in &fields {
            let key = f["id"].as_str().unwrap();
            answers[key] = json!({"answers":answer[key]});
        }
        json!({"jsonrpc":"2.0","id":id,"result":{"answers":answers}})
    })
}

fn interrupt(ctx: &mut ContextRun<'_>, p: &mut Process, native: &str, turn: &str) -> Result<()> {
    use std::time::{Duration, Instant};
    p.send(json!({"jsonrpc":"2.0","id":5,"method":"turn/interrupt","params":{"threadId":native,"turnId":turn}}))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(m) = p.poll(Duration::from_millis(100))?
            && m["method"] == "turn/completed"
            && m["params"]["turn"]["id"] == turn
            && m["params"]["turn"]["status"] == "interrupted"
        {
            ctx.terminal_error = true;
            ctx.event("interrupted", &json!(turn))?;
            bail!("Codex 已确认中断")
        }
    }
    bail!("未收到中断回执，需核实原生状态")
}

impl Adapter for Codex {
    fn source(&self) -> Result<String> {
        source(&self.cli, "CODEX_HOME", "app-server")
    }
    fn run(&self, ctx: &mut ContextRun<'_>, plan: &Plan) -> Result<Reply> {
        let mut p = Process::start(
            Command::new(&self.cli)
                .arg("app-server")
                .current_dir(&ctx.job.cwd),
        )?;
        request(
            ctx,
            &mut p,
            1,
            "initialize",
            json!({"clientInfo":{"name":"legato","title":"Legato","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),
        )?;
        p.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))?;
        let mut params = json!({"cwd":ctx.job.cwd,"sandbox":"read-only","approvalPolicy":"never"});
        let (specs, instructions) = crate::workspace::specs(ctx);
        if !specs.is_empty() {
            params["developerInstructions"] = json!(instructions);
            params["config"] =
                json!({"features.shell_tool":false,"features.apply_patch_freeform":false});
            if plan.native.is_none() {
                params["dynamicTools"] = json!(specs);
            }
        }
        if ctx.job.options["model"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        {
            params["model"] = ctx.job.options["model"].clone();
        }
        let method = if let Some(id) = &plan.native {
            params["threadId"] = json!(id);
            "thread/resume"
        } else {
            "thread/start"
        };
        let opened = request(ctx, &mut p, 2, method, params)?;
        let native = opened["thread"]["id"]
            .as_str()
            .context("Codex 未返回线程 ID")?
            .to_owned();
        ensure!(
            plan.native.as_ref().is_none_or(|prev| *prev == native),
            "Codex 原生会话不匹配"
        );
        ctx.event("native", &json!(native))?;
        if !plan.history.is_empty() {
            let items:Vec<_>=plan.history.iter().map(|m|{
                let assistant=m["role"]=="assistant";
                let text=format!("[Legato 历史引用 · {} · {}]\n{}",m["harness"].as_str().unwrap(),m["role"].as_str().unwrap(),m["body"].as_str().unwrap());
                json!({"type":"message","role":if assistant{"assistant"}else{"user"},"content":[{"type":if assistant{"output_text"}else{"input_text"},"text":text}]})
            }).collect();
            ctx.check()?;
            ctx.sent = true;
            request(
                ctx,
                &mut p,
                3,
                "thread/inject_items",
                json!({"threadId":native,"items":items}),
            )?;
        }
        ctx.check()?;
        ctx.sent = true;
        let mut start = json!({"threadId":native,"input":[{"type":"text","text":ctx.job.prompt}]});
        if ctx.job.options["effort"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        {
            start["effort"] = ctx.job.options["effort"].clone();
        }
        if ctx.job.plan_mode {
            let model = opened["model"]
                .as_str()
                .context("Codex 未返回计划模式需要的模型 ID")?;
            start["collaborationMode"] = json!({"mode":"plan","settings":{"model":model,"reasoning_effort":start["effort"],"developer_instructions":null}});
        }
        let started = request(ctx, &mut p, 4, "turn/start", start)?;
        let turn = started["turn"]["id"]
            .as_str()
            .context("缺少 Codex 轮次 ID")?;
        let mut replies = Vec::new();
        let mut deltas = String::new();
        loop {
            let msg = match ctx.receive(&mut p) {
                Ok(msg) => msg,
                Err(e) => {
                    if ctx.cancelled {
                        interrupt(ctx, &mut p, &native, turn)?;
                    }
                    return Err(e);
                }
            };
            let m = msg["method"].as_str().unwrap_or("");
            let a = &msg["params"];
            if a["threadId"].as_str().is_some_and(|t| t != native)
                || a["turnId"].as_str().is_some_and(|t| t != turn)
            {
                if msg.get("id").is_some() {
                    deny(&mut p, &msg)?;
                }
                continue;
            }
            match m {
                "item/tool/call" if msg.get("id").is_some() => {
                    ensure!(
                        a["threadId"] == native && a["turnId"] == turn,
                        "工具调用不属于当前任务"
                    );
                    let result = crate::workspace::execute(
                        ctx,
                        &mut p,
                        &msg["id"].to_string(),
                        a["tool"].as_str().unwrap_or(""),
                        &a["arguments"],
                    )?;
                    p.send(json!({"jsonrpc":"2.0","id":msg["id"],"result":{"success":result["ok"],"contentItems":[{"type":"inputText","text":result["text"]}]}}))?;
                }
                "item/completed" if a["item"]["type"] == "commandExecution" => {
                    let command = a["item"]["command"].as_str().unwrap_or_default();
                    let output = a["item"]["aggregatedOutput"].as_str().unwrap_or_default();
                    ctx.event("tool",&json!({"label":command,"ok":a["item"]["exitCode"]==0,"body":format!("{}\n{}",command,output)}))?;
                }
                "item/tool/requestUserInput" if msg.get("id").is_some() => {
                    if let Err(e) = input(ctx, &mut p, &msg) {
                        if ctx.cancelled {
                            interrupt(ctx, &mut p, &native, turn)?;
                        }
                        return Err(e);
                    }
                }
                "item/agentMessage/delta" => {
                    if let Some(s) = a["delta"].as_str() {
                        deltas.push_str(s);
                        ctx.event("delta", &a["delta"])?;
                    }
                }
                "item/completed" if a["item"]["type"] == "agentMessage" => {
                    if let Some(s) = a["item"]["text"].as_str() {
                        replies.push(s.to_string())
                    }
                }
                "thread/compacted" => ctx.event("native_compaction", &json!(true))?,
                "turn/completed" if a["turn"]["id"] == turn => {
                    if a["turn"]["status"] != "completed" {
                        ctx.terminal_error = true;
                        bail!("Codex 未完成本轮，请检查原生登录和模型可用性")
                    }
                    let text = if replies.is_empty() {
                        deltas
                    } else {
                        replies.join("\n\n")
                    };
                    return Ok(Reply { native, text });
                }
                _ if msg.get("id").is_some() => deny(&mut p, &msg)?,
                _ => (),
            }
        }
    }
}
