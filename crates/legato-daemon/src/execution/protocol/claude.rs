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

use std::sync::atomic::Ordering;

use crate::execution::harness::process_group::{
    graceful_terminate_tokio, spawn_tokio_process_group,
};
use crate::execution::types::{AdapterRunOutput, AdapterRunRequest};

use super::watchdog::OrphanWatchdog;
use super::{
    BridgeAttentionContext, PreparedBridgeEnv, apply_bridge_env, emit_activity, recv_steer,
    request_attention_decision, wait_for_cancel,
};

/// Bidirectional Claude Code `stream-json` host protocol bridge.
///
/// Uses `--input-format stream-json --output-format stream-json --verbose --permission-prompt-tool stdio`
/// so mid-run `control_request` frames (`can_use_tool` for tool approvals and `AskUserQuestion`)
/// are routed cleanly into `AttentionBus` and answered via `control_response` over stdin.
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

    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--include-partial-messages",
        "--verbose",
    ]);

    // When routing through Legato Gateway, isolate user settings sources so any `env.ANTHROPIC_BASE_URL`
    // inside `~/.claude/settings.json` cannot hijack Legato's scoped gateway endpoint.
    if prepared.using_gateway {
        cmd.args(["--setting-sources", ""]);
    }

    let effective_native = req
        .native_permission
        .as_ref()
        .or(ctx.native_permission.as_ref());
    if perm_mode == PermissionMode::ReadOnly {
        cmd.args(["--permission-mode", "plan", "--permission-prompts", "none"]);
    } else if let Some(sel) = effective_native {
        match sel {
            legato_protocol::NativePermissionSelection::FollowCliDefault => {
                // Omit `--permission-mode` so user's local `~/.claude` setting is respected,
                // while still attaching `--permission-prompt-tool stdio` to bridge interactive approvals.
                cmd.args(["--permission-prompt-tool", "stdio"]);
            }
            legato_protocol::NativePermissionSelection::Mode { mode_id } => {
                match mode_id.as_str() {
                    "plan" => {
                        cmd.args(["--permission-mode", "plan", "--permission-prompts", "none"]);
                    }
                    "dontAsk" => {
                        cmd.args(["--permission-mode", "dontAsk", "--permission-prompts", "none"]);
                    }
                    "bypassPermissions" => {
                        cmd.args([
                            "--permission-mode",
                            "bypassPermissions",
                            "--allow-dangerously-skip-permissions",
                        ]);
                    }
                    other => {
                        let id = if other.is_empty() { "manual" } else { other };
                        cmd.args([
                            "--permission-mode",
                            id,
                            "--permission-prompt-tool",
                            "stdio",
                        ]);
                    }
                }
            }
            _ => {
                cmd.args([
                    "--permission-mode",
                    "manual",
                    "--permission-prompt-tool",
                    "stdio",
                ]);
            }
        }
    } else {
        match perm_mode {
            PermissionMode::Ask | PermissionMode::Smart => {
                cmd.args([
                    "--permission-mode",
                    "manual",
                    "--permission-prompt-tool",
                    "stdio",
                ]);
            }
            PermissionMode::Auto => {
                cmd.args([
                    "--permission-mode",
                    "bypassPermissions",
                    "--allow-dangerously-skip-permissions",
                ]);
            }
            PermissionMode::ReadOnly => {
                cmd.args(["--permission-mode", "plan", "--permission-prompts", "none"]);
            }
        }
    }

    if let Some(model) = prepared.resolved_model.as_deref().filter(|m| !m.is_empty()) {
        cmd.args(["--model", model]);
    }
    if let Some(effort) = req
        .reasoning_effort
        .as_deref()
        .filter(|e| matches!(*e, "low" | "medium" | "high" | "max"))
    {
        cmd.args(["--effort", effort]);
    }
    if let Some(sys) = req
        .system_context
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        cmd.args(["--append-system-prompt", sys]);
    }
    if let Some(sid) = req.resume_session_id.as_deref().filter(|s| !s.is_empty()) {
        cmd.args(["--resume", sid]);
    }
    for arg in &prepared.mcp_cli_args {
        cmd.arg(arg);
    }

    let mut child = spawn_tokio_process_group(cmd).map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed to spawn claude stream-json bridge: {err}"),
        )
    })?;

    let mut stdin = child.stdin().take().ok_or_else(|| {
        RpcError::new(ErrorCode::InternalError, "claude bridge stdin unavailable")
    })?;
    let stdout = child.stdout().take().ok_or_else(|| {
        RpcError::new(ErrorCode::InternalError, "claude bridge stdout unavailable")
    })?;
    let stderr = child.stderr().take();

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_string(&mut buf).await;
        }
        buf
    });

    // Write user turn envelope into Claude's stream-json stdin.
    let user_msg = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": req.prompt
        }
    });
    write_jsonl(&mut stdin, &user_msg).await?;

    let mut lines = BufReader::new(stdout).lines();
    let mut cancel_rx = ctx.cancel_rx.clone();
    let mut full_text = String::new();
    let mut saw_stream_deltas = false;
    let mut native_session_id: Option<String> = None;
    let mut tokens_in: u64 = 0;
    let mut tokens_out: u64 = 0;
    let mut is_result_error = false;
    let mut saw_result = false;
    let mut result_error_text = String::new();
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
                            "claude stalled with no stream or OS I/O activity (watchdog tier {})",
                            watchdog.current_tier().label()
                        ),
                    ));
                }
                continue;
            }
            Some(steer_text) = recv_steer(ctx) => {
                let steer_frame = json!({
                    "type": "user",
                    "message": {
                        "role": "user",
                        "content": format!("[Live Mid-Run Steering from User]\n{steer_text}")
                    }
                });
                let _ = write_jsonl(&mut stdin, &steer_frame).await;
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
                let interrupt = json!({
                    "type": "control_request",
                    "request_id": "legato_cancel",
                    "request": { "subtype": "interrupt" }
                });
                let _ = write_jsonl(&mut stdin, &interrupt).await;
                graceful_terminate_tokio(&mut child, Duration::from_millis(800)).await;
                return Err(RpcError::new(ErrorCode::AgentExecutionFailed, "claude run cancelled"));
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
                    format!("claude stdout read error: {err}"),
                ));
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        if let Some(sid) = val.get("session_id").and_then(Value::as_str)
            && !sid.is_empty()
        {
            native_session_id = Some(sid.to_owned());
        }

        match val.get("type").and_then(Value::as_str) {
            Some("system") => {
                let sub = val.get("subtype").and_then(Value::as_str).unwrap_or("");
                let status = val.get("status").and_then(Value::as_str).unwrap_or("");
                let is_compacting = sub == "status" && status == "compacting";
                let finished_compacting = sub == "compact_boundary"
                    || (sub == "status" && !status.is_empty() && status != "compacting");
                if is_compacting {
                    watchdog.set_compacting_or_subagent(true);
                    if let Some(ref flag) = ctx.compacting {
                        flag.store(true, Ordering::SeqCst);
                    }
                } else if finished_compacting {
                    watchdog.set_compacting_or_subagent(false);
                    if let Some(ref flag) = ctx.compacting {
                        flag.store(false, Ordering::SeqCst);
                    }
                }
            }
            Some("control_request") => {
                handle_claude_control_request(&val, ctx, perm_mode, &mut stdin).await?;
                watchdog.mark_activity();
            }
            Some("stream_event") => {
                if let Some(delta) = val
                    .pointer("/event/delta/text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    saw_stream_deltas = true;
                    full_text.push_str(delta);
                    let _ = chunks.send(delta.to_owned());
                } else if let Some(thinking) = val
                    .pointer("/event/delta/thinking")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    emit_activity(
                        ctx,
                        RunActivityKind::ThinkingDelta,
                        "Thinking",
                        Some(thinking.chars().take(240).collect()),
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                    );
                } else if val.pointer("/event/type").and_then(Value::as_str)
                    == Some("content_block_start")
                    && val.pointer("/event/content_block/type").and_then(Value::as_str)
                        == Some("tool_use")
                {
                    let name = val
                        .pointer("/event/content_block/name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    emit_activity(
                        ctx,
                        RunActivityKind::ToolStarted,
                        name,
                        None,
                        None,
                        None,
                        Some("running".to_owned()),
                        None,
                        None,
                        None,
                    );
                }
            }
            Some("assistant") => {
                if let Some(content) = val.pointer("/message/content").and_then(Value::as_array) {
                    for block in content {
                        match block.get("type").and_then(Value::as_str) {
                            Some("text") if !saw_stream_deltas => {
                                if let Some(t) = block.get("text").and_then(Value::as_str)
                                    && !t.is_empty()
                                {
                                    full_text.push_str(t);
                                    let _ = chunks.send(t.to_owned());
                                }
                            }
                            Some("thinking") if !saw_stream_deltas => {
                                if let Some(th) = block.get("thinking").and_then(Value::as_str)
                                    && !th.is_empty()
                                {
                                    emit_activity(
                                        ctx,
                                        RunActivityKind::ThinkingDelta,
                                        "Thinking",
                                        Some(th.chars().take(240).collect()),
                                        None,
                                        None,
                                        None,
                                        None,
                                        None,
                                        None,
                                    );
                                }
                            }
                            Some("tool_use") => {
                                let name = block
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("tool");
                                let input = block.get("input").unwrap_or(&Value::Null);
                                let path = input
                                    .get("file_path")
                                    .or_else(|| input.get("path"))
                                    .and_then(Value::as_str)
                                    .map(str::to_owned);
                                let command = input
                                    .get("command")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned);
                                emit_activity(
                                    ctx,
                                    RunActivityKind::ToolStarted,
                                    name,
                                    None,
                                    path.clone(),
                                    command,
                                    Some("running".to_owned()),
                                    None,
                                    None,
                                    None,
                                );
                                if matches!(name, "Edit" | "Write" | "MultiEdit")
                                    && let Some(p) = path
                                {
                                    emit_activity(
                                        ctx,
                                        RunActivityKind::FileChanged,
                                        format!("Modified {p}"),
                                        None,
                                        Some(p),
                                        None,
                                        Some("changed".to_owned()),
                                        None,
                                        None,
                                        None,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Some("user") => {
                if let Some(content) = val.pointer("/message/content").and_then(Value::as_array) {
                    for block in content {
                        if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                            let is_err = block
                                .get("is_error")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            emit_activity(
                                ctx,
                                RunActivityKind::ToolFinished,
                                "Tool completed",
                                None,
                                None,
                                None,
                                Some(if is_err { "failed" } else { "ok" }.to_owned()),
                                None,
                                None,
                                None,
                            );
                        }
                    }
                }
            }
            Some("result") => {
                saw_result = true;
                if let Some(u) = val.get("usage") {
                    if let Some(i) = u.get("input_tokens").and_then(Value::as_u64) {
                        tokens_in = i;
                    }
                    if let Some(o) = u.get("output_tokens").and_then(Value::as_u64) {
                        tokens_out = o;
                    }
                }
                if val.get("is_error").and_then(Value::as_bool) == Some(true) {
                    is_result_error = true;
                    if let Some(r) = val.get("result").and_then(Value::as_str) {
                        result_error_text = r.to_owned();
                    }
                } else if full_text.is_empty()
                    && let Some(r) = val.get("result").and_then(Value::as_str)
                    && !r.is_empty()
                {
                    full_text.push_str(r);
                    let _ = chunks.send(r.to_owned());
                }
                break;
            }
            _ => {}
        }
    }

    drop(stdin);
    let status = match tokio::time::timeout(Duration::from_secs(10), child.wait()).await {
        Ok(Ok(st)) => Some(st),
        _ => {
            graceful_terminate_tokio(&mut child, Duration::from_millis(500)).await;
            child.try_wait().ok().flatten()
        }
    };
    let stderr_text = stderr_task.await.unwrap_or_default();

    if is_result_error {
        let detail = if !result_error_text.is_empty() {
            result_error_text
        } else if !stderr_text.trim().is_empty() {
            stderr_text.trim().to_owned()
        } else {
            "claude reported an error result".to_owned()
        };
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, detail));
    }

    if let Some(st) = status
        && !st.success()
        && (!saw_result || full_text.trim().is_empty())
    {
        let detail = if !stderr_text.trim().is_empty() {
            stderr_text.trim().to_owned()
        } else {
            format!("claude exited with status {}", st.code().unwrap_or(-1))
        };
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, detail));
    }
    if !saw_result && full_text.trim().is_empty() {
        let detail = if !stderr_text.trim().is_empty() {
            stderr_text.trim().to_owned()
        } else {
            "claude stream-json exited prematurely without returning a result".to_owned()
        };
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, detail));
    }

    Ok(AdapterRunOutput {
        full_text,
        tokens_in: i64::try_from(tokens_in).unwrap_or(i64::MAX),
        tokens_out: i64::try_from(tokens_out).unwrap_or(i64::MAX),
        native_session_id,
        stderr_diagnostics: (!stderr_text.trim().is_empty()).then_some(stderr_text),
        discovered_acp_modes: None,
    })
}

async fn handle_claude_control_request(
    val: &Value,
    ctx: &BridgeAttentionContext,
    perm_mode: PermissionMode,
    stdin: &mut tokio::process::ChildStdin,
) -> Result<(), RpcError> {
    let request_id = val
        .get("request_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let req_obj = val.get("request").unwrap_or(&Value::Null);
    let subtype = req_obj.get("subtype").and_then(Value::as_str).unwrap_or("");

    if subtype != "can_use_tool" {
        // Acknowledge unknown control requests gracefully without crashing the session.
        let resp = json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": {}
            }
        });
        return write_jsonl(stdin, &resp).await;
    }

    let tool_name = req_obj
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("Tool");
    let display_name = req_obj
        .get("display_name")
        .and_then(Value::as_str)
        .unwrap_or(tool_name);
    let input = req_obj.get("input").cloned().unwrap_or_else(|| json!({}));
    let description = req_obj
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let suggestions = req_obj.get("permission_suggestions").cloned();
    let tool_use_id = req_obj
        .get("tool_use_id")
        .and_then(Value::as_str)
        .map(str::to_owned);

    let is_plan_exit = tool_name.eq_ignore_ascii_case("ExitPlanMode")
        || tool_name.eq_ignore_ascii_case("exit_plan_mode");
    let raw_cmd_hint = input
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("");
    let raw_path_hint = input
        .get("file_path")
        .or_else(|| input.get("path"))
        .and_then(Value::as_str);
    let risk_eval = crate::infra::DefaultRiskAnalyzer::evaluate_deterministic(
        None,
        if raw_cmd_hint.is_empty() {
            tool_name
        } else {
            raw_cmd_hint
        },
        raw_path_hint,
    );

    // Orthogonal risk gate (`PermissionRiskTier` × `smart_risk_assist`):
    // - Plan-exit gates and hard-blacklisted commands / sensitive paths NEVER auto-approve!
    // - When `smart_risk_assist` is enabled in interactive/auto-edit tiers, safe read-only operations
    //   auto-proceed while writes and high-risk actions escalate to the Inbox.
    let eff_tier = if perm_mode == PermissionMode::ReadOnly {
        legato_protocol::PermissionRiskTier::ReadOnly
    } else {
        ctx.permission_risk_tier
    };
    if tool_name != "AskUserQuestion"
        && crate::infra::DefaultRiskAnalyzer::should_auto_allow_with_assist(
            eff_tier,
            ctx.smart_risk_assist,
            &risk_eval,
            is_plan_exit,
        )
    {
        let resp = json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": {
                    "behavior": "allow",
                    "updatedInput": input
                }
            }
        });
        return write_jsonl(stdin, &resp).await;
    }
    if perm_mode == PermissionMode::ReadOnly && tool_name != "AskUserQuestion" {
        let resp = json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": {
                    "behavior": "deny",
                    "message": "Read-only mode disallows mutating tools."
                }
            }
        });
        return write_jsonl(stdin, &resp).await;
    }

    let is_question = tool_name == "AskUserQuestion";
    let (kind, title, question, consequence, options, supports_inline) = if is_question {
        let (q_title, q_body, q_opts) = extract_claude_ask_question(&input);
        (
            AttentionKind::Question,
            q_title,
            q_body,
            "回复后 Claude Code 将基于你的选择继续执行。".to_owned(),
            q_opts,
            true,
        )
    } else {
        let target_hint = input
            .get("file_path")
            .or_else(|| input.get("path"))
            .or_else(|| input.get("command"))
            .and_then(Value::as_str)
            .unwrap_or(description);
        let title = if target_hint.is_empty() {
            format!("Claude Code 请求使用 {display_name}")
        } else {
            format!("{display_name} · {}", truncate_chars(target_hint, 72))
        };
        let question = if !description.is_empty() {
            description.to_owned()
        } else {
            format!("是否允许 Claude Code 执行工具 `{tool_name}`？")
        };
        let consequence = match tool_name {
            "Bash" | "PowerShell" => "将在当前工作目录执行终端命令，可能修改文件或环境状态。",
            "Write" | "Edit" | "NotebookEdit" => "将写入或修改工作区文件。",
            _ => "将执行该工具并把结果返回给 Claude Code 继续推理。",
        }
        .to_owned();
        let opts = vec![
            AttentionOption {
                id: "allow".to_owned(),
                label: "允许本次".to_owned(),
                description: Some("仅放行当前这次工具调用".to_owned()),
                action: Some("allow".to_owned()),
                high_impact: true,
            },
            AttentionOption {
                id: "allow_similar".to_owned(),
                label: "允许同类".to_owned(),
                description: Some("本会话内同类操作自动放行".to_owned()),
                action: Some("allow_similar".to_owned()),
                high_impact: true,
            },
            AttentionOption {
                id: "deny".to_owned(),
                label: "拒绝".to_owned(),
                description: Some("阻止本次调用并把拒绝原因返回给执行者".to_owned()),
                action: Some("deny".to_owned()),
                high_impact: false,
            },
        ];
        (
            AttentionKind::Permission,
            title,
            question,
            consequence,
            opts,
            false,
        )
    };

    let evidence = json!({
        "harness": "claude",
        "protocol": "stream_json_host",
        "tool_name": tool_name,
        "display_name": display_name,
        "tool_use_id": tool_use_id,
        "description": description,
        "input": input,
    })
    .to_string();

    let (decision, ack_tx) = request_attention_decision(
        ctx,
        kind,
        title,
        question,
        consequence,
        evidence,
        options,
        supports_inline,
        Some(request_id.clone()),
    )
    .await?;

    let has_note = decision
        .note
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    let (response_payload, note_mode) = if is_question {
        if decision.action == AttentionDecisionAction::Deny {
            let msg = decision
                .note
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("User cancelled the question in Legato Inbox");
            (
                json!({ "behavior": "deny", "message": msg }),
                if has_note {
                    NoteDeliveryMode::InlineWithResponse
                } else {
                    NoteDeliveryMode::None
                },
            )
        } else {
            let updated = build_claude_question_updated_input(&input, &decision);
            (
                json!({ "behavior": "allow", "updatedInput": updated }),
                if has_note {
                    NoteDeliveryMode::InlineWithResponse
                } else {
                    NoteDeliveryMode::None
                },
            )
        }
    } else {
        match decision.action {
            AttentionDecisionAction::Allow => {
                let mut effective_input = input.clone();
                if let Some(cmd_override) = decision
                    .command_override
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && let Some(map) = effective_input.as_object_mut()
                {
                    map.insert("command".to_owned(), Value::String(cmd_override.to_owned()));
                }
                (
                    json!({ "behavior": "allow", "updatedInput": effective_input }),
                    if has_note {
                        NoteDeliveryMode::QueuedAsNextMessage
                    } else {
                        NoteDeliveryMode::None
                    },
                )
            }
            AttentionDecisionAction::AllowSimilar => {
                let mut effective_input = input.clone();
                if let Some(cmd_override) = decision
                    .command_override
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && let Some(map) = effective_input.as_object_mut()
                {
                    map.insert("command".to_owned(), Value::String(cmd_override.to_owned()));
                }
                let mut body = json!({ "behavior": "allow", "updatedInput": effective_input });
                if let Some(sug) = suggestions.filter(|v| v.is_array())
                    && let Some(map) = body.as_object_mut()
                {
                    map.insert("updatedPermissions".to_owned(), sug);
                }
                (
                    body,
                    if has_note {
                        NoteDeliveryMode::QueuedAsNextMessage
                    } else {
                        NoteDeliveryMode::None
                    },
                )
            }
            _ => {
                let msg = decision
                    .note
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Denied by user in Legato Inbox");
                (
                    json!({ "behavior": "deny", "message": msg }),
                    if has_note {
                        NoteDeliveryMode::InlineWithResponse
                    } else {
                        NoteDeliveryMode::None
                    },
                )
            }
        }
    };

    let wire = json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": response_payload
        }
    });

    match write_jsonl(stdin, &wire).await {
        Ok(()) => {
            let _ = ack_tx.send(Ok(note_mode));
            Ok(())
        }
        Err(err) => {
            let _ = ack_tx.send(Err(err.detail.clone()));
            Err(err)
        }
    }
}

fn extract_claude_ask_question(input: &Value) -> (String, String, Vec<AttentionOption>) {
    let mut options = Vec::new();
    if let Some(questions) = input.get("questions").and_then(Value::as_array)
        && let Some(first) = questions.first()
    {
        let header = first
            .get("header")
            .and_then(Value::as_str)
            .unwrap_or("Claude Code 提问");
        let q = first
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or("请确认下一步选择");
        if let Some(opts) = first.get("options").and_then(Value::as_array) {
            for opt in opts {
                if let Some(label) = opt.get("label").and_then(Value::as_str) {
                    options.push(AttentionOption {
                        id: label.to_owned(),
                        label: label.to_owned(),
                        description: opt
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        action: Some("answer".to_owned()),
                        high_impact: false,
                    });
                }
            }
        }
        return (header.to_owned(), q.to_owned(), options);
    }
    (
        "Claude Code 提问".to_owned(),
        "请回答 Claude Code 的问题".to_owned(),
        options,
    )
}

fn build_claude_question_updated_input(
    input: &Value,
    decision: &legato_protocol::AttentionDecision,
) -> Value {
    let mut updated = input.clone();
    let mut parts = Vec::new();
    if !decision.selected_option_ids.is_empty() {
        parts.push(decision.selected_option_ids.join(", "));
    }
    if let Some(ans) = decision
        .answer_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(ans.to_owned());
    }
    if let Some(note) = decision
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(note.to_owned());
    }
    let answer_str = parts.join(" — ");

    let mut answers_map = serde_json::Map::new();
    if let Some(questions) = input.get("questions").and_then(Value::as_array) {
        for q in questions {
            if let Some(q_text) = q.get("question").and_then(Value::as_str) {
                answers_map.insert(q_text.to_owned(), Value::String(answer_str.clone()));
            }
        }
    }
    if let Some(obj) = updated.as_object_mut() {
        obj.insert("answers".to_owned(), Value::Object(answers_map));
    }
    updated
}

async fn write_jsonl(stdin: &mut tokio::process::ChildStdin, val: &Value) -> Result<(), RpcError> {
    let mut line = serde_json::to_string(val)
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.map_err(|e| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed writing claude stream-json stdin: {e}"),
        )
    })?;
    stdin.flush().await.map_err(|e| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed flushing claude stream-json stdin: {e}"),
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
