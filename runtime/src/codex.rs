use crate::{
    adapter::{Adapter, ContextRun, Reply, source},
    db::Plan,
    transport::Process,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Instant};
mod session;
pub(crate) use session::Sessions;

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
        let mut timing = Timing::new();
        timing.phase(ctx, "connecting")?;
        let (mut live, reused, forked) = session::acquire(&self.cli, ctx, plan)?;
        timing.reused = reused;
        timing.forked = forked;
        timing.transport = live.transport;
        timing.ready = Some(timing.ms());
        let result = run_turn(ctx, plan, &mut live, &mut timing);
        if result.is_ok() {
            timing.phase(ctx, "done")?;
            ctx.sessions.put(live);
        }
        result
    }
}

struct Timing {
    start: Instant,
    reused: bool,
    forked: bool,
    transport: &'static str,
    ready: Option<u64>,
    reply: Option<u64>,
    retries: u32,
    replying: bool,
}
impl Timing {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            reused: false,
            forked: false,
            transport: "native",
            ready: None,
            reply: None,
            retries: 0,
            replying: false,
        }
    }
    fn ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn phase(&mut self, ctx: &ContextRun<'_>, phase: &str) -> Result<()> {
        self.replying = phase == "replying";
        ctx.event("codex_status",&json!({"phase":phase,"transport":self.transport,"reused":self.reused,"forked":self.forked,"readyMs":self.ready,"firstMs":self.reply,"elapsedMs":self.ms(),"retries":self.retries}))
    }
    fn first(&mut self, ctx: &ContextRun<'_>) -> Result<()> {
        if self.reply.is_none() {
            self.reply = Some(self.ms());
        }
        if !self.replying {
            self.phase(ctx, "replying")?;
        }
        Ok(())
    }
}
fn run_turn(
    ctx: &mut ContextRun<'_>,
    plan: &Plan,
    live: &mut session::Live,
    timing: &mut Timing,
) -> Result<Reply> {
    let native = live.native.clone();
    let p = &mut live.process;
    ctx.event("native", &json!(native))?;
    if !plan.history.is_empty() {
        timing.phase(ctx, "handoff")?;
        let items:Vec<_>=plan.history.iter().map(|m|{
                let assistant=m["role"]=="assistant";
                let text=if crate::context::standing(m){
                    format!("[Legato · {}]\n{}",crate::context::label(m),m["body"].as_str().unwrap())
                } else {
                    format!("[Legato 历史引用 · {} · {}]\n{}",m["harness"].as_str().unwrap(),m["role"].as_str().unwrap(),m["body"].as_str().unwrap())
                };
                json!({"type":"message","role":if assistant{"assistant"}else{"user"},"content":[{"type":if assistant{"output_text"}else{"input_text"},"text":text}]})
            }).collect();
        ctx.check()?;
        ctx.sent = true;
        request(
            ctx,
            p,
            3,
            "thread/inject_items",
            json!({"threadId":native,"items":items}),
        )?;
    }
    ctx.check()?;
    ctx.sent = true;
    let mut input_items = vec![json!({"type":"text","text":ctx.job.prompt})];
    let image_ids = crate::media::all(&plan.history, &ctx.job.options["images"]);
    input_items.extend(crate::media::inputs(&ctx.db.db, "codex", &image_ids)?);
    let mut start = json!({"threadId":native,"input":input_items});
    if ctx.job.options["effort"]
        .as_str()
        .is_some_and(|s| !s.is_empty())
    {
        start["effort"] = ctx.job.options["effort"].clone();
    }
    if ctx.job.plan_mode {
        let model = live
            .model
            .as_str()
            .context("Codex 未返回计划模式需要的模型 ID")?;
        start["collaborationMode"] = json!({"mode":"plan","settings":{"model":model,"reasoning_effort":start["effort"],"developer_instructions":null}});
    }
    timing.phase(ctx, "waiting")?;
    let started = request(ctx, p, 4, "turn/start", start)?;
    let turn = started["turn"]["id"]
        .as_str()
        .context("缺少 Codex 轮次 ID")?;
    ctx.event("steer_ready", &json!(true))?;
    let mut replies = Vec::new();
    let mut deltas = String::new();
    loop {
        let msg = match ctx.receive_turn(p, Some((&native, turn))) {
            Ok(msg) => msg,
            Err(e) => {
                if ctx.cancelled {
                    interrupt(ctx, p, &native, turn)?;
                }
                return Err(e);
            }
        };
        if crate::guidance::acknowledge(&ctx.db.db, ctx.job.id, turn, &msg)? {
            continue;
        }
        let m = msg["method"].as_str().unwrap_or("");
        let a = &msg["params"];
        if a["threadId"].as_str().is_some_and(|t| t != native)
            || a["turnId"].as_str().is_some_and(|t| t != turn)
        {
            if msg.get("id").is_some() {
                deny(p, &msg)?;
            }
            continue;
        }
        match m {
            "error" if a["willRetry"] == true => {
                // App Server may coalesce the first notification. Only keep the
                // numeric counter; never log native errors containing headers or URLs.
                let attempt = a["error"]["message"]
                    .as_str()
                    .and_then(|s| s.split_once('/'))
                    .and_then(|(prefix, _)| prefix.split_whitespace().last())
                    .and_then(|n| n.parse::<u32>().ok())
                    .unwrap_or(0);
                timing.retries = timing.retries.saturating_add(1).max(attempt);
                timing.phase(ctx, "retrying")?;
            }
            "warning"
                if a["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("Falling back from WebSockets")) =>
            {
                timing.transport = "fallback";
                live.transport = "fallback";
                timing.phase(ctx, "fallback")?;
            }
            "item/started"
                if matches!(
                    a["item"]["type"].as_str(),
                    Some("reasoning" | "commandExecution")
                ) =>
            {
                timing.phase(
                    ctx,
                    if a["item"]["type"] == "reasoning" {
                        "thinking"
                    } else {
                        "tool"
                    },
                )?;
            }
            "item/tool/call" if msg.get("id").is_some() => {
                ensure!(
                    a["threadId"] == native && a["turnId"] == turn,
                    "工具调用不属于当前任务"
                );
                timing.phase(ctx, "tool")?;
                let result = crate::workspace::execute(
                    ctx,
                    p,
                    &msg["id"].to_string(),
                    a["tool"].as_str().unwrap_or(""),
                    &a["arguments"],
                )?;
                timing.phase(ctx, "waiting")?;
                p.send(json!({"jsonrpc":"2.0","id":msg["id"],"result":{"success":result["ok"],"contentItems":[{"type":"inputText","text":result["text"]}]}}))?;
            }
            "item/completed" if a["item"]["type"] == "commandExecution" => {
                let command = a["item"]["command"].as_str().unwrap_or_default();
                let output = a["item"]["aggregatedOutput"].as_str().unwrap_or_default();
                timing.phase(ctx, "waiting")?;
                ctx.event("tool",&json!({"label":command,"ok":a["item"]["exitCode"]==0,"body":format!("{}\n{}",command,output)}))?;
            }
            "item/tool/requestUserInput" if msg.get("id").is_some() => {
                if let Err(e) = input(ctx, p, &msg) {
                    if ctx.cancelled {
                        interrupt(ctx, p, &native, turn)?;
                    }
                    return Err(e);
                }
            }
            "item/agentMessage/delta" => {
                if let Some(s) = a["delta"].as_str() {
                    if !s.is_empty() {
                        timing.first(ctx)?;
                    }
                    deltas.push_str(s);
                    ctx.event("delta", &a["delta"])?;
                }
            }
            "item/completed" if a["item"]["type"] == "agentMessage" => {
                if let Some(s) = a["item"]["text"].as_str() {
                    if !s.is_empty() {
                        timing.first(ctx)?;
                    }
                    replies.push(s.to_string())
                }
            }
            "thread/tokenUsage/updated" if a["threadId"] == native && a["turnId"] == turn => {
                if let Some(total) = a["tokenUsage"]["last"]["totalTokens"].as_i64() {
                    ctx.event("usage", &json!({"total":total,"window":a["tokenUsage"]["modelContextWindow"],"model":live.model,"used":total}))?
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
            _ if msg.get("id").is_some() => deny(p, &msg)?,
            _ => (),
        }
    }
}
