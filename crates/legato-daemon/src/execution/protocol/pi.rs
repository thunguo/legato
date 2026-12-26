use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionOption, ErrorCode, NoteDeliveryMode,
    PermissionMode, RpcError, RunActivityKind,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::execution::harness::process_group::{
    graceful_terminate_tokio, spawn_tokio_process_group,
};
use crate::execution::types::{AdapterRunOutput, AdapterRunRequest};

use super::watchdog::OrphanWatchdog;
use super::{
    BridgeAttentionContext, PreparedBridgeEnv, apply_bridge_env, emit_activity, recv_steer,
    wait_for_cancel,
};

/// Bidirectional Pi (`pi --mode rpc`) JSONL protocol bridge.
///
/// Verified against `@earendil-works/pi-coding-agent` v1.10.0 (`docs/rpc.md`, `docs/rpc-extension-ui.md`,
/// `docs/security.md`):
/// - Built-in tools (`read`, `bash`, `edit`, `write`) do NOT expose a per-tool confirmation gate.
///   Legato NEVER fakes approvals for Pi; in `ReadOnly` mode it enforces `--tools read,grep,find,ls`
///   and reports `AgentCapabilities::tool_permissions = false` honestly in the UI.
/// - Bidirectional `extension_ui_request` dialogs (`select`, `confirm`, `input`, `editor`) ARE
///   bridged faithfully to `AttentionBus` and answered with `extension_ui_response`.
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

    cmd.args(["--mode", "rpc"]);

    let effective_session_id =
        if let Some(sid) = req.resume_session_id.as_deref().filter(|s| !s.is_empty()) {
            cmd.args(["--session", sid]);
            Some(sid.to_owned())
        } else if perm_mode != PermissionMode::ReadOnly && !ctx.thread_id.is_empty() {
            let sess_dir = super::thread_bridge_session_dir(&ctx.thread_id, "pi", &req.cwd);
            if std::fs::create_dir_all(&sess_dir).is_ok() {
                // Only an explicit resume ID may reopen a prior session. Parallel
                // branches and fresh attempts in one thread need distinct files.
                let sess_file = sess_dir.join(format!("{}.jsonl", uuid::Uuid::new_v4()));
                let sid = sess_file.display().to_string();
                cmd.args(["--session", &sid]);
                Some(sid)
            } else {
                cmd.arg("--no-session");
                None
            }
        } else {
            cmd.arg("--no-session");
            None
        };

    if prepared.using_gateway {
        let model = prepared
            .resolved_model
            .as_deref()
            .filter(|m| !m.is_empty())
            .unwrap_or("default");
        cmd.args(["--provider", "legato", "--model", model]);
    } else if let Some(model) = prepared
        .resolved_model
        .as_deref()
        .filter(|m| !m.is_empty() && *m != "default")
    {
        cmd.args(["--model", model]);
    }

    if let Some(sys) = req
        .system_context
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        cmd.args(["--append-system-prompt", sys]);
    }

    let effective_native = req
        .native_permission
        .as_ref()
        .or(ctx.native_permission.as_ref());
    if perm_mode == PermissionMode::ReadOnly {
        cmd.args(["--tools", "read,grep,find,ls"]);
    } else if let Some(sel) = effective_native {
        match sel {
            legato_protocol::NativePermissionSelection::FollowCliDefault => {
                // Omit `--tools` / `--no-tools` to follow Pi CLI's default tool configuration.
            }
            legato_protocol::NativePermissionSelection::ToolSet {
                allowed_tools,
                no_builtin_tools,
            } => {
                if *no_builtin_tools || allowed_tools.is_empty() {
                    cmd.arg("--no-tools");
                } else {
                    cmd.args(["--tools", &allowed_tools.join(",")]);
                }
            }
            legato_protocol::NativePermissionSelection::Mode { mode_id } => {
                if mode_id.eq_ignore_ascii_case("plan") || mode_id.eq_ignore_ascii_case("read-only")
                {
                    cmd.args(["--tools", "read,grep,find,ls"]);
                } else if mode_id.eq_ignore_ascii_case("chat_only")
                    || mode_id.eq_ignore_ascii_case("no-tools")
                {
                    cmd.arg("--no-tools");
                }
            }
            _ => {}
        }
    }
    if req.mcp_injection.as_ref().is_some_and(|m| m.strict_mode) {
        cmd.arg("--no-skills");
    }

    let mut child = spawn_tokio_process_group(cmd).map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed to spawn pi --mode rpc: {err}"),
        )
    })?;

    if let Some(sid) = effective_session_id.as_deref() {
        ctx.checkpoint_native_session(&req.cwd, sid).await?;
    }

    let mut stdin = child
        .stdin()
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "pi rpc stdin unavailable"))?;
    let stdout = child
        .stdout()
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "pi rpc stdout unavailable"))?;
    let stderr = child.stderr().take();

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_string(&mut buf).await;
        }
        buf
    });

    send_jsonl(
        &mut stdin,
        &json!({
            "id": "prompt-1",
            "type": "prompt",
            "message": req.prompt
        }),
    )
    .await?;

    let mut lines = BufReader::new(stdout).lines();
    let mut cancel_rx = ctx.cancel_rx.clone();
    let mut full_text = String::new();
    let mut tokens_in: u64 = 0;
    let mut tokens_out: u64 = 0;
    let mut rpc_error: Option<String> = None;
    let mut saw_settled = false;

    let mut steer_idx: u64 = 0;
    let mut watchdog = OrphanWatchdog::new();
    loop {
        let wd_deadline = watchdog.next_deadline();
        let next_line = tokio::select! {
            line = lines.next_line() => line,
            _ = tokio::time::sleep_until(wd_deadline) => {
                if watchdog.check_stalled(child.id()) {
                    graceful_terminate_tokio(&mut child, Duration::from_millis(600)).await;
                    return Err(RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!(
                            "pi rpc stalled with no stream or OS I/O activity (watchdog tier {})",
                            watchdog.current_tier().label()
                        ),
                    ));
                }
                continue;
            }
            Some(steer_text) = recv_steer(ctx) => {
                steer_idx += 1;
                let _ = send_jsonl(
                    &mut stdin,
                    &json!({
                        "id": format!("steer-{steer_idx}"),
                        "type": "steer",
                        "message": steer_text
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
                continue;
            }
            _ = wait_for_cancel(&mut cancel_rx) => {
                let _ = send_jsonl(&mut stdin, &json!({ "id": "abort-1", "type": "abort" })).await;
                graceful_terminate_tokio(&mut child, Duration::from_millis(800)).await;
                return Err(RpcError::new(ErrorCode::AgentExecutionFailed, "pi rpc run cancelled"));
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
                    format!("pi rpc stdout read error: {err}"),
                ));
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        match val.get("type").and_then(Value::as_str) {
            Some("response") => {
                if val.get("command").and_then(Value::as_str) == Some("prompt") {
                    if val.get("success").and_then(Value::as_bool) == Some(false) {
                        rpc_error = Some(
                            val.get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("pi prompt command failed")
                                .to_owned(),
                        );
                        break;
                    }
                    if val.pointer("/data/disposition").and_then(Value::as_str) == Some("handled") {
                        saw_settled = true;
                        break;
                    }
                }
            }
            Some("message_update") => {
                let ev = val.get("assistantMessageEvent").unwrap_or(&Value::Null);
                if ev.get("type").and_then(Value::as_str) == Some("text_delta")
                    && let Some(delta) = ev.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    full_text.push_str(delta);
                    let _ = chunks.send(delta.to_owned());
                }
            }
            Some("message_end") => {
                let msg = val.get("message").unwrap_or(&Value::Null);
                let stop_reason = msg.get("stopReason").and_then(Value::as_str);
                if stop_reason == Some("error")
                    && let Some(err) = msg.get("errorMessage").and_then(Value::as_str)
                {
                    rpc_error = Some(err.to_owned());
                } else if stop_reason.is_some() {
                    rpc_error = None;
                }
                if let Some(u) = msg.get("usage") {
                    if let Some(i) = u
                        .get("input")
                        .or_else(|| u.get("inputTokens"))
                        .and_then(Value::as_u64)
                    {
                        tokens_in = tokens_in.saturating_add(i);
                    }
                    if let Some(o) = u
                        .get("output")
                        .or_else(|| u.get("outputTokens"))
                        .and_then(Value::as_u64)
                    {
                        tokens_out = tokens_out.saturating_add(o);
                    }
                    watchdog.mark_usage_seen();
                }
            }
            Some("tool_execution_start") => {
                let tool = val
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                let path = val
                    .pointer("/args/path")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let cmd = val
                    .pointer("/args/command")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                super::emit_call(
                    ctx,
                    val.get("toolCallId"),
                    RunActivityKind::ToolStarted,
                    tool,
                    None,
                    path,
                    cmd,
                    Some("running".to_owned()),
                    None,
                    None,
                    None,
                );
            }
            Some("tool_execution_update") => {
                if let Some(partial) = val
                    .pointer("/partialResult/content/0/text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    super::emit_call(
                        ctx,
                        val.get("toolCallId"),
                        RunActivityKind::ToolOutputDelta,
                        val.get("toolName")
                            .and_then(Value::as_str)
                            .unwrap_or("tool"),
                        Some(partial.chars().take(240).collect()),
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                    );
                }
            }
            Some("tool_execution_end") => {
                let tool = val
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                let is_err = val.get("isError").and_then(Value::as_bool).unwrap_or(false);
                super::emit_call(
                    ctx,
                    val.get("toolCallId"),
                    RunActivityKind::ToolFinished,
                    tool,
                    None,
                    None,
                    None,
                    Some(if is_err { "failed" } else { "ok" }.to_owned()),
                    None,
                    None,
                    None,
                );
            }
            Some("extension_ui_request") => {
                handle_pi_extension_ui(&val, &req.cwd, ctx, &mut stdin).await?;
            }
            Some("agent_settled") => {
                saw_settled = true;
                break;
            }
            _ => {}
        }
    }

    drop(stdin);
    let exit_status = match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
        Ok(Ok(st)) => Some(st),
        _ => {
            graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
            child.try_wait().ok().flatten()
        }
    };
    let stderr_text = stderr_task.await.unwrap_or_default();

    if let Some(err) = rpc_error {
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, err));
    }
    if !saw_settled {
        let failed_exit = exit_status.is_some_and(|st| !st.success());
        if failed_exit || full_text.trim().is_empty() {
            let detail = if !stderr_text.trim().is_empty() {
                stderr_text.trim().to_owned()
            } else if let Some(st) = exit_status {
                format!(
                    "pi rpc exited prematurely with status {}",
                    st.code().unwrap_or(-1)
                )
            } else {
                "pi rpc closed stdout prematurely without settling".to_owned()
            };
            return Err(RpcError::new(ErrorCode::AgentExecutionFailed, detail));
        }
    }

    Ok(AdapterRunOutput {
        full_text,
        tokens_in: i64::try_from(tokens_in).unwrap_or(i64::MAX),
        tokens_out: i64::try_from(tokens_out).unwrap_or(i64::MAX),
        native_session_id: effective_session_id,
        stderr_diagnostics: (!stderr_text.trim().is_empty()).then_some(stderr_text),
        discovered_acp_modes: None,
    })
}

async fn handle_pi_extension_ui(
    val: &Value,
    cwd: &Path,
    ctx: &BridgeAttentionContext,
    stdin: &mut tokio::process::ChildStdin,
) -> Result<(), RpcError> {
    let method = val.get("method").and_then(Value::as_str).unwrap_or("");
    let Some(req_id) = val.get("id").and_then(Value::as_str) else {
        return Ok(());
    };

    // Fire-and-forget UI methods expect no response per `docs/rpc-extension-ui.md`.
    if !matches!(method, "select" | "confirm" | "input" | "editor") {
        return Ok(());
    }

    let title = val
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Pi 扩展请求交互")
        .to_owned();
    let question = val
        .get("message")
        .or_else(|| val.get("placeholder"))
        .or_else(|| val.get("prefill"))
        .and_then(Value::as_str)
        .unwrap_or(&title)
        .to_owned();

    let (kind, options, supports_inline) = match method {
        "confirm" => (
            AttentionKind::Permission,
            vec![
                AttentionOption {
                    id: "allow".to_owned(),
                    label: "确认".to_owned(),
                    description: None,
                    action: Some("allow".to_owned()),
                    high_impact: true,
                },
                AttentionOption {
                    id: "deny".to_owned(),
                    label: "取消".to_owned(),
                    description: None,
                    action: Some("deny".to_owned()),
                    high_impact: false,
                },
            ],
            false,
        ),
        "select" => {
            let opts = val
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(|s| AttentionOption {
                            id: s.to_owned(),
                            label: s.to_owned(),
                            description: None,
                            action: Some("answer".to_owned()),
                            high_impact: false,
                        })
                        .collect()
                })
                .unwrap_or_default();
            (AttentionKind::Question, opts, false)
        }
        _ => (AttentionKind::Question, Vec::new(), true),
    };

    let evidence = json!({
        "harness": "pi",
        "protocol": "pi_rpc_extension_ui",
        "method": method,
        "request": val,
    })
    .to_string();

    let (decision, ack_tx) = super::request_with_defaults(
        ctx,
        kind,
        title,
        question,
        "回答后 Pi 扩展将继续执行当前任务。".to_owned(),
        evidence,
        options,
        supports_inline,
        Some(req_id.to_owned()),
        Some(super::permission::Defaults {
            root: cwd,
            auto_allow: false,
            read_only: false,
        }),
    )
    .await?;

    let has_note = decision
        .note
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    let (wire, note_mode) = match method {
        "confirm" => {
            let confirmed = matches!(
                decision.action,
                AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
            );
            (
                json!({
                    "type": "extension_ui_response",
                    "id": req_id,
                    "confirmed": confirmed
                }),
                if has_note {
                    NoteDeliveryMode::QueuedAsNextMessage
                } else {
                    NoteDeliveryMode::None
                },
            )
        }
        "select" => {
            if decision.action == AttentionDecisionAction::Deny {
                (
                    json!({ "type": "extension_ui_response", "id": req_id, "cancelled": true }),
                    if has_note {
                        NoteDeliveryMode::QueuedAsNextMessage
                    } else {
                        NoteDeliveryMode::None
                    },
                )
            } else {
                let value = decision
                    .selected_option_ids
                    .first()
                    .cloned()
                    .or_else(|| decision.answer_text.clone())
                    .unwrap_or_default();
                (
                    json!({ "type": "extension_ui_response", "id": req_id, "value": value }),
                    if has_note {
                        NoteDeliveryMode::QueuedAsNextMessage
                    } else {
                        NoteDeliveryMode::None
                    },
                )
            }
        }
        _ => {
            if decision.action == AttentionDecisionAction::Deny {
                (
                    json!({ "type": "extension_ui_response", "id": req_id, "cancelled": true }),
                    if has_note {
                        NoteDeliveryMode::QueuedAsNextMessage
                    } else {
                        NoteDeliveryMode::None
                    },
                )
            } else {
                let mut text = decision.answer_text.clone().unwrap_or_default();
                if let Some(note) = decision
                    .note
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(note);
                }
                (
                    json!({ "type": "extension_ui_response", "id": req_id, "value": text }),
                    if has_note {
                        NoteDeliveryMode::InlineWithResponse
                    } else {
                        NoteDeliveryMode::None
                    },
                )
            }
        }
    };

    match send_jsonl(stdin, &wire).await {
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

async fn send_jsonl(stdin: &mut tokio::process::ChildStdin, val: &Value) -> Result<(), RpcError> {
    let mut line = serde_json::to_string(val)
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.map_err(|e| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed writing pi rpc stdin: {e}"),
        )
    })?;
    stdin.flush().await.map_err(|e| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed flushing pi rpc stdin: {e}"),
        )
    })
}
