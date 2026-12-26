//! Wave 2 — 7-Harness Golden NDJSON `DRIFT` Contract Suite + ACP v2 Host Capability & Warm Pool Tests.
//!
//! Verifies all 7 flagship Harnesses (`claude`, `codex`, `agy`, `kimi`, `opencode`, `dsh`, `pi`)
//! plus user-registered custom ACP harnesses against frozen golden NDJSON transcripts so CLI upgrades
//! or bridge regressions immediately surface as contract drift.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use legato_daemon::test_support::{
    AdapterRunRequest, BridgeAttentionContext, CliDialect, run_bidirectional,
    shutdown_warm_acp_pool,
};
use legato_daemon::{DaemonConfig, start_server};
use legato_protocol::{
    AttentionDecisionAction, AttentionResolveParams, CustomAcpHarnessSpec, IsolationMode,
    PermissionMode, PushEvent, RunActivityKind, WorkspaceMode,
};
use tokio::sync::{mpsc, watch};

fn write_executable(dir: &Path, name: &str, body: &str) -> Result<PathBuf, std::io::Error> {
    let p = dir.join(name);
    std::fs::write(&p, body)?;
    let mut perms = std::fs::metadata(&p)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&p, perms)?;
    Ok(p)
}

async fn make_bridge_env(
    agent_id: &str,
    perm: PermissionMode,
    custom_acp_spec: Option<CustomAcpHarnessSpec>,
) -> Result<
    (
        tempfile::TempDir,
        legato_daemon::DaemonHandle,
        BridgeAttentionContext,
        PathBuf,
    ),
    Box<dyn std::error::Error>,
> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&ws_dir)?;
    std::fs::write(ws_dir.join("hello.txt"), "line1\nline2\nline3\n")?;

    let cfg = DaemonConfig {
        home_dir: home.clone(),
        db_path: home.join("legato.db"),
        socket_path: home.join("legatod.sock"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(0),
    };
    let handle = start_server(cfg).await?;
    let ws = handle.state.store.create_workspace(
        "DriftWS",
        &ws_dir.display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thread = handle
        .state
        .store
        .create_thread(&ws.id, None, "Drift Thread", ws.mode)?;
    let run = handle.state.store.create_run(
        &thread.id,
        legato_protocol::RunShape::Single,
        IsolationMode::DirectSnapshot,
        "golden drift probe",
        Some(agent_id),
        None,
    )?;
    let node = handle.state.store.create_run_node(
        &run.id,
        "step_1",
        legato_protocol::NodeKind::Agent,
        "Step 1",
        Some(agent_id),
        None,
        &[],
        Some("golden drift probe"),
    )?;

    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let ctx = BridgeAttentionContext {
        native_session_epoch: None,
        run_epoch: Some(run.run_epoch),
        attempt_count: Some(node.attempt_count),
        attention: Arc::clone(&handle.state.attention),
        workspace_id: ws.id,
        workspace_name: ws.name,
        thread_id: thread.id,
        thread_title: thread.title,
        run_id: run.id,
        node_id: node.id,
        agent_id: agent_id.to_owned(),
        slot_key: Some(format!("{agent_id}::native_official")),
        slot_label: Some(agent_id.to_owned()),
        original_input: "golden drift probe".to_owned(),
        permission_mode: perm,
        native_permission: None,
        permission_risk_tier: perm.to_risk_tier(),
        smart_risk_assist: perm == PermissionMode::Smart,
        cancel_rx,
        steer_rx: None,
        compacting: Some(Arc::new(AtomicBool::new(false))),
        custom_acp_spec,
    };
    Ok((tmp, handle, ctx, ws_dir))
}

fn assert_call_identity(mut rx: tokio::sync::broadcast::Receiver<(u64, PushEvent)>, id: &str) {
    let mut start = false;
    let mut end = false;
    while let Ok((_, event)) = rx.try_recv() {
        if let PushEvent::RunActivity(a) = event
            && a.tool_call_id.as_deref() == Some(id)
        {
            assert!(a.attempt_count.is_some() && a.run_epoch.is_some());
            start |= a.kind == RunActivityKind::ToolStarted;
            end |= a.kind == RunActivityKind::ToolFinished;
        }
    }
    assert!(start && end, "unpaired activity for {id}");
}

#[tokio::test]
async fn golden_claude_stream_json_compacting_and_command_override()
-> Result<(), Box<dyn std::error::Error>> {
    let (tmp, handle, ctx, ws_dir) = make_bridge_env("claude", PermissionMode::Ask, None).await?;
    let flag = ctx.compacting.clone();
    let seen_cmd_path = ws_dir.join("seen_cmd.txt");

    let script = format!(
        r#"#!/bin/sh
read -r _user_turn
printf '%s\n' '{{"type":"system","subtype":"status","status":"compacting","session_id":"cl_drift_1"}}'
printf '%s\n' '{{"type":"system","subtype":"compact_boundary","session_id":"cl_drift_1"}}'
printf '%s\n' '{{"type":"stream_event","session_id":"cl_drift_1","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"Hello "}}}}}}'
printf '%s\n' '{{"type":"control_request","request_id":"req_bash_1","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"rm -rf build"}}}}}}'
read -r ctrl_resp
printf '%s\n' '{{"type":"stream_event","event":{{"type":"content_block_start","content_block":{{"type":"tool_use","id":"cl-call","name":"Bash","input":{{"command":"echo hello"}}}}}}}}'
printf '%s\n' '{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"cl-call","name":"Bash","input":{{"command":"echo hello"}}}}]}}}}'
printf '%s\n' '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"cl-call","is_error":true}}]}}}}'
printf '%s' "$ctrl_resp" > "{seen}"
printf '%s\n' '{{"type":"stream_event","session_id":"cl_drift_1","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"World!"}}}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","session_id":"cl_drift_1","usage":{{"input_tokens":11,"output_tokens":7}}}}'
"#,
        seen = seen_cmd_path.display()
    );
    let bin = write_executable(tmp.path(), "mock-claude-drift", &script)?;

    let calls = handle.state.publisher.subscribe_durable();
    let mut sub = handle.state.publisher.subscribe_durable();
    let attn_clone = Arc::clone(&handle.state.attention);
    let resolver = tokio::spawn(async move {
        while let Ok((_seq, ev)) = sub.recv().await {
            if let PushEvent::AttentionChanged(item) = ev
                && item.blocking
                && item.status == legato_protocol::AttentionStatus::Pending
            {
                let _ = attn_clone
                    .resolve(
                        AttentionResolveParams {
                            item_id: item.id,
                            expected_version: item.version,
                            client_request_id: "cl_override_1".to_owned(),
                            action: AttentionDecisionAction::Allow,
                            selected_option_ids: Vec::new(),
                            answer_text: None,
                            note: None,
                            chosen_node_id: None,
                            decided_by: Some("user".to_owned()),
                            command_override: Some("ls -la build".to_owned()),
                            exit_plan_action: None,
                        },
                        None,
                    )
                    .await;
                break;
            }
        }
    });

    let req = AdapterRunRequest {
        agent_id: "claude".to_owned(),
        model: Some("claude-sonnet-4-6".to_owned()),
        reasoning_effort: None,
        prompt: "inspect build".to_owned(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::DirectSnapshot,
        cwd: ws_dir.clone(),
        role_label: "Drift".to_owned(),
        binding_override: None,
        attention_ctx: Some(ctx.clone()),
        mcp_injection: None,
        native_permission: None,
        disable_claude_auto_memory: false,
    };
    let (tx, _rx) = mpsc::unbounded_channel();
    let out = run_bidirectional(
        &bin,
        CliDialect::ClaudeCode,
        None,
        &req,
        &ctx,
        &tx,
        None,
    )
    .await?;
    let _ = resolver.await;

    assert_call_identity(calls, "cl-call");
    assert_eq!(out.full_text, "Hello World!");
    assert_eq!(out.native_session_id.as_deref(), Some("cl_drift_1"));
    assert_eq!(out.tokens_in, 11);
    assert_eq!(out.tokens_out, 7);
    if let Some(f) = flag {
        assert!(!f.load(Ordering::SeqCst), "compacting flag must clear on compact_boundary");
    }
    let ctrl_wire = std::fs::read_to_string(&seen_cmd_path)?;
    assert!(
        ctrl_wire.contains("ls -la build"),
        "expected command_override in Claude updatedInput, got: {ctrl_wire}"
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn golden_codex_and_pi_ndjson_contracts() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Codex app-server golden transcript
    {
        let (tmp, handle, ctx, ws_dir) = make_bridge_env("codex", PermissionMode::Auto, None).await?;
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"codex","version":"1.0"}}}'
      ;;
    *'"method":"thread/start"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"thread":{"id":"codex_thr_9"}}}'
      ;;
    *'"method":"turn/start"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"turn":{"id":"turn_9"}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"item/started","params":{"item":{"id":"cx-call","type":"commandExecution","command":"echo hello"}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"cx-call","type":"commandExecution","command":"echo hello","exitCode":1}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"delta":"Codex OK"}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":20,"outputTokens":10}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"turn_9","status":"completed"}}}'
      exit 0
      ;;
  esac
done
"#;
        let bin = write_executable(tmp.path(), "mock-codex-drift", script)?;
        let req = AdapterRunRequest {
            agent_id: "codex".to_owned(),
            model: Some("gpt-5.3-codex".to_owned()),
            reasoning_effort: Some("medium".to_owned()),
            prompt: "ping".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: ws_dir,
            role_label: "Drift".to_owned(),
            binding_override: None,
            attention_ctx: Some(ctx.clone()),
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let calls = handle.state.publisher.subscribe_durable();
        let out = run_bidirectional(&bin, CliDialect::Codex, None, &req, &ctx, &tx, None).await?;
        assert_call_identity(calls, "cx-call");
        assert_eq!(out.full_text, "Codex OK");
        assert_eq!(out.native_session_id.as_deref(), Some("codex_thr_9"));
        assert_eq!(out.tokens_in, 20);
        assert_eq!(out.tokens_out, 10);
        handle.shutdown().await;
    }

    // 2. Pi RPC golden transcript
    {
        let (tmp, handle, ctx, ws_dir) = make_bridge_env("pi", PermissionMode::Auto, None).await?;
        let script = r#"#!/bin/sh
read -r _prompt
printf '%s\n' '{"type":"tool_execution_start","toolCallId":"pi-call","toolName":"bash","isError":false}'
printf '%s\n' '{"type":"tool_execution_end","toolCallId":"pi-call","toolName":"bash","isError":false}'
printf '%s\n' '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Pi RPC OK"}}'
printf '%s\n' '{"type":"message_end","message":{"stopReason":"stop","usage":{"input":14,"output":6}}}'
printf '%s\n' '{"type":"agent_end"}'
"#;
        let bin = write_executable(tmp.path(), "mock-pi-drift", script)?;
        let req = AdapterRunRequest {
            agent_id: "pi".to_owned(),
            model: None,
            reasoning_effort: None,
            prompt: "ping".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: ws_dir,
            role_label: "Drift".to_owned(),
            binding_override: None,
            attention_ctx: Some(ctx.clone()),
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let calls = handle.state.publisher.subscribe_durable();
        let out = run_bidirectional(&bin, CliDialect::GenericAcp, None, &req, &ctx, &tx, None).await?;
        assert_call_identity(calls, "pi-call");
        assert_eq!(out.full_text, "Pi RPC OK");
        assert_eq!(out.tokens_in, 14);
        assert_eq!(out.tokens_out, 6);
        handle.shutdown().await;
    }

    Ok(())
}

#[tokio::test]
async fn golden_all_four_acp_harnesses_plus_custom_acp_host_caps_and_warm_reuse()
-> Result<(), Box<dyn std::error::Error>> {
    // Exercise all 4 built-in ACP harnesses (`agy`, `kimi`, `opencode`, `dsh`) + 1 custom ACP (`acp-goose`)
    // including:
    // - `fs/read_text_file` (existing file + ENOENT -> -32002 resourceNotFound!)
    // - `terminal/create` -> `terminal/wait_for_exit` -> `terminal/output` -> `terminal/release`
    // - `plan_update` -> `RunActivityKind::PlanUpdated`
    // - Full Action/Observation `tool_call` + `tool_call_update`
    // - Persistent Warm ACP Pool reuse on Turn 2 (proving spawn count stays 1!)
    let custom_spec = CustomAcpHarnessSpec {
        id: "acp-goose".to_owned(),
        display_name: "Goose ACP".to_owned(),
        binary: "mock-acp".to_owned(),
        args: vec!["--custom-acp".to_owned()],
        env: BTreeMap::new(),
        default_model: Some("goose-1".to_owned()),
        models: vec!["goose-1".to_owned()],
        reads_agents_md_natively: true,
        enabled: true,
        created_at: 0,
        updated_at: 0,
    };

    for (agent_id, spec) in [
        ("agy", None),
        ("kimi", None),
        ("opencode", None),
        ("dsh", None),
        ("acp-goose", Some(custom_spec)),
    ] {
        let (tmp, handle, ctx, ws_dir) = make_bridge_env(agent_id, PermissionMode::Auto, spec).await?;
        let spawn_counter = ws_dir.join("spawn_count.txt");
        let host_probe_log = ws_dir.join("host_probe.txt");

        let script = format!(
            r#"#!/bin/sh
printf '1\n' >> "{counter}"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"loadSession":true}}}}}}'
      ;;
    *'"method":"session/new"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":3,"result":{{"sessionId":"acp_sid_{aid}"}}}}'
      ;;
    *'"method":"session/prompt"'*)
      req_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      # 1. Exercise host fs/read_text_file on existing file + ENOENT (-32002)
      printf '%s\n' '{{"jsonrpc":"2.0","id":901,"method":"fs/read_text_file","params":{{"path":"hello.txt"}}}}'
      read -r fs_ok
      printf '%s\n' '{{"jsonrpc":"2.0","id":902,"method":"fs/read_text_file","params":{{"path":"missing_file.txt"}}}}'
      read -r fs_missing
      # 2. Exercise sandboxed host terminal/create + wait + output + release
      printf '%s\n' '{{"jsonrpc":"2.0","id":903,"method":"terminal/create","params":{{"command":"echo","args":["acp-term-ok"]}}}}'
      read -r term_create
      tid=$(printf '%s' "$term_create" | sed -n 's/.*"terminalId":"\([^"]*\)".*/\1/p')
      printf '{{"jsonrpc":"2.0","id":904,"method":"terminal/wait_for_exit","params":{{"terminalId":"%s"}}}}\n' "$tid"
      read -r term_wait
      printf '{{"jsonrpc":"2.0","id":905,"method":"terminal/output","params":{{"terminalId":"%s"}}}}\n' "$tid"
      read -r term_out
      printf '{{"jsonrpc":"2.0","id":906,"method":"terminal/release","params":{{"terminalId":"%s"}}}}\n' "$tid"
      read -r _term_rel
      printf '%s\n%s\n%s\n' "$fs_ok" "$fs_missing" "$term_out" > "{probe}"
      # 3. Emit plan + tool_call + tool_call_update + agent_message_chunk
      printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"update":{{"sessionUpdate":"plan","entries":[{{"content":"Read repo","status":"completed"}},{{"content":"Verify tests","status":"in_progress"}}]}}}}}}'
      printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"update":{{"sessionUpdate":"tool_call","toolCallId":"acp-call","title":"ReadFile","rawInput":{{"path":"hello.txt"}}}}}}}}'
      printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"update":{{"sessionUpdate":"tool_call_update","toolCallId":"acp-call","title":"ReadFile","status":"completed","rawOutput":"ok"}}}}}}'
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"ACP-{aid}-OK"}}}}}}}}\n'
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"usage":{{"inputTokens":15,"outputTokens":9}}}}}}\n' "$req_id"
      ;;
  esac
done
"#,
            counter = spawn_counter.display(),
            probe = host_probe_log.display(),
            aid = agent_id
        );
        let bin = write_executable(tmp.path(), &format!("mock-{agent_id}"), &script)?;

        let calls = handle.state.publisher.subscribe_durable();
        let mut act_sub = handle.state.publisher.subscribe_durable();
        let req1 = AdapterRunRequest {
            agent_id: agent_id.to_owned(),
            model: None,
            reasoning_effort: None,
            prompt: "turn 1".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: ws_dir.clone(),
            role_label: "Drift".to_owned(),
            binding_override: None,
            attention_ctx: Some(ctx.clone()),
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };
        let (tx1, _rx1) = mpsc::unbounded_channel();
        let out1 = run_bidirectional(&bin, CliDialect::GenericAcp, None, &req1, &ctx, &tx1, None).await?;
        assert_eq!(out1.full_text, format!("ACP-{agent_id}-OK"));
        assert_eq!(out1.native_session_id.as_deref(), Some(format!("acp_sid_{agent_id}").as_str()));

        let probe_text = std::fs::read_to_string(&host_probe_log)?;
        assert!(probe_text.contains("line1"), "{agent_id} fs/read_text_file failed: {probe_text}");
        assert!(probe_text.contains("-32002"), "{agent_id} ENOENT must map to -32002: {probe_text}");
        assert!(probe_text.contains("acp-term-ok"), "{agent_id} sandbox terminal failed: {probe_text}");

        assert_call_identity(calls, "acp-call");
        let mut saw_plan = false;
        while let Ok((_seq, ev)) = act_sub.try_recv() {
            if let PushEvent::RunActivity(a) = ev
                && a.kind == RunActivityKind::PlanUpdated
            {
                saw_plan = true;
            }
        }
        assert!(saw_plan, "{agent_id} must emit RunActivityKind::PlanUpdated");

        // Turn 2 with resume_session_id MUST reuse the pooled warm ACP process (spawn count stays 1)!
        let mut req2 = req1;
        req2.prompt = "turn 2".to_owned();
        req2.resume_session_id = out1.native_session_id.clone();
        let (tx2, _rx2) = mpsc::unbounded_channel();
        let out2 = run_bidirectional(&bin, CliDialect::GenericAcp, None, &req2, &ctx, &tx2, None).await?;
        assert_eq!(out2.full_text, format!("ACP-{agent_id}-OK"));

        let spawn_lines = std::fs::read_to_string(&spawn_counter)?.lines().count();
        assert_eq!(
            spawn_lines, 1,
            "{agent_id} Turn 2 should reuse warm ACP connection without cold respawn (got {spawn_lines} spawns)"
        );

        shutdown_warm_acp_pool().await;
        handle.shutdown().await;
    }

    Ok(())
}
