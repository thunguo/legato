//! One owner per app-server connection and active turn. Never resume pending
//! responses from disk. DB IDs identify cards, wire IDs identify RPC requests.
use super::{Timing, deny, elicitation, native_read};
use crate::{
    adapter::ContextRun,
    db::rows,
    interaction::{
        self, InteractionKind, InteractionRequest, InteractionResponse, InteractionState, activity,
    },
    transport::{CHANNEL_CAPACITY, Process},
    workspace,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

const MCP: &str = "mcpServer/elicitation/request";
const INPUT: &str = "item/tool/requestUserInput";
const TOOL: &str = "item/tool/call";

fn key(id: &Value) -> Result<String> {
    if let Some(s) = id.as_str().filter(|s| s.len() <= 512) {
        return Ok(format!("s:{s}"));
    }
    ensure!(id.is_i64() || id.is_u64(), "原生请求编号格式错误");
    Ok(format!("n:{id}"))
}

fn tool_result(value: Value) -> Value {
    json!({"success":value["ok"],"contentItems":[{"type":"inputText","text":value["text"]}]})
}

// Both immediate and approved tools advance the native patch baseline only
// after the managed operation succeeds.
fn finish_tool(
    ctx: &mut ContextRun<'_>,
    p: &mut Process,
    job: workspace::Task,
    answer: Option<&Value>,
    patch_base: &mut Option<i64>,
    timing: &mut Timing,
) -> Result<Value> {
    let changes_files = job.changes_files();
    let result = job.finish(ctx, p, answer)?;
    if patch_base.is_some() && result["ok"] == true && changes_files {
        *patch_base = Some(crate::timeline::capture(
            &ctx.db.db,
            ctx.job.sid,
            "native",
            "托管写入后",
            Some(ctx.job.id),
        )?);
    }
    timing.phase(ctx, "waiting")?;
    Ok(result)
}

struct PendingRequest {
    id: i64,
    raw: Value,
    request: InteractionRequest,
    task: Option<workspace::Task>,
    state: InteractionState,
}

pub(super) struct Dispatch {
    thread: String,
    pub turn: String,
    pub patch_base: Option<i64>,
    external: bool,
    seen: HashMap<String, u64>,
    pending: HashMap<String, PendingRequest>,
    early: VecDeque<Value>,
    submissions: VecDeque<Value>,
    last: Instant,
    frames: usize,
}
impl Dispatch {
    pub fn new(thread: &str, external: bool, patch_base: Option<i64>) -> Self {
        Self {
            thread: thread.into(),
            turn: String::new(),
            external,
            patch_base,
            seen: HashMap::new(),
            pending: HashMap::new(),
            early: VecDeque::new(),
            submissions: VecDeque::new(),
            last: Instant::now(),
            frames: 0,
        }
    }

    // Before the turn exists, we cannot attribute a server request. During
    // turn/start keep early frames in order; a turn/started event can identify
    // the turn before its RPC response. Don't deadlock on an unowned request.
    pub fn start(&mut self, ctx: &mut ContextRun<'_>, p: &mut Process, start: Value) -> Result<()> {
        p.send(json!({"jsonrpc":"2.0","method":"turn/start","id":4,"params":start}))?;
        let mut unowned = None;
        loop {
            ctx.check()?;
            if unowned.is_some_and(|at: Instant| at.elapsed() >= Duration::from_millis(350)) {
                for msg in self.early.iter().filter(|m| m.get("id").is_some()) {
                    deny(p, msg)?;
                }
                self.early.retain(|m| m.get("id").is_none());
                unowned = None;
            }
            ensure!(
                self.last.elapsed() < Duration::from_secs(300),
                "原生接口 300 秒无响应"
            );
            let Some(msg) = p.poll(Duration::from_millis(80))? else {
                continue;
            };
            self.last = Instant::now();
            if msg["id"] == 4 && msg.get("method").is_none() {
                if !msg["error"].is_null() {
                    ctx.terminal_error = true;
                    anyhow::bail!("Codex 拒绝启动轮次")
                }
                self.turn = msg["result"]["turn"]["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("缺少 Codex 轮次 ID")?
                    .into();
                return Ok(());
            }
            if msg["method"] == "turn/started"
                && msg["params"]["threadId"] == self.thread
                && let Some(turn) = msg["params"]["turn"]["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
            {
                self.turn = turn.into();
                return Ok(());
            }
            if msg.get("id").is_some() {
                unowned.get_or_insert_with(Instant::now);
            }
            ensure!(self.early.len() < 1024, "启动阶段协议消息过多");
            self.early.push_back(msg);
        }
    }

    fn blocking(&self) -> bool {
        self.pending
            .values()
            .any(|item| item.request.blocking && item.state == InteractionState::Pending)
    }
    pub fn clean(&self) -> bool {
        self.pending.is_empty() && self.early.is_empty() && self.submissions.is_empty()
    }

    // Serve submissions even under continuous output. Poll queued events before
    // committing a decision so that observed withdrawals and stops win.
    pub fn next(
        &mut self,
        ctx: &mut ContextRun<'_>,
        p: &mut Process,
        timing: &mut Timing,
    ) -> Result<Value> {
        loop {
            ctx.check()?;
            let waiting = self.blocking();
            if !waiting
                && self.early.is_empty()
                && let Some(cmd) =
                    crate::guidance::take(&ctx.db.db, ctx.job.id, &self.thread, &self.turn)?
            {
                p.send(cmd)?;
            }
            ensure!(
                waiting || self.last.elapsed() < Duration::from_secs(300),
                "原生接口 300 秒无响应"
            );
            if self.early.is_empty() {
                if self.frames >= 96 && self.submissions.is_empty() {
                    self.collect(ctx, p)?;
                }
                if self.early.is_empty()
                    && let Some(row) = self.submissions.pop_front()
                {
                    self.forward(ctx, p, row, timing)?;
                    if !self.submissions.is_empty() {
                        self.drain(p)?;
                    }
                    continue;
                }
            }
            let msg = match self.early.pop_front() {
                Some(m) => Some(m),
                None => p.poll(Duration::from_millis(60))?,
            };
            let Some(msg) = msg else {
                if waiting {
                    self.last = Instant::now();
                }
                self.collect(ctx, p)?;
                continue;
            };
            self.frames += 1;
            self.last = Instant::now();
            if msg.get("method").is_none() && msg["id"] == 4 {
                ensure!(
                    msg["result"]["turn"]["id"] == self.turn,
                    "启动回执的轮次不一致"
                );
                continue;
            }
            let a = &msg["params"];
            if msg["method"] == "serverRequest/resolved" {
                if a["threadId"] == self.thread
                    && let Ok(k) = key(&a["requestId"])
                    && let Some(req) = self.pending.remove(&k)
                {
                    if req.state == InteractionState::Forwarded {
                        if !req.request.is_external() {
                            continue;
                        }
                        activity(
                            &ctx.db.db,
                            ctx.job.id,
                            Some(req.id),
                            "resolved",
                            "原生请求已结束",
                        )?;
                    } else {
                        self.submissions.retain(|row| row["id"] != req.id);
                        let tx = ctx.db.db.transaction()?;
                        interaction::expire(&tx, ctx.job.id, Some(req.id))?;
                        activity(
                            &tx,
                            ctx.job.id,
                            Some(req.id),
                            "expired",
                            "请求已撤回，未发送答复",
                        )?;
                        tx.commit()?;
                    }
                }
                continue;
            }
            if msg.get("method").is_some() && msg.get("id").is_some() {
                self.handle(ctx, p, &msg, timing)?;
                continue;
            }
            if a["threadId"].as_str().is_some_and(|t| t != self.thread)
                || a["turnId"].as_str().is_some_and(|t| t != self.turn)
            {
                continue;
            }
            return Ok(msg);
        }
    }

    fn handle(
        &mut self,
        ctx: &mut ContextRun<'_>,
        p: &mut Process,
        msg: &Value,
        timing: &mut Timing,
    ) -> Result<()> {
        let a = &msg["params"];
        let m = msg["method"].as_str().unwrap_or("");
        let Ok(k) = key(&msg["id"]) else {
            return deny(p, msg);
        };
        let prefix = match m {
            MCP => "mcp",
            INPUT => "input",
            TOOL => "tool",
            "item/commandExecution/requestApproval" => "command",
            _ => {
                ensure!(!self.pending.contains_key(&k), "原生请求编号冲突，停止回传");
                return deny(p, msg);
            }
        };
        if a["threadId"] != self.thread
            || !(a["turnId"] == self.turn || (m == MCP && a["turnId"].is_null()))
        {
            ensure!(!self.pending.contains_key(&k), "原生请求归属冲突，未回传");
            return deny(p, msg);
        }
        let mut hash = DefaultHasher::new();
        msg.hash(&mut hash);
        let fingerprint = hash.finish();
        if let Some(old) = self.seen.insert(k.clone(), fingerprint) {
            ensure!(old == fingerprint, "原生请求编号冲突，停止回传");
            return Ok(());
        }
        let dbkey = format!("{prefix}:{k}");
        let mut task = None;
        let parsed = match m {
            MCP if !self.external => {
                activity(
                    &ctx.db.db,
                    ctx.job.id,
                    None,
                    "unsupported",
                    "此任务不允许申请外部工具授权",
                )?;
                return deny(p, msg);
            }
            "item/commandExecution/requestApproval" => {
                if self.patch_base.is_none() || !native_read(&ctx.job.cwd, a) {
                    return deny(p, msg);
                }
                ctx.check()?;
                return p
                    .send(json!({"jsonrpc":"2.0","id":msg["id"],"result":{"decision":"accept"}}));
            }
            MCP => elicitation::mcp(a),
            INPUT => elicitation::input(a),
            TOOL if matches!(
                a["tool"].as_str(),
                Some("legato_task" | "legato_delegate" | "legato_decision" | "legato_progress")
            ) =>
            {
                let value = crate::mission::tool(
                    ctx,
                    &dbkey,
                    a["tool"].as_str().unwrap(),
                    &a["arguments"],
                )?;
                return p.send(json!({"jsonrpc":"2.0","id":msg["id"],"result":tool_result(value)}));
            }
            TOOL if a["tool"] == "legato_history" => {
                let value = crate::recall::query(ctx, &a["arguments"])?;
                return p.send(json!({"jsonrpc":"2.0","id":msg["id"],"result":tool_result(value)}));
            }
            TOOL if a["tool"] == "legato_tasks" => {
                ctx.check()?;
                let Ok(value) = crate::tasks::report(ctx, &a["arguments"]) else {
                    return deny(p, msg);
                };
                return p.send(json!({"jsonrpc":"2.0","id":msg["id"],"result":tool_result(value)}));
            }
            _ => {
                timing.phase(ctx, "tool")?;
                let Ok(job) = workspace::prepare(
                    ctx,
                    &dbkey,
                    a["tool"].as_str().unwrap_or(""),
                    &a["arguments"],
                ) else {
                    ctx.check()?;
                    return deny(p, msg);
                };
                let Some(f) = job.approval.clone() else {
                    let result = finish_tool(ctx, p, job, None, &mut self.patch_base, timing)?;
                    return p.send(
                        json!({"jsonrpc":"2.0","id":msg["id"],"result":tool_result(result)}),
                    );
                };
                task = Some(job);
                InteractionRequest::new(InteractionKind::Project, true, vec![f])
            }
        };
        let req = match parsed {
            Ok(r) => r,
            Err(reason) => {
                activity(
                    &ctx.db.db,
                    ctx.job.id,
                    None,
                    "unsupported",
                    &format!("当前不支持此请求 · {reason}"),
                )?;
                return deny(p, msg);
            }
        };
        let id = req.register(ctx, &dbkey)?;
        self.pending.insert(
            k,
            PendingRequest {
                id,
                raw: msg["id"].clone(),
                request: req,
                task,
                state: InteractionState::Pending,
            },
        );
        Ok(())
    }

    // Include every frame that was already in the reader's channel when we
    // observed an answer, plus the reader's in-flight frame. A continuous
    // stream of new deltas cannot starve a submission indefinitely.
    fn drain(&mut self, p: &mut Process) -> Result<()> {
        for _ in 0..=CHANNEL_CAPACITY {
            let Some(frame) = p.poll(Duration::ZERO)? else {
                break;
            };
            self.early.push_back(frame);
        }
        Ok(())
    }

    fn collect(&mut self, ctx: &ContextRun<'_>, p: &mut Process) -> Result<()> {
        self.frames = 0;
        if !self
            .pending
            .values()
            .any(|q| q.state == InteractionState::Pending)
        {
            return Ok(());
        }
        self.submissions = rows(
            &ctx.db.db,
            "SELECT json_object('id',id,'answer',json(answer),'state',state)
            FROM questions WHERE turn=? AND state='submitted' ORDER BY id",
            [ctx.job.id],
        )?
        .into();
        if !self.submissions.is_empty() {
            self.drain(p)?;
        }
        Ok(())
    }

    fn forward(
        &mut self,
        ctx: &mut ContextRun<'_>,
        p: &mut Process,
        row: Value,
        timing: &mut Timing,
    ) -> Result<()> {
        ctx.check()?;
        ensure!(p.alive()?, "原生连接已断开");
        let item = self
            .pending
            .values_mut()
            .find(|q| row["id"] == q.id && q.state == InteractionState::Pending)
            .context("已提交的请求不属于此连接")?;
        item.state = InteractionState::parse(row["state"].as_str().context("请求状态无效")?)?;
        let answer = &row["answer"];
        let result = match item.request.kind {
            InteractionKind::Confirmation | InteractionKind::Form => {
                InteractionResponse::validate(&item.request.fields, answer)?.value()
            }
            InteractionKind::Input => {
                let mut answers = json!({});
                for f in &item.request.fields {
                    let id = f["id"].as_str().context("问题编号无效")?;
                    answers[id] = json!({"answers":answer[id]});
                }
                json!({"answers":answers})
            }
            InteractionKind::Project => tool_result(finish_tool(
                ctx,
                p,
                item.task.take().context("项目操作已失效")?,
                Some(answer),
                &mut self.patch_base,
                timing,
            )?),
        };
        ctx.check()?;
        p.send(json!({"jsonrpc":"2.0","id":item.raw,"result":result}))?;
        ctx.db.forwarded(ctx.job.id, item.id)?;
        item.state = InteractionState::Forwarded;
        if item.request.is_external() {
            let (phase, label) = match answer["action"].as_str() {
                Some("accept") => ("allowed", "你已允许本次请求，已回传，等待工具结果"),
                Some("decline") => ("declined", "你已拒绝本次请求，已回传"),
                _ => ("cancelled", "你已取消本次请求，已回传"),
            };
            activity(&ctx.db.db, ctx.job.id, Some(item.id), phase, label)?;
        }
        Ok(())
    }

    pub fn finish(&mut self, ctx: &mut ContextRun<'_>) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let tx = ctx.db.db.transaction()?;
        for item in self.pending.values() {
            if item.state == InteractionState::Pending {
                activity(
                    &tx,
                    ctx.job.id,
                    Some(item.id),
                    "expired",
                    "轮次已结束，未发送答复",
                )?;
            }
        }
        interaction::expire(&tx, ctx.job.id, None)?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn tool_activity(ctx: &ContextRun<'_>, item: &Value, started: bool) -> Result<()> {
    let safe = |v: &Value| {
        v.as_str()
            .filter(|s| {
                s.len() <= 128 && s.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c))
            })
            .unwrap_or("MCP")
            .to_owned()
    };
    let name = if item["server"] == "cua_repl" {
        "Computer Use".to_string()
    } else {
        format!("{} · {}", safe(&item["server"]), safe(&item["tool"]))
    };
    let (phase, label) = outcome(item, started);
    activity(
        &ctx.db.db,
        ctx.job.id,
        None,
        phase,
        &format!("{name} · {label}"),
    )
}

fn outcome(item: &Value, started: bool) -> (&'static str, &'static str) {
    let failed =
        item["status"] == "failed" || !item["error"].is_null() || item["result"]["isError"] == true;
    // Summarize known signals without persisting the output (including AX text).
    let cua = item["server"] == "cua_repl";
    let first = item["result"]["content"][0]["text"].as_str().unwrap_or("");
    let surface = &item["result"]["_meta"]["codex/toolSurface"];
    if started {
        ("started", "正在执行")
    } else if cua && first.starts_with("Computer Use was not approved") {
        ("denied", "应用访问未获授权")
    } else if cua && first.starts_with("Invalid app:") {
        ("failed", "未识别应用名称")
    } else if failed {
        ("failed", "工具执行失败")
    } else if cua
        && item["status"] == "completed"
        && surface["kind"] == "computerUse"
        && surface["app"]["appId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
        && item["result"]["content"].as_array().is_some_and(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block["text"].as_str())
                .any(|body| {
                    // Some plugin versions prepend another block or put the app
                    // and window headers on separate lines.
                    body.lines().take(5).any(|line| {
                        line.trim()
                            .strip_prefix("Window:")
                            .is_some_and(|title| !title.trim().is_empty())
                    })
                })
        })
    {
        ("window", "已获取应用窗口状态")
    } else if item["status"] == "completed" {
        ("completed", "工具调用结束")
    } else {
        ("unknown", "结果待核实")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completion_and_authorization_are_not_window_evidence() {
        let mut event = json!({"server":"cua_repl","status":"completed","result":{
            "_meta":{"codex/toolSurface":{"kind":"computerUse","app":{"appId":"test.app"}}},
            "content":[{"text":"done"}]
        }});
        assert_eq!(outcome(&event, true).0, "started");
        assert_eq!(outcome(&event, false).0, "completed");
        event["result"]["content"][0]["text"] =
            json!("Computer Use was not approved to use Example");
        assert_eq!(outcome(&event, false).0, "denied");
        event["result"]["content"] = json!([{"text":"Info"},{"text":"App: Example\nWindow: 14"}]);
        assert_eq!(outcome(&event, false).0, "window");
        event["status"] = json!("failed");
        assert_eq!(outcome(&event, false).0, "failed");
        event["status"] = json!("completed");
        event["result"]["_meta"] = Value::Null;
        assert_eq!(outcome(&event, false).0, "completed");
    }
}
