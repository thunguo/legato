use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use legato_protocol::{
    AgentBinding, AttentionDecisionAction, AttentionKind, AttentionOption, ErrorCode,
    NoteDeliveryMode, PermissionMode, PushEvent, RpcError, RunActivityKind,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;

use std::sync::atomic::Ordering;

use crate::execution::harness::process_group::{
    graceful_terminate_tokio, spawn_tokio_process_group,
};
use crate::execution::types::{AdapterRunOutput, AdapterRunRequest};
use crate::infra::event_bus::BOARD_DETAIL_MAX_BYTES;

use super::watchdog::OrphanWatchdog;
use super::{
    BridgeAttentionContext, PreparedBridgeEnv, apply_bridge_env, emit_activity, recv_steer,
    request_attention_decision, wait_for_cancel,
};

type CodexPipes = (
    Box<dyn process_wrap::tokio::ChildWrapper>,
    ChildStdin,
    ChildStdout,
);

/// Working and drawing threads share transport, but have separate process environments,
/// tool surfaces, event handlers and lifetimes.
pub(crate) fn spawn_codex(mut cmd: Command) -> Result<CodexPipes, RpcError> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    let mut child = spawn_tokio_process_group(cmd).map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed to spawn codex app-server: {err}"),
        )
    })?;

    let stdin = child
        .stdin()
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "codex bridge stdin unavailable"))?;
    let stdout = child.stdout().take().ok_or_else(|| {
        RpcError::new(ErrorCode::InternalError, "codex bridge stdout unavailable")
    })?;
    Ok((child, stdin, stdout))
}

pub(crate) async fn initialize_codex(stdin: &mut ChildStdin) -> Result<(), RpcError> {
    send_rpc(
        stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": {
                    "name": "legato",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "capabilities": {
                    "experimentalApi": true
                }
            }
        }),
    )
    .await
}

/// Keep command-by-command review for projects and for explicit Legato guardrails.
/// An unavailable policy store must never relax the review policy.
async fn standalone_reads(ctx: &BridgeAttentionContext) -> bool {
    let workspace = ctx.workspace_id.clone();
    let thread = ctx.thread_id.clone();
    let run = ctx.run_id.clone();
    ctx.attention
        .store()
        .run_read(move |store| {
            Ok(store.get_thread(&thread)?.project_id.is_none()
                && store
                    .list_effective_policy_rules(Some(&workspace), Some(&thread), Some(&run))?
                    .is_empty())
        })
        .await
        .unwrap_or(false)
}

/// Bidirectional Codex `app-server` JSON-RPC bridge.
///
/// Verified against `codex app-server generate-json-schema` (v0.172.0):
/// - Handshake: `initialize` -> `initialized` -> `thread/start` (or `thread/resume`) -> `turn/start`
/// - Streaming: `item/agentMessage/delta`, `thread/tokenUsage/updated`, `turn/completed`
/// - Server requests routed to `AttentionBus`:
///   - `item/commandExecution/requestApproval` & `execCommandApproval`
///   - `item/fileChange/requestApproval` & `applyPatchApproval`
///   - `item/tool/requestUserInput`
///   - `mcpServer/elicitation/request` & `item/permissions/requestApproval`
pub async fn run(
    binary_path: &Path,
    req: &AdapterRunRequest,
    ctx: &BridgeAttentionContext,
    prepared: &PreparedBridgeEnv,
    perm_mode: PermissionMode,
    chunks: &mpsc::UnboundedSender<String>,
) -> Result<AdapterRunOutput, RpcError> {
    let mut cmd = Command::new(binary_path);
    cmd.current_dir(if req.cwd.is_dir() {
        req.cwd.as_path()
    } else {
        Path::new(".")
    })
    .stderr(Stdio::piped());
    apply_bridge_env(&mut cmd, prepared);

    cmd.arg("app-server");
    for arg in &prepared.prefix_args {
        cmd.arg(arg);
    }
    if let Some(model) = prepared.resolved_model.as_deref().filter(|m| !m.is_empty()) {
        cmd.args(["-c", &format!("model=\"{model}\"")]);
    }

    let (mut child, mut stdin, stdout) = spawn_codex(cmd)?;
    let stderr = child.stderr().take();

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_string(&mut buf).await;
        }
        buf
    });

    initialize_codex(&mut stdin).await?;

    let effective_native = req
        .native_permission
        .as_ref()
        .or(ctx.native_permission.as_ref());
    let sandboxed_read = perm_mode == PermissionMode::ReadOnly
        && req.isolation_mode == legato_protocol::IsolationMode::ReadOnly
        && effective_native.is_some_and(crate::infra::harness_permissions::codex_sandboxed_read)
        && standalone_reads(ctx).await;
    let (approval_policy, sandbox_mode): (Option<String>, Option<String>) = if perm_mode
        == PermissionMode::ReadOnly
    {
        let approval = if sandboxed_read {
            "on-request"
        } else {
            "untrusted"
        };
        (Some(approval.to_owned()), Some("read-only".to_owned()))
    } else if let Some(sel) = effective_native {
        match sel {
            legato_protocol::NativePermissionSelection::FollowCliDefault => (None, None),
            legato_protocol::NativePermissionSelection::Dimensions { values } => (
                values.get("approval_policy").cloned(),
                values.get("sandbox").cloned(),
            ),
            legato_protocol::NativePermissionSelection::Mode { mode_id } => {
                match mode_id.as_str() {
                    "read-only" | "plan" => {
                        (Some("untrusted".to_owned()), Some("read-only".to_owned()))
                    }
                    "danger-full-access" | "bypass" | "yolo" => (
                        Some("never".to_owned()),
                        Some("danger-full-access".to_owned()),
                    ),
                    "auto" | "accept-edits" => {
                        (Some("never".to_owned()), Some("workspace-write".to_owned()))
                    }
                    _ => (
                        Some("on-request".to_owned()),
                        Some("workspace-write".to_owned()),
                    ),
                }
            }
            _ => (
                Some("on-request".to_owned()),
                Some("workspace-write".to_owned()),
            ),
        }
    } else {
        match perm_mode {
            PermissionMode::Ask | PermissionMode::Smart => (
                Some("untrusted".to_owned()),
                Some("workspace-write".to_owned()),
            ),
            PermissionMode::Auto => (Some("never".to_owned()), Some("workspace-write".to_owned())),
            PermissionMode::ReadOnly => (Some("never".to_owned()), Some("read-only".to_owned())),
        }
    };
    let cwd_str = req.cwd.display().to_string();

    let mut lines = BufReader::new(stdout).lines();
    let mut cancel_rx = ctx.cancel_rx.clone();
    let mut thread_id: Option<String> = None;
    let mut turn_id: Option<String> = None;
    let mut full_text = String::new();
    let mut mcp_calls = HashMap::new();
    let mut tokens_in: u64 = 0;
    let mut tokens_out: u64 = 0;
    let mut pending_resume = req
        .resume_session_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut turn_error: Option<String> = None;
    let mut saw_turn_completed = false;
    let handshake_deadline = tokio::time::Instant::now() + Duration::from_secs(30);

    let mut steer_seq: i64 = 500;
    let mut watchdog = OrphanWatchdog::new();
    loop {
        let wd_deadline = watchdog.next_deadline();
        let next_line = tokio::select! {
            line = lines.next_line() => line,
            _ = tokio::time::sleep_until(handshake_deadline), if thread_id.is_none() => {
                graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "codex app-server handshake timed out after 30s",
                ));
            }
            _ = tokio::time::sleep_until(wd_deadline), if thread_id.is_some() => {
                if watchdog.check_stalled(child.id()) {
                    graceful_terminate_tokio(&mut child, Duration::from_millis(600)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!(
                            "codex app-server stalled with no stream or OS I/O activity (watchdog tier {})",
                            watchdog.current_tier().label()
                        ),
                    ));
                }
                continue;
            }
            Some(steer_text) = recv_steer(ctx) => {
                if let Some(ref tid) = thread_id {
                    steer_seq += 1;
                    let params = if let Some(ref turn) = turn_id {
                        json!({
                            "threadId": tid,
                            "expectedTurnId": turn,
                            "input": [{ "type": "text", "text": steer_text }]
                        })
                    } else {
                        json!({
                            "threadId": tid,
                            "input": [{ "type": "text", "text": steer_text }]
                        })
                    };
                    let _ = send_rpc(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": steer_seq,
                            "method": "turn/steer",
                            "params": params
                        }),
                    )
                    .await;
                    emit_activity(
                        ctx,
                        RunActivityKind::ToolStarted,
                        "已实时注入中途引导",
                        Some(steer_text.chars().take(120).collect()),
                        None,
                        None,
                        Some("steered".to_owned()),
                        None,
                        None,
                        None,
                    );
                }
                continue;
            }
            _ = wait_for_cancel(&mut cancel_rx) => {
                if let (Some(tid), Some(turn)) = (&thread_id, &turn_id) {
                    let _ = send_rpc(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": 99,
                            "method": "turn/interrupt",
                            "params": { "threadId": tid, "turnId": turn }
                        }),
                    )
                    .await;
                }
                graceful_terminate_tokio(&mut child, Duration::from_millis(800)).await;
                return Err(RpcError::new(ErrorCode::AgentExecutionFailed, "codex run cancelled"));
            }
        };

        let line = match next_line {
            Ok(Some(l)) => {
                watchdog.mark_activity();
                l
            }
            Ok(None) => break,
            Err(err) => {
                graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("codex app-server read error: {err}"),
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

        // Case A: Server-initiated JSON-RPC Request (has both `id` and `method`).
        if msg.get("method").is_some() && msg.get("id").is_some() {
            handle_codex_server_request(&msg, &req.cwd, ctx, perm_mode, sandboxed_read, &mut stdin)
                .await?;
            continue;
        }

        // Case B: Response to our client requests (id = 1, 2, 3, 4).
        if let Some(id_num) = msg.get("id").and_then(Value::as_i64) {
            if id_num == 1 {
                if let Some(err) = msg.get("error") {
                    graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!("codex initialize failed: {err}"),
                    ));
                }
                send_rpc(
                    &mut stdin,
                    &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                )
                .await?;
                if let Some(res_id) = pending_resume.take() {
                    let mut params = json!({
                        "threadId": res_id,
                        "cwd": cwd_str,
                    });
                    if let Some(ap) = approval_policy.as_deref() {
                        params["approvalPolicy"] = Value::String(ap.to_owned());
                    }
                    if let Some(sb) = sandbox_mode.as_deref() {
                        params["sandbox"] = Value::String(sb.to_owned());
                    }
                    if let Some(m) = prepared.resolved_model.as_deref().filter(|s| !s.is_empty()) {
                        params["model"] = Value::String(m.to_owned());
                    }
                    if let Some(sys) = req
                        .system_context
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                    {
                        params["developerInstructions"] = Value::String(sys.to_owned());
                    }
                    send_rpc(
                        &mut stdin,
                        &json!({ "jsonrpc": "2.0", "id": 2, "method": "thread/resume", "params": params }),
                    )
                    .await?;
                } else {
                    send_thread_start(
                        &mut stdin,
                        2,
                        &cwd_str,
                        approval_policy.as_deref(),
                        sandbox_mode.as_deref(),
                        prepared.resolved_model.as_deref(),
                        req.system_context.as_deref(),
                    )
                    .await?;
                }
            } else if matches!(id_num, 2 | 3) {
                if id_num == 2 && msg.get("error").is_some() {
                    // Do not recapture a rejected ID if interrupted during fallback.
                    if req.resume_session_id.is_some() {
                        ctx.set_native_session(&req.cwd, None).await?;
                    }
                    send_thread_start(
                        &mut stdin,
                        3,
                        &cwd_str,
                        approval_policy.as_deref(),
                        sandbox_mode.as_deref(),
                        prepared.resolved_model.as_deref(),
                        req.system_context.as_deref(),
                    )
                    .await?;
                    continue;
                }
                if let Some(err) = msg.get("error") {
                    graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!("codex thread/start failed: {err}"),
                    ));
                }
                if sandboxed_read
                    && (msg["result"]["sandbox"]["type"] != "readOnly"
                        || msg["result"]["sandbox"]["networkAccess"] != false)
                {
                    graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        "Codex did not confirm the offline read-only sandbox".to_owned(),
                    ));
                }
                if let Some(tid) = msg.pointer("/result/thread/id").and_then(Value::as_str) {
                    ctx.checkpoint_native_session(&req.cwd, tid).await?;
                    if let Some(epoch) = ctx.native_session_epoch {
                        // A subsequent turn/start may override a resumed thread's model.
                        let chosen = prepared
                            .resolved_model
                            .as_deref()
                            .filter(|m| !m.is_empty() && *m != "default")
                            .or_else(|| msg.pointer("/result/model").and_then(Value::as_str));
                        ctx.attention.publisher().board_model(
                            &ctx.run_id,
                            &ctx.node_id,
                            epoch,
                            chosen.map(str::to_owned),
                            if prepared.using_gateway {
                                req.binding_override.clone().unwrap_or_default()
                            } else {
                                AgentBinding::NativeOfficial
                            },
                        );
                    }
                    thread_id = Some(tid.to_owned());
                    send_turn_start(
                        &mut stdin,
                        4,
                        tid,
                        req,
                        prepared.resolved_model.as_deref(),
                        approval_policy.as_deref(),
                        sandbox_mode.as_deref(),
                    )
                    .await?;
                }
            } else if id_num == 4 {
                if let Some(err) = msg.get("error") {
                    graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!("codex turn/start failed: {err}"),
                    ));
                }
                if let Some(t) = msg.pointer("/result/turn/id").and_then(Value::as_str) {
                    turn_id = Some(t.to_owned());
                }
            }
            continue;
        }

        // Case C: Server notifications.
        match msg.get("method").and_then(Value::as_str) {
            Some("item/agentMessage/delta") => {
                if let Some(delta) = msg
                    .pointer("/params/delta")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    full_text.push_str(delta);
                    let _ = chunks.send(delta.to_owned());
                }
            }
            Some("item/reasoning/summaryTextDelta" | "item/reasoning/textDelta") => {
                if let Some(delta) = msg
                    .pointer("/params/delta")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    emit_activity(
                        ctx,
                        RunActivityKind::ThinkingDelta,
                        "Reasoning",
                        Some(delta.chars().take(240).collect()),
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                    );
                }
            }
            Some("turn/plan/updated") => {
                if let Some(steps) = msg.pointer("/params/plan").and_then(Value::as_array) {
                    let plan = steps
                        .iter()
                        .filter_map(|s| {
                            let text = s.get("step")?.as_str()?;
                            let marker = match s["status"].as_str() {
                                Some("completed") => "✓ ",
                                Some("inProgress" | "in_progress") => "▶ ",
                                Some("pending") => "○ ",
                                _ => "",
                            };
                            Some(format!("{marker}{text}"))
                        })
                        .take(6)
                        .collect::<Vec<_>>()
                        .join(" · ");
                    if !plan.is_empty() {
                        emit_activity(
                            ctx,
                            RunActivityKind::PlanUpdated,
                            "Plan",
                            Some(plan.chars().take(360).collect()),
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                        );
                    }
                }
            }
            Some("item/started") => {
                let item = msg.pointer("/params/item").unwrap_or(&Value::Null);
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "commandExecution" => {
                        let cmd = item
                            .get("command")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        super::emit_call(
                            ctx,
                            item.get("id"),
                            RunActivityKind::ToolStarted,
                            "Shell",
                            None,
                            None,
                            cmd,
                            Some("running".to_owned()),
                            None,
                            None,
                            None,
                        );
                    }
                    "fileChange" => {
                        let path = item
                            .pointer("/changes/0/path")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        super::emit_call(
                            ctx,
                            item.get("id"),
                            RunActivityKind::ToolStarted,
                            "Edit",
                            None,
                            path,
                            None,
                            Some("running".to_owned()),
                            None,
                            None,
                            None,
                        );
                    }
                    "mcpToolCall" => {
                        emit_mcp_call(ctx, item, &mut mcp_calls, RunActivityKind::ToolStarted);
                    }
                    _ => {}
                }
            }
            Some("item/commandExecution/outputDelta") => {
                if let Some(delta) = msg
                    .pointer("/params/delta")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    super::emit_call(
                        ctx,
                        msg.pointer("/params/itemId"),
                        RunActivityKind::ToolOutputDelta,
                        "Shell output",
                        Some(delta.chars().take(240).collect()),
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                    );
                }
            }
            Some("item/completed") => {
                let item = msg.pointer("/params/item").unwrap_or(&Value::Null);
                observe_board_item(ctx, item);
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "mcpToolCall" {
                    emit_mcp_call(ctx, item, &mut mcp_calls, RunActivityKind::ToolFinished);
                } else if matches!(kind, "commandExecution" | "fileChange") {
                    let status = match item.get("exitCode").and_then(Value::as_i64) {
                        Some(n) if n != 0 => "failed",
                        code => item
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or(if code == Some(0) { "ok" } else { "unknown" }),
                    }
                    .to_owned();
                    let duration_ms = item.get("durationMs").and_then(Value::as_u64);
                    super::emit_call(
                        ctx,
                        item.get("id"),
                        RunActivityKind::ToolFinished,
                        kind,
                        None,
                        item.pointer("/changes/0/path")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        item.get("command")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        Some(status),
                        duration_ms,
                        None,
                        None,
                    );
                    if kind == "fileChange"
                        && let Some(changes) = item.get("changes").and_then(Value::as_array)
                    {
                        for ch in changes {
                            if let Some(p) = ch.get("path").and_then(Value::as_str) {
                                super::emit_call(
                                    ctx,
                                    item.get("id"),
                                    RunActivityKind::FileChanged,
                                    format!("Modified {p}"),
                                    None,
                                    Some(p.to_owned()),
                                    None,
                                    Some("changed".to_owned()),
                                    None,
                                    None,
                                    None,
                                );
                            }
                        }
                    }
                }
            }
            Some("thread/tokenUsage/updated") => {
                if let Some(u) = msg.pointer("/params/tokenUsage/last") {
                    if let Some(i) = u.get("inputTokens").and_then(Value::as_u64) {
                        tokens_in = i;
                    }
                    if let Some(o) = u.get("outputTokens").and_then(Value::as_u64) {
                        tokens_out = o;
                    }
                }
                // Codex reports usage after each generation, including tool searches.
                // More calls may follow. Only turn/completed is final.
            }
            Some("thread/compacting" | "context/compacting") => {
                watchdog.set_compacting_or_subagent(true);
                if let Some(ref flag) = ctx.compacting {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            Some("thread/compacted" | "context/compacted") => {
                watchdog.set_compacting_or_subagent(false);
                if let Some(ref flag) = ctx.compacting {
                    flag.store(false, Ordering::SeqCst);
                }
            }
            Some("error") => {
                if let Some(m) = msg
                    .pointer("/params/error/message")
                    .or_else(|| msg.pointer("/params/message"))
                    .and_then(Value::as_str)
                {
                    turn_error = Some(m.to_owned());
                }
            }
            Some("turn/completed") => {
                saw_turn_completed = true;
                let turn = msg.pointer("/params/turn").unwrap_or(&Value::Null);
                let status = turn.get("status").and_then(Value::as_str).unwrap_or("");
                if status == "failed" {
                    let err_msg = turn
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .or(turn_error.as_deref())
                        .unwrap_or("codex turn failed")
                        .to_owned();
                    turn_error = Some(err_msg);
                } else {
                    // Clear any earlier transient retry error now that the turn explicitly completed cleanly.
                    turn_error = None;
                    if full_text.is_empty()
                        && let Some(items) = turn.get("items").and_then(Value::as_array)
                    {
                        for item in items {
                            if item.get("type").and_then(Value::as_str) == Some("agentMessage")
                                && let Some(t) = item.get("text").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                full_text.push_str(t);
                                let _ = chunks.send(t.to_owned());
                            }
                        }
                    }
                }
                break;
            }
            _ => {}
        }
    }

    drop(stdin);
    let exit_status = if saw_turn_completed {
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
    let stderr_text = stderr_task.await.unwrap_or_default();

    if let Some(err) = turn_error {
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, err));
    }
    if !saw_turn_completed {
        let detail = if !stderr_text.trim().is_empty() {
            stderr_text.trim().to_owned()
        } else if let Some(st) = exit_status {
            format!(
                "codex app-server exited prematurely before turn completion (status {})",
                st.code().unwrap_or(-1)
            )
        } else {
            "codex app-server closed stdout prematurely before turn completion".to_owned()
        };
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, detail));
    }

    Ok(AdapterRunOutput {
        full_text,
        tokens_in: i64::try_from(tokens_in).unwrap_or(i64::MAX),
        tokens_out: i64::try_from(tokens_out).unwrap_or(i64::MAX),
        native_session_id: thread_id,
        stderr_diagnostics: (!stderr_text.trim().is_empty()).then_some(stderr_text),
        discovered_acp_modes: None,
    })
}

/// Forward a completed item once, without adding its contents to RunActivity or
/// retaining complete input/output buffers in the normal execution path.
fn observe_board_item(ctx: &BridgeAttentionContext, item: &Value) {
    let bus = ctx.attention.publisher();
    let Some(epoch) = ctx.native_session_epoch else {
        return;
    };
    if !bus.board_enabled(&ctx.run_id) {
        return;
    }
    match item["type"].as_str() {
        Some("agentMessage") => {
            // The durable run summary supplies the final answer. A completed public
            // message also avoids forwarding individual deltas a second time.
            if matches!(
                item["phase"].as_str(),
                Some("commentary" | "unknown") | None
            ) && let Some(text) = item["text"].as_str().filter(|s| !s.trim().is_empty())
            {
                bus.board_public(&ctx.run_id, &ctx.node_id, epoch, &board_text(text));
            }
        }
        Some("mcpToolCall" | "commandExecution") => {
            if let Some(id) = item["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                && let Some(detail) = board_detail(item)
            {
                bus.board_detail(&ctx.run_id, &ctx.node_id, epoch, id, detail);
            }
        }
        _ => {}
    }
}

fn private_field(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "token",
        "password",
        "passwd",
        "authorization",
        "api_key",
        "api-key",
        "apikey",
        "secret",
        "cookie",
        "credential",
        "private key",
        "private_key",
        "privatekey",
        ".pem",
        ".env",
        ".ssh/",
        ".npmrc",
        ".netrc",
        "auth.json",
        "id_rsa",
        "id_ed25519",
        "<think",
        "<reasoning",
        "<analysis",
    ]
    .iter()
    .any(|p| lower.contains(p))
}

fn board_text(text: &str) -> String {
    let text = &text[..text.floor_char_boundary(BOARD_DETAIL_MAX_BYTES)];
    if text.contains("PRIVATE KEY-----")
        || text.contains("<think")
        || text.contains("<reasoning")
        || text.contains("<analysis")
    {
        return "[REDACTED]".into();
    }
    let lines = text
        .lines()
        .map(|s| if private_field(s) { "[REDACTED]" } else { s })
        .collect::<Vec<_>>()
        .join("\n");
    let mut result = crate::execution::terminal::redact_secrets(&lines);
    result.truncate(result.floor_char_boundary(BOARD_DETAIL_MAX_BYTES));
    result
}

// Build only a bounded subset, omitting opaque attachments and sensitive fields.
// The byte budget is debited during traversal as well as after JSON escaping.
fn board_fields(value: &Value, budget: &mut usize) -> Value {
    *budget = budget.saturating_sub(1);
    match value {
        Value::Object(fields) => {
            if matches!(value["type"].as_str(), Some("image" | "audio" | "resource")) {
                return Value::Null;
            }
            let mut out = serde_json::Map::new();
            for (key, v) in fields {
                if *budget <= key.len() {
                    break;
                }
                *budget -= key.len();
                if !private_field(key)
                    && !matches!(
                        key.as_str(),
                        "_meta" | "arguments" | "script" | "base64" | "blob"
                    )
                {
                    out.insert(key.clone(), board_fields(v, budget));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            let mut out = Vec::new();
            for v in items {
                if *budget == 0 {
                    break;
                }
                out.push(board_fields(v, budget));
            }
            Value::Array(out)
        }
        Value::String(s) => {
            let text = board_text(&s[..s.floor_char_boundary(*budget)]);
            *budget = budget.saturating_sub(text.len());
            Value::String(text)
        }
        _ => value.clone(),
    }
}

pub(super) fn board_detail(item: &Value) -> Option<String> {
    let mut detail = if let Some(message) = item.pointer("/error/message").and_then(Value::as_str) {
        board_text(message)
    } else if item["type"] == "commandExecution" {
        let command = item["command"].as_str().unwrap_or_default();
        // Don't copy source files or credential dumps to a second model.
        if private_field(command)
            || command.contains("printenv")
            || item["commandActions"]
                .as_array()
                .is_some_and(|actions| actions.iter().any(|a| a["type"] == "read"))
        {
            return None;
        }
        board_text(item["aggregatedOutput"].as_str()?)
    } else if let Some(data) = item
        .pointer("/result/structuredContent")
        .filter(|v| !v.is_null())
    {
        let mut remaining = BOARD_DETAIL_MAX_BYTES;
        crate::execution::terminal::redact_secrets(&board_fields(data, &mut remaining).to_string())
    } else {
        let mut output = String::new();
        for block in item.pointer("/result/content")?.as_array()? {
            if block["type"] == "text"
                && let Some(s) = block["text"].as_str()
            {
                if !output.is_empty() {
                    output.push('\n');
                }
                output.push_str(
                    &s[..s
                        .floor_char_boundary(BOARD_DETAIL_MAX_BYTES.saturating_sub(output.len()))],
                );
                if output.len() >= BOARD_DETAIL_MAX_BYTES {
                    break;
                }
            }
        }
        board_text(&output)
    };
    detail.truncate(detail.floor_char_boundary(BOARD_DETAIL_MAX_BYTES));
    (!detail.trim().is_empty()).then_some(detail)
}

// Only the short title is display metadata. Never persist the script, other arguments
// or tool output in the activity log.
fn mcp_title(item: &Value) -> Option<String> {
    let raw = item.pointer("/arguments/title")?.as_str()?;
    let raw = raw.chars().take(512).collect::<String>();
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    Some(truncate_chars(
        &crate::execution::terminal::redact_secrets(&text),
        120,
    ))
}

fn emit_mcp_call(
    ctx: &BridgeAttentionContext,
    item: &Value,
    calls: &mut HashMap<String, (String, Option<String>)>,
    kind: RunActivityKind,
) {
    let id = item["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256);
    let started = kind == RunActivityKind::ToolStarted;
    // Some servers omit arguments on completion. Never borrow another concurrent call's title.
    let previous = id.filter(|_| !started).and_then(|id| calls.remove(id));
    let tool = item["tool"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| previous.as_ref().map(|(name, _)| name.as_str()))
        .unwrap_or("mcp_tool");
    let mut event = ctx.activity(kind, tool);
    event.tool_call_id = id.map(str::to_owned);
    event.tool_title = mcp_title(item).or_else(|| previous.and_then(|(_, title)| title));
    if started {
        if let Some(id) = id {
            calls.insert(
                id.to_owned(),
                (event.label.clone(), event.tool_title.clone()),
            );
        }
        event.status = Some("running".to_owned());
    } else {
        event.status = Some(item["status"].as_str().unwrap_or("unknown").to_owned());
        event.duration_ms = item["durationMs"].as_u64();
    }
    ctx.attention
        .publisher()
        .emit(PushEvent::RunActivity(event));
}

async fn send_thread_start(
    stdin: &mut tokio::process::ChildStdin,
    id: i64,
    cwd: &str,
    approval_policy: Option<&str>,
    sandbox_mode: Option<&str>,
    model: Option<&str>,
    system_context: Option<&str>,
) -> Result<(), RpcError> {
    let mut params = json!({
        "cwd": cwd,
    });
    if let Some(ap) = approval_policy {
        params["approvalPolicy"] = Value::String(ap.to_owned());
    }
    if let Some(sb) = sandbox_mode {
        params["sandbox"] = Value::String(sb.to_owned());
    }
    if let Some(m) = model.filter(|s| !s.is_empty()) {
        params["model"] = Value::String(m.to_owned());
    }
    if let Some(sys) = system_context.filter(|s| !s.trim().is_empty()) {
        params["developerInstructions"] = Value::String(sys.to_owned());
    }
    send_rpc(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": id, "method": "thread/start", "params": params }),
    )
    .await
}

async fn send_turn_start(
    stdin: &mut tokio::process::ChildStdin,
    id: i64,
    thread_id: &str,
    req: &AdapterRunRequest,
    model: Option<&str>,
    approval_policy: Option<&str>,
    sandbox_mode: Option<&str>,
) -> Result<(), RpcError> {
    let mut params = json!({
        "threadId": thread_id,
        "input": [{ "type": "text", "text": req.prompt }],
    });
    if let Some(ap) = approval_policy {
        params["approvalPolicy"] = Value::String(ap.to_owned());
    }
    if let Some(sb) = sandbox_mode {
        params["sandbox"] = Value::String(sb.to_owned());
    }
    if let Some(m) = model.filter(|s| !s.is_empty()) {
        params["model"] = Value::String(m.to_owned());
    }
    if let Some(effort) = req.reasoning_effort.as_deref().filter(|e| !e.is_empty()) {
        params["effort"] = Value::String(effort.to_owned());
    }
    send_rpc(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": id, "method": "turn/start", "params": params }),
    )
    .await
}

async fn handle_codex_server_request(
    msg: &Value,
    cwd: &Path,
    ctx: &BridgeAttentionContext,
    perm_mode: PermissionMode,
    sandboxed_read: bool,
    stdin: &mut tokio::process::ChildStdin,
) -> Result<(), RpcError> {
    let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").unwrap_or(&Value::Null);

    match method {
        "item/commandExecution/requestApproval" | "execCommandApproval" => {
            let command_text = super::permission::command_text(&params["command"]);
            let command = command_text.as_deref().unwrap_or("(command)");
            let risk_eval =
                crate::infra::DefaultRiskAnalyzer::evaluate_deterministic(None, command, None);
            let eff_tier = if perm_mode == PermissionMode::ReadOnly {
                legato_protocol::PermissionRiskTier::ReadOnly
            } else {
                ctx.permission_risk_tier
            };
            // An on-request command approval can leave the sandbox. Even a
            // normally harmless command must not acquire that permission.
            let auto_allow = !sandboxed_read
                && crate::infra::DefaultRiskAnalyzer::should_auto_allow_with_assist(
                    eff_tier,
                    ctx.smart_risk_assist,
                    &risk_eval,
                    false,
                );
            let reason = params
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("Codex CLI 请求执行命令");
            let options = vec![
                AttentionOption {
                    id: "allow".to_owned(),
                    label: "允许本次".to_owned(),
                    description: Some("仅放行本次命令执行".to_owned()),
                    action: Some("allow".to_owned()),
                    high_impact: true,
                },
                AttentionOption {
                    id: "allow_similar".to_owned(),
                    label: "本会话同类放行".to_owned(),
                    description: Some("允许本会话内匹配的同类命令".to_owned()),
                    action: Some("allow_similar".to_owned()),
                    high_impact: true,
                },
                AttentionOption {
                    id: "deny".to_owned(),
                    label: "拒绝".to_owned(),
                    description: Some("拒绝本次命令，Codex 将尝试替代方案".to_owned()),
                    action: Some("deny".to_owned()),
                    high_impact: false,
                },
            ];
            let evidence = json!({
                "harness": "codex",
                "protocol": "app_server",
                "method": method,
                "command": command_text,
                "cwd": params.get("cwd"),
                "reason": reason,
                "params": params,
            })
            .to_string();

            let (decision, ack_tx) = super::request_with_defaults(
                ctx,
                AttentionKind::Permission,
                format!("Codex 执行命令 · {}", truncate_chars(command, 64)),
                reason.to_owned(),
                "允许后将在工作区执行该 Shell 命令，可能修改文件或依赖。".to_owned(),
                evidence,
                options,
                false,
                Some(req_id.to_string()),
                Some(super::permission::Defaults {
                    root: cwd,
                    auto_allow,
                    read_only: perm_mode == PermissionMode::ReadOnly,
                }),
            )
            .await?;

            let command_override = decision
                .command_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let decision_val = if command_override.is_some()
                && matches!(
                    decision.action,
                    AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
                ) {
                json!("decline")
            } else {
                match decision.action {
                    AttentionDecisionAction::Allow => json!("accept"),
                    _ => json!("decline"),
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
            let mut result_body = json!({ "decision": decision_val });
            if let Some(edited) = command_override
                && let Some(obj) = result_body.as_object_mut()
            {
                obj.insert(
                    "reason".to_owned(),
                    Value::String(format!(
                        "User edited command — please run this instead: {edited}"
                    )),
                );
            } else if decision.action == AttentionDecisionAction::Deny
                && let Some(note) = decision
                    .note
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                && let Some(obj) = result_body.as_object_mut()
            {
                obj.insert("reason".to_owned(), Value::String(note.to_owned()));
            }
            let res = send_rpc(
                stdin,
                &json!({ "jsonrpc": "2.0", "id": req_id, "result": result_body }),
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
        "item/fileChange/requestApproval" | "applyPatchApproval" => {
            let grant_root = params
                .get("grantRoot")
                .and_then(Value::as_str)
                .unwrap_or("");
            let risk_eval = crate::infra::DefaultRiskAnalyzer::evaluate_deterministic(
                None,
                "apply_patch",
                if grant_root.is_empty() {
                    None
                } else {
                    Some(grant_root)
                },
            );
            let eff_tier = if perm_mode == PermissionMode::ReadOnly {
                legato_protocol::PermissionRiskTier::ReadOnly
            } else {
                ctx.permission_risk_tier
            };
            let auto_allow = crate::infra::DefaultRiskAnalyzer::should_auto_allow_with_assist(
                eff_tier,
                ctx.smart_risk_assist,
                &risk_eval,
                false,
            );
            let reason = params
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("Codex CLI 请求修改工作区文件");
            let options = vec![
                AttentionOption {
                    id: "allow".to_owned(),
                    label: "允许修改".to_owned(),
                    description: Some("应用本次文件变更".to_owned()),
                    action: Some("allow".to_owned()),
                    high_impact: true,
                },
                AttentionOption {
                    id: "allow_similar".to_owned(),
                    label: "本会话自动放行".to_owned(),
                    description: Some("允许本会话内后续文件修改".to_owned()),
                    action: Some("allow_similar".to_owned()),
                    high_impact: true,
                },
                AttentionOption {
                    id: "deny".to_owned(),
                    label: "拒绝".to_owned(),
                    description: Some("拒绝本次文件修改".to_owned()),
                    action: Some("deny".to_owned()),
                    high_impact: false,
                },
            ];
            let title = if grant_root.is_empty() {
                "Codex 请求修改文件".to_owned()
            } else {
                format!("Codex 修改文件 · {}", truncate_chars(grant_root, 56))
            };
            let evidence = json!({
                "harness": "codex",
                "protocol": "app_server",
                "method": method,
                "grantRoot": grant_root,
                "reason": reason,
                "params": params,
            })
            .to_string();

            let (decision, ack_tx) = super::request_with_defaults(
                ctx,
                AttentionKind::Permission,
                title,
                reason.to_owned(),
                "允许后将把补丁写入工作区文件。".to_owned(),
                evidence,
                options,
                false,
                Some(req_id.to_string()),
                Some(super::permission::Defaults {
                    root: cwd,
                    auto_allow,
                    read_only: perm_mode == PermissionMode::ReadOnly,
                }),
            )
            .await?;

            let dec_str = match decision.action {
                AttentionDecisionAction::Allow => "accept",
                _ => "decline",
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
            let res = send_rpc(
                stdin,
                &json!({ "jsonrpc": "2.0", "id": req_id, "result": { "decision": dec_str } }),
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
        "item/tool/requestUserInput" => {
            let questions = params
                .get("questions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let first = questions.first().unwrap_or(&Value::Null);
            let title = first
                .get("header")
                .and_then(Value::as_str)
                .unwrap_or("Codex 提问")
                .to_owned();
            let question = first
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or("请回答 Codex 的问题")
                .to_owned();
            let mut options = Vec::new();
            if let Some(opts) = first.get("options").and_then(Value::as_array) {
                for o in opts {
                    if let Some(label) = o.get("label").and_then(Value::as_str) {
                        options.push(AttentionOption {
                            id: label.to_owned(),
                            label: label.to_owned(),
                            description: o
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            action: Some("answer".to_owned()),
                            high_impact: false,
                        });
                    }
                }
            }
            let evidence = json!({
                "harness": "codex",
                "protocol": "app_server",
                "method": method,
                "questions": questions,
            })
            .to_string();

            let (decision, ack_tx) = request_attention_decision(
                ctx,
                AttentionKind::Question,
                title,
                question,
                "提交回答后 Codex 将根据你的输入继续当前任务。".to_owned(),
                evidence,
                options,
                true,
                Some(req_id.to_string()),
            )
            .await?;

            let mut answers_vec = decision.selected_option_ids.clone();
            if let Some(ans) = decision
                .answer_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                answers_vec.push(ans.to_owned());
            }
            if let Some(note) = decision
                .note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                answers_vec.push(note.to_owned());
            }

            let mut answers_map = serde_json::Map::new();
            for q in &questions {
                if let Some(qid) = q.get("id").and_then(Value::as_str) {
                    answers_map.insert(qid.to_owned(), json!({ "answers": answers_vec }));
                }
            }
            let has_note = decision
                .note
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            let note_mode = if has_note {
                NoteDeliveryMode::InlineWithResponse
            } else {
                NoteDeliveryMode::None
            };
            let res = send_rpc(
                stdin,
                &json!({ "jsonrpc": "2.0", "id": req_id, "result": { "answers": answers_map } }),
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
        _ => {
            // Decline unsupported server requests cleanly so Codex never deadlocks waiting for a reply.
            send_rpc(
                stdin,
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32601, "message": format!("unsupported host request: {method}") }
                }),
            )
            .await
        }
    }
}

pub(crate) async fn send_rpc(
    stdin: &mut tokio::process::ChildStdin,
    val: &Value,
) -> Result<(), RpcError> {
    let mut line = serde_json::to_string(val)
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.map_err(|e| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed writing codex app-server stdin: {e}"),
        )
    })?;
    stdin.flush().await.map_err(|e| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed flushing codex app-server stdin: {e}"),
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
