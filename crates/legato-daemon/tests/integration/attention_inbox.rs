use std::time::Duration;

use legato_client::DaemonClient;
use legato_daemon::start_server;
use legato_protocol::{
    AgentSelection, AttentionDecisionAction, AttentionKind, AttentionResolveParams,
    AttentionResolveResult, AttentionStatus, DaemonStatus, ErrorCode, IsolationMode, PushEvent,
    RunShape, RunStartParams, RunStartResult, RunStatus, Thread, ThreadCreateParams,
    ThreadGetParams, ThreadSnapshot, Workspace, WorkspaceCreateParams, WorkspaceMode,
};
use tempfile::tempdir;

use super::common::{make_test_agent_info, test_config, wait_run_succeeded};

#[derive(Debug)]
struct ScriptedAttentionAdapter {
    info: legato_protocol::AgentInfo,
    allow_bypass: bool,
    summary_mode: std::sync::Arc<std::sync::atomic::AtomicU8>, // 0 = valid JSON, 1 = invalid garbage, 2 = error
}

impl legato_daemon::test_support::AgentAdapter for ScriptedAttentionAdapter {
    fn id(&self) -> &str {
        &self.info.id
    }

    fn info(&self) -> legato_protocol::AgentInfo {
        self.info.clone()
    }

    fn supports_read_only_bypass(&self) -> bool {
        self.allow_bypass
    }

    fn run_streaming(
        &self,
        req: legato_daemon::test_support::AdapterRunRequest,
        chunks: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> futures_util::future::BoxFuture<
        '_,
        Result<legato_daemon::test_support::AdapterRunOutput, legato_protocol::RpcError>,
    > {
        Box::pin(async move {
            if req.role_label == "LegatoHiddenSummary" {
                let mode = self.summary_mode.load(std::sync::atomic::Ordering::SeqCst);
                if mode == 2 {
                    return Err(legato_protocol::RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        "summary model rate limited",
                    ));
                }
                let text = if mode == 1 {
                    "This is NOT JSON and must never trigger a rule-based fallback!".to_owned()
                } else {
                    serde_json::json!({
                        "headline": format!("{} summary ready", self.info.id),
                        "summary": "Model-generated structured completion summary.",
                        "outcome": "succeeded",
                        "next_steps": ["Review changes", "Merge PR"]
                    })
                    .to_string()
                };
                let _ = chunks.send(text.clone());
                return Ok(legato_daemon::test_support::AdapterRunOutput {
                    full_text: text,
                    tokens_in: 12,
                    tokens_out: 24,
                    native_session_id: None,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }
            if req.role_label == "LegatoBypassAsk" {
                let ans = format!(
                    "Bypass read-only answer from {}: checked safely.",
                    self.info.id
                );
                let _ = chunks.send(ans.clone());
                return Ok(legato_daemon::test_support::AdapterRunOutput {
                    full_text: ans,
                    tokens_in: 8,
                    tokens_out: 16,
                    native_session_id: Some("bypass_session_MUST_NOT_BE_SAVED".to_owned()),
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }
            let text = format!("Primary work done by {} for: {}", self.info.id, req.prompt);
            let _ = chunks.send(text.clone());
            Ok(legato_daemon::test_support::AdapterRunOutput {
                full_text: text,
                tokens_in: 10,
                tokens_out: 20,
                native_session_id: Some(format!("native_sid_{}", self.info.id)),
                stderr_diagnostics: None,
                discovered_acp_modes: None,
            })
        })
    }
}

#[tokio::test]
async fn attention_bus_all_kinds_reserved_mcp_idempotency_conflict_security_and_replay()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "InboxWS".to_owned(),
                root_path: tmp.path().display().to_string(),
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
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "All Kinds Test".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let baseline_status: DaemonStatus =
        client.call("daemon.status", &serde_json::json!({})).await?;
    let seq_before = baseline_status.latest_event_seq;

    // Test producers for Permission, Question, and the 3 reserved MCP Hub kinds.
    let blocking_kinds = [
        AttentionKind::Permission,
        AttentionKind::Question,
        AttentionKind::McpToolApproval,
        AttentionKind::McpElicitation,
        AttentionKind::McpSampling,
    ];
    let mut raised_waiters = Vec::new();
    for (idx, kind) in blocking_kinds.into_iter().enumerate() {
        let (item, rx) = handle
            .state
            .attention
            .raise_blocking_with_waiter(
                legato_db::NewAttentionItem {
                    kind,
                    workspace_id: ws.id.clone(),
                    workspace_name: ws.name.clone(),
                    thread_id: thread.id.clone(),
                    thread_title: thread.title.clone(),
                    run_id: None,
                    node_id: None,
                    agent_id: Some("claude".to_owned()),
                    slot_key: Some("claude::native_official".to_owned()),
                    slot_label: Some("Claude Code · 官方登录".to_owned()),
                    group_key: Some("grp_all_kinds".to_owned()),
                    title: format!("Blocking item #{idx}"),
                    question: format!("Decide for {kind:?}"),
                    consequence: "Consequence description".to_owned(),
                    evidence_json: "{}".to_owned(),
                    options: Vec::new(),
                    original_input: "Original task prompt".to_owned(),
                    summary: None,
                    summary_state: legato_protocol::AttentionSummaryState::None,
                    resolver_ref: None,
                },
                true,
            )
            .await?;
        raised_waiters.push((item, rx));
    }

    // Also raise an activity item (`handoff_done`) — MUST NOT inflate actionable_count!
    let activity_item = handle.state.attention.raise(legato_db::NewAttentionItem {
        kind: AttentionKind::HandoffDone,
        workspace_id: ws.id.clone(),
        workspace_name: ws.name.clone(),
        thread_id: thread.id.clone(),
        thread_title: thread.title.clone(),
        run_id: None,
        node_id: None,
        agent_id: Some("codex".to_owned()),
        slot_key: None,
        slot_label: None,
        group_key: None,
        title: "Auto handoff complete".to_owned(),
        question: "Claude -> Codex".to_owned(),
        consequence: String::new(),
        evidence_json: "{}".to_owned(),
        options: Vec::new(),
        original_input: "Original task prompt".to_owned(),
        summary: None,
        summary_state: legato_protocol::AttentionSummaryState::None,
        resolver_ref: None,
    })?;

    let list_all: legato_protocol::AttentionListResult = client
        .call(
            "attention.list",
            &legato_protocol::AttentionListParams {
                include_resolved: false,
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        list_all.actionable_count, 5,
        "only blocking items count toward badge"
    );
    assert_eq!(list_all.unread_activity_count, 1);

    // Security assertion: free-form text ("拒绝" / "批准") NEVER overrides explicit `action`!
    let (perm_item, perm_rx) = raised_waiters.remove(0);
    let perm_delivered = std::sync::Arc::new(std::sync::Mutex::new(None));
    let perm_delivered_bg = std::sync::Arc::clone(&perm_delivered);
    tokio::spawn(async move {
        if let Ok(env) = perm_rx.await {
            if let Ok(mut g) = perm_delivered_bg.lock() {
                *g = Some(env.decision.action);
            }
            let _ = env
                .ack_tx
                .send(Ok(legato_protocol::NoteDeliveryMode::InlineWithResponse));
        }
    });

    let perm_res: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: perm_item.id.clone(),
                expected_version: perm_item.version,
                client_request_id: "sec_allow_with_reject_note".to_owned(),
                action: AttentionDecisionAction::Allow,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: Some("拒绝这个旧方案，改用新方案（包含拒绝字样但显式点允许）".to_owned()),
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert_eq!(perm_res.item.status, AttentionStatus::Resolved);
    assert_eq!(
        perm_delivered.lock().ok().and_then(|g| *g),
        Some(AttentionDecisionAction::Allow),
        "note text containing '拒绝' must NEVER flip explicit Allow action"
    );

    // Resolve remaining 4 items (Question + 3 reserved MCP items) with explicit Deny/Answer.
    for (idx, (item, rx)) in raised_waiters.into_iter().enumerate() {
        let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
        let captured_bg = std::sync::Arc::clone(&captured);
        tokio::spawn(async move {
            if let Ok(env) = rx.await {
                if let Ok(mut g) = captured_bg.lock() {
                    *g = Some(env.decision.action);
                }
                let _ = env.ack_tx.send(Ok(legato_protocol::NoteDeliveryMode::None));
            }
        });
        let action = if idx == 0 {
            AttentionDecisionAction::Answer
        } else {
            AttentionDecisionAction::Deny
        };
        let res: AttentionResolveResult = client
            .call(
                "attention.resolve",
                &AttentionResolveParams {
                    item_id: item.id,
                    expected_version: item.version,
                    client_request_id: format!("req_kind_{idx}"),
                    action,
                    selected_option_ids: Vec::new(),
                    answer_text: if idx == 0 {
                        Some("批准并选择方案 A".to_owned())
                    } else {
                        None
                    },
                    note: Some("批准（即使写批准，显式点拒绝也必须拒绝）".to_owned()),
                    chosen_node_id: None,
                    decided_by: None,
                    command_override: None,
                    exit_plan_action: None,
                },
            )
            .await?;
        assert_eq!(res.item.status, AttentionStatus::Resolved);
        assert_eq!(captured.lock().ok().and_then(|g| *g), Some(action));
    }

    // Mark activity item read -> unread_activity_count drops to 0.
    let read_res: legato_protocol::AttentionMarkReadResult = client
        .call(
            "attention.mark_read",
            &legato_protocol::AttentionMarkReadParams {
                item_ids: vec![activity_item.id],
            },
        )
        .await?;
    assert_eq!(read_res.updated_count, 1);
    assert_eq!(read_res.unread_activity_count, 0);

    // Disconnect replay: events.replay(since_seq = seq_before) recovers every AttentionChanged in order!
    let replay: legato_protocol::EventsReplayResult = client
        .call(
            "events.replay",
            &legato_protocol::EventsReplayParams {
                since_seq: seq_before,
                limit: Some(200),
            },
        )
        .await?;
    assert!(!replay.needs_snapshot);
    assert!(replay.latest_seq > seq_before);
    let mut prev_seq = seq_before;
    let mut attention_events = 0usize;
    for ev in &replay.events {
        assert!(
            ev.seq > prev_seq,
            "replayed events must be strictly monotonic"
        );
        prev_seq = ev.seq;
        if matches!(ev.event, PushEvent::AttentionChanged(_)) {
            attention_events += 1;
        }
    }
    assert!(
        attention_events >= 10,
        "expected durable replay of attention events, got {attention_events}"
    );

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn attention_bus_restart_and_hot_upgrade_reconciliation()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;

    // Daemon #1: start a DAG that pauses at a HumanGate, plus raise live-process items & FailoverOffer.
    let handle1 = start_server(test_config(tmp.path(), None)).await?;
    let client1 = DaemonClient::connect(&handle1.socket_path).await?;
    let mut events1 = client1.subscribe();

    let ws: Workspace = client1
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "RestartWS".to_owned(),
                root_path: tmp.path().display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let thread: Thread = client1
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Hot Upgrade Reconcile".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let yaml = r#"
name: Restartable Gate
description: Gate survives restart cleanly
isolation: read_only
nodes:
  - id: prep
    kind: agent
    agent: claude
    prompt: Prepare deploy
  - id: gate
    kind: gate
    deps: [prep]
    gate_prompt: Deploy to production?
  - id: finish
    kind: agent
    deps: [gate]
    agent: codex
    prompt: Finalize deployment
"#;
    let started: RunStartResult = client1
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Run restartable DAG".to_owned(),
                shape: RunShape::Dag,
                agents: Vec::new(),
                isolation_mode: IsolationMode::ReadOnly,
                workflow_yaml: Some(yaml.to_owned()),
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

    let mut gate_item = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while gate_item.is_none() && tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_seq, PushEvent::AttentionChanged(it)))) =
            tokio::time::timeout(Duration::from_secs(2), events1.recv()).await
            && it.kind == AttentionKind::HumanGate
            && it.status == AttentionStatus::Pending
        {
            gate_item = Some(it);
        }
    }
    let gate_item = gate_item.ok_or("gate item did not appear before restart")?;

    let (live_perm, _rx_perm) = handle1
        .state
        .attention
        .raise_blocking_with_waiter(
            legato_db::NewAttentionItem {
                kind: AttentionKind::Permission,
                workspace_id: ws.id.clone(),
                workspace_name: ws.name.clone(),
                thread_id: thread.id.clone(),
                thread_title: thread.title.clone(),
                run_id: None,
                node_id: None,
                agent_id: Some("claude".to_owned()),
                slot_key: None,
                slot_label: None,
                group_key: None,
                title: "Live permission".to_owned(),
                question: "Write file?".to_owned(),
                consequence: "Writes file".to_owned(),
                evidence_json: "{}".to_owned(),
                options: Vec::new(),
                original_input: "Write".to_owned(),
                summary: None,
                summary_state: legato_protocol::AttentionSummaryState::None,
                resolver_ref: None,
            },
            false,
        )
        .await?;

    let persisted_failover = handle1.state.attention.raise(legato_db::NewAttentionItem {
        kind: AttentionKind::FailoverOffer,
        workspace_id: ws.id.clone(),
        workspace_name: ws.name.clone(),
        thread_id: thread.id.clone(),
        thread_title: thread.title.clone(),
        run_id: Some(started.run.id.clone()),
        node_id: None,
        agent_id: Some("claude".to_owned()),
        slot_key: None,
        slot_label: None,
        group_key: None,
        title: "Persisted failover offer".to_owned(),
        question: "Switch to Codex?".to_owned(),
        consequence: "Continues on Codex".to_owned(),
        evidence_json: "{}".to_owned(),
        options: Vec::new(),
        original_input: "Run restartable DAG".to_owned(),
        summary: None,
        summary_state: legato_protocol::AttentionSummaryState::None,
        resolver_ref: None,
    })?;

    drop(client1);
    handle1.shutdown().await;

    // Daemon #2: boot on exact same DB & socket path -> triggers `reconcile_on_startup()`.
    let handle2 = start_server(test_config(tmp.path(), None)).await?;
    let client2 = DaemonClient::connect(&handle2.socket_path).await?;
    let mut events2 = client2.subscribe();

    let perm_after: legato_protocol::AttentionItem = client2
        .call(
            "attention.get",
            &legato_protocol::AttentionGetParams {
                item_id: live_perm.id,
            },
        )
        .await?;
    assert_eq!(perm_after.status, AttentionStatus::Expired);
    assert!(
        perm_after
            .expire_reason
            .as_deref()
            .is_some_and(|e| e.contains("重启")),
        "expired permission must explain restart reason, got: {:?}",
        perm_after.expire_reason
    );

    let failover_after: legato_protocol::AttentionItem = client2
        .call(
            "attention.get",
            &legato_protocol::AttentionGetParams {
                item_id: persisted_failover.id,
            },
        )
        .await?;
    assert_eq!(failover_after.status, AttentionStatus::Pending);

    let gate_after: legato_protocol::AttentionItem = client2
        .call(
            "attention.get",
            &legato_protocol::AttentionGetParams {
                item_id: gate_item.id.clone(),
            },
        )
        .await?;
    assert_eq!(gate_after.status, AttentionStatus::Pending);

    // Resolving the surviving HumanGate after restart re-attaches & finishes the remaining DAG nodes!
    let resolved: AttentionResolveResult = client2
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: gate_after.id,
                expected_version: gate_after.version,
                client_request_id: "post_restart_gate_ok".to_owned(),
                action: AttentionDecisionAction::Allow,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: Some("Approved after daemon upgrade".to_owned()),
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert_eq!(resolved.item.status, AttentionStatus::Resolved);

    let seen = wait_run_succeeded(&mut events2, &started.run.id).await;
    assert!(seen.iter().any(|e| matches!(
        e,
        PushEvent::RunUpdated(r) if r.id == started.run.id && r.status == RunStatus::Succeeded
    )));

    handle2.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn attention_bus_followup_ask_bypass_zero_pollution_and_queued_drain()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), None)).await?;
    let summary_mode = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    handle
        .state
        .agents
        .register_custom(std::sync::Arc::new(ScriptedAttentionAdapter {
            info: make_test_agent_info("claude"),
            allow_bypass: true,
            summary_mode: std::sync::Arc::clone(&summary_mode),
        }));
    handle
        .state
        .agents
        .register_custom(std::sync::Arc::new(ScriptedAttentionAdapter {
            info: make_test_agent_info("pi"),
            allow_bypass: false,
            summary_mode,
        }));

    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();
    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "AskWS".to_owned(),
                root_path: tmp.path().display().to_string(),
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
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Follow-up Ask Test".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // Turn 1 establishes native_bindings (`native_sid_claude`) and last_assistant_agent (`claude`).
    let r1: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Initial analysis".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("test-model".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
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
    let _ = wait_run_succeeded(&mut events, &r1.run.id).await;
    let binding_before = handle
        .state
        .store
        .get_native_binding(&thread.id, "claude")?;
    assert_eq!(
        binding_before.as_ref().map(|b| b.0.as_str()),
        Some("native_sid_claude")
    );

    // Path A: Bypass ask on `claude` while pending item is open.
    let (perm_claude, _rx) = handle
        .state
        .attention
        .raise_blocking_with_waiter(
            legato_db::NewAttentionItem {
                kind: AttentionKind::Permission,
                workspace_id: ws.id.clone(),
                workspace_name: ws.name.clone(),
                thread_id: thread.id.clone(),
                thread_title: thread.title.clone(),
                run_id: Some(r1.run.id.clone()),
                node_id: None,
                agent_id: Some("claude".to_owned()),
                slot_key: Some("claude::native_official".to_owned()),
                slot_label: Some("Claude Code · 官方登录".to_owned()),
                group_key: None,
                title: "Write config".to_owned(),
                question: "Modify settings.toml?".to_owned(),
                consequence: "Edits config".to_owned(),
                evidence_json: "{}".to_owned(),
                options: Vec::new(),
                original_input: "Initial analysis".to_owned(),
                summary: None,
                summary_state: legato_protocol::AttentionSummaryState::None,
                resolver_ref: None,
            },
            true,
        )
        .await?;

    let ask_bypass: legato_protocol::AttentionAskResult = client
        .call(
            "attention.ask",
            &legato_protocol::AttentionAskParams {
                item_id: perm_claude.id.clone(),
                expected_version: perm_claude.version,
                client_request_id: "ask_bypass_1".to_owned(),
                question: "Will this overwrite production secrets?".to_owned(),
            },
        )
        .await?;
    assert!(!ask_bypass.conflict);
    assert_eq!(
        ask_bypass.message.as_ref().map(|m| m.mode),
        Some(legato_protocol::AttentionAskMode::Bypass)
    );

    // Wait for async bypass task to mark Answered.
    let mut answered = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !answered && tokio::time::Instant::now() < deadline {
        let latest: legato_protocol::AttentionItem = client
            .call(
                "attention.get",
                &legato_protocol::AttentionGetParams {
                    item_id: perm_claude.id.clone(),
                },
            )
            .await?;
        if latest
            .messages
            .iter()
            .any(|m| m.status == legato_protocol::AttentionAskStatus::Answered)
        {
            answered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(answered, "bypass follow-up ask did not complete");

    // Zero-pollution invariants: native_bindings untouched, last_assistant_agent untouched,
    // thread messages contain tagged followup_question & followup_answer!
    let binding_after = handle
        .state
        .store
        .get_native_binding(&thread.id, "claude")?;
    assert_eq!(
        binding_after.as_ref().map(|b| b.0.as_str()),
        Some("native_sid_claude"),
        "bypass ask must NEVER overwrite native_bindings"
    );
    let snap: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    assert!(
        snap.messages
            .iter()
            .any(|m| m.tag.as_deref() == Some("followup_question")),
        "follow-up question must mirror into thread with tag"
    );
    assert!(
        snap.messages
            .iter()
            .any(|m| m.tag.as_deref() == Some("followup_answer")),
        "follow-up answer must mirror into thread with tag"
    );
    assert_eq!(
        handle.state.store.last_assistant_agent(&thread.id)?,
        Some("claude".to_owned())
    );

    // Path B: Queued ask on `pi` (`allow_bypass == false`) -> records Queued, then drains when thread settles!
    let (perm_pi, _rx_pi) = handle
        .state
        .attention
        .raise_blocking_with_waiter(
            legato_db::NewAttentionItem {
                kind: AttentionKind::Question,
                workspace_id: ws.id,
                workspace_name: ws.name,
                thread_id: thread.id.clone(),
                thread_title: thread.title,
                run_id: None,
                node_id: None,
                agent_id: Some("pi".to_owned()),
                slot_key: Some("pi::native_official".to_owned()),
                slot_label: Some("Pi".to_owned()),
                group_key: None,
                title: "Choose format".to_owned(),
                question: "JSON or YAML?".to_owned(),
                consequence: "Sets output format".to_owned(),
                evidence_json: "{}".to_owned(),
                options: Vec::new(),
                original_input: "Export".to_owned(),
                summary: None,
                summary_state: legato_protocol::AttentionSummaryState::None,
                resolver_ref: None,
            },
            false,
        )
        .await?;

    let ask_queued: legato_protocol::AttentionAskResult = client
        .call(
            "attention.ask",
            &legato_protocol::AttentionAskParams {
                item_id: perm_pi.id.clone(),
                expected_version: perm_pi.version,
                client_request_id: "ask_queued_1".to_owned(),
                question: "Does YAML preserve comments?".to_owned(),
            },
        )
        .await?;
    assert_eq!(
        ask_queued.message.as_ref().map(|m| m.mode),
        Some(legato_protocol::AttentionAskMode::Queued)
    );
    assert_eq!(
        ask_queued.message.as_ref().map(|m| m.status),
        Some(legato_protocol::AttentionAskStatus::Queued)
    );

    // Draining queued asks for the thread answers it cleanly.
    handle
        .state
        .run_engine
        .drain_queued_asks_for_thread(&thread.id)
        .await;
    let pi_after: legato_protocol::AttentionItem = client
        .call(
            "attention.get",
            &legato_protocol::AttentionGetParams {
                item_id: perm_pi.id,
            },
        )
        .await?;
    assert!(
        pi_after
            .messages
            .iter()
            .any(|m| m.status == legato_protocol::AttentionAskStatus::Answered),
        "queued ask must be answered after drain"
    );
    // Even though `pi` answered a follow-up ask, `last_assistant_agent` MUST stay `claude`!
    assert_eq!(
        handle.state.store.last_assistant_agent(&thread.id)?,
        Some("claude".to_owned()),
        "follow-up answer must NEVER pollute last_assistant_agent"
    );

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn attention_bus_model_summary_strict_json_no_rule_fallback_failover_and_retry()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), None)).await?;
    // Mode 1: claude returns non-JSON garbage for summary -> MUST NOT fall back to rule concat!
    let claude_summary_mode = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(1));
    handle
        .state
        .agents
        .register_custom(std::sync::Arc::new(ScriptedAttentionAdapter {
            info: make_test_agent_info("claude"),
            allow_bypass: true,
            summary_mode: std::sync::Arc::clone(&claude_summary_mode),
        }));

    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();
    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "SummaryWS".to_owned(),
                root_path: tmp.path().display().to_string(),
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
                title: "Model Summary Test".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let r1: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id,
                prompt: "Refactor error handling".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("test-model".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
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
    let _ = wait_run_succeeded(&mut events, &r1.run.id).await;

    // Wait for RunCompleted summary task to settle into `Failed` (proving NO rule-based fallback!).
    let mut failed_item = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while failed_item.is_none() && tokio::time::Instant::now() < deadline {
        let list: legato_protocol::AttentionListResult = client
            .call(
                "attention.list",
                &legato_protocol::AttentionListParams {
                    lane: Some(legato_protocol::AttentionLane::Activity),
                    include_resolved: true,
                    ..Default::default()
                },
            )
            .await?;
        if let Some(it) = list.items.into_iter().find(|i| {
            i.run_id.as_deref() == Some(r1.run.id.as_str())
                && i.kind == AttentionKind::RunCompleted
                && i.summary_state == legato_protocol::AttentionSummaryState::Failed
        }) {
            failed_item = Some(it);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let failed_item =
        failed_item.ok_or("expected summary_state == Failed when model returned non-JSON")?;
    assert!(
        failed_item.summary.is_none(),
        "FORBIDDEN to fall back to rule concatenation when model summary fails"
    );
    assert!(failed_item.summary_error.is_some());

    // Now flip claude to return valid JSON and invoke `attention.retry_summary`!
    claude_summary_mode.store(0, std::sync::atomic::Ordering::SeqCst);
    let _: legato_protocol::AttentionItem = client
        .call(
            "attention.retry_summary",
            &legato_protocol::AttentionRetrySummaryParams {
                item_id: failed_item.id.clone(),
            },
        )
        .await?;

    let mut ready_item = None;
    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(5);
    while ready_item.is_none() && tokio::time::Instant::now() < deadline2 {
        let it: legato_protocol::AttentionItem = client
            .call(
                "attention.get",
                &legato_protocol::AttentionGetParams {
                    item_id: failed_item.id.clone(),
                },
            )
            .await?;
        if it.summary_state == legato_protocol::AttentionSummaryState::Ready {
            ready_item = Some(it);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let ready_item = ready_item.ok_or("retry_summary did not produce Ready model summary")?;
    let summary = ready_item
        .summary
        .ok_or("missing AttentionSummary payload")?;
    assert_eq!(summary.headline, "claude summary ready");
    assert_eq!(
        summary.outcome,
        legato_protocol::AttentionSummaryOutcome::Succeeded
    );
    assert_eq!(summary.generated_by_agent.as_deref(), Some("claude"));

    // Also verify failover-chain summary retry: when primary `claude` errors on summary,
    // the next slot in `auto_routing.failover_chain` (`codex`) generates the JSON summary!
    let codex_summary_mode = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    handle
        .state
        .agents
        .register_custom(std::sync::Arc::new(ScriptedAttentionAdapter {
            info: make_test_agent_info("codex"),
            allow_bypass: true,
            summary_mode: codex_summary_mode,
        }));
    claude_summary_mode.store(2, std::sync::atomic::Ordering::SeqCst);
    let _: legato_protocol::AutoRoutingGetResult = client
        .call(
            "auto_routing.set",
            &legato_protocol::AutoRoutingSetParams {
                config: legato_protocol::AutoRoutingConfig {
                    default_slot: None,
                    rules: Vec::new(),
                    failover_chain: vec![legato_protocol::ExecutionSlot {
                        id: "slot_codex_sum".to_owned(),
                        label: Some("Codex Summary Backup".to_owned()),
                        agent_id: "codex".to_owned(),
                        binding: legato_protocol::AgentBinding::NativeOfficial,
                        model: Some("test-model".to_owned()),
                        enabled: true,
                        native_permission: None,
                        smart_risk_assist: None,
                    }],
                    failover_policy: legato_protocol::FailoverPolicyMode::SmartTiered,
                },
            },
        )
        .await?;

    let r2: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: ready_item.thread_id,
                prompt: "Add metrics endpoint".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("test-model".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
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
    let _ = wait_run_succeeded(&mut events, &r2.run.id).await;

    let mut failover_summary_item = None;
    let deadline3 = tokio::time::Instant::now() + Duration::from_secs(5);
    while failover_summary_item.is_none() && tokio::time::Instant::now() < deadline3 {
        let list: legato_protocol::AttentionListResult = client
            .call(
                "attention.list",
                &legato_protocol::AttentionListParams {
                    lane: Some(legato_protocol::AttentionLane::Activity),
                    include_resolved: true,
                    ..Default::default()
                },
            )
            .await?;
        if let Some(it) = list.items.into_iter().find(|i| {
            i.run_id.as_deref() == Some(r2.run.id.as_str())
                && i.kind == AttentionKind::RunCompleted
                && i.summary_state == legato_protocol::AttentionSummaryState::Ready
        }) {
            failover_summary_item = Some(it);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let fs_item = failover_summary_item
        .ok_or("expected failover chain slot `codex` to generate summary when `claude` failed")?;
    let fs_sum = fs_item.summary.ok_or("missing failover summary")?;
    assert_eq!(fs_sum.headline, "codex summary ready");
    assert_eq!(fs_sum.generated_by_agent.as_deref(), Some("codex"));

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn attention_bus_supplementary_note_inline_and_queued_as_next_message()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "NoteWS".to_owned(),
                root_path: tmp.path().display().to_string(),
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
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Note Delivery Test".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // Case 1: protocol supports inline note (`supports_inline_note = true`).
    let (inline_item, inline_rx) = handle
        .state
        .attention
        .raise_blocking_with_waiter(
            legato_db::NewAttentionItem {
                kind: AttentionKind::Permission,
                workspace_id: ws.id.clone(),
                workspace_name: ws.name.clone(),
                thread_id: thread.id.clone(),
                thread_title: thread.title.clone(),
                run_id: None,
                node_id: None,
                agent_id: Some("claude".to_owned()),
                slot_key: None,
                slot_label: None,
                group_key: None,
                title: "Inline note perm".to_owned(),
                question: "Allow edit?".to_owned(),
                consequence: "Edits file".to_owned(),
                evidence_json: "{}".to_owned(),
                options: Vec::new(),
                original_input: "Edit".to_owned(),
                summary: None,
                summary_state: legato_protocol::AttentionSummaryState::None,
                resolver_ref: None,
            },
            true,
        )
        .await?;
    tokio::spawn(async move {
        if let Ok(env) = inline_rx.await {
            let _ = env
                .ack_tx
                .send(Ok(legato_protocol::NoteDeliveryMode::InlineWithResponse));
        }
    });
    let r_inline: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: inline_item.id,
                expected_version: inline_item.version,
                client_request_id: "note_inline_1".to_owned(),
                action: AttentionDecisionAction::Allow,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: Some("Also keep formatting minimal".to_owned()),
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert_eq!(
        r_inline.item.decision.as_ref().map(|d| d.note_delivery),
        Some(legato_protocol::NoteDeliveryMode::InlineWithResponse)
    );

    // Case 2: protocol does NOT support inline note (`supports_inline_note = false`)
    // -> records `QueuedAsNextMessage` and sends the note as a follow-up user message!
    let (queued_item, queued_rx) = handle
        .state
        .attention
        .raise_blocking_with_waiter(
            legato_db::NewAttentionItem {
                kind: AttentionKind::Permission,
                workspace_id: ws.id,
                workspace_name: ws.name,
                thread_id: thread.id.clone(),
                thread_title: thread.title,
                run_id: None,
                node_id: None,
                agent_id: Some("codex".to_owned()),
                slot_key: None,
                slot_label: None,
                group_key: None,
                title: "Queued note perm".to_owned(),
                question: "Allow write?".to_owned(),
                consequence: "Writes file".to_owned(),
                evidence_json: "{}".to_owned(),
                options: Vec::new(),
                original_input: "Write".to_owned(),
                summary: None,
                summary_state: legato_protocol::AttentionSummaryState::None,
                resolver_ref: None,
            },
            false,
        )
        .await?;
    tokio::spawn(async move {
        if let Ok(env) = queued_rx.await {
            let _ = env
                .ack_tx
                .send(Ok(legato_protocol::NoteDeliveryMode::QueuedAsNextMessage));
        }
    });
    let r_queued: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: queued_item.id,
                expected_version: queued_item.version,
                client_request_id: "note_queued_1".to_owned(),
                action: AttentionDecisionAction::Allow,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: Some("Follow-up instruction sent as next message".to_owned()),
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert_eq!(
        r_queued.item.decision.as_ref().map(|d| d.note_delivery),
        Some(legato_protocol::NoteDeliveryMode::QueuedAsNextMessage)
    );

    // Verify the supplementary note was dispatched as a user message in the thread!
    let snap: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thread.id,
            },
        )
        .await?;
    assert!(
        snap.messages.iter().any(|m| m
            .content_md
            .contains("Follow-up instruction sent as next message")),
        "supplementary note must be dispatched as next user message when protocol cannot carry it inline"
    );

    handle.shutdown().await;
    Ok(())
}

#[derive(Debug)]
struct ParallelInteractiveAdapter {
    info: legato_protocol::AgentInfo,
    mode: &'static str, // "perm_write" | "question" | "perm_deny"
    target_file: &'static str,
}

impl legato_daemon::test_support::AgentAdapter for ParallelInteractiveAdapter {
    fn id(&self) -> &str {
        &self.info.id
    }

    fn info(&self) -> legato_protocol::AgentInfo {
        self.info.clone()
    }

    fn run_streaming(
        &self,
        req: legato_daemon::test_support::AdapterRunRequest,
        chunks: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> legato_daemon::test_support::BoxFuture<
        '_,
        Result<legato_daemon::test_support::AdapterRunOutput, legato_protocol::RpcError>,
    > {
        let agent_id = self.info.id.clone();
        let mode = self.mode;
        let target_file = self.target_file;
        Box::pin(async move {
            if req.role_label == "LegatoHiddenSummary" {
                let payload = serde_json::json!({
                    "headline": format!("{agent_id} completed cleanly"),
                    "summary": format!("Model summary generated directly by {agent_id}."),
                    "outcome": "succeeded",
                    "next_steps": [format!("Review {agent_id} diff")]
                })
                .to_string();
                return Ok(legato_daemon::test_support::AdapterRunOutput {
                    full_text: payload,
                    tokens_in: 12,
                    tokens_out: 18,
                    native_session_id: None,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }
            if req.role_label == "LegatoBypassAsk" {
                assert_eq!(
                    req.isolation_mode,
                    IsolationMode::ReadOnly,
                    "bypass follow-up must strictly run read-only"
                );
                let reply = format!("Bypass answer from {agent_id}: only modifies {target_file}.");
                return Ok(legato_daemon::test_support::AdapterRunOutput {
                    full_text: reply,
                    tokens_in: 8,
                    tokens_out: 10,
                    native_session_id: Some("bypass_sid_must_not_persist".to_owned()),
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }

            let ctx = req.attention_ctx.clone().ok_or_else(|| {
                legato_protocol::RpcError::new(
                    ErrorCode::InternalError,
                    "missing attention_ctx on interactive parallel run",
                )
            })?;

            match mode {
                "perm_write" => {
                    let (decision, ack_tx) =
                        legato_daemon::test_support::request_attention_decision(
                            &ctx,
                            AttentionKind::Permission,
                            format!("Write {target_file}"),
                            format!("{agent_id} wants to write {target_file}"),
                            "Modifies workspace file".to_owned(),
                            serde_json::json!({"tool_name":"Write","file_path":target_file})
                                .to_string(),
                            vec![
                                legato_protocol::AttentionOption {
                                    id: "allow".to_owned(),
                                    label: "允许".to_owned(),
                                    description: None,
                                    action: Some("allow".to_owned()),
                                    high_impact: false,
                                },
                                legato_protocol::AttentionOption {
                                    id: "deny".to_owned(),
                                    label: "拒绝".to_owned(),
                                    description: None,
                                    action: Some("deny".to_owned()),
                                    high_impact: false,
                                },
                            ],
                            true,
                            None,
                        )
                        .await?;
                    let delivery = if decision.note.is_some() {
                        legato_protocol::NoteDeliveryMode::InlineWithResponse
                    } else {
                        legato_protocol::NoteDeliveryMode::None
                    };
                    let _ = ack_tx.send(Ok(delivery));
                    let reply = if decision.action == AttentionDecisionAction::Allow {
                        let _ = std::fs::write(req.cwd.join(target_file), format!("ok:{agent_id}"));
                        format!("Wrote {target_file} (note={:?})", decision.note)
                    } else {
                        format!("Denied writing {target_file}")
                    };
                    let _ = chunks.send(reply.clone());
                    Ok(legato_daemon::test_support::AdapterRunOutput {
                        full_text: reply,
                        tokens_in: 30,
                        tokens_out: 20,
                        native_session_id: Some(format!("{agent_id}_native_sid_1")),
                        stderr_diagnostics: None,
                        discovered_acp_modes: None,
                    })
                }
                "question" => {
                    let (decision, ack_tx) =
                        legato_daemon::test_support::request_attention_decision(
                            &ctx,
                            AttentionKind::Question,
                            "Choose storage engine".to_owned(),
                            "Which DB engine should we target?".to_owned(),
                            "Determines migration dialect".to_owned(),
                            "{}".to_owned(),
                            vec![
                                legato_protocol::AttentionOption {
                                    id: "sqlite".to_owned(),
                                    label: "SQLite".to_owned(),
                                    description: None,
                                    action: Some("answer".to_owned()),
                                    high_impact: false,
                                },
                                legato_protocol::AttentionOption {
                                    id: "postgres".to_owned(),
                                    label: "PostgreSQL".to_owned(),
                                    description: None,
                                    action: Some("answer".to_owned()),
                                    high_impact: false,
                                },
                            ],
                            false,
                            None,
                        )
                        .await?;
                    let _ = ack_tx.send(Ok(legato_protocol::NoteDeliveryMode::None));
                    let picked = decision
                        .selected_option_ids
                        .first()
                        .cloned()
                        .or(decision.answer_text)
                        .unwrap_or_else(|| "sqlite".to_owned());
                    let reply = format!("Proceeded with {picked}");
                    let _ = chunks.send(reply.clone());
                    Ok(legato_daemon::test_support::AdapterRunOutput {
                        full_text: reply,
                        tokens_in: 25,
                        tokens_out: 15,
                        native_session_id: Some(format!("{agent_id}_native_sid_1")),
                        stderr_diagnostics: None,
                        discovered_acp_modes: None,
                    })
                }
                _ => {
                    let (decision, ack_tx) =
                        legato_daemon::test_support::request_attention_decision(
                            &ctx,
                            AttentionKind::Permission,
                            format!("Write {target_file}"),
                            format!("{agent_id} wants to write {target_file}"),
                            "Modifies workspace file".to_owned(),
                            serde_json::json!({"tool_name":"Write","file_path":target_file})
                                .to_string(),
                            vec![
                                legato_protocol::AttentionOption {
                                    id: "allow".to_owned(),
                                    label: "允许".to_owned(),
                                    description: None,
                                    action: Some("allow".to_owned()),
                                    high_impact: false,
                                },
                                legato_protocol::AttentionOption {
                                    id: "deny".to_owned(),
                                    label: "拒绝".to_owned(),
                                    description: None,
                                    action: Some("deny".to_owned()),
                                    high_impact: false,
                                },
                            ],
                            false,
                            None,
                        )
                        .await?;
                    let _ = ack_tx.send(Ok(legato_protocol::NoteDeliveryMode::None));
                    let reply = if decision.action == AttentionDecisionAction::Allow {
                        let _ = std::fs::write(req.cwd.join(target_file), "unexpected");
                        "Wrote unexpectedly".to_owned()
                    } else {
                        "Respected deny".to_owned()
                    };
                    let _ = chunks.send(reply.clone());
                    Ok(legato_daemon::test_support::AdapterRunOutput {
                        full_text: reply,
                        tokens_in: 18,
                        tokens_out: 9,
                        native_session_id: Some(format!("{agent_id}_native_sid_1")),
                        stderr_diagnostics: None,
                        discovered_acp_modes: None,
                    })
                }
            }
        })
    }
}

#[tokio::test]
async fn three_session_parallel_attention_bus_e2e() -> Result<(), Box<dyn std::error::Error>> {
    use legato_protocol::{
        AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, AgentSelection,
        AttentionAskParams, AttentionAskResult, AttentionAskStatus, AttentionItem, AttentionLane,
        AttentionListParams, AttentionListResult, AttentionMarkReadParams, AttentionSummaryState,
        EventsReplayParams, EventsReplayResult, PermissionMode, RunStartResult,
    };
    use std::sync::Arc;

    let tmp = tempdir()?;
    let ws_a_dir = tmp.path().join("ws_alpha");
    let ws_b_dir = tmp.path().join("ws_beta");
    std::fs::create_dir_all(&ws_a_dir)?;
    std::fs::create_dir_all(&ws_b_dir)?;

    let handle = start_server(test_config(tmp.path(), None)).await?;
    let mk_info = |id: &str, name: &str| AgentInfo {
        id: id.to_owned(),
        display_name: name.to_owned(),
        binary_name: id.to_owned(),
        availability: AgentAvailability::Ready,
        version: Some("2.0".to_owned()),
        auth_source: Some("official".to_owned()),
        default_model: Some("default".to_owned()),
        models: vec!["default".to_owned()],
        model_catalog: Vec::new(),
        reasoning_efforts: Vec::new(),
        auth_methods: Vec::new(),
        active_binding: Some(AgentBinding::NativeOfficial),
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: false,
            cost_reporting: false,
            ..Default::default()
        },
        permission_schema: Default::default(),
        install_hint: None,
        login_hint: None,
        diagnostics: None,
    };

    handle
        .state
        .agents
        .register_custom(Arc::new(ParallelInteractiveAdapter {
            info: mk_info("claude", "Claude Code"),
            mode: "perm_write",
            target_file: "claude_parallel.txt",
        }));
    handle
        .state
        .agents
        .register_custom(Arc::new(ParallelInteractiveAdapter {
            info: mk_info("codex", "Codex CLI"),
            mode: "question",
            target_file: "unused.txt",
        }));
    handle
        .state
        .agents
        .register_custom(Arc::new(ParallelInteractiveAdapter {
            info: mk_info("kimi", "Kimi Code"),
            mode: "perm_deny",
            target_file: "kimi_parallel.txt",
        }));

    let client = DaemonClient::connect(&handle.socket_path).await?;
    let ws_a: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Alpha".to_owned(),
                root_path: ws_a_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let ws_b: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Beta".to_owned(),
                root_path: ws_b_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;

    let thr_a: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_a.id.clone(),
                project_id: None,
                title: "Session A · Claude Auth".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let thr_b: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_a.id.clone(),
                project_id: None,
                title: "Session B · Codex DB".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let thr_c: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_b.id.clone(),
                project_id: None,
                title: "Session C · Kimi Cleanup".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let before_replay: EventsReplayResult = client
        .call(
            "events.replay",
            &EventsReplayParams {
                since_seq: 0,
                limit: Some(100),
            },
        )
        .await?;
    let cursor_seq = before_replay.latest_seq;

    // Launch ALL THREE sessions in parallel!
    for (thr, agent, prompt) in [
        (&thr_a, "claude", "Implement auth middleware"),
        (&thr_b, "codex", "Choose storage engine"),
        (&thr_c, "kimi", "Clean temp files"),
    ] {
        let _: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    title_input: None,
                    thread_id: thr.id.clone(),
                    prompt: prompt.to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: agent.to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: Some(PermissionMode::Ask),
                    native_permission: None,
                    smart_risk_assist: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                    ..Default::default()
                },
            )
            .await?;
    }

    // Wait until all 3 blocking items are simultaneously pending in the unified global Inbox!
    let mut pending_a = None;
    let mut pending_b = None;
    let mut pending_c = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let list: AttentionListResult = client
            .call(
                "attention.list",
                &AttentionListParams {
                    lane: Some(AttentionLane::Actionable),
                    include_resolved: false,
                    ..Default::default()
                },
            )
            .await?;
        pending_a = list
            .items
            .iter()
            .find(|i| i.thread_id == thr_a.id && i.status == AttentionStatus::Pending)
            .cloned();
        pending_b = list
            .items
            .iter()
            .find(|i| i.thread_id == thr_b.id && i.status == AttentionStatus::Pending)
            .cloned();
        pending_c = list
            .items
            .iter()
            .find(|i| i.thread_id == thr_c.id && i.status == AttentionStatus::Pending)
            .cloned();
        if pending_a.is_some() && pending_b.is_some() && pending_c.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let item_a = pending_a.ok_or("missing pending permission for thread A")?;
    let item_b = pending_b.ok_or("missing pending question for thread B")?;
    let item_c = pending_c.ok_or("missing pending permission for thread C")?;
    assert_eq!(item_a.workspace_name, "Alpha");
    assert_eq!(item_c.workspace_name, "Beta");

    // 1. Follow-up ask on paused Session A via read-only bypass without unblocking or switching!
    let ask_res: AttentionAskResult = client
        .call(
            "attention.ask",
            &AttentionAskParams {
                item_id: item_a.id.clone(),
                expected_version: item_a.version,
                question: "Will this touch any public API?".to_owned(),
                client_request_id: "parallel_ask_a".to_owned(),
            },
        )
        .await?;
    assert_eq!(
        ask_res.message.as_ref().map(|m| m.mode),
        Some(legato_protocol::AttentionAskMode::Bypass)
    );

    let mut answered = false;
    let ask_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < ask_deadline {
        let refreshed: AttentionItem = client
            .call(
                "attention.get",
                &legato_protocol::AttentionGetParams {
                    item_id: item_a.id.clone(),
                },
            )
            .await?;
        if refreshed
            .messages
            .iter()
            .any(|m| m.status == AttentionAskStatus::Answered)
        {
            answered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(answered, "bypass follow-up answer never arrived");
    // Verify bypass did NOT pollute thread A's native session binding!
    assert!(
        handle
            .state
            .store
            .get_native_session_id(&thr_a.id, "claude")?
            .is_none(),
        "bypass ask must NOT write native session binding"
    );

    // 2. Resolve ALL 3 sessions from the global Inbox without ever switching active thread!
    let item_a_latest: AttentionItem = client
        .call(
            "attention.get",
            &legato_protocol::AttentionGetParams {
                item_id: item_a.id.clone(),
            },
        )
        .await?;
    let res_a: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: item_a_latest.id.clone(),
                expected_version: item_a_latest.version,
                client_request_id: "parallel_res_a".to_owned(),
                action: AttentionDecisionAction::Allow,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: Some("Keep middleware stateless".to_owned()),
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert_eq!(res_a.item.status, AttentionStatus::Resolved);

    let res_b: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: item_b.id.clone(),
                expected_version: item_b.version,
                client_request_id: "parallel_res_b".to_owned(),
                action: AttentionDecisionAction::Answer,
                selected_option_ids: vec!["sqlite".to_owned()],
                answer_text: Some("SQLite".to_owned()),
                note: None,
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert_eq!(res_b.item.status, AttentionStatus::Resolved);

    let res_c: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: item_c.id.clone(),
                expected_version: item_c.version,
                client_request_id: "parallel_res_c".to_owned(),
                action: AttentionDecisionAction::Deny,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: None,
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert_eq!(res_c.item.status, AttentionStatus::Resolved);

    // 3. Wait until all 3 completion activity notifications have Ready model summaries!
    let mut ready_activities = Vec::new();
    let done_deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < done_deadline {
        let list: AttentionListResult = client
            .call(
                "attention.list",
                &AttentionListParams {
                    lane: Some(AttentionLane::Activity),
                    include_resolved: true,
                    ..Default::default()
                },
            )
            .await?;
        ready_activities = list
            .items
            .into_iter()
            .filter(|i| {
                i.kind == AttentionKind::RunCompleted
                    && i.summary_state == AttentionSummaryState::Ready
            })
            .collect();
        if ready_activities.len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        ready_activities.len(),
        3,
        "all 3 parallel sessions must emit model-generated run_completed summaries"
    );
    // Verify file side effects: A allowed -> written; C denied -> NOT written!
    assert_eq!(
        std::fs::read_to_string(ws_a_dir.join("claude_parallel.txt"))?,
        "ok:claude"
    );
    assert!(
        !ws_b_dir.join("kimi_parallel.txt").exists(),
        "denied Kimi session must NOT write file"
    );
    // Verify thread A messages contain mirrored followup_question and followup_answer tags!
    let snap_a: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thr_a.id.clone(),
            },
        )
        .await?;
    assert!(
        snap_a
            .messages
            .iter()
            .any(|m| m.tag.as_deref() == Some("followup_question"))
    );
    assert!(
        snap_a
            .messages
            .iter()
            .any(|m| m.tag.as_deref() == Some("followup_answer"))
    );
    assert_eq!(
        handle
            .state
            .store
            .get_native_session_id(&thr_a.id, "claude")?
            .as_deref(),
        Some("claude_native_sid_1")
    );

    // 4. Mark Session A's activity notification as read & verify replay catches all missed events!
    let act_a = ready_activities
        .iter()
        .find(|i| i.thread_id == thr_a.id)
        .ok_or("missing activity for thread A")?;
    let _: serde_json::Value = client
        .call(
            "attention.mark_read",
            &AttentionMarkReadParams {
                item_ids: vec![act_a.id.clone()],
            },
        )
        .await?;
    let replayed: EventsReplayResult = client
        .call(
            "events.replay",
            &EventsReplayParams {
                since_seq: cursor_seq,
                limit: Some(500),
            },
        )
        .await?;
    assert!(!replayed.needs_snapshot);
    assert!(
        replayed.events.windows(2).all(|w| w[0].seq < w[1].seq),
        "replayed events must be strictly monotonic"
    );
    assert!(
        replayed
            .events
            .iter()
            .any(|e| matches!(e.event, PushEvent::AttentionMessageAdded(_))),
        "replay must include follow-up ask message event"
    );
    assert!(
        replayed
            .events
            .iter()
            .any(|e| matches!(e.event, PushEvent::AttentionChanged(_))),
        "replay must include attention state change events"
    );

    handle.shutdown().await;
    Ok(())
}
