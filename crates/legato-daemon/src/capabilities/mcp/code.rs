//! Run-scoped Code Mode. The interpreter has no authority over tool selection,
//! approval, execution identity, or persistence. All calls go through the bridge.
mod output;
mod worker;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use legato_db::NewCodeExecution;
use legato_protocol::{McpDiscoveryConfig, NodeStatus, RunStatus};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio::time::{Instant, timeout};
use uuid::Uuid;

use super::store::McpServerRecord;
use super::{McpHub, RunMcpSession, code_schema, progressive_discovery};
use crate::infra::error::McpRpcError as Error;
use output::Output;
use worker::{Frame, Worker};

type Result<T> = std::result::Result<T, Error>;
fn failed(msg: &str) -> Error {
    Error::UpstreamFailed(msg.into())
}
fn denied(msg: &str) -> Error {
    Error::PolicyDenied(msg.into())
}
pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn enabled(config: &McpDiscoveryConfig, s: &RunMcpSession) -> bool {
    config.code_mode_enabled
        && !s.workspace_id.is_empty()
        && config.code_mode_workspace_ids.contains(&s.workspace_id)
}

pub(super) fn definition() -> Value {
    json!({"name":"mcp_execute", "description":"Run short sandboxed Python for filtering or combining results from ONE MCP server. Prefer direct tools for simple queries. Use mcp.call('server__tool', {args}) on visible tools only, up to 16 serial calls. Each call is checked and may require approval. No OS access. Last expression is the JSON result. mcp.call returns structuredContent or text. For large results use mcp.read(result['artifact'], 0), then read JSON text pages via text, next_offset, complete. Return a small summary. Never retry uncertain writes.","inputSchema":{"type":"object","required":["code"],"properties":{"code":{"type":"string","maxLength":16384}},"additionalProperties":false}})
}

fn request_digest(token: &str, id: &Value) -> String {
    digest(json!([token, id]).to_string().as_bytes())
}

struct Active {
    token: String,
    request: Value,
    cancel: watch::Sender<bool>,
}

/// Runs already hold a resource slot. This map owns cancellation handles, not a second scheduler.
#[derive(Default)]
pub(super) struct Registry {
    state: Mutex<State>,
    changed: tokio::sync::Notify,
}
#[derive(Default)]
struct State {
    draining: bool,
    active: HashMap<String, Active>,
    recent: std::collections::VecDeque<String>,
}
struct Lease(Arc<Registry>, String);
impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.active.remove(&self.1) {
            state
                .recent
                .push_back(request_digest(&entry.token, &entry.request));
            if state.recent.len() > 256 {
                state.recent.pop_front();
            }
        }
        self.0.changed.notify_waiters();
    }
}
// The connection task can disappear at any await. The supervisor still owns the
// lease, worker, approval waiter and audit until the cancellation is durable.
struct OnDisconnect(watch::Sender<bool>);
impl Drop for OnDisconnect {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}
impl Registry {
    fn register(
        self: &Arc<Self>,
        s: &RunMcpSession,
        id: &Value,
    ) -> Result<(Lease, watch::Receiver<bool>, OnDisconnect)> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.draining || state.active.contains_key(&s.run_id) {
            return Err(denied("Code execution busy or draining"));
        }
        let (cancel, rx) = watch::channel(false);
        state.active.insert(
            s.run_id.clone(),
            Active {
                token: s.run_token.clone(),
                request: id.clone(),
                cancel: cancel.clone(),
            },
        );
        Ok((
            Lease(self.clone(), s.run_id.clone()),
            rx,
            OnDisconnect(cancel),
        ))
    }
    pub(super) fn cancel(&self, token: Option<&str>, request: Option<&Value>) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut found = false;
        for entry in state.active.values() {
            if token.is_none_or(|t| t == entry.token) && request.is_none_or(|r| r == &entry.request)
            {
                entry.cancel.send_replace(true);
                found = true;
            }
        }
        found
            || token
                .zip(request)
                .is_some_and(|(t, r)| state.recent.contains(&request_digest(t, r)))
    }
    async fn drain(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .draining = true;
        self.cancel(None, None);
        loop {
            let changed = self.changed.notified();
            if self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .active
                .is_empty()
            {
                break;
            }
            changed.await;
        }
    }
}

struct Tool {
    server: Arc<McpServerRecord>,
    hash: String,
}
struct Execution {
    id: String,
    session: RunMcpSession,
    run_epoch: i64,
    cancel: watch::Receiver<bool>,
    tools: HashMap<String, Tool>,
    started: Instant,
    approvals: std::sync::atomic::AtomicU64,
}

/// Evidence carried only by the host, never deserialized from the worker.
pub(super) struct CodeCall<'a> {
    execution: &'a Execution,
    tool: &'a Tool,
    pub(super) ordinal: u32,
    pub(super) authorized: std::sync::OnceLock<legato_protocol::PolicyDecision>,
    pub(super) decision: std::sync::OnceLock<legato_protocol::PolicyDecision>,
    pub(super) risk: std::sync::OnceLock<legato_protocol::ToolRiskClass>,
}
impl CodeCall<'_> {
    pub(super) fn execution_id(&self) -> &str {
        &self.execution.id
    }
    pub(super) fn hash(&self) -> &str {
        &self.tool.hash
    }
    pub(super) fn check(
        &self,
        rec: &McpServerRecord,
        row: Option<&legato_db::McpToolSchemaRecord>,
        args: &Value,
    ) -> Result<()> {
        let row = row.ok_or_else(|| denied("Code tool schema unavailable"))?;
        if rec != self.tool.server.as_ref()
            || row.quarantined
            || row.approved_hash.is_empty()
            || row.latest_hash != row.approved_hash
            || row.approved_hash != self.tool.hash
        {
            return Err(denied(
                "Code tool configuration changed or schema quarantined",
            ));
        }
        code_schema::validate(&row.input_schema_json, args).map_err(Error::InvalidParams)
    }
    pub(super) async fn verify(&self, hub: &McpHub) -> Result<()> {
        self.execution.check(hub).await
    }
    pub(super) async fn revalidate(
        &self,
        hub: &McpHub,
        name: &str,
        args: &Value,
        expected: &legato_protocol::PolicyDecision,
        grant_id: Option<&str>,
    ) -> Result<legato_protocol::PolicyDecision> {
        self.verify(hub).await?;
        let rec = hub
            .config_store
            .get_record(&self.tool.server.id)
            .ok_or_else(|| denied("Code tool revoked"))?;
        let (session, records) = hub
            .resolve_active_records(Some(&self.execution.session.run_token))
            .await;
        let session = session.ok_or_else(|| denied("Code session revoked"))?;
        if !hub.code_tools(&session, records).await?.contains_key(name) {
            return Err(denied("Code tool no longer visible"));
        }
        let (_, raw) = name
            .split_once("__")
            .ok_or_else(|| denied("Invalid code tool"))?;
        let row = hub.db.get_mcp_tool_schema(&rec.id, raw)?;
        self.check(&rec, row.as_ref(), args)?;
        let approval = rec
            .tool_policies
            .get(raw)
            .map_or(rec.default_tool_approval, |p| p.approval);
        let ctx = hub
            .tool_context(Some(&self.execution.session), row.as_ref(), raw, approval)
            .await;
        let live = hub
            .policy
            .evaluate_code_tool(&rec.id, &rec.slug, raw, args, &ctx);
        let granted_here = grant_id.is_some()
            && live.effect == legato_protocol::PolicyEffect::Allow
            && live.origin == Some(legato_protocol::PolicyOrigin::SessionAllowSimilar)
            && live.matched_rule_id.as_deref() == grant_id;
        if live.effect == legato_protocol::PolicyEffect::Deny
            || (&live != expected && !granted_here)
        {
            return Err(denied("Code tool authorization changed"));
        }
        Ok(live)
    }
    pub(super) async fn approval<T>(&self, future: impl Future<Output = T>) -> Result<T> {
        let start = Instant::now();
        let budget = Duration::from_secs(120).saturating_sub(self.execution.approval_time());
        let result = self.execution.bounded(budget, future).await;
        self.execution.approvals.fetch_add(
            start.elapsed().as_micros() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        result
    }
    pub(super) async fn upstream<T>(&self, future: impl Future<Output = T>) -> Result<T> {
        self.execution
            .bounded(
                self.execution.remaining().min(Duration::from_secs(15)),
                future,
            )
            .await
    }
}

impl Execution {
    fn approval_time(&self) -> Duration {
        Duration::from_micros(self.approvals.load(std::sync::atomic::Ordering::Relaxed))
    }
    fn remaining(&self) -> Duration {
        (Duration::from_secs(30) + self.approval_time()).saturating_sub(self.started.elapsed())
    }
    async fn bounded<T>(&self, budget: Duration, future: impl Future<Output = T>) -> Result<T> {
        let budget = budget.min(Duration::from_secs(150).saturating_sub(self.started.elapsed()));
        if budget.is_zero() {
            return Err(failed("Code execution deadline exceeded"));
        }
        let mut cancel = self.cancel.clone();
        tokio::select! {
            biased;
            _=cancel.wait_for(|v| *v)=>Err(denied("Code execution cancelled")),
            result=timeout(budget,future)=>result.map_err(|_|failed("Code execution deadline exceeded")),
        }
    }
    async fn check(&self, hub: &McpHub) -> Result<()> {
        let s = &self.session;
        let live = hub
            .run_sessions
            .read()
            .await
            .get(&s.run_token)
            .is_some_and(|v| {
                v.run_id == s.run_id
                    && v.node_id == s.node_id
                    && v.attempt_epoch == s.attempt_epoch
                    && v.agent_id == s.agent_id
                    && v.thread_id == s.thread_id
                    && v.workspace_id == s.workspace_id
                    && v.action_surface == s.action_surface
                    && v.risk_tier == s.risk_tier
                    && v.permission_mode == s.permission_mode
                    && v.active_hub_server_ids == s.active_hub_server_ids
            });
        if !live
            || *self.cancel.borrow()
            || !enabled(&hub.discovery_config(), s)
            || self.remaining().is_zero()
        {
            return Err(denied("Code execution cancelled or run scope changed"));
        }
        let node = hub.db.get_run_node(&s.node_id)?;
        let run = hub.db.get_run(&s.run_id)?;
        if node.run_id != s.run_id
            || node.attempt_epoch != s.attempt_epoch
            || run.run_epoch != self.run_epoch
            || run.thread_id != s.thread_id
            || !matches!(
                node.status,
                NodeStatus::Running | NodeStatus::WaitingApproval
            )
            || !matches!(run.status, RunStatus::Running | RunStatus::WaitingApproval)
        {
            return Err(denied("Stale code execution attempt"));
        }
        Ok(())
    }
    async fn run(&self, hub: &Arc<McpHub>, source: &str, out: &mut Output) -> Result<Value> {
        self.check(hub).await?;
        let mut worker = Worker::start().await?;
        let result = self.drive(hub, source, out, &mut worker).await;
        worker.stop().await;
        result
    }
    async fn drive(
        &self,
        hub: &Arc<McpHub>,
        source: &str,
        out: &mut Output,
        worker: &mut Worker,
    ) -> Result<Value> {
        let mut input = json!({"code":source});
        let mut server: Option<&str> = None;
        let mut reads = 0;
        loop {
            self.check(hub).await?;
            let frame = self.bounded(self.remaining(), worker.turn(input)).await??;
            let value = match frame {
                Frame::Call { tool, args } => {
                    if out.calls >= 16 || !args.is_object() || args.to_string().len() > 65536 {
                        return Err(denied("Code tool call or argument limit exceeded"));
                    }
                    let target = self
                        .tools
                        .get(&tool)
                        .ok_or_else(|| denied("Code tool not visible in this run"))?;
                    if *server.get_or_insert(&target.server.id) != target.server.id {
                        return Err(denied("Code execution is restricted to one server"));
                    }
                    out.calls += 1;
                    let ctx = CodeCall {
                        execution: self,
                        tool: target,
                        ordinal: out.calls,
                        decision: Default::default(),
                        authorized: Default::default(),
                        risk: Default::default(),
                    };
                    let id = json!(format!("code:{}:{}", self.id, out.calls));
                    let result = hub
                        .bridge_call_upstream_tool(
                            Some(&self.session.run_token),
                            &tool,
                            args.clone(),
                            None,
                            &id,
                            Some(&ctx),
                        )
                        .await?;
                    self.check(hub).await?;
                    out.intermediate(hub, &ctx, tool, args, result).await?
                }
                Frame::Read { id, offset } => {
                    reads += 1;
                    if reads > 256 || id.len() > 128 {
                        return Err(denied("Code artifact read limit exceeded"));
                    }
                    out.read(hub, self, id, offset).await?
                }
                Frame::Done {
                    value,
                    stdout,
                    stdout_bytes,
                } => {
                    self.check(hub).await?;
                    return out.finish(hub, &self.id, value, stdout, stdout_bytes).await;
                }
                Frame::Error { message } => {
                    return Err(failed(&message.chars().take(256).collect::<String>()));
                }
                Frame::Ready => return Err(failed("Unexpected code worker handshake")),
            };
            input = json!({"value":value});
        }
    }
}

impl McpHub {
    pub(crate) async fn drain_code(&self) {
        if timeout(Duration::from_secs(5), self.code_registry.drain())
            .await
            .is_err()
        {
            tracing::warn!("Code worker cleanup exceeded drain budget");
        }
    }
    async fn code_tools(
        &self,
        s: &RunMcpSession,
        records: Vec<McpServerRecord>,
    ) -> Result<HashMap<String, Tool>> {
        let mut entries = Vec::new();
        for rec in records {
            let rows = self.db.mcp_tool_identities(&rec.id)?;
            let rec = Arc::new(rec);
            for (raw, hash) in rows {
                if rec.tool_policies.get(&raw).is_none_or(|p| p.enabled) {
                    entries.push((rec.clone(), raw, hash));
                }
            }
        }
        let progressive = progressive_discovery(&self.discovery_config(), entries.len());
        let unlocked = s.unlocked_tools.read().await;
        let mut tools = HashMap::new();
        for (server, raw, hash) in entries {
            let name = format!("{}__{}", server.slug, raw);
            if progressive
                && !s.prioritized_mcps.contains(&server.slug)
                && !server.tool_policies.get(&raw).is_some_and(|p| p.pinned)
                && !unlocked.contains(&name)
            {
                continue;
            }
            if tools.insert(name, Tool { server, hash }).is_some() {
                return Err(denied("Ambiguous tool name"));
            }
        }
        Ok(tools)
    }

    pub(super) async fn execute_code(
        self: &Arc<Self>,
        token: Option<&str>,
        args: &Value,
        id: &Value,
    ) -> Result<Value> {
        let token = token.ok_or_else(|| denied("Code Mode requires an active run"))?;
        let (s, records) = self.resolve_active_records(Some(token)).await;
        let s = s
            .filter(|v| enabled(&self.discovery_config(), v))
            .ok_or_else(|| denied("Code Mode is disabled or session expired"))?;
        let source = args
            .get("code")
            .and_then(Value::as_str)
            .filter(|v| {
                !v.trim().is_empty()
                    && v.len() <= 16384
                    && args.as_object().is_some_and(|m| m.len() == 1)
            })
            .ok_or_else(|| {
                Error::InvalidParams("Expected only code (1–16384 UTF-8 bytes)".into())
            })?;
        if !(id.is_string() || id.is_i64() || id.is_u64()) || id.to_string().len() > 1024 {
            return Err(Error::InvalidParams("Invalid code request id".into()));
        }
        let (lease, cancel, _disconnect) = self.code_registry.register(&s, id)?;
        let run_epoch = self.db.get_run(&s.run_id)?.run_epoch;
        let tools = self.code_tools(&s, records).await?;
        let exec = Execution {
            id: Uuid::new_v4().to_string(),
            session: s.clone(),
            run_epoch,
            cancel,
            tools,
            started: Instant::now(),
            approvals: Default::default(),
        };
        exec.check(self).await?;
        let exec_id = exec.id.clone();
        let script_hash = digest(source.as_bytes());
        let request_hash = request_digest(token, id);
        let source = source.to_owned();
        let hub = self.clone();
        tokio::spawn(async move {
            let _lease = lease;
            hub.db
                .run_write(move |db| {
                    db.begin_code_execution(&NewCodeExecution {
                        id: &exec_id,
                        request_hash: &request_hash,
                        workspace_id: &s.workspace_id,
                        thread_id: &s.thread_id,
                        run_id: &s.run_id,
                        node_id: &s.node_id,
                        attempt_epoch: s.attempt_epoch,
                        script_hash: &script_hash,
                    })
                })
                .await?;
            let mut out = Output::default();
            let result = exec.run(&hub, &source, &mut out).await;
            let status = if *exec.cancel.borrow() {
                "cancelled"
            } else if result.is_ok() {
                "completed"
            } else {
                "failed"
            };
            hub.db
                .run_write(move |db| {
                    db.finish_code_execution(&exec.id, status, out.calls, out.bytes, out.truncated)
                })
                .await?;
            result
        })
        .await
        .map_err(|_| failed("Code supervisor stopped"))?
    }
}
