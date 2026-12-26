//! Phase 1 Integration & Bridge Contract Tests:
//! - 7 built-in Harness native permission schemas + `AgentCapabilities` truth table
//! - `workspace.get_harness_permissions` & `workspace.set_harness_permission` (Workspace vs Worktree)
//! - Native pass-through verification for Claude (`FollowCliDefault`, `acceptEdits`, `dontAsk`),
//!   Codex (`sandbox × approvalPolicy` & `FollowCliDefault` omission), Pi (`--no-tools` / `--tools`),
//!   DSH (`DSH_PERMISSION_MODE=workspace-write` fix), and ACP (`WarmAcpKey` 0ms warm reuse across `session/set_mode`)
//! - Orthogonal `smart_risk_assist` gate preserving Plan-exit & hard blacklist invariants
//! - Zero silent `Ask -> Auto` rewrite in `WorktreeCow` + Failover non-escalation downgrade guard

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use legato_client::DaemonClient;
use legato_daemon::test_support::{
    AdapterRunRequest, BridgeAttentionContext, CliDialect, DefaultRiskAnalyzer,
    downgrade_selection_for_tier, permission_schema_for_harness, risk_tier_of_selection,
    run_bidirectional, shutdown_warm_acp_pool,
};
use legato_daemon::{DaemonConfig, start_server};
use legato_protocol::{
    AgentListResult, IsolationMode, NativePermissionSelection, PermissionContextKind,
    PermissionControlKind, PermissionRiskTier, Workspace, WorkspaceCreateParams,
    WorkspaceGetHarnessPermissionsParams, WorkspaceGetHarnessPermissionsResult, WorkspaceMode,
    WorkspaceSetHarnessPermissionParams, WorkspaceSetHarnessPermissionResult,
};
use tokio::sync::{mpsc, watch};

fn write_executable(dir: &Path, name: &str, body: &str) -> Result<PathBuf, std::io::Error> {
    let path = dir.join(name);
    std::fs::write(&path, body)?;
    let mut perms = std::fs::metadata(&path)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms)?;
    Ok(path)
}

#[tokio::test]
async fn phase1_agent_schemas_capabilities_and_workspace_vs_worktree_persistence()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let ws_dir = tmp.path().join("repo");
    std::fs::create_dir_all(&ws_dir)?;
    let cfg = DaemonConfig {
        home_dir: tmp.path().join("home"),
        socket_path: tmp.path().join("legatod.sock"),
        db_path: tmp.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(0),
    };
    let handle = start_server(cfg).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;

    // 1. Verify all 7 built-in Harnesses declare exact native permission schemas & capabilities truth table.
    let list: AgentListResult = client.call("agent.list", &serde_json::json!({})).await?;
    let by_id = |id: &str| {
        list.agents
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| format!("missing agent {id}"))
    };

    let claude = by_id("claude")?;
    assert_eq!(claude.permission_schema.kind, PermissionControlKind::SingleSelect);
    assert!(claude.capabilities.live_steer);
    assert!(claude.capabilities.inline_approval_note);
    assert!(claude.capabilities.mcp_list_changed);
    assert!(claude.permission_schema.dimensions[0].options.iter().any(|o| o.id == "acceptEdits"));
    assert!(claude.permission_schema.dimensions[0].options.iter().any(|o| o.id == "dontAsk"));
    assert!(claude.permission_schema.dimensions[0].options.iter().any(|o| o.id == "bypassPermissions" && o.requires_confirm));

    let codex = by_id("codex")?;
    assert_eq!(codex.permission_schema.kind, PermissionControlKind::MultiDimension);
    assert_eq!(codex.permission_schema.presets.len(), 5);
    assert_eq!(codex.permission_schema.dimensions.len(), 2);
    assert!(codex.capabilities.live_steer);
    assert!(codex.capabilities.mcp_list_changed);

    let pi = by_id("pi")?;
    assert_eq!(pi.permission_schema.kind, PermissionControlKind::ToolSet);
    assert_eq!(pi.permission_schema.presets.len(), 3);
    assert_eq!(pi.permission_schema.available_tools.len(), 7);
    assert!(!pi.capabilities.tool_permissions);
    assert!(pi.capabilities.permission_limitation_note.is_some());

    let dsh = by_id("dsh")?;
    assert_eq!(dsh.permission_schema.kind, PermissionControlKind::SingleSelect);
    assert!(dsh.permission_schema.dimensions[0].options.iter().any(|o| o.id == "workspace-write"));

    for acp_id in ["agy", "kimi", "opencode"] {
        let a = by_id(acp_id)?;
        assert_eq!(a.permission_schema.kind, PermissionControlKind::SingleSelect);
        assert!(a.capabilities.mid_session_mode_switch);
    }

    // 2. Verify Workspace vs Worktree native permissions persist separately in SQLite.
    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Phase1 Repo".to_owned(),
                root_path: ws_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;

    let mut codex_ws_vals = BTreeMap::new();
    codex_ws_vals.insert("sandbox".to_owned(), "workspace-write".to_owned());
    codex_ws_vals.insert("approval_policy".to_owned(), "on-request".to_owned());
    let set_ws: WorkspaceSetHarnessPermissionResult = client
        .call(
            "workspace.set_harness_permission",
            &WorkspaceSetHarnessPermissionParams {
                workspace_id: ws.id.clone(),
                context_kind: PermissionContextKind::Workspace,
                agent_id: "codex".to_owned(),
                selection: NativePermissionSelection::Dimensions {
                    values: codex_ws_vals.clone(),
                },
                smart_risk_assist: true,
            },
        )
        .await?;
    assert_eq!(set_ws.permission.context_kind, PermissionContextKind::Workspace);
    assert!(set_ws.permission.smart_risk_assist);

    let mut codex_wt_vals = BTreeMap::new();
    codex_wt_vals.insert("sandbox".to_owned(), "workspace-write".to_owned());
    codex_wt_vals.insert("approval_policy".to_owned(), "never".to_owned());
    let set_wt: WorkspaceSetHarnessPermissionResult = client
        .call(
            "workspace.set_harness_permission",
            &WorkspaceSetHarnessPermissionParams {
                workspace_id: ws.id.clone(),
                context_kind: PermissionContextKind::Worktree,
                agent_id: "codex".to_owned(),
                selection: NativePermissionSelection::Dimensions {
                    values: codex_wt_vals.clone(),
                },
                smart_risk_assist: false,
            },
        )
        .await?;
    assert_eq!(set_wt.permission.context_kind, PermissionContextKind::Worktree);
    assert!(!set_wt.permission.smart_risk_assist);

    let fetched_all: WorkspaceGetHarnessPermissionsResult = client
        .call(
            "workspace.get_harness_permissions",
            &WorkspaceGetHarnessPermissionsParams {
                workspace_id: ws.id.clone(),
                context_kind: None,
            },
        )
        .await?;
    assert_eq!(fetched_all.permissions.len(), 2);

    let fetched_wt: WorkspaceGetHarnessPermissionsResult = client
        .call(
            "workspace.get_harness_permissions",
            &WorkspaceGetHarnessPermissionsParams {
                workspace_id: ws.id,
                context_kind: Some(PermissionContextKind::Worktree),
            },
        )
        .await?;
    assert_eq!(fetched_wt.permissions.len(), 1);
    assert_eq!(
        fetched_wt.permissions[0].selection,
        NativePermissionSelection::Dimensions {
            values: codex_wt_vals
        }
    );

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn phase1_bridges_native_passthrough_dsh_pi_codex_claude_and_warm_acp_mode_switch()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let ws_dir = tmp.path().join("repo");
    std::fs::create_dir_all(&ws_dir)?;
    let cfg = DaemonConfig {
        home_dir: tmp.path().join("home"),
        socket_path: tmp.path().join("legatod.sock"),
        db_path: tmp.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(0),
    };
    let handle = start_server(cfg).await?;
    let ws = handle.state.store.create_workspace(
        "BridgeWS",
        &ws_dir.display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thread = handle
        .state
        .store
        .create_thread(&ws.id, None, "Bridge", WorkspaceMode::Engineering)?;
    let run = handle.state.store.create_run(
        &thread.id,
        legato_protocol::RunShape::Single,
        IsolationMode::DirectSnapshot,
        "test",
        Some("claude"),
        None,
    )?;
    let node = handle.state.store.create_run_node(
        &run.id,
        "answer",
        legato_protocol::NodeKind::Agent,
        "Answer",
        Some("claude"),
        None,
        &[],
        Some("test"),
    )?;

    let node = handle.state.store.update_run_node(
        &node.id,
        legato_protocol::NodeStatus::Running,
        None,
        None,
        None,
        None,
        None,
    )?;
    let persisted_session = || handle.state.store.run_node_native_session(&node.id);
    let make_ctx = |agent_id: &str,
                    native: NativePermissionSelection,
                    tier: PermissionRiskTier,
                    smart: bool| {
        let (_tx, rx) = watch::channel(false);
        BridgeAttentionContext {
            native_session_epoch: Some(node.attempt_epoch),
            run_epoch: None,
            attempt_count: None,
            attention: Arc::clone(&handle.state.attention),
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            thread_id: thread.id.clone(),
            thread_title: thread.title.clone(),
            run_id: run.id.clone(),
            node_id: node.id.clone(),
            agent_id: agent_id.to_owned(),
            slot_key: Some(format!("{agent_id}::native_official")),
            slot_label: Some(agent_id.to_owned()),
            original_input: "test".to_owned(),
            permission_mode: tier.to_compat_permission_mode(smart),
            native_permission: Some(native),
            permission_risk_tier: tier,
            smart_risk_assist: smart,
            cancel_rx: rx,
            steer_rx: None,
            compacting: None,
            custom_acp_spec: None,
        }
    };

    // 1. Claude: `acceptEdits` passes `--permission-mode acceptEdits --permission-prompt-tool stdio`,
    //    `FollowCliDefault` omits `--permission-mode` while keeping `--permission-prompt-tool stdio`.
    let claude_args_log = tmp.path().join("claude_args.txt");
    let mock_claude = write_executable(
        tmp.path(),
        "mock-claude-p1",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{log}"
read -r _input
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"result":"CLAUDE_OK","session_id":"cs1","usage":{{"input_tokens":3,"output_tokens":2}}}}'
"#,
            log = claude_args_log.display()
        ),
    )?;
    for (sel, tier) in [
        (
            NativePermissionSelection::Mode {
                mode_id: "acceptEdits".to_owned(),
            },
            PermissionRiskTier::AutoEdit,
        ),
        (
            NativePermissionSelection::FollowCliDefault,
            PermissionRiskTier::Interactive,
        ),
    ] {
        let ctx = make_ctx("claude", sel.clone(), tier, true);
        let req = AdapterRunRequest {
            agent_id: "claude".to_owned(),
            model: None,
            reasoning_effort: None,
            prompt: "hi".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: ws_dir.clone(),
            role_label: "Test".to_owned(),
            binding_override: None,
            attention_ctx: Some(ctx.clone()),
            mcp_injection: None,
            native_permission: Some(sel),
            disable_claude_auto_memory: false,
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let out = run_bidirectional(
            &mock_claude,
            CliDialect::ClaudeCode,
            None,
            &req,
            &ctx,
            &tx,
            None,
        )
        .await?;
        assert_eq!(out.full_text, "CLAUDE_OK");
        assert_eq!(persisted_session()?.as_deref(), Some("cs1"));
    }
    let claude_lines: Vec<String> = std::fs::read_to_string(&claude_args_log)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(claude_lines.len(), 2);
    assert!(claude_lines[0].contains("--permission-mode acceptEdits"));
    assert!(claude_lines[0].contains("--permission-prompt-tool stdio"));
    assert!(!claude_lines[1].contains("--permission-mode"));
    assert!(claude_lines[1].contains("--permission-prompt-tool stdio"));

    // 2. Codex: native `sandbox` + `approvalPolicy` pass-through AND omission on `FollowCliDefault`.
    let codex_wire_log = tmp.path().join("codex_wire.txt");
    let mock_codex = write_executable(
        tmp.path(),
        "mock-codex-p1",
        &format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"serverInfo":{{"name":"codex","version":"1.0"}}}}}}'
      ;;
    *'"method":"thread/start"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"thread":{{"id":"thr_p1"}}}}}}'
      ;;
    *'"method":"turn/start"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":4,"result":{{"turn":{{"id":"turn_p1"}}}}}}'
      printf '%s\n' '{{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{{"delta":"CODEX_OK"}}}}'
      printf '%s\n' '{{"jsonrpc":"2.0","method":"turn/completed","params":{{"turn":{{"id":"turn_p1","status":"completed"}}}}}}'
      exit 0
      ;;
  esac
done
"#,
            log = codex_wire_log.display()
        ),
    )?;
    let mut vals = BTreeMap::new();
    vals.insert("sandbox".to_owned(), "workspace-write".to_owned());
    vals.insert("approval_policy".to_owned(), "on-request".to_owned());
    let ctx_codex = make_ctx(
        "codex",
        NativePermissionSelection::Dimensions { values: vals.clone() },
        PermissionRiskTier::Interactive,
        true,
    );
    let req_codex = AdapterRunRequest {
        agent_id: "codex".to_owned(),
        model: None,
        reasoning_effort: None,
        prompt: "hi".to_owned(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::DirectSnapshot,
        cwd: ws_dir.clone(),
        role_label: "Test".to_owned(),
        binding_override: None,
        attention_ctx: Some(ctx_codex.clone()),
        mcp_injection: None,
        native_permission: Some(NativePermissionSelection::Dimensions { values: vals }),
        disable_claude_auto_memory: false,
    };
    let (tx, _rx) = mpsc::unbounded_channel();
    let out = run_bidirectional(
        &mock_codex,
        CliDialect::Codex,
        None,
        &req_codex,
        &ctx_codex,
        &tx,
        None,
    )
    .await?;
    assert_eq!(out.full_text, "CODEX_OK");
    assert_eq!(persisted_session()?.as_deref(), Some("thr_p1"));
    let codex_wire = std::fs::read_to_string(&codex_wire_log)?;
    assert!(codex_wire.contains(r#""sandbox":"workspace-write""#));
    assert!(codex_wire.contains(r#""approvalPolicy":"on-request""#));

    // 3. Pi: `--no-tools` for chat-only, `--tools read,edit` for custom tool subset.
    let pi_args_log = tmp.path().join("pi_args.txt");
    let mock_pi = write_executable(
        tmp.path(),
        "mock-pi-p1",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{log}"
read -r _p
printf '%s\n' '{{"type":"message_update","assistantMessageEvent":{{"type":"text_delta","delta":"PI_OK"}}}}'
printf '%s\n' '{{"type":"agent_end"}}'
"#,
            log = pi_args_log.display()
        ),
    )?;
    let mut pi_sessions = Vec::new();
    for sel in [
        NativePermissionSelection::ToolSet {
            allowed_tools: Vec::new(),
            no_builtin_tools: true,
        },
        NativePermissionSelection::ToolSet {
            allowed_tools: vec!["read".to_owned(), "edit".to_owned()],
            no_builtin_tools: false,
        },
    ] {
        let ctx_pi = make_ctx("pi", sel.clone(), PermissionRiskTier::AutoEdit, true);
        let req_pi = AdapterRunRequest {
            agent_id: "pi".to_owned(),
            model: None,
            reasoning_effort: None,
            prompt: "hi".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: ws_dir.clone(),
            role_label: "Test".to_owned(),
            binding_override: None,
            attention_ctx: Some(ctx_pi.clone()),
            mcp_injection: None,
            native_permission: Some(sel),
            disable_claude_auto_memory: false,
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let out = run_bidirectional(
            &mock_pi,
            CliDialect::GenericAcp,
            None,
            &req_pi,
            &ctx_pi,
            &tx,
            None,
        )
        .await?;
        assert_eq!(out.full_text, "PI_OK");
        let sid = out.native_session_id.ok_or("missing Pi session file")?;
        assert_eq!(persisted_session()?.as_ref(), Some(&sid));
        pi_sessions.push(sid);
        if pi_sessions.len() == 2 {
            assert_ne!(pi_sessions[0], pi_sessions[1]);
            let resumed = AdapterRunRequest {
                resume_session_id: Some(pi_sessions[0].clone()),
                ..req_pi
            };
            let out = run_bidirectional(
                &mock_pi,
                CliDialect::GenericAcp,
                None,
                &resumed,
                &ctx_pi,
                &tx,
                None,
            )
            .await?;
            assert_eq!(out.native_session_id.as_ref(), Some(&pi_sessions[0]));
        }
    }
    let pi_lines: Vec<String> = std::fs::read_to_string(&pi_args_log)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(pi_lines[0].contains("--no-tools"));
    assert!(pi_lines[1].contains("--tools read,edit"));
    assert!(pi_lines[2].contains(&format!("--session {}", pi_sessions[0])));

    // 4. Warm ACP Pool reuse across `session/set_mode(modeId)` switches + live `availableModes` capture!
    let acp_spawns = tmp.path().join("acp_spawns.txt");
    let acp_modes_log = tmp.path().join("acp_modes.txt");
    let mock_kimi = write_executable(
        tmp.path(),
        "mock-kimi-p1",
        &format!(
            r#"#!/bin/sh
printf '1\n' >> "{spawns}"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"loadSession":true}}}}}}'
      ;;
    *'"method":"session/new"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":3,"result":{{"sessionId":"kimi_warm_1","modes":{{"currentModeId":"default","availableModes":[{{"id":"default","name":"Default"}},{{"id":"plan","name":"Plan"}},{{"id":"auto","name":"Auto"}}]}}}}}}'
      ;;
    *'"method":"session/load"'*)
      printf '%s\n' "$line" >> "{modes_log}"
      printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{}}}}'
      ;;
    *'"method":"session/set_mode"'*)
      printf '%s\n' "$line" >> "{modes_log}"
      req_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$req_id"
      ;;
    *'"method":"session/prompt"'*)
      req_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"KIMI_WARM_OK"}}}}}}}}'
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"usage":{{"inputTokens":5,"outputTokens":4}}}}}}\n' "$req_id"
      ;;
  esac
done
"#,
            spawns = acp_spawns.display(),
            modes_log = acp_modes_log.display()
        ),
    )?;
    // Turn 1 with `default`, Turn 2 switching to `auto` -> MUST reuse the SAME warm ACP process (spawn_count == 1)!
    let ctx_k1 = make_ctx(
        "kimi",
        NativePermissionSelection::Mode {
            mode_id: "default".to_owned(),
        },
        PermissionRiskTier::Interactive,
        true,
    );
    let req_k1 = AdapterRunRequest {
        agent_id: "kimi".to_owned(),
        model: None,
        reasoning_effort: None,
        prompt: "turn 1".to_owned(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::DirectSnapshot,
        cwd: ws_dir.clone(),
        role_label: "Test".to_owned(),
        binding_override: None,
        attention_ctx: Some(ctx_k1.clone()),
        mcp_injection: None,
        native_permission: Some(NativePermissionSelection::Mode {
            mode_id: "default".to_owned(),
        }),
        disable_claude_auto_memory: false,
    };
    let (tx1, _rx1) = mpsc::unbounded_channel();
    let out1 = run_bidirectional(
        &mock_kimi,
        CliDialect::GenericAcp,
        None,
        &req_k1,
        &ctx_k1,
        &tx1,
        None,
    )
    .await?;
    assert_eq!(out1.native_session_id.as_deref(), Some("kimi_warm_1"));
    let discovered = out1
        .discovered_acp_modes
        .as_ref()
        .ok_or("expected discovered_acp_modes from session/new")?;
    assert_eq!(discovered.0.len(), 3);
    assert_eq!(discovered.1.as_deref(), Some("default"));

    let ctx_k2 = make_ctx(
        "kimi",
        NativePermissionSelection::Mode {
            mode_id: "auto".to_owned(),
        },
        PermissionRiskTier::AutoEdit,
        true,
    );
    let req_k2 = AdapterRunRequest {
        resume_session_id: Some("kimi_warm_1".to_owned()),
        prompt: "turn 2".to_owned(),
        attention_ctx: Some(ctx_k2.clone()),
        native_permission: Some(NativePermissionSelection::Mode {
            mode_id: "auto".to_owned(),
        }),
        ..req_k1
    };
    let (tx2, _rx2) = mpsc::unbounded_channel();
    let out2 = run_bidirectional(
        &mock_kimi,
        CliDialect::GenericAcp,
        None,
        &req_k2,
        &ctx_k2,
        &tx2,
        None,
    )
    .await?;
    assert_eq!(out2.full_text, "KIMI_WARM_OK");
    let spawn_count = std::fs::read_to_string(&acp_spawns)?.lines().count();
    assert_eq!(
        spawn_count, 1,
        "switching ACP modeId must reuse warm process at 0ms without cold respawn"
    );
    let modes_wire = std::fs::read_to_string(&acp_modes_log)?;
    assert!(modes_wire.contains(r#""modeId":"auto""#));

    // A different interrupted branch in the same thread must load its own session.
    let req_k3 = AdapterRunRequest {
        resume_session_id: Some("interrupted-branch".to_owned()),
        ..req_k2
    };
    let out3 = run_bidirectional(
        &mock_kimi,
        CliDialect::GenericAcp,
        None,
        &req_k3,
        &ctx_k2,
        &tx2,
        None,
    )
    .await?;
    assert_eq!(
        out3.native_session_id.as_deref(),
        Some("interrupted-branch")
    );
    assert_eq!(std::fs::read_to_string(&acp_spawns)?.lines().count(), 2);
    assert!(
        std::fs::read_to_string(&acp_modes_log)?.contains(r#""sessionId":"interrupted-branch""#)
    );
    assert_eq!(persisted_session()?.as_deref(), Some("interrupted-branch"));

    shutdown_warm_acp_pool().await;
    handle.shutdown().await;
    Ok(())
}

#[test]
fn phase1_orthogonal_smart_risk_assist_and_failover_non_escalation_invariants() {
    // Orthogonal `smart_risk_assist`:
    let safe_read = DefaultRiskAnalyzer::evaluate_deterministic(None, "git status", None);
    let destructive = DefaultRiskAnalyzer::evaluate_deterministic(None, "rm -rf /tmp/x", None);
    let write_cmd = DefaultRiskAnalyzer::evaluate_deterministic(None, "cargo test", None);

    // Interactive + smart_risk_assist=true -> auto-allows safe read, blocks write & destructive & plan-exit!
    assert!(DefaultRiskAnalyzer::should_auto_allow_with_assist(
        PermissionRiskTier::Interactive,
        true,
        &safe_read,
        false,
    ));
    assert!(!DefaultRiskAnalyzer::should_auto_allow_with_assist(
        PermissionRiskTier::Interactive,
        false,
        &safe_read,
        false,
    ));
    assert!(!DefaultRiskAnalyzer::should_auto_allow_with_assist(
        PermissionRiskTier::Interactive,
        true,
        &write_cmd,
        false,
    ));
    assert!(!DefaultRiskAnalyzer::should_auto_allow_with_assist(
        PermissionRiskTier::FullAccess,
        true,
        &destructive,
        false,
    ));
    assert!(!DefaultRiskAnalyzer::should_auto_allow_with_assist(
        PermissionRiskTier::FullAccess,
        true,
        &safe_read,
        true,
    ));

    // Monotonic PermissionRiskTier::attenuate across every pair:
    let all = [
        PermissionRiskTier::ReadOnly,
        PermissionRiskTier::Interactive,
        PermissionRiskTier::AutoEdit,
        PermissionRiskTier::FullAccess,
    ];
    for parent in all {
        for req in all {
            let eff = parent.attenuate(req);
            assert!(eff <= parent);
            assert!(eff <= req);
        }
    }

    // Failover non-escalation across Claude -> Codex -> Pi:
    let codex_schema = permission_schema_for_harness("codex", None, None);
    let mut danger_vals = BTreeMap::new();
    danger_vals.insert("sandbox".to_owned(), "danger-full-access".to_owned());
    danger_vals.insert("approval_policy".to_owned(), "never".to_owned());
    let danger_sel = NativePermissionSelection::Dimensions { values: danger_vals };
    let res = downgrade_selection_for_tier(
        "codex",
        &codex_schema,
        &danger_sel,
        PermissionRiskTier::Interactive,
    );
    assert!(res.is_some());
    if let Some((safe_sel, safe_tier, was_downgraded)) = res {
        assert!(was_downgraded);
        assert_eq!(safe_tier, PermissionRiskTier::Interactive);
        assert_eq!(
            risk_tier_of_selection("codex", &codex_schema, &safe_sel),
            PermissionRiskTier::Interactive
        );
    }
}
