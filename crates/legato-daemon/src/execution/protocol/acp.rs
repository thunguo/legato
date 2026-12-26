use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionOption, ErrorCode, NoteDeliveryMode,
    PermissionMode, RpcError, RunActivityKind,
};
use process_wrap::tokio::ChildWrapper;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, Semaphore, mpsc};
use uuid::Uuid;

use crate::execution::harness::command_compiler::compile_acp_launch;
use crate::execution::harness::process_group::{
    graceful_terminate_tokio, spawn_tokio_process_group,
};
use crate::execution::types::{AdapterRunOutput, AdapterRunRequest};
use crate::infra::sandbox::stays_within_workspace;

use super::watchdog::OrphanWatchdog;
use super::{
    BridgeAttentionContext, PreparedBridgeEnv, apply_bridge_env, emit_activity,
    request_attention_decision, wait_for_cancel,
};

const ACP_COLD_START_CONCURRENCY: usize = 3;
const WARM_ACP_POOL_CAPACITY: usize = 4;
const WARM_ACP_IDLE_TTL: Duration = Duration::from_secs(180);
const MAX_HOST_TERMINAL_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_HOST_READ_FILE_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WarmAcpKey {
    thread_id: String,
    agent_id: String,
    binary_path: PathBuf,
    cwd: PathBuf,
    using_gateway: bool,
    /// Fingerprint of ONLY launch-level CLI flags / env vars so `session/set_mode(modeId)`
    /// switches reuse the live warm ACP process at 0ms latency!
    launch_perm_fingerprint: String,
}

struct WarmAcpConn {
    child: Box<dyn ChildWrapper>,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    session_id: String,
    session_meta: Value,
    next_req_id: i64,
    last_config_seq: u64,
    last_used: Instant,
    /// Keeps ephemeral gateway/MCP dirs alive while the warm process runs!
    _guards: Vec<super::ScopedBridgeDirGuard>,
}

struct AcpWarmPool {
    entries: Mutex<HashMap<WarmAcpKey, WarmAcpConn>>,
}

impl AcpWarmPool {
    fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    async fn take(&self, key: &WarmAcpKey, session_id: &str) -> Option<WarmAcpConn> {
        let mut guard = self.entries.lock().await;
        // Evict expired warm entries first.
        let expired_keys: Vec<WarmAcpKey> = guard
            .iter()
            .filter(|(_, conn)| conn.last_used.elapsed() > WARM_ACP_IDLE_TTL)
            .map(|(k, _)| k.clone())
            .collect();
        for ek in expired_keys {
            if let Some(mut conn) = guard.remove(&ek) {
                graceful_terminate_tokio(&mut conn.child, Duration::from_millis(300)).await;
            }
        }
        // A sibling branch or a more recent turn may have populated the same pool key.
        if guard.get(key)?.session_id != session_id {
            return None;
        }
        let mut conn = guard.remove(key)?;
        // Verify child has not exited while idle.
        if conn.child.try_wait().ok().flatten().is_some() {
            return None;
        }
        Some(conn)
    }

    async fn put(&self, key: WarmAcpKey, mut conn: WarmAcpConn) {
        conn.last_used = Instant::now();
        let mut guard = self.entries.lock().await;
        if let Some(mut replaced) = guard.insert(key, conn) {
            graceful_terminate_tokio(&mut replaced.child, Duration::from_millis(300)).await;
        }
        while guard.len() > WARM_ACP_POOL_CAPACITY {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| k.clone())
            {
                if let Some(mut evicted) = guard.remove(&oldest_key) {
                    graceful_terminate_tokio(&mut evicted.child, Duration::from_millis(300)).await;
                }
            } else {
                break;
            }
        }
    }

    async fn shutdown_all(&self) {
        let drained: Vec<WarmAcpConn> = {
            let mut guard = self.entries.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for mut conn in drained {
            graceful_terminate_tokio(&mut conn.child, Duration::from_millis(400)).await;
        }
    }
}

fn acp_session_start_gate() -> &'static Semaphore {
    static GATE: OnceLock<Semaphore> = OnceLock::new();
    GATE.get_or_init(|| Semaphore::new(ACP_COLD_START_CONCURRENCY))
}

fn global_warm_acp_pool() -> &'static AcpWarmPool {
    static POOL: OnceLock<AcpWarmPool> = OnceLock::new();
    POOL.get_or_init(AcpWarmPool::new)
}

/// Gracefully terminate all pooled warm ACP subprocesses on daemon shutdown/teardown.
pub async fn shutdown_warm_acp_pool() {
    global_warm_acp_pool().shutdown_all().await;
}

/// Host-side sandboxed terminal session owned by one ACP turn (`terminal/create`..`terminal/release`).
struct HostTerminalSlot {
    child: Box<dyn ChildWrapper>,
    output: Arc<Mutex<Vec<u8>>>,
    exit_code: Arc<Mutex<Option<i32>>>,
    reader_task: tokio::task::JoinHandle<()>,
}

impl HostTerminalSlot {
    async fn cleanup(&mut self) {
        graceful_terminate_tokio(&mut self.child, Duration::from_millis(300)).await;
        self.reader_task.abort();
    }
}

/// Unified Agent Client Protocol (ACP v1/v2) stdio JSON-RPC bridge serving:
/// - Built-in flagship ACP Harnesses: `agy`, `kimi`, `opencode`, `dsh`
/// - Any user-registered custom ACP CLI (`acp-*`)
///
/// Wave 2 capabilities:
/// - Persistent Warm ACP Pool (`AcpWarmPool`) eliminating Turn 2+ cold-start latency
/// - Concurrency gate (`acp_session_start_gate`) preventing parallel startup stampedes
/// - `config_option_update` watermark fence preventing stale notifications clobbering model choice
/// - Sandboxed host capabilities (`fs/read_text_file` with `ENOENT -> -32002`, `fs/write_text_file`,
///   `terminal/*` via `process-wrap` jailed to `cwd`, and `session/elicitation` -> `AttentionBus`)
/// - Full `Action <-> Observation` causal activity emission + `plan` / `plan_update`
/// - Three-tier dual-signal `OrphanWatchdog`
pub async fn run(
    binary_path: &Path,
    req: &AdapterRunRequest,
    ctx: &BridgeAttentionContext,
    prepared: &PreparedBridgeEnv,
    perm_mode: PermissionMode,
    chunks: &mpsc::UnboundedSender<String>,
) -> Result<AdapterRunOutput, RpcError> {
    let cwd_str = req.cwd.display().to_string();
    let effective_prompt = match req
        .system_context
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        Some(sys) => format!("{sys}\n\n---\n\n{}", req.prompt),
        None => req.prompt.clone(),
    };

    let effective_native = req
        .native_permission
        .as_ref()
        .or(ctx.native_permission.as_ref());
    let launch_perm_fingerprint = crate::infra::harness_permissions::acp_launch_perm_fingerprint(
        &req.agent_id,
        effective_native,
        perm_mode,
    );
    let warm_key = WarmAcpKey {
        thread_id: ctx.thread_id.clone(),
        agent_id: req.agent_id.clone(),
        binary_path: binary_path.to_path_buf(),
        cwd: req.cwd.clone(),
        using_gateway: prepared.using_gateway,
        launch_perm_fingerprint,
    };

    // Only reuse a warm connection when resuming the exact session (never reuse across fresh/forked runs
    // or when custom ephemeral gateway config files must be swapped).
    let can_use_warm_pool = !prepared.using_gateway && prepared.scoped_file_arg.is_none();
    let warm_conn = if can_use_warm_pool && let Some(sid) = req.resume_session_id.as_deref() {
        global_warm_acp_pool().take(&warm_key, sid).await
    } else {
        None
    };

    let (
        mut child,
        mut stdin,
        mut lines,
        stderr_task,
        mut session_id,
        mut next_req_id,
        mut prompt_req_id,
        mut last_config_seq,
        reused_warm,
    ) = if let Some(mut warm) = warm_conn {
        let sid = warm.session_id.clone();
        ctx.checkpoint_native_session(&req.cwd, &sid).await?;
        let mut n_id = warm.next_req_id;
        let mut p_id = None;
        let mut cfg_seq = warm.last_config_seq;
        // Reuse live initialized ACP process & session directly without re-running `initialize`/`session/load`!
        let dispatch_res = configure_session_and_prompt(
            &mut warm.stdin,
            &sid,
            &warm.session_meta,
            perm_mode,
            effective_native,
            prepared.resolved_model.as_deref(),
            &effective_prompt,
            &mut n_id,
            &mut p_id,
            &mut cfg_seq,
        )
        .await;
        if dispatch_res.is_ok() {
            (
                warm.child,
                warm.stdin,
                warm.lines,
                None,
                Some(sid),
                n_id,
                p_id,
                cfg_seq,
                true,
            )
        } else {
            graceful_terminate_tokio(&mut warm.child, Duration::from_millis(300)).await;
            spawn_cold_acp(binary_path, req, ctx, prepared, perm_mode).await?
        }
    } else {
        spawn_cold_acp(binary_path, req, ctx, prepared, perm_mode).await?
    };

    let mut cancel_rx = ctx.cancel_rx.clone();
    let mut pending_resume = if reused_warm {
        None
    } else {
        req.resume_session_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let mut session_meta = Value::Null;
    let mut full_text = String::new();
    let mut tokens_in: u64 = 0;
    let mut tokens_out: u64 = 0;
    let mut prompt_error: Option<String> = None;
    let mut saw_prompt_response = false;
    let mut host_terminals: HashMap<String, HostTerminalSlot> = HashMap::new();
    let handshake_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut watchdog = OrphanWatchdog::new();

    loop {
        let wd_deadline = watchdog.next_deadline();
        let next_line = tokio::select! {
            line = lines.next_line() => line,
            _ = tokio::time::sleep_until(handshake_deadline), if prompt_req_id.is_none() => {
                cleanup_host_terminals(&mut host_terminals).await;
                graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("{} ACP handshake timed out after 30s", req.agent_id),
                ));
            }
            _ = tokio::time::sleep_until(wd_deadline), if prompt_req_id.is_some() => {
                if watchdog.check_stalled(child.id()) {
                    cleanup_host_terminals(&mut host_terminals).await;
                    graceful_terminate_tokio(&mut child, Duration::from_millis(600)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!(
                            "{} ACP stalled with no stream or OS I/O activity (watchdog tier {})",
                            req.agent_id,
                            watchdog.current_tier().label()
                        ),
                    ));
                }
                continue;
            }
            _ = wait_for_cancel(&mut cancel_rx) => {
                if let Some(sid) = &session_id {
                    let _ = send_rpc(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "method": "session/cancel",
                            "params": { "sessionId": sid }
                        }),
                    )
                    .await;
                }
                cleanup_host_terminals(&mut host_terminals).await;
                graceful_terminate_tokio(&mut child, Duration::from_millis(800)).await;
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("{} ACP run cancelled", req.agent_id),
                ));
            }
        };

        let line = match next_line {
            Ok(Some(l)) => {
                watchdog.mark_activity();
                l
            }
            Ok(None) => break,
            Err(err) => {
                cleanup_host_terminals(&mut host_terminals).await;
                graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("{} ACP stdout read error: {err}", req.agent_id),
                ));
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        // Case A: Server-initiated JSON-RPC request (`session/request_permission`, `fs/*`, `terminal/*`, `elicitation`).
        if msg.get("method").is_some() && msg.get("id").is_some() {
            handle_acp_server_request(
                &msg,
                &req.agent_id,
                &req.cwd,
                ctx,
                perm_mode,
                &mut stdin,
                &mut host_terminals,
            )
            .await?;
            watchdog.mark_activity();
            continue;
        }

        // Case B: Responses to our client requests.
        if let Some(id_num) = msg.get("id").and_then(Value::as_i64) {
            if id_num == 1 {
                if let Some(err) = msg.get("error") {
                    cleanup_host_terminals(&mut host_terminals).await;
                    graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!("{} ACP initialize failed: {err}", req.agent_id),
                    ));
                }
                let supports_load = msg
                    .pointer("/result/agentCapabilities/loadSession")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if supports_load && let Some(res_sid) = pending_resume.take() {
                    send_rpc(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "session/load",
                            "params": {
                                "sessionId": res_sid,
                                "cwd": cwd_str,
                                "mcpServers": prepared.acp_mcp_servers
                            }
                        }),
                    )
                    .await?;
                } else {
                    if pending_resume.is_some() {
                        ctx.set_native_session(&req.cwd, None).await?;
                    }
                    send_rpc(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "session/new",
                            "params": {
                                "cwd": cwd_str,
                                "mcpServers": prepared.acp_mcp_servers
                            }
                        }),
                    )
                    .await?;
                }
            } else if id_num == 2 {
                if msg.get("error").is_some() {
                    ctx.set_native_session(&req.cwd, None).await?;
                    send_rpc(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "session/new",
                            "params": {
                                "cwd": cwd_str,
                                "mcpServers": prepared.acp_mcp_servers
                            }
                        }),
                    )
                    .await?;
                } else {
                    let result = msg.get("result").cloned().unwrap_or(Value::Null);
                    let sid = result
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .or(req.resume_session_id.as_deref())
                        .unwrap_or("")
                        .to_owned();
                    ctx.checkpoint_native_session(&req.cwd, &sid).await?;
                    session_id = Some(sid.clone());
                    session_meta = result.clone();
                    configure_session_and_prompt(
                        &mut stdin,
                        &sid,
                        &result,
                        perm_mode,
                        effective_native,
                        prepared.resolved_model.as_deref(),
                        &effective_prompt,
                        &mut next_req_id,
                        &mut prompt_req_id,
                        &mut last_config_seq,
                    )
                    .await?;
                }
            } else if id_num == 3 {
                if let Some(err) = msg.get("error") {
                    cleanup_host_terminals(&mut host_terminals).await;
                    graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!("{} ACP session/new failed: {err}", req.agent_id),
                    ));
                }
                let result = msg.get("result").cloned().unwrap_or(Value::Null);
                let sid = result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        RpcError::new(
                            ErrorCode::AgentExecutionFailed,
                            format!("{} ACP session/new missing sessionId", req.agent_id),
                        )
                    })?
                    .to_owned();
                ctx.checkpoint_native_session(&req.cwd, &sid).await?;
                session_id = Some(sid.clone());
                session_meta = result.clone();
                configure_session_and_prompt(
                    &mut stdin,
                    &sid,
                    &result,
                    perm_mode,
                    effective_native,
                    prepared.resolved_model.as_deref(),
                    &effective_prompt,
                    &mut next_req_id,
                    &mut prompt_req_id,
                    &mut last_config_seq,
                )
                .await?;
            } else if Some(id_num) == prompt_req_id {
                saw_prompt_response = true;
                if let Some(err) = msg.get("error") {
                    let detail = err
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| err.to_string());
                    prompt_error = Some(detail);
                } else if let Some(u) = msg.pointer("/result/usage") {
                    if let Some(i) = u
                        .get("inputTokens")
                        .or_else(|| u.get("input_tokens"))
                        .and_then(Value::as_u64)
                    {
                        tokens_in = i;
                    }
                    if let Some(o) = u
                        .get("outputTokens")
                        .or_else(|| u.get("output_tokens"))
                        .and_then(Value::as_u64)
                    {
                        tokens_out = o;
                    }
                    watchdog.mark_usage_seen();
                }
                break;
            }
            continue;
        }

        // Case C: ACP streaming notifications (`session/update`).
        // Fence strictly by `prompt_req_id.is_some()` so `session/load` history replay NEVER
        // pollutes the current turn's `full_text` or emits duplicate live deltas!
        if msg.get("method").and_then(Value::as_str) == Some("session/update") {
            if prompt_req_id.is_none() {
                continue;
            }
            let update = msg.pointer("/params/update").unwrap_or(&Value::Null);
            let kind = update
                .get("sessionUpdate")
                .or_else(|| update.get("session_update"))
                .and_then(Value::as_str)
                .unwrap_or("");
            match kind {
                "agent_message_chunk" => {
                    let text_opt = update
                        .pointer("/content/text")
                        .and_then(Value::as_str)
                        .or_else(|| update.get("content").and_then(Value::as_str));
                    if let Some(t) = text_opt
                        && !t.is_empty()
                    {
                        full_text.push_str(t);
                        let _ = chunks.send(t.to_owned());
                    }
                }
                "agent_thought_chunk" => {
                    let text_opt = update
                        .pointer("/content/text")
                        .and_then(Value::as_str)
                        .or_else(|| update.get("content").and_then(Value::as_str));
                    if let Some(t) = text_opt
                        && !t.is_empty()
                    {
                        emit_activity(
                            ctx,
                            RunActivityKind::ThinkingDelta,
                            "Thinking",
                            Some(t.chars().take(240).collect()),
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                        );
                    }
                }
                "tool_call" => {
                    // Preserve full Action causal metadata (input, path, command).
                    let title = update
                        .get("title")
                        .or_else(|| update.get("name"))
                        .or_else(|| update.get("kind"))
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    let path = update
                        .pointer("/locations/0/path")
                        .or_else(|| update.pointer("/rawInput/file_path"))
                        .or_else(|| update.pointer("/rawInput/path"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let command = update
                        .pointer("/rawInput/command")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let detail = update
                        .get("rawInput")
                        .filter(|v| !v.is_null())
                        .map(|v| truncate_chars(&v.to_string(), 240));
                    super::emit_call(
                        ctx,
                        update.get("toolCallId"),
                        RunActivityKind::ToolStarted,
                        title,
                        detail,
                        path,
                        command,
                        Some("running".to_owned()),
                        None,
                        None,
                        None,
                    );
                }
                "tool_call_update" => {
                    let status = update.get("status").and_then(Value::as_str).unwrap_or("");
                    let title = update
                        .get("title")
                        .or_else(|| update.get("toolCallId"))
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    let path = update
                        .pointer("/locations/0/path")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let output_detail = extract_acp_tool_observation(update);
                    if matches!(status, "completed" | "failed" | "cancelled") {
                        super::emit_call(
                            ctx,
                            update.get("toolCallId"),
                            RunActivityKind::ToolFinished,
                            title,
                            output_detail.clone(),
                            path.clone(),
                            None,
                            Some(status.to_owned()),
                            None,
                            None,
                            None,
                        );
                        // Also emit structured `FileChanged` when a diff content block is attached.
                        if status == "completed"
                            && let Some(changed_path) = extract_acp_diff_path(update).or(path)
                            && has_acp_diff_content(update)
                        {
                            super::emit_call(
                                ctx,
                                update.get("toolCallId"),
                                RunActivityKind::FileChanged,
                                changed_path.clone(),
                                output_detail,
                                Some(changed_path),
                                None,
                                Some("changed".to_owned()),
                                None,
                                None,
                                None,
                            );
                        }
                    } else if let Some(delta) = output_detail {
                        super::emit_call(
                            ctx,
                            update.get("toolCallId"),
                            RunActivityKind::ToolOutputDelta,
                            title,
                            Some(delta),
                            path,
                            None,
                            (!status.is_empty()).then(|| status.to_owned()),
                            None,
                            None,
                            None,
                        );
                    }
                }
                "plan" | "plan_update" => {
                    if let Some(entries) = update.get("entries").and_then(Value::as_array) {
                        let summary: Vec<String> = entries
                            .iter()
                            .take(6)
                            .filter_map(|e| {
                                let content = e.get("content").and_then(Value::as_str)?;
                                let st =
                                    e.get("status").and_then(Value::as_str).unwrap_or("pending");
                                Some(format!("[{st}] {}", truncate_chars(content, 72)))
                            })
                            .collect();
                        if !summary.is_empty() {
                            emit_activity(
                                ctx,
                                RunActivityKind::PlanUpdated,
                                format!("Plan ({} steps)", entries.len()),
                                Some(summary.join(" · ")),
                                None,
                                None,
                                Some("updated".to_owned()),
                                None,
                                None,
                                None,
                            );
                        }
                    }
                }
                "config_option_update" => {
                    // Watermark fence: ignore stale notifications whose sequence is older than
                    // our last explicit `session/set_config_option` request!
                    let notif_seq = update
                        .get("seq")
                        .or_else(|| msg.pointer("/params/seq"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    if notif_seq >= last_config_seq
                        && let Some(opts) = update.get("configOptions")
                        && session_meta.is_object()
                        && let Some(obj) = session_meta.as_object_mut()
                    {
                        obj.insert("configOptions".to_owned(), opts.clone());
                    }
                }
                "usage_update" => {
                    if let Some(i) = update
                        .get("inputTokens")
                        .or_else(|| update.get("input_tokens"))
                        .and_then(Value::as_u64)
                    {
                        tokens_in = i;
                    }
                    if let Some(o) = update
                        .get("outputTokens")
                        .or_else(|| update.get("output_tokens"))
                        .and_then(Value::as_u64)
                    {
                        tokens_out = o;
                    }
                }
                _ => {}
            }
        }
    }

    cleanup_host_terminals(&mut host_terminals).await;

    let (parsed_modes, parsed_cur_mode) =
        crate::execution::catalog::parse_acp_session_modes(&session_meta);
    let discovered_acp_modes =
        (!parsed_modes.is_empty()).then_some((parsed_modes, parsed_cur_mode));

    // If the turn completed cleanly and warm pooling is allowed, park the live ACP server
    // in `AcpWarmPool` so Turn 2 executes with zero process spawn latency!
    if saw_prompt_response
        && prompt_error.is_none()
        && can_use_warm_pool
        && let Some(sid) = session_id.clone().filter(|s| !s.is_empty())
        && child.try_wait().ok().flatten().is_none()
    {
        if let Some(t) = stderr_task {
            t.abort();
        }
        global_warm_acp_pool()
            .put(
                warm_key,
                WarmAcpConn {
                    child,
                    stdin,
                    lines,
                    session_id: sid.clone(),
                    session_meta,
                    next_req_id,
                    last_config_seq,
                    last_used: Instant::now(),
                    _guards: Vec::new(),
                },
            )
            .await;
        return Ok(AdapterRunOutput {
            full_text,
            tokens_in: i64::try_from(tokens_in).unwrap_or(i64::MAX),
            tokens_out: i64::try_from(tokens_out).unwrap_or(i64::MAX),
            native_session_id: Some(sid),
            stderr_diagnostics: None,
            discovered_acp_modes,
        });
    }

    drop(stdin);
    let exit_status = if saw_prompt_response {
        graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
        child.try_wait().ok().flatten()
    } else {
        match tokio::time::timeout(Duration::from_secs(3), child.wait()).await {
            Ok(Ok(st)) => Some(st),
            _ => {
                graceful_terminate_tokio(&mut child, Duration::from_millis(400)).await;
                child.try_wait().ok().flatten()
            }
        }
    };
    let stderr_text = match stderr_task {
        Some(t) => t.await.unwrap_or_default(),
        None => String::new(),
    };

    if let Some(err) = prompt_error {
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, err));
    }
    if !saw_prompt_response {
        let detail = if !stderr_text.trim().is_empty() {
            stderr_text.trim().to_owned()
        } else if let Some(st) = exit_status {
            format!(
                "{} ACP exited prematurely before prompt completion (status {})",
                req.agent_id,
                st.code().unwrap_or(-1)
            )
        } else {
            format!(
                "{} ACP closed stdout prematurely before prompt completion",
                req.agent_id
            )
        };
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, detail));
    }

    Ok(AdapterRunOutput {
        full_text,
        tokens_in: i64::try_from(tokens_in).unwrap_or(i64::MAX),
        tokens_out: i64::try_from(tokens_out).unwrap_or(i64::MAX),
        native_session_id: session_id,
        stderr_diagnostics: (!stderr_text.trim().is_empty()).then_some(stderr_text),
        discovered_acp_modes,
    })
}

type ColdAcpTuple = (
    Box<dyn ChildWrapper>,
    ChildStdin,
    Lines<BufReader<ChildStdout>>,
    Option<tokio::task::JoinHandle<String>>,
    Option<String>,
    i64,
    Option<i64>,
    u64,
    bool,
);

async fn spawn_cold_acp(
    binary_path: &Path,
    req: &AdapterRunRequest,
    ctx: &BridgeAttentionContext,
    prepared: &PreparedBridgeEnv,
    perm_mode: PermissionMode,
) -> Result<ColdAcpTuple, RpcError> {
    // Acquire bounded startup concurrency gate (`acp-session-start-gate`) so parallel rooms/compares
    // never stampede CLI startups or OAuth token refreshes.
    let _permit = acp_session_start_gate()
        .acquire()
        .await
        .map_err(|_| RpcError::new(ErrorCode::InternalError, "ACP startup gate closed"))?;

    let effective_native = req
        .native_permission
        .as_ref()
        .or(ctx.native_permission.as_ref());
    let compiled = compile_acp_launch(
        &req.agent_id,
        &req.cwd,
        perm_mode,
        effective_native,
        &prepared.mcp_cli_args,
        prepared.scoped_file_arg.as_ref(),
        ctx.custom_acp_spec.as_ref(),
    )
    .ok_or_else(|| {
        RpcError::new(
            ErrorCode::AgentUnavailable,
            format!("unsupported ACP harness '{}'", req.agent_id),
        )
    })?;

    let mut cmd = Command::new(binary_path);
    cmd.current_dir(if req.cwd.is_dir() {
        req.cwd.as_path()
    } else {
        Path::new(".")
    })
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    for (k, v) in &compiled.env {
        cmd.env(k, v);
    }
    apply_bridge_env(&mut cmd, prepared);
    cmd.args(&compiled.args);

    let mut child = spawn_tokio_process_group(cmd).map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed to spawn {} ACP server: {err}", req.agent_id),
        )
    })?;

    let mut stdin = child
        .stdin()
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "ACP bridge stdin unavailable"))?;
    let stdout = child
        .stdout()
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "ACP bridge stdout unavailable"))?;
    let stderr = child.stderr().take();

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_string(&mut buf).await;
        }
        buf
    });

    // 1. ACP v1/v2 `initialize` handshake advertising Legato's sandboxed host capabilities.
    let allow_mutating_host = perm_mode != PermissionMode::ReadOnly;
    send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {
                        "readTextFile": true,
                        "writeTextFile": allow_mutating_host
                    },
                    "terminal": allow_mutating_host,
                    "elicitation": true
                },
                "clientInfo": {
                    "name": "legato",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
    )
    .await?;

    let lines = BufReader::new(stdout).lines();
    Ok((
        child,
        stdin,
        lines,
        Some(stderr_task),
        None,
        10,
        None,
        0,
        false,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn configure_session_and_prompt(
    stdin: &mut ChildStdin,
    sid: &str,
    session_result: &Value,
    perm_mode: PermissionMode,
    native_permission: Option<&legato_protocol::NativePermissionSelection>,
    resolved_model: Option<&str>,
    prompt: &str,
    next_req_id: &mut i64,
    prompt_req_id: &mut Option<i64>,
    last_config_seq: &mut u64,
) -> Result<(), RpcError> {
    // 1. Set ACP session mode:
    //    - ReadOnly isolation ALWAYS enforces `plan` if advertised.
    //    - Explicit `NativePermissionSelection::Mode { mode_id }` passes exact `modeId` via `session/set_mode`.
    //    - `NativePermissionSelection::FollowCliDefault` leaves the ACP server's current mode untouched.
    //    - Legacy `PermissionMode` falls back to candidate matching.
    if let Some(avail) = session_result
        .pointer("/modes/availableModes")
        .and_then(Value::as_array)
    {
        let current = session_result
            .pointer("/modes/currentModeId")
            .and_then(Value::as_str);
        let target_mode: Option<&str> = if perm_mode == PermissionMode::ReadOnly {
            avail.iter().find_map(|m| {
                m.get("id")
                    .and_then(Value::as_str)
                    .filter(|id| *id == "plan")
            })
        } else if let Some(sel) = native_permission {
            match sel {
                legato_protocol::NativePermissionSelection::FollowCliDefault => None,
                legato_protocol::NativePermissionSelection::Mode { mode_id } => {
                    avail.iter().find_map(|m| {
                        m.get("id")
                            .and_then(Value::as_str)
                            .filter(|id| *id == mode_id.as_str())
                    })
                }
                _ => None,
            }
        } else {
            let desired_candidates: &[&str] = match perm_mode {
                PermissionMode::ReadOnly => &["plan"],
                PermissionMode::Auto => &["auto", "accept-edits", "yolo"],
                PermissionMode::Ask | PermissionMode::Smart => &["default"],
            };
            desired_candidates.iter().find_map(|cand| {
                avail
                    .iter()
                    .find_map(|m| m.get("id").and_then(Value::as_str).filter(|id| id == cand))
            })
        };
        if let Some(target_mode) = target_mode
            && current != Some(target_mode)
        {
            let id = *next_req_id;
            *next_req_id += 1;
            send_rpc(
                stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "session/set_mode",
                    "params": { "sessionId": sid, "modeId": target_mode }
                }),
            )
            .await?;
        }
    }

    // 2. Select model via ACP `session/set_config_option` and bump config watermark sequence.
    if let Some(model_want) = resolved_model.filter(|m| !m.is_empty() && *m != "default")
        && let Some(cfg_opts) = session_result
            .get("configOptions")
            .and_then(Value::as_array)
    {
        for opt in cfg_opts {
            if opt.get("category").and_then(Value::as_str) == Some("model")
                && let Some(opt_id) = opt.get("id").and_then(Value::as_str)
                && let Some(choices) = opt.get("options").and_then(Value::as_array)
                && let Some(matched) = choices.iter().find_map(|c| {
                    let v = c.get("value").and_then(Value::as_str)?;
                    (v == model_want || v.ends_with(&format!("/{model_want}"))).then_some(v)
                })
                && opt.get("currentValue").and_then(Value::as_str) != Some(matched)
            {
                let id = *next_req_id;
                *next_req_id += 1;
                *last_config_seq = last_config_seq.saturating_add(1);
                send_rpc(
                    stdin,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "method": "session/set_config_option",
                        "params": {
                            "sessionId": sid,
                            "configId": opt_id,
                            "value": matched
                        }
                    }),
                )
                .await?;
            }
        }
    }

    // 3. Dispatch `session/prompt`.
    let pid = *next_req_id;
    *next_req_id += 1;
    *prompt_req_id = Some(pid);
    send_rpc(
        stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": pid,
            "method": "session/prompt",
            "params": {
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": prompt }]
            }
        }),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn handle_acp_server_request(
    msg: &Value,
    agent_id: &str,
    cwd: &Path,
    ctx: &BridgeAttentionContext,
    perm_mode: PermissionMode,
    stdin: &mut ChildStdin,
    host_terminals: &mut HashMap<String, HostTerminalSlot>,
) -> Result<(), RpcError> {
    let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").unwrap_or(&Value::Null);

    match method {
        "session/request_permission" => {
            handle_acp_permission(req_id, params, agent_id, cwd, ctx, perm_mode, stdin).await
        }
        "fs/read_text_file" => handle_acp_fs_read(req_id, params, cwd, stdin).await,
        "fs/write_text_file" => {
            handle_acp_fs_write(req_id, params, agent_id, cwd, ctx, perm_mode, stdin).await
        }
        "terminal/create" => {
            handle_acp_terminal_create(
                req_id,
                params,
                agent_id,
                cwd,
                ctx,
                perm_mode,
                stdin,
                host_terminals,
            )
            .await
        }
        "terminal/output" => handle_acp_terminal_output(req_id, params, stdin, host_terminals).await,
        "terminal/wait_for_exit" => {
            handle_acp_terminal_wait(req_id, params, stdin, host_terminals).await
        }
        "terminal/kill" => handle_acp_terminal_kill(req_id, params, stdin, host_terminals).await,
        "terminal/release" => {
            handle_acp_terminal_release(req_id, params, stdin, host_terminals).await
        }
        "session/elicitation" | "elicitation/create" => {
            handle_acp_elicitation(req_id, params, agent_id, ctx, stdin).await
        }
        _ => {
            send_rpc(
                stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32601, "message": format!("unsupported ACP host method: {method}") }
                }),
            )
            .await
        }
    }
}

async fn handle_acp_fs_read(
    req_id: Value,
    params: &Value,
    cwd: &Path,
    stdin: &mut ChildStdin,
) -> Result<(), RpcError> {
    let Some(raw_path) = params.get("path").and_then(Value::as_str) else {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32602, "message": "fs/read_text_file missing path" }
            }),
        )
        .await;
    };
    let target = resolve_jailed_path(cwd, raw_path);
    let Some(safe_path) = target else {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32603, "message": format!("path escapes workspace sandbox: {raw_path}") }
            }),
        )
        .await;
    };
    match tokio::fs::read(&safe_path).await {
        Ok(bytes) => {
            let truncated = bytes.len() > MAX_HOST_READ_FILE_BYTES;
            let slice = if truncated {
                &bytes[..MAX_HOST_READ_FILE_BYTES]
            } else {
                &bytes
            };
            let mut content = String::from_utf8_lossy(slice).into_owned();
            // Optional ACP `line` (1-indexed) and `limit` slicing.
            if let Some(start_line) = params.get("line").and_then(Value::as_u64) {
                let skip = usize::try_from(start_line.saturating_sub(1)).unwrap_or(0);
                let limit = params
                    .get("limit")
                    .and_then(Value::as_u64)
                    .and_then(|l| usize::try_from(l).ok())
                    .unwrap_or(usize::MAX);
                content = content
                    .lines()
                    .skip(skip)
                    .take(limit)
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            send_rpc(
                stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "content": content }
                }),
            )
            .await
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Map ENOENT to standard ACP/MCP `resourceNotFound` (-32002) error code!
            send_rpc(
                stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32002, "message": format!("resourceNotFound: {raw_path}") }
                }),
            )
            .await
        }
        Err(err) => send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32603, "message": format!("failed reading {raw_path}: {err}") }
            }),
        )
        .await,
    }
}

async fn handle_acp_fs_write(
    req_id: Value,
    params: &Value,
    agent_id: &str,
    cwd: &Path,
    ctx: &BridgeAttentionContext,
    perm_mode: PermissionMode,
    stdin: &mut ChildStdin,
) -> Result<(), RpcError> {
    if perm_mode == PermissionMode::ReadOnly {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32603, "message": "fs/write_text_file denied in read_only mode" }
            }),
        )
        .await;
    }
    let Some(raw_path) = params.get("path").and_then(Value::as_str) else {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32602, "message": "fs/write_text_file missing path" }
            }),
        )
        .await;
    };
    let content = params.get("content").and_then(Value::as_str).unwrap_or("");
    let Some(safe_path) = resolve_jailed_path(cwd, raw_path) else {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32603, "message": format!("path escapes workspace sandbox: {raw_path}") }
            }),
        )
        .await;
    };

    {
        let evidence = json!({
            "harness": agent_id,
            "protocol": "acp",
            "method": "fs/write_text_file",
            "path": raw_path,
            "bytes": content.len(),
        })
        .to_string();
        let (decision, ack_tx) = super::request_with_defaults(
            ctx,
            AttentionKind::Permission,
            format!("{agent_id} 写入文件 · {}", truncate_chars(raw_path, 60)),
            format!("允许写入 `{raw_path}` ({} bytes)?", content.len()),
            "允许后将修改工作区中的该文件。".to_owned(),
            evidence,
            default_permission_options(),
            false,
            Some(req_id.to_string()),
            Some(super::permission::Defaults {
                root: cwd,
                auto_allow: perm_mode != PermissionMode::Ask,
                read_only: perm_mode == PermissionMode::ReadOnly,
            }),
        )
        .await?;
        if !matches!(
            decision.action,
            AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
        ) {
            let deny_msg = decision
                .note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Denied by user in Legato Inbox");
            let _ = ack_tx.send(Ok(if decision.note.is_some() {
                NoteDeliveryMode::InlineWithResponse
            } else {
                NoteDeliveryMode::None
            }));
            return send_rpc(
                stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32000, "message": deny_msg }
                }),
            )
            .await;
        }
        let _ = ack_tx.send(Ok(NoteDeliveryMode::None));
    }

    if let Some(parent) = safe_path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    match tokio::fs::write(&safe_path, content.as_bytes()).await {
        Ok(()) => {
            emit_activity(
                ctx,
                RunActivityKind::FileChanged,
                raw_path,
                Some(format!("wrote {} bytes via ACP host fs", content.len())),
                Some(raw_path.to_owned()),
                None,
                Some("written".to_owned()),
                None,
                None,
                None,
            );
            send_rpc(
                stdin,
                &json!({ "jsonrpc": "2.0", "id": req_id, "result": {} }),
            )
            .await
        }
        Err(err) => send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32603, "message": format!("failed writing {raw_path}: {err}") }
            }),
        )
        .await,
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_acp_terminal_create(
    req_id: Value,
    params: &Value,
    agent_id: &str,
    cwd: &Path,
    ctx: &BridgeAttentionContext,
    perm_mode: PermissionMode,
    stdin: &mut ChildStdin,
    host_terminals: &mut HashMap<String, HostTerminalSlot>,
) -> Result<(), RpcError> {
    if perm_mode == PermissionMode::ReadOnly {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32603, "message": "terminal/create denied in read_only mode" }
            }),
        )
        .await;
    }
    let raw_cmd = params
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw_cmd.is_empty() {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32602, "message": "terminal/create missing command" }
            }),
        )
        .await;
    }
    let raw_args: Vec<String> = params
        .get("args")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let display_cmd = if raw_args.is_empty() {
        raw_cmd.to_owned()
    } else {
        format!("{raw_cmd} {}", raw_args.join(" "))
    };
    let term_cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .and_then(|p| resolve_jailed_path(cwd, p))
        .unwrap_or_else(|| cwd.to_path_buf());

    let effective_shell_override;
    {
        let evidence = json!({
            "harness": agent_id,
            "protocol": "acp",
            "method": "terminal/create",
            "command": display_cmd,
            "cwd": term_cwd.display().to_string(),
        })
        .to_string();
        let (decision, ack_tx) = super::request_with_defaults(
            ctx,
            AttentionKind::Permission,
            format!("{agent_id} 执行命令 · {}", truncate_chars(&display_cmd, 60)),
            display_cmd.clone(),
            "允许后将在沙盒进程组中执行该命令，可随时终止。".to_owned(),
            evidence,
            default_permission_options(),
            true,
            Some(req_id.to_string()),
            Some(super::permission::Defaults {
                root: cwd,
                auto_allow: perm_mode != PermissionMode::Ask,
                read_only: perm_mode == PermissionMode::ReadOnly,
            }),
        )
        .await?;
        if !matches!(
            decision.action,
            AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
        ) {
            let deny_msg = decision
                .note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Denied by user in Legato Inbox");
            let _ = ack_tx.send(Ok(if decision.note.is_some() {
                NoteDeliveryMode::InlineWithResponse
            } else {
                NoteDeliveryMode::None
            }));
            return send_rpc(
                stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32000, "message": deny_msg }
                }),
            )
            .await;
        }
        effective_shell_override = decision
            .command_override
            .clone()
            .filter(|s| !s.trim().is_empty());
        let _ = ack_tx.send(Ok(NoteDeliveryMode::None));
    }

    let mut cmd = if let Some(ref overridden) = effective_shell_override {
        let mut c = Command::new("sh");
        c.arg("-lc").arg(overridden);
        c
    } else if raw_args.is_empty() && raw_cmd.contains(' ') {
        let mut c = Command::new("sh");
        c.arg("-lc").arg(raw_cmd);
        c
    } else {
        let mut c = Command::new(raw_cmd);
        c.args(&raw_args);
        c
    };
    cmd.current_dir(&term_cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true);
    if let Some(env_arr) = params.get("env").and_then(Value::as_array) {
        for item in env_arr {
            if let (Some(k), Some(v)) = (
                item.get("name").and_then(Value::as_str),
                item.get("value").and_then(Value::as_str),
            ) {
                cmd.env(k, v);
            }
        }
    }

    let mut child = match spawn_tokio_process_group(cmd) {
        Ok(c) => c,
        Err(err) => {
            return send_rpc(
                stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32603, "message": format!("terminal/create failed: {err}") }
                }),
            )
            .await;
        }
    };

    let mut out_pipe = child.stdout().take();
    let mut err_pipe = child.stderr().take();
    let output = Arc::new(Mutex::new(Vec::<u8>::new()));
    let exit_code = Arc::new(Mutex::new(None::<i32>));
    let out_c = Arc::clone(&output);
    let reader_task = tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            let mut progressed = false;
            if let Some(ref mut o) = out_pipe {
                match o.read(&mut buf).await {
                    Ok(0) => out_pipe = None,
                    Ok(n) => {
                        append_bounded(&out_c, &buf[..n]).await;
                        progressed = true;
                    }
                    Err(_) => out_pipe = None,
                }
            }
            if let Some(ref mut e) = err_pipe {
                match e.read(&mut buf).await {
                    Ok(0) => err_pipe = None,
                    Ok(n) => {
                        append_bounded(&out_c, &buf[..n]).await;
                        progressed = true;
                    }
                    Err(_) => err_pipe = None,
                }
            }
            if out_pipe.is_none() && err_pipe.is_none() {
                break;
            }
            if !progressed {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    });

    let terminal_id = format!("term_{}", Uuid::new_v4().simple());
    host_terminals.insert(
        terminal_id.clone(),
        HostTerminalSlot {
            child,
            output,
            exit_code,
            reader_task,
        },
    );
    emit_activity(
        ctx,
        RunActivityKind::ToolStarted,
        "SandboxTerminal",
        None,
        Some(term_cwd.display().to_string()),
        Some(effective_shell_override.unwrap_or(display_cmd)),
        Some("running".to_owned()),
        None,
        None,
        None,
    );
    send_rpc(
        stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": { "terminalId": terminal_id }
        }),
    )
    .await
}

async fn handle_acp_terminal_output(
    req_id: Value,
    params: &Value,
    stdin: &mut ChildStdin,
    host_terminals: &mut HashMap<String, HostTerminalSlot>,
) -> Result<(), RpcError> {
    let tid = params
        .get("terminalId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(slot) = host_terminals.get_mut(tid) else {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32002, "message": format!("unknown terminalId: {tid}") }
            }),
        )
        .await;
    };
    if let Ok(Some(st)) = slot.child.try_wait() {
        *slot.exit_code.lock().await = Some(st.code().unwrap_or(-1));
    }
    let text = String::from_utf8_lossy(&slot.output.lock().await).into_owned();
    let code = *slot.exit_code.lock().await;
    let mut result =
        json!({ "output": text, "truncated": text.len() >= MAX_HOST_TERMINAL_OUTPUT_BYTES });
    if let Some(c) = code {
        result["exitStatus"] = json!({ "exitCode": c });
    }
    send_rpc(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": req_id, "result": result }),
    )
    .await
}

async fn handle_acp_terminal_wait(
    req_id: Value,
    params: &Value,
    stdin: &mut ChildStdin,
    host_terminals: &mut HashMap<String, HostTerminalSlot>,
) -> Result<(), RpcError> {
    let tid = params
        .get("terminalId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(slot) = host_terminals.get_mut(tid) else {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32002, "message": format!("unknown terminalId: {tid}") }
            }),
        )
        .await;
    };
    let code = match tokio::time::timeout(Duration::from_secs(60), slot.child.wait()).await {
        Ok(Ok(st)) => st.code().unwrap_or(-1),
        _ => {
            graceful_terminate_tokio(&mut slot.child, Duration::from_millis(400)).await;
            -1
        }
    };
    *slot.exit_code.lock().await = Some(code);
    send_rpc(
        stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": { "exitCode": code }
        }),
    )
    .await
}

async fn handle_acp_terminal_kill(
    req_id: Value,
    params: &Value,
    stdin: &mut ChildStdin,
    host_terminals: &mut HashMap<String, HostTerminalSlot>,
) -> Result<(), RpcError> {
    let tid = params
        .get("terminalId")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(slot) = host_terminals.get_mut(tid) {
        graceful_terminate_tokio(&mut slot.child, Duration::from_millis(400)).await;
    }
    send_rpc(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": req_id, "result": {} }),
    )
    .await
}

async fn handle_acp_terminal_release(
    req_id: Value,
    params: &Value,
    stdin: &mut ChildStdin,
    host_terminals: &mut HashMap<String, HostTerminalSlot>,
) -> Result<(), RpcError> {
    let tid = params
        .get("terminalId")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(mut slot) = host_terminals.remove(tid) {
        slot.cleanup().await;
    }
    send_rpc(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": req_id, "result": {} }),
    )
    .await
}

async fn handle_acp_elicitation(
    req_id: Value,
    params: &Value,
    agent_id: &str,
    ctx: &BridgeAttentionContext,
    stdin: &mut ChildStdin,
) -> Result<(), RpcError> {
    let message = params
        .get("message")
        .or_else(|| params.get("prompt"))
        .and_then(Value::as_str)
        .unwrap_or("执行者需要你的补充信息以继续");
    let evidence = json!({
        "harness": agent_id,
        "protocol": "acp",
        "method": "session/elicitation",
        "params": params,
    })
    .to_string();
    let (decision, ack_tx) = request_attention_decision(
        ctx,
        AttentionKind::Question,
        format!("{agent_id} 询问 · {}", truncate_chars(message, 60)),
        message.to_owned(),
        "回复后执行者将基于你的回答继续当前会话。".to_owned(),
        evidence,
        Vec::new(),
        true,
        Some(req_id.to_string()),
    )
    .await?;

    let result = if decision.action == AttentionDecisionAction::Deny {
        json!({ "action": "decline" })
    } else {
        let answer = decision
            .answer_text
            .as_deref()
            .or(decision.note.as_deref())
            .unwrap_or("")
            .trim();
        json!({
            "action": "accept",
            "content": { "answer": answer }
        })
    };
    let send_res = send_rpc(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": req_id, "result": result }),
    )
    .await;
    match send_res {
        Ok(()) => {
            let _ = ack_tx.send(Ok(NoteDeliveryMode::InlineWithResponse));
            Ok(())
        }
        Err(e) => {
            let _ = ack_tx.send(Err(e.detail.clone()));
            Err(e)
        }
    }
}

async fn handle_acp_permission(
    req_id: Value,
    params: &Value,
    agent_id: &str,
    cwd: &Path,
    ctx: &BridgeAttentionContext,
    perm_mode: PermissionMode,
    stdin: &mut ChildStdin,
) -> Result<(), RpcError> {
    let raw_opts = params
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let pick_option = |kinds: &[&str]| -> Option<String> {
        for want in kinds {
            if let Some(found) = raw_opts.iter().find_map(|o| {
                let k = o.get("kind").and_then(Value::as_str)?;
                (k == *want)
                    .then(|| o.get("optionId").and_then(Value::as_str).map(str::to_owned))?
            }) {
                return Some(found);
            }
        }
        None
    };

    let tool_call = params.get("toolCall").unwrap_or(&Value::Null);
    let tc_title = tool_call
        .get("title")
        .or_else(|| tool_call.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("执行工具操作");
    let tc_kind = tool_call
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("tool");
    let tc_cmd = tool_call
        .pointer("/rawInput/command")
        .or_else(|| tool_call.get("command"))
        .and_then(Value::as_str)
        .unwrap_or(tc_title);
    let tc_path = tool_call
        .pointer("/rawInput/path")
        .or_else(|| tool_call.pointer("/rawInput/file_path"))
        .and_then(Value::as_str);
    let is_plan_exit = tc_title.to_lowercase().contains("exit_plan")
        || tc_title.to_lowercase().contains("exitplan");
    let risk_eval =
        crate::infra::DefaultRiskAnalyzer::evaluate_deterministic(None, tc_cmd, tc_path);
    let eff_tier = if perm_mode == PermissionMode::ReadOnly {
        legato_protocol::PermissionRiskTier::ReadOnly
    } else {
        ctx.permission_risk_tier
    };

    let auto_allow = crate::infra::DefaultRiskAnalyzer::should_auto_allow_with_assist(
        eff_tier,
        ctx.smart_risk_assist,
        &risk_eval,
        is_plan_exit,
    );
    let mut ui_options = Vec::new();
    for o in &raw_opts {
        let Some(oid) = o.get("optionId").and_then(Value::as_str) else {
            continue;
        };
        let label = o.get("name").and_then(Value::as_str).unwrap_or(oid);
        let kind = o.get("kind").and_then(Value::as_str).unwrap_or("");
        let (action, high_impact) = match kind {
            "allow_once" => ("allow", true),
            "allow_always" => ("allow_similar", true),
            "reject_once" | "reject_always" => ("deny", false),
            _ => ("allow", false),
        };
        ui_options.push(AttentionOption {
            id: oid.to_owned(),
            label: label.to_owned(),
            description: None,
            action: Some(action.to_owned()),
            high_impact,
        });
    }
    if ui_options.is_empty() {
        ui_options = default_permission_options();
    }

    let consequence = match tc_kind {
        "execute" => "允许后将在工作区执行命令，可能修改文件或系统状态。",
        "edit" | "write" | "delete" => "允许后将写入、修改或删除工作区文件。",
        _ => "允许后执行者将继续执行该工具操作。",
    }
    .to_owned();

    let evidence = json!({
        "harness": agent_id,
        "protocol": "acp",
        "toolCall": tool_call,
        "options": raw_opts,
    })
    .to_string();

    let (decision, ack_tx) = super::request_with_defaults(
        ctx,
        AttentionKind::Permission,
        format!("{agent_id} 请求权限 · {}", truncate_chars(tc_title, 64)),
        tc_title.to_owned(),
        consequence,
        evidence,
        ui_options,
        false,
        Some(req_id.to_string()),
        Some(super::permission::Defaults {
            root: cwd,
            auto_allow,
            read_only: perm_mode == PermissionMode::ReadOnly,
        }),
    )
    .await?;

    let outcome = match decision.action {
        AttentionDecisionAction::Allow => {
            if let Some(exact) = decision.selected_option_ids.first().filter(|id| {
                raw_opts.iter().any(|o| {
                    o.get("optionId").and_then(Value::as_str) == Some(id.as_str())
                        && o["kind"] != "allow_always"
                })
            }) {
                json!({ "outcome": "selected", "optionId": exact })
            } else if let Some(oid) = pick_option(&["allow_once"]) {
                json!({ "outcome": "selected", "optionId": oid })
            } else {
                json!({ "outcome": "cancelled" })
            }
        }
        _ => {
            if let Some(oid) = pick_option(&["reject_once", "reject_always"]) {
                json!({ "outcome": "selected", "optionId": oid })
            } else {
                json!({ "outcome": "cancelled" })
            }
        }
    };

    let has_note = decision
        .note
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let note_mode = if has_note {
        NoteDeliveryMode::QueuedAsNextMessage
    } else {
        NoteDeliveryMode::None
    };

    let mut result_obj = json!({ "outcome": outcome });
    if let Some(note) = decision
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && decision.action == AttentionDecisionAction::Deny
        && let Some(map) = result_obj.as_object_mut()
    {
        map.insert("reason".to_owned(), Value::String(note.to_owned()));
    }

    let res = send_rpc(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": req_id, "result": result_obj }),
    )
    .await;
    match res {
        Ok(()) => {
            let _ = ack_tx.send(Ok(note_mode));
            Ok(())
        }
        Err(e) => {
            let _ = ack_tx.send(Err(e.detail.clone()));
            Err(e)
        }
    }
}

fn default_permission_options() -> Vec<AttentionOption> {
    vec![
        AttentionOption {
            id: "allow".to_owned(),
            label: "允许".to_owned(),
            description: None,
            action: Some("allow".to_owned()),
            high_impact: true,
        },
        AttentionOption {
            id: "deny".to_owned(),
            label: "拒绝".to_owned(),
            description: None,
            action: Some("deny".to_owned()),
            high_impact: false,
        },
    ]
}

fn resolve_jailed_path(cwd: &Path, raw: &str) -> Option<PathBuf> {
    let p = Path::new(raw);
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let candidate = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    if candidate.exists() {
        return stays_within_workspace(cwd, &candidate).then_some(candidate);
    }
    // File does not exist yet (needed for ENOENT -> -32002 and new file writes):
    // verify its nearest existing ancestor stays strictly within `cwd`.
    let cwd_canon = cwd.canonicalize().ok()?;
    let mut anc = candidate.parent();
    while let Some(dir) = anc {
        if dir.exists() {
            let dir_canon = dir.canonicalize().ok()?;
            return dir_canon.starts_with(&cwd_canon).then_some(candidate);
        }
        anc = dir.parent();
    }
    None
}

async fn append_bounded(target: &Arc<Mutex<Vec<u8>>>, incoming: &[u8]) {
    let mut guard = target.lock().await;
    if guard.len() >= MAX_HOST_TERMINAL_OUTPUT_BYTES {
        return;
    }
    let space = MAX_HOST_TERMINAL_OUTPUT_BYTES - guard.len();
    let take = incoming.len().min(space);
    guard.extend_from_slice(&incoming[..take]);
}

async fn cleanup_host_terminals(map: &mut HashMap<String, HostTerminalSlot>) {
    for (_, mut slot) in map.drain() {
        slot.cleanup().await;
    }
}

fn extract_acp_tool_observation(update: &Value) -> Option<String> {
    if let Some(raw) = update.get("rawOutput").filter(|v| !v.is_null()) {
        return Some(truncate_chars(&raw.to_string(), 240));
    }
    if let Some(arr) = update.get("content").and_then(Value::as_array) {
        for item in arr {
            if let Some(txt) = item
                .pointer("/content/text")
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                return Some(truncate_chars(txt.trim(), 240));
            }
            if item.get("type").and_then(Value::as_str) == Some("diff")
                && let Some(path) = item.get("path").and_then(Value::as_str)
            {
                return Some(format!("diff updated: {path}"));
            }
        }
    }
    None
}

fn has_acp_diff_content(update: &Value) -> bool {
    update
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .any(|item| item.get("type").and_then(Value::as_str) == Some("diff"))
        })
}

fn extract_acp_diff_path(update: &Value) -> Option<String> {
    update
        .get("content")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|item| {
            (item.get("type").and_then(Value::as_str) == Some("diff"))
                .then(|| item.get("path").and_then(Value::as_str).map(str::to_owned))?
        })
}

async fn send_rpc(stdin: &mut ChildStdin, val: &Value) -> Result<(), RpcError> {
    let mut line = serde_json::to_string(val)
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.map_err(|e| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed writing ACP stdin: {e}"),
        )
    })?;
    stdin.flush().await.map_err(|e| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed flushing ACP stdin: {e}"),
        )
    })
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}
