use std::time::Duration;

use legato_client::DaemonClient;
use legato_daemon::{DaemonConfig, start_server};
use legato_protocol::{
    AgentSelection, ErrorCode, HandoffMode, IsolationMode, PushEvent, RunShape, RunStartParams,
    RunStartResult, RunStatus, Thread, ThreadCreateParams, Workspace, WorkspaceCreateParams,
    WorkspaceMode,
};
use tempfile::tempdir;

use super::common::{test_config, wait_run_succeeded};

#[tokio::test]
async fn gateway_provider_vault_scoped_binding_and_embedded_mini_pty_work_end_to_end()
-> Result<(), Box<dyn std::error::Error>> {
    use legato_protocol::{
        AgentAvailability, AgentBinding, AgentBindingSetParams, AgentInfo, GatewayStatus,
        GatewayWireProtocol, ProviderConfigView, ProviderDeleteParams, ProviderDeleteResult,
        ProviderListResult, ProviderPresetsResult, ProviderTestParams, ProviderTestResult,
        ProviderUpsertParams, RoutingGroupInfo, RoutingMemberInfo, RoutingStrategy,
        RoutingUpsertParams, SetupPtyStartParams, SetupPtyStartResult,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // 1. Spawn a tiny mock upstream server responding to GET /v1/models
    let mock_listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let mock_port = mock_listener.local_addr()?.port();
    let mock_task = tokio::spawn(async move {
        while let Ok((mut sock, _)) = mock_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let body =
                    r#"{"object":"list","data":[{"id":"claude-relay-pro"},{"id":"deepseek-r1"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    // 2. Verify independent Legato gateway is running on ephemeral port (never Magpie's 3425)
    let gw_status: GatewayStatus = client
        .call("gateway.status", &serde_json::json!({}))
        .await?;
    assert!(gw_status.running);
    assert_ne!(gw_status.port, 0);
    assert_ne!(gw_status.port, 3425);

    // 3. Verify built-in presets include OpenRouter & DeepSeek
    let presets: ProviderPresetsResult = client
        .call("provider.presets", &serde_json::json!({}))
        .await?;
    assert!(presets.presets.iter().any(|p| p.id == "openrouter"));
    assert!(presets.presets.iter().any(|p| p.id == "deepseek"));

    // 4. Test connectivity & live model discovery against mock upstream
    let tested: ProviderTestResult = client
        .call(
            "provider.test",
            &ProviderTestParams {
                id: None,
                protocol: GatewayWireProtocol::OpenAiChat,
                base_url: format!("http://127.0.0.1:{mock_port}/v1"),
                api_key: Some("sk-relay-secret-9999".to_owned()),
                extra_headers: std::collections::BTreeMap::new(),
            },
        )
        .await?;
    assert!(tested.ok, "provider.test failed: {:?}", tested.error);
    assert_eq!(tested.models, vec!["claude-relay-pro", "deepseek-r1"]);

    // 5. Upsert provider into encrypted vault & confirm secret is masked in provider.list
    let saved: ProviderConfigView = client
        .call(
            "provider.upsert",
            &ProviderUpsertParams {
                id: Some("my-relay".to_owned()),
                name: "My Relay".to_owned(),
                preset_id: Some("openai-compat".to_owned()),
                protocol: GatewayWireProtocol::OpenAiChat,
                base_url: format!("http://127.0.0.1:{mock_port}/v1"),
                api_key: Some("sk-relay-secret-9999".to_owned()),
                enabled: Some(true),
                models: tested.models.clone(),
                default_model: Some("claude-relay-pro".to_owned()),
                extra_headers: std::collections::BTreeMap::new(),
            },
        )
        .await?;
    assert!(saved.has_api_key);
    assert_eq!(saved.api_key_masked.as_deref(), Some("sk-r••••9999"));

    let listed: ProviderListResult = client.call("provider.list", &serde_json::json!({})).await?;
    assert_eq!(listed.providers.len(), 1);
    assert!(!serde_json::to_string(&listed)?.contains("sk-relay-secret-9999"));

    // 6. Create a routing group & bind Claude Code with zero-pollution scoped isolation
    let grp: RoutingGroupInfo = client
        .call(
            "routing.upsert",
            &RoutingUpsertParams {
                id: Some("ha-pool".to_owned()),
                name: "HA Pool".to_owned(),
                strategy: RoutingStrategy::PriorityOrder,
                members: vec![RoutingMemberInfo {
                    provider_id: "my-relay".to_owned(),
                    model: Some("claude-relay-pro".to_owned()),
                }],
            },
        )
        .await?;
    assert_eq!(grp.id, "ha-pool");

    let bound_agent: AgentInfo = client
        .call(
            "agent.binding_set",
            &AgentBindingSetParams {
                agent_id: "claude".to_owned(),
                binding: AgentBinding::LegatoGateway {
                    target_id: "my-relay".to_owned(),
                    default_model: Some("claude-relay-pro".to_owned()),
                },
            },
        )
        .await?;
    assert_eq!(bound_agent.availability, AgentAvailability::Ready);
    assert_eq!(
        bound_agent.models,
        vec!["claude-relay-pro".to_owned(), "deepseek-r1".to_owned()]
    );
    assert_eq!(
        bound_agent.default_model.as_deref(),
        Some("claude-relay-pro")
    );
    assert!(
        bound_agent
            .auth_source
            .as_deref()
            .is_some_and(|s| s.contains("legato_gateway"))
    );

    // Switching back to NativeOfficial restores original catalog cleanly
    let native_agent: AgentInfo = client
        .call(
            "agent.binding_set",
            &AgentBindingSetParams {
                agent_id: "claude".to_owned(),
                binding: AgentBinding::NativeOfficial,
            },
        )
        .await?;
    assert_eq!(
        native_agent.active_binding,
        Some(AgentBinding::NativeOfficial)
    );
    assert!(native_agent.models.iter().any(|m| m == "claude-sonnet-4-6"));

    // 7. Embedded zero-unsafe Mini-PTY streams real terminal output & exit code
    let pty: SetupPtyStartResult = client
        .call(
            "setup_pty.start",
            &SetupPtyStartParams {
                agent_id: "claude".to_owned(),
                command: Some("printf 'LEGATO_PTY_OK\\n'".to_owned()),
                cwd: None,
                cols: Some(80),
                rows: Some(20),
            },
        )
        .await?;
    let mut pty_text = String::new();
    let mut pty_exited = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !pty_exited && tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_seq, PushEvent::SetupPtyOutput(ev)))) =
            tokio::time::timeout(Duration::from_secs(2), events.recv()).await
            && ev.session_id == pty.session_id
        {
            pty_text.push_str(&ev.chunk);
            if ev.exited {
                assert_eq!(ev.exit_code, Some(0));
                pty_exited = true;
            }
        }
    }
    assert!(pty_exited, "mini-PTY did not emit exit event");
    assert!(
        pty_text.contains("LEGATO_PTY_OK"),
        "unexpected mini-PTY output: {pty_text:?}"
    );

    let del: ProviderDeleteResult = client
        .call(
            "provider.delete",
            &ProviderDeleteParams {
                id: "my-relay".to_owned(),
            },
        )
        .await?;
    assert!(del.deleted);

    handle.shutdown().await;
    mock_task.abort();
    Ok(())
}

#[derive(Debug)]
struct ScriptedFailAdapter {
    info: legato_protocol::AgentInfo,
    write_before_fail: std::sync::atomic::AtomicBool,
    error_detail: String,
}

impl legato_daemon::test_support::AgentAdapter for ScriptedFailAdapter {
    fn id(&self) -> &str {
        &self.info.id
    }

    fn info(&self) -> legato_protocol::AgentInfo {
        self.info.clone()
    }

    fn run_streaming(
        &self,
        req: legato_daemon::test_support::AdapterRunRequest,
        _chunks: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> legato_daemon::test_support::BoxFuture<
        '_,
        Result<legato_daemon::test_support::AdapterRunOutput, legato_protocol::RpcError>,
    > {
        let write_file = self
            .write_before_fail
            .load(std::sync::atomic::Ordering::SeqCst);
        let detail = self.error_detail.clone();
        Box::pin(async move {
            if write_file {
                let _ = std::fs::write(req.cwd.join("partial_work.txt"), "halfway edit\n");
            }
            Err(legato_protocol::RpcError::new(
                ErrorCode::AgentExecutionFailed,
                detail,
            ))
        })
    }
}

#[tokio::test]
async fn unified_auto_routing_and_smart_tiered_cross_subscription_failover()
-> Result<(), Box<dyn std::error::Error>> {
    use legato_protocol::{
        AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, AutoRouteDecision,
        AutoRouteRule, AutoRoutingConfig, AutoRoutingGetResult, AutoRoutingPreviewParams,
        AutoRoutingResetCooldownParams, AutoRoutingSetParams, ExecutionFailureKind, ExecutionSlot,
        FailoverPolicyMode, RunHandoffContinueParams,
    };

    let tmp = tempdir()?;
    let ws_dir = tmp.path().join("repo");
    std::fs::create_dir_all(&ws_dir)?;
    std::fs::write(ws_dir.join("README.md"), "# Test\n")?;

    let cfg = DaemonConfig {
        home_dir: tmp.path().join("home"),
        socket_path: tmp.path().join("legatod.sock"),
        db_path: tmp.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::ZERO,
    };
    let handle = start_server(cfg).await?;
    let mut events = handle.state.events_tx.subscribe();

    // Replace `claude` with a scripted adapter that triggers 5-hour quota exhaustion.
    let write_before_fail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let scripted = std::sync::Arc::new(ScriptedFailAdapter {
        info: AgentInfo {
            id: "claude".to_owned(),
            display_name: "Claude Code".to_owned(),
            binary_name: "claude".to_owned(),
            availability: AgentAvailability::Ready,
            version: Some("1.0".to_owned()),
            auth_source: Some("official_oauth".to_owned()),
            default_model: Some("claude-sonnet-4-6".to_owned()),
            models: vec!["claude-sonnet-4-6".to_owned()],
            model_catalog: Vec::new(),
            reasoning_efforts: vec!["medium".to_owned()],
            auth_methods: Vec::new(),
            active_binding: Some(AgentBinding::NativeOfficial),
            capabilities: AgentCapabilities {
                streaming: true,
                native_session_resume: true,
                tool_permissions: true,
                structured_diff: true,
                vision: true,
                cost_reporting: true,
                ..Default::default()
            },
            permission_schema: Default::default(),
            install_hint: None,
            login_hint: None,
            diagnostics: None,
        },
        write_before_fail: std::sync::atomic::AtomicBool::new(false),
        error_detail: "Claude 5-hour usage limit reached".to_owned(),
    });
    let scripted_ptr = std::sync::Arc::clone(&scripted);
    let _ = write_before_fail;
    handle.state.agents.register_custom(scripted);

    let client = DaemonClient::connect(&handle.socket_path).await?;
    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "FailoverRepo".to_owned(),
                root_path: ws_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws.id,
                project_id: None,
                title: "Failover Test".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let claude_slot = ExecutionSlot {
        id: "slot_claude".to_owned(),
        label: Some("Claude Code · 官方登录".to_owned()),
        agent_id: "claude".to_owned(),
        binding: AgentBinding::NativeOfficial,
        model: Some("claude-sonnet-4-6".to_owned()),
        enabled: true,
        native_permission: None,
        smart_risk_assist: None,
    };
    let codex_slot = ExecutionSlot {
        id: "slot_codex".to_owned(),
        label: Some("Codex CLI · 官方登录".to_owned()),
        agent_id: "codex".to_owned(),
        binding: AgentBinding::NativeOfficial,
        model: Some("gpt-5.3-codex".to_owned()),
        enabled: true,
        native_permission: None,
        smart_risk_assist: None,
    };

    // 1. Configure unified Auto-Routing rules + SmartTiered failover chain
    let saved: AutoRoutingGetResult = client
        .call(
            "auto_routing.set",
            &AutoRoutingSetParams {
                config: AutoRoutingConfig {
                    default_slot: Some(claude_slot.clone()),
                    rules: vec![AutoRouteRule {
                        id: "rule_review".to_owned(),
                        name: "架构评审".to_owned(),
                        keywords: vec!["review".to_owned(), "架构".to_owned()],
                        access_filter: None,
                        target: claude_slot.clone(),
                        enabled: true,
                    }],
                    failover_chain: vec![claude_slot.clone(), codex_slot.clone()],
                    failover_policy: FailoverPolicyMode::SmartTiered,
                },
            },
        )
        .await?;
    assert_eq!(
        saved.config.failover_policy,
        FailoverPolicyMode::SmartTiered
    );

    let preview: AutoRouteDecision = client
        .call(
            "auto_routing.preview",
            &AutoRoutingPreviewParams {
                prompt: "请帮我做一次架构评审".to_owned(),
                isolation_mode: Some(IsolationMode::ReadOnly),
            },
        )
        .await?;
    assert_eq!(preview.slot.agent_id, "claude");
    assert_eq!(preview.matched_rule_name.as_deref(), Some("架构评审"));

    // 2. Pre-mutation quota exhaustion -> AUTOMATIC seamless failover to Codex!
    let started: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "请做一次架构 review".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "auto".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;

    let mut saw_auto_handoff = false;
    let mut run_succeeded = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !run_succeeded && tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_seq, ev))) =
            tokio::time::timeout(Duration::from_secs(2), events.recv()).await
        {
            match ev {
                PushEvent::HandoffPrepared(r)
                    if r.run_id == started.run.id
                        && r.to_agent_id == "codex"
                        && r.summary_preview.contains("自动接力") =>
                {
                    saw_auto_handoff = true;
                }
                PushEvent::RunUpdated(r)
                    if r.id == started.run.id && r.status == RunStatus::Succeeded =>
                {
                    run_succeeded = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        saw_auto_handoff,
        "expected automatic failover handoff receipt"
    );
    assert!(run_succeeded, "expected run to succeed seamlessly on Codex");

    // Claude slot is now cooling down -> next preview automatically skips to Codex!
    let after_cool: AutoRouteDecision = client
        .call(
            "auto_routing.preview",
            &AutoRoutingPreviewParams {
                prompt: "再做一次架构评审".to_owned(),
                isolation_mode: Some(IsolationMode::DirectSnapshot),
            },
        )
        .await?;
    assert_eq!(after_cool.slot.agent_id, "codex");
    assert!(!after_cool.skipped_cooling_slots.is_empty());

    // Reset cooldown -> Claude returns to ready
    let reset: AutoRoutingGetResult = client
        .call(
            "auto_routing.reset_cooldown",
            &AutoRoutingResetCooldownParams { slot_key: None },
        )
        .await?;
    assert!(reset.cooldowns.is_empty());

    // 3. Mid-write quota exhaustion (after creating `partial_work.txt`) ->
    // SmartTiered pauses cleanly WITHOUT mixing edits and emits `FailoverOffered`!
    scripted_ptr
        .write_before_fail
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let mid_run: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "请修改代码文件".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;

    let mut received_offer = None;
    let mut mid_failed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while (!mid_failed || received_offer.is_none()) && tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_seq, ev))) =
            tokio::time::timeout(Duration::from_secs(2), events.recv()).await
        {
            match ev {
                PushEvent::FailoverOffered(offer) if offer.run_id == mid_run.run.id => {
                    received_offer = Some(offer);
                }
                PushEvent::RunUpdated(r)
                    if r.id == mid_run.run.id && r.status == RunStatus::Failed =>
                {
                    mid_failed = true;
                }
                _ => {}
            }
        }
    }
    let offer = received_offer.ok_or("expected mid-write FailoverOffered event")?;
    assert_eq!(offer.changed_files_count, 1);
    assert_eq!(offer.failure_kind, ExecutionFailureKind::QuotaExhausted);
    assert_eq!(offer.suggested_slot.agent_id, "codex");

    // 4. 1-click `run.handoff_continue` seamlessly completes the task on Codex!
    let continued: RunStartResult = client
        .call(
            "run.handoff_continue",
            &RunHandoffContinueParams {
                run_id: mid_run.run.id,
                target_slot: offer.suggested_slot,
            },
        )
        .await?;
    let mut cont_done = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !cont_done && tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_seq, PushEvent::RunUpdated(r)))) =
            tokio::time::timeout(Duration::from_secs(2), events.recv()).await
            && r.id == continued.run.id
            && r.status == RunStatus::Succeeded
        {
            cont_done = true;
        }
    }
    assert!(
        cont_done,
        "expected handoff_continue run to succeed on Codex"
    );

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn cross_source_switch_isolates_native_session_for_same_agent()
-> Result<(), Box<dyn std::error::Error>> {
    use legato_protocol::AgentBinding;
    let tmp = tempdir()?;
    let ws_dir = tmp.path().join("repo");
    std::fs::create_dir_all(&ws_dir)?;

    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "CrossSourceRepo".to_owned(),
                root_path: ws_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::ReadOnly,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws.id,
                project_id: None,
                title: "Cross-Source Isolation".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // Turn 1: Claude Official -> Fresh (persists native session tagged with `claude::native_official`)
    let r1: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Turn 1 on official subscription".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("claude-sonnet-4-6".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: Some(AgentBinding::NativeOfficial),
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::ReadOnly,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let ev1 = wait_run_succeeded(&mut events, &r1.run.id).await;
    assert!(ev1.iter().any(|e| matches!(
        e,
        PushEvent::HandoffPrepared(h) if h.mode == HandoffMode::Fresh
    )));

    // Turn 2: Claude Official again -> HotResume allowed (same agent + same source)
    let r2: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Turn 2 still official".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("claude-sonnet-4-6".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: Some(AgentBinding::NativeOfficial),
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::ReadOnly,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let ev2 = wait_run_succeeded(&mut events, &r2.run.id).await;
    assert!(ev2.iter().any(|e| matches!(
        e,
        PushEvent::HandoffPrepared(h) if h.mode == HandoffMode::HotResume
    )));

    // Turn 3: Same agent (`claude`), DIFFERENT compute source (`prov_kimi`) ->
    // MUST NOT HotResume; must start a fresh native session with Context Spine handoff packet!
    let r3: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Turn 3 switched to Kimi Coding Plan".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("kimi-for-coding".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: Some(AgentBinding::LegatoGateway {
                        target_id: "prov_kimi".to_owned(),
                        default_model: Some("kimi-for-coding".to_owned()),
                    }),
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::ReadOnly,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let ev3 = wait_run_succeeded(&mut events, &r3.run.id).await;
    assert!(ev3.iter().any(|e| matches!(
        e,
        PushEvent::HandoffPrepared(h)
            if h.mode == HandoffMode::CrossAgentPacket
                && h.to_agent_id == "claude"
                && h.summary_preview.contains("Switched compute source")
    )));

    // Turn 4: Same agent (`claude`), SAME gateway source (`prov_kimi`) -> HotResume allowed again!
    let r4: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Turn 4 stays on Kimi Coding Plan".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("kimi-for-coding".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: Some(AgentBinding::LegatoGateway {
                        target_id: "prov_kimi".to_owned(),
                        default_model: Some("kimi-for-coding".to_owned()),
                    }),
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::ReadOnly,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let ev4 = wait_run_succeeded(&mut events, &r4.run.id).await;
    assert!(ev4.iter().any(|e| matches!(
        e,
        PushEvent::HandoffPrepared(h) if h.mode == HandoffMode::HotResume
    )));

    // Turn 5: Same agent (`claude`), switched to another gateway provider (`prov_glm`) -> fresh session!
    let r5: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id,
                prompt: "Turn 5 switched to GLM Coding Plan".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("glm-5.4".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: Some(AgentBinding::LegatoGateway {
                        target_id: "prov_glm".to_owned(),
                        default_model: Some("glm-5.4".to_owned()),
                    }),
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::ReadOnly,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let ev5 = wait_run_succeeded(&mut events, &r5.run.id).await;
    assert!(ev5.iter().any(|e| matches!(
        e,
        PushEvent::HandoffPrepared(h)
            if h.mode == HandoffMode::CrossAgentPacket
                && h.summary_preview.contains("Switched compute source")
    )));

    handle.shutdown().await;
    Ok(())
}
