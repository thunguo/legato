use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;

use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionOption, ErrorCode, NoteDeliveryMode,
    PermissionMode, RpcError, RunActivityKind,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::execution::types::{AdapterRunOutput, AdapterRunRequest};

use super::{
    BridgeAttentionContext, PreparedBridgeEnv, apply_bridge_env, emit_activity,
    request_attention_decision, wait_for_cancel,
};

/// Unified Agent Client Protocol (ACP) stdio JSON-RPC bridge serving 4 Harnesses:
/// - `agy acp` (Antigravity)
/// - `kimi acp` (Kimi Code CLI)
/// - `opencode acp` (OpenCode)
/// - `dsh --profile acp` (DeepSeek Harness)
///
/// Preserves 100% of A/B scoped gateway injection, native session resume (`session/load`),
/// live streaming (`session/update` -> `agent_message_chunk`), cancellation (`session/cancel`),
/// token usage extraction, and bidirectional `session/request_permission` -> `AttentionBus`.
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
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    apply_bridge_env(&mut cmd, prepared);

    match req.agent_id.as_str() {
        "agy" => {
            cmd.args(["acp", "--disable-telemetry"]);
            if perm_mode == PermissionMode::Auto {
                cmd.arg("--dangerously-skip-permissions");
            }
            for arg in &prepared.mcp_cli_args {
                cmd.arg(arg);
            }
        }
        "kimi" => {
            cmd.arg("acp");
        }
        "opencode" => {
            cmd.args(["acp", "--cwd", &req.cwd.display().to_string()]);
        }
        "dsh" => {
            cmd.args(["--profile", "acp"]);
            if let Some((flag, path)) = &prepared.scoped_file_arg {
                cmd.arg(flag).arg(path);
            }
        }
        other => {
            return Err(RpcError::new(
                ErrorCode::AgentUnavailable,
                format!("unsupported ACP harness '{other}'"),
            ));
        }
    }

    let mut child = cmd.spawn().map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed to spawn {} ACP server: {err}", req.agent_id),
        )
    })?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "ACP bridge stdin unavailable"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "ACP bridge stdout unavailable"))?;
    let stderr = child.stderr.take();

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_string(&mut buf).await;
        }
        buf
    });

    // 1. ACP `initialize` handshake.
    send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
                    "terminal": false
                },
                "clientInfo": {
                    "name": "legato",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
    )
    .await?;

    let cwd_str = req.cwd.display().to_string();
    let effective_prompt = match req
        .system_context
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        Some(sys) => format!("{sys}\n\n---\n\n{}", req.prompt),
        None => req.prompt.clone(),
    };

    let mut lines = BufReader::new(stdout).lines();
    let mut cancel_rx = ctx.cancel_rx.clone();
    let mut session_id: Option<String> = None;
    let mut pending_resume = req
        .resume_session_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut prompt_req_id: Option<i64> = None;
    let mut next_req_id: i64 = 10;
    let mut full_text = String::new();
    let mut tokens_in: u64 = 0;
    let mut tokens_out: u64 = 0;
    let mut prompt_error: Option<String> = None;
    let mut tool_calls: HashMap<String, AcpToolState> = HashMap::new();

    loop {
        let next_line = tokio::select! {
            line = lines.next_line() => line,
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
                let _ = child.kill().await;
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("{} ACP run cancelled", req.agent_id),
                ));
            }
        };

        let line = match next_line {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(err) => {
                let _ = child.kill().await;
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

        // Case A: Server-initiated JSON-RPC request (`session/request_permission`, etc.).
        if msg.get("method").is_some() && msg.get("id").is_some() {
            handle_acp_server_request(&msg, &req.agent_id, ctx, perm_mode, &mut stdin).await?;
            continue;
        }

        // Case B: Responses to our client requests.
        if let Some(id_num) = msg.get("id").and_then(Value::as_i64) {
            if id_num == 1 {
                if let Some(err) = msg.get("error") {
                    let _ = child.kill().await;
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
                    // Fallback from session/load failure to fresh session/new.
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
                    let sid = msg
                        .pointer("/result/sessionId")
                        .and_then(Value::as_str)
                        .or(req.resume_session_id.as_deref())
                        .unwrap_or("")
                        .to_owned();
                    session_id = Some(sid.clone());
                    configure_session_and_prompt(
                        &mut stdin,
                        &sid,
                        msg.get("result").unwrap_or(&Value::Null),
                        perm_mode,
                        prepared.resolved_model.as_deref(),
                        &effective_prompt,
                        &mut next_req_id,
                        &mut prompt_req_id,
                    )
                    .await?;
                }
            } else if id_num == 3 {
                if let Some(err) = msg.get("error") {
                    let _ = child.kill().await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!("{} ACP session/new failed: {err}", req.agent_id),
                    ));
                }
                let result = msg.get("result").unwrap_or(&Value::Null);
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
                session_id = Some(sid.clone());
                configure_session_and_prompt(
                    &mut stdin,
                    &sid,
                    result,
                    perm_mode,
                    prepared.resolved_model.as_deref(),
                    &effective_prompt,
                    &mut next_req_id,
                    &mut prompt_req_id,
                )
                .await?;
            } else if Some(id_num) == prompt_req_id {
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
                }
                break;
            }
            continue;
        }

        // Case C: ACP streaming notifications (`session/update`).
        if msg.get("method").and_then(Value::as_str) == Some("session/update") {
            // Per ACP spec, `session/load` replays prior turns via `session/update`
            // notifications before returning its JSON-RPC result. Ignore every update
            // until `session/prompt` has actually been dispatched so previous turns
            // never leak into the new run's message, thinking, or tool timeline.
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
                    let call_id = acp_tool_call_id(update);
                    let prev = call_id.as_deref().and_then(|id| tool_calls.get(id));
                    let state = extract_acp_tool_fields(update, prev);
                    if let Some(id) = call_id {
                        tool_calls.insert(id, state.clone());
                    }
                    emit_activity(
                        ctx,
                        RunActivityKind::ToolStarted,
                        state.display_label(),
                        state.detail.clone(),
                        state.path.clone(),
                        state.command.clone(),
                        Some("running".to_owned()),
                        None,
                        state.additions,
                        state.deletions,
                    );
                }
                "tool_call_update" => {
                    // Merge intermediate `in_progress` updates too: OpenCode often populates
                    // `rawInput`, `locations`, and the real command/title before `completed`.
                    let call_id = acp_tool_call_id(update);
                    let prev = call_id.as_deref().and_then(|id| tool_calls.get(id));
                    let state = extract_acp_tool_fields(update, prev);
                    let status = update
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if let Some(id) = &call_id {
                        if matches!(status, "completed" | "failed" | "cancelled") {
                            tool_calls.remove(id);
                        } else {
                            tool_calls.insert(id.clone(), state.clone());
                        }
                    }
                    if matches!(status, "completed" | "failed" | "cancelled") {
                        emit_activity(
                            ctx,
                            RunActivityKind::ToolFinished,
                            state.display_label(),
                            state.detail,
                            state.path,
                            state.command,
                            Some(status.to_owned()),
                            None,
                            state.additions,
                            state.deletions,
                        );
                    }
                }
                _ => {}
            }
        }
    }

    drop(stdin);
    let _ = child.kill().await;
    let _ = child.wait().await;
    let stderr_text = stderr_task.await.unwrap_or_default();

    if let Some(err) = prompt_error {
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, err));
    }

    Ok(AdapterRunOutput {
        full_text,
        tokens_in: i64::try_from(tokens_in).unwrap_or(i64::MAX),
        tokens_out: i64::try_from(tokens_out).unwrap_or(i64::MAX),
        native_session_id: session_id,
        stderr_diagnostics: (!stderr_text.trim().is_empty()).then_some(stderr_text),
    })
}

#[allow(clippy::too_many_arguments)]
async fn configure_session_and_prompt(
    stdin: &mut tokio::process::ChildStdin,
    sid: &str,
    session_result: &Value,
    perm_mode: PermissionMode,
    resolved_model: Option<&str>,
    prompt: &str,
    next_req_id: &mut i64,
    prompt_req_id: &mut Option<i64>,
) -> Result<(), RpcError> {
    // 1. Set ACP session mode if the server advertises matching availableModes (`plan` / `auto` / `default`).
    if let Some(avail) = session_result
        .pointer("/modes/availableModes")
        .and_then(Value::as_array)
    {
        let desired_candidates: &[&str] = match perm_mode {
            PermissionMode::ReadOnly => &["plan"],
            PermissionMode::Auto => &["auto", "accept-edits", "yolo"],
            PermissionMode::Ask => &["default"],
        };
        let current = session_result
            .pointer("/modes/currentModeId")
            .and_then(Value::as_str);
        if let Some(target_mode) = desired_candidates.iter().find_map(|cand| {
            avail
                .iter()
                .find_map(|m| m.get("id").and_then(Value::as_str).filter(|id| id == cand))
        }) && current != Some(target_mode)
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

    // 2. Select model via ACP `session/set_config_option` if the server advertises an exact match.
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

async fn handle_acp_server_request(
    msg: &Value,
    agent_id: &str,
    ctx: &BridgeAttentionContext,
    perm_mode: PermissionMode,
    stdin: &mut tokio::process::ChildStdin,
) -> Result<(), RpcError> {
    let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").unwrap_or(&Value::Null);

    if method != "session/request_permission" {
        return send_rpc(
            stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": format!("unsupported ACP host method: {method}") }
            }),
        )
        .await;
    }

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

    if perm_mode == PermissionMode::Auto {
        let outcome = match pick_option(&["allow_once", "allow_always"]) {
            Some(oid) => json!({ "outcome": "selected", "optionId": oid }),
            None => json!({ "outcome": "cancelled" }),
        };
        return send_rpc(
            stdin,
            &json!({ "jsonrpc": "2.0", "id": req_id, "result": { "outcome": outcome } }),
        )
        .await;
    }
    if perm_mode == PermissionMode::ReadOnly {
        let outcome = match pick_option(&["reject_once", "reject_always"]) {
            Some(oid) => json!({ "outcome": "selected", "optionId": oid }),
            None => json!({ "outcome": "cancelled" }),
        };
        return send_rpc(
            stdin,
            &json!({ "jsonrpc": "2.0", "id": req_id, "result": { "outcome": outcome } }),
        )
        .await;
    }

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
        ui_options = vec![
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
        ];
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

    let (decision, ack_tx) = request_attention_decision(
        ctx,
        AttentionKind::Permission,
        format!("{agent_id} 请求权限 · {}", truncate_chars(tc_title, 64)),
        tc_title.to_owned(),
        consequence,
        evidence,
        ui_options,
        false,
        Some(req_id.to_string()),
    )
    .await?;

    let outcome = match decision.action {
        AttentionDecisionAction::Allow => {
            if let Some(exact) = decision.selected_option_ids.first().filter(|id| {
                raw_opts
                    .iter()
                    .any(|o| o.get("optionId").and_then(Value::as_str) == Some(id.as_str()))
            }) {
                json!({ "outcome": "selected", "optionId": exact })
            } else if let Some(oid) = pick_option(&["allow_once", "allow_always"]) {
                json!({ "outcome": "selected", "optionId": oid })
            } else {
                json!({ "outcome": "cancelled" })
            }
        }
        AttentionDecisionAction::AllowSimilar => {
            if let Some(oid) = pick_option(&["allow_always", "allow_once"]) {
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

    let res = send_rpc(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": req_id, "result": { "outcome": outcome } }),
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

async fn send_rpc(stdin: &mut tokio::process::ChildStdin, val: &Value) -> Result<(), RpcError> {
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

#[derive(Debug, Clone, Default)]
struct AcpToolState {
    kind: Option<String>,
    title: Option<String>,
    detail: Option<String>,
    path: Option<String>,
    command: Option<String>,
    additions: Option<u32>,
    deletions: Option<u32>,
}

impl AcpToolState {
    fn display_label(&self) -> String {
        if let Some(t) = &self.title
            && !t.trim().is_empty()
        {
            return t.clone();
        }
        if let Some(k) = &self.kind
            && !k.trim().is_empty()
        {
            return k.clone();
        }
        "tool".to_owned()
    }
}

fn acp_tool_call_id(update: &Value) -> Option<String> {
    update
        .get("toolCallId")
        .or_else(|| update.get("tool_call_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn is_generic_acp_title(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "" | "tool"
            | "bash"
            | "shell"
            | "exec"
            | "execute"
            | "run"
            | "read"
            | "write"
            | "edit"
            | "glob"
            | "grep"
            | "search"
            | "task"
            | "other"
    )
}

fn clean_acp_path(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() || s == "." || s == "./" {
        return None;
    }
    Some(s.to_owned())
}

fn extract_acp_output_text(update: &Value) -> Option<String> {
    if let Some(raw) = update.get("rawOutput").or_else(|| update.get("raw_output")) {
        if let Some(s) = raw.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(truncate_chars(trimmed, 1200));
            }
        } else if let Some(obj) = raw.as_object() {
            let mut chunks = Vec::new();
            for key in ["stdout", "output", "text", "stderr", "error"] {
                if let Some(s) = obj.get(key).and_then(Value::as_str) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        chunks.push(trimmed.to_owned());
                    }
                }
            }
            if !chunks.is_empty() {
                return Some(truncate_chars(&chunks.join("\n"), 1200));
            }
        }
    }
    if let Some(items) = update.get("content").and_then(Value::as_array) {
        let mut texts = Vec::new();
        for item in items {
            let ty = item.get("type").and_then(Value::as_str).unwrap_or("");
            if ty == "diff" {
                continue;
            }
            let text_opt = item
                .pointer("/content/text")
                .and_then(Value::as_str)
                .or_else(|| item.get("text").and_then(Value::as_str))
                .or_else(|| item.get("output").and_then(Value::as_str));
            if let Some(s) = text_opt {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    texts.push(trimmed.to_owned());
                }
            }
        }
        if !texts.is_empty() {
            return Some(truncate_chars(&texts.join("\n"), 1200));
        }
    }
    None
}

fn extract_acp_diff_info(update: &Value) -> (Option<String>, Option<u32>, Option<u32>) {
    let Some(items) = update.get("content").and_then(Value::as_array) else {
        return (None, None, None);
    };
    let mut diff_path = None;
    let mut add_total: u32 = 0;
    let mut del_total: u32 = 0;
    let mut saw_diff = false;
    for item in items {
        if item.get("type").and_then(Value::as_str) != Some("diff") {
            continue;
        }
        saw_diff = true;
        if diff_path.is_none() {
            diff_path = clean_acp_path(item.get("path").and_then(Value::as_str));
        }
        let old_lines = item
            .get("oldText")
            .or_else(|| item.get("old_text"))
            .and_then(Value::as_str)
            .map(|s| if s.is_empty() { 0 } else { s.lines().count() })
            .unwrap_or(0);
        let new_lines = item
            .get("newText")
            .or_else(|| item.get("new_text"))
            .and_then(Value::as_str)
            .map(|s| if s.is_empty() { 0 } else { s.lines().count() })
            .unwrap_or(0);
        if new_lines >= old_lines {
            add_total = add_total.saturating_add((new_lines - old_lines) as u32);
        } else {
            del_total = del_total.saturating_add((old_lines - new_lines) as u32);
        }
    }
    if saw_diff {
        (diff_path, Some(add_total), Some(del_total))
    } else {
        (None, None, None)
    }
}

/// Extract structured tool metadata from ACP `tool_call` / `tool_call_update` payloads.
/// Preserves richer fields across `pending -> in_progress -> completed` updates and filters
/// out OpenCode's placeholder `"."` cwd location so UI never renders `"已列出 ."`.
fn extract_acp_tool_fields(update: &Value, prev: Option<&AcpToolState>) -> AcpToolState {
    let raw_input = update
        .get("rawInput")
        .or_else(|| update.get("raw_input"))
        .unwrap_or(&Value::Null);

    let kind = update
        .get("kind")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| prev.and_then(|p| p.kind.clone()));

    let incoming_title = update
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let prev_title = prev.and_then(|p| p.title.as_deref());
    let title = match (incoming_title, prev_title) {
        (Some(t), Some(p)) => {
            if !is_generic_acp_title(t) || is_generic_acp_title(p) {
                Some(t.to_owned())
            } else {
                Some(p.to_owned())
            }
        }
        (Some(t), None) => Some(t.to_owned()),
        (None, Some(p)) => Some(p.to_owned()),
        (None, None) => kind.clone(),
    };

    let (diff_path, diff_add, diff_del) = extract_acp_diff_info(update);

    let path = clean_acp_path(update.pointer("/locations/0/path").and_then(Value::as_str))
        .or_else(|| {
            clean_acp_path(
                raw_input
                    .get("filePath")
                    .or_else(|| raw_input.get("file_path"))
                    .or_else(|| raw_input.get("path"))
                    .and_then(Value::as_str),
            )
        })
        .or(diff_path)
        .or_else(|| prev.and_then(|p| p.path.clone()));

    let is_exec_tool = kind.as_deref() == Some("execute")
        || matches!(
            prev_title.map(|s| s.to_ascii_lowercase()).as_deref(),
            Some("bash" | "shell" | "exec" | "execute")
        );

    let command = raw_input
        .get("command")
        .or_else(|| raw_input.get("cmd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            if is_exec_tool {
                incoming_title
                    .filter(|t| !is_generic_acp_title(t))
                    .map(str::to_owned)
            } else {
                None
            }
        })
        .or_else(|| prev.and_then(|p| p.command.clone()));

    let output_text = extract_acp_output_text(update);
    let input_detail = raw_input
        .get("pattern")
        .or_else(|| raw_input.get("query"))
        .or_else(|| raw_input.get("description"))
        .or_else(|| raw_input.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, 120));
    let detail = output_text
        .or(input_detail)
        .or_else(|| prev.and_then(|p| p.detail.clone()));

    let additions = diff_add.or_else(|| prev.and_then(|p| p.additions));
    let deletions = diff_del.or_else(|| prev.and_then(|p| p.deletions));

    AcpToolState {
        kind,
        title,
        detail,
        path,
        command,
        additions,
        deletions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_tool_extraction_preserves_opencode_bash_command_and_strips_dot_path() {
        let started = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_1",
            "title": "bash",
            "kind": "execute",
            "locations": [{ "path": "." }]
        });
        let s1 = extract_acp_tool_fields(&started, None);
        assert_eq!(s1.path, None, "placeholder '.' location must be ignored");
        assert_eq!(s1.command, None);

        let finished = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_1",
            "title": "ls && cat AGENTS.md | head -80",
            "status": "completed"
        });
        let s2 = extract_acp_tool_fields(&finished, Some(&s1));
        assert_eq!(s2.command.as_deref(), Some("ls && cat AGENTS.md | head -80"));
        assert_eq!(s2.path, None);
    }

    #[test]
    fn acp_tool_extraction_captures_raw_input_and_diff_across_in_progress() {
        let started = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_2",
            "title": "edit",
            "kind": "edit"
        });
        let s1 = extract_acp_tool_fields(&started, None);

        let progress = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_2",
            "status": "in_progress",
            "rawInput": { "filePath": "ui/chat.tsx", "description": "update layout" }
        });
        let s2 = extract_acp_tool_fields(&progress, Some(&s1));

        let completed = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_2",
            "status": "completed",
            "content": [{ "type": "diff", "path": "ui/chat.tsx", "oldText": "a\nb", "newText": "a\nb\nc\nd" }]
        });
        let s3 = extract_acp_tool_fields(&completed, Some(&s2));
        assert_eq!(s3.path.as_deref(), Some("ui/chat.tsx"));
        assert_eq!(s3.detail.as_deref(), Some("update layout"));
        assert_eq!(s3.additions, Some(2));
        assert_eq!(s3.deletions, Some(0));
    }
}
