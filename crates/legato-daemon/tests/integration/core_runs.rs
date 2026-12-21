use std::time::Duration;

use legato_client::{DaemonClient, mcp_stdio as mcp};
use legato_daemon::start_server;
use legato_protocol::{
    AgentSelection, AttentionDecisionAction, AttentionKind, AttentionResolveParams,
    AttentionResolveResult, AttentionStatus, EntityReference, HandoffMode, IsolationMode,
    PatchCommentParams, PatchDispatchFixParams, PushEvent, ReferenceKind, ReviewComment,
    RuleCategory, RuleMemory, RuleScope, RuleUpsertParams, RunShape, RunStartParams,
    RunStartResult, RunStatus, Thread, ThreadCreateParams, ThreadGetParams, ThreadSearchParams,
    ThreadSearchResult, ThreadSnapshot, Workspace, WorkspaceCreateParams, WorkspaceListFilesParams,
    WorkspaceListFilesResult, WorkspaceMode,
};
use tempfile::tempdir;

use super::common::{test_config, wait_run_succeeded};

#[tokio::test]
async fn uds_handshake_streaming_single_compare_discuss_and_search()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let hello = client.hello("legato-test", "2.0.0-alpha.1").await?;
    assert!(hello.compatible);
    assert_eq!(hello.protocol_version, 2);

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Studio".to_owned(),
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
                title: "Zero-polling push verification".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let started: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Compare architecture options for daemon push streaming".to_owned(),
                shape: RunShape::Compare,
                agents: vec![
                    AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("claude-sonnet-4-6".to_owned()),
                        reasoning_effort: Some("high".to_owned()),
                        role_tag: None,
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                    AgentSelection {
                        agent_id: "codex".to_owned(),
                        model: Some("gpt-5.3-codex".to_owned()),
                        reasoning_effort: Some("medium".to_owned()),
                        role_tag: None,
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                ],
                isolation_mode: IsolationMode::DirectSnapshot,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: vec![],
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(started.nodes.len(), 2);

    let seen = wait_run_succeeded(&mut events, &started.run.id).await;
    let delta_chunks = seen
            .iter()
            .filter(|ev| {
                matches!(ev, PushEvent::RunDelta(d) if d.run_id == started.run.id && !d.chunk.is_empty())
            })
            .count();
    assert!(
        delta_chunks >= 4,
        "expected streaming deltas, got {delta_chunks}"
    );

    let snapshot: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    assert_eq!(snapshot.runs.len(), 1);
    assert!(snapshot.messages.len() >= 2);

    let search: ThreadSearchResult = client
        .call(
            "thread.search",
            &ThreadSearchParams {
                query: "streaming".to_owned(),
                limit: Some(10),
            },
        )
        .await?;
    assert!(!search.hits.is_empty());

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn live_context_spine_hot_resume_cross_agent_handoff_and_mcp_server()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("project");
    std::fs::create_dir_all(repo.join(".github/workflows"))?;
    std::fs::write(repo.join("AGENTS.md"), "Always avoid unwrap() in Rust.\n")?;
    std::fs::write(repo.join(".github/workflows/ci.yml"), "name: CI\n")?;
    std::fs::write(repo.join(".env"), "API_SECRET=topsecret\n")?;

    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "MyRepo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;

    // Verify safe file listing exposes `.github/workflows/ci.yml` and hides `.env`
    let files: WorkspaceListFilesResult = client
        .call(
            "workspace.list_files",
            &WorkspaceListFilesParams {
                workspace_id: ws.id.clone(),
                query: None,
                limit: Some(50),
            },
        )
        .await?;
    assert!(files.files.contains(&".github/workflows/ci.yml".to_owned()));
    assert!(!files.files.contains(&".env".to_owned()));

    // Seed a global rule so Context Spine injects it
    let _rule: RuleMemory = client
        .call(
            "rule.upsert",
            &RuleUpsertParams {
                id: None,
                scope: RuleScope::Global,
                scope_id: None,
                category: RuleCategory::Instruction,
                title: "Zero polling".to_owned(),
                content_md: "Use push events instead of setInterval.".to_owned(),
                pinned: true,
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
                title: "Claude -> Codex Handoff".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // Turn 1: Claude starts fresh
    let r1: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Update CI workflow for Rust checks".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("claude-sonnet-4-6".to_owned()),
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
                references: vec![EntityReference {
                    kind: ReferenceKind::File,
                    id: ".github/workflows/ci.yml".to_owned(),
                    label: ".github/workflows/ci.yml".to_owned(),
                }],
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let ev1 = wait_run_succeeded(&mut events, &r1.run.id).await;
    assert!(ev1.iter().any(|e| matches!(
        e,
        PushEvent::HandoffPrepared(h) if h.mode == HandoffMode::Fresh && h.rules_count >= 1
    )));

    // Turn 2: Same agent (Claude) -> HotResume using persisted native_bindings!
    let r2: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Add clippy step too".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("claude-sonnet-4-6".to_owned()),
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
                references: vec![],
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let ev2 = wait_run_succeeded(&mut events, &r2.run.id).await;
    assert!(ev2.iter().any(|e| matches!(
            e,
            PushEvent::HandoffPrepared(h) if h.mode == HandoffMode::HotResume && h.to_agent_id == "claude"
        )));

    // Turn 3: Switch to Codex -> CrossAgentPacket from Claude -> Codex!
    let r3: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Review Claude's CI workflow and fix issue #2".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "codex".to_owned(),
                    model: Some("gpt-5.3-codex".to_owned()),
                    reasoning_effort: Some("high".to_owned()),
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
                references: vec![],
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
                && h.from_agent_id.as_deref() == Some("claude")
                && h.to_agent_id == "codex"
                && h.rules_count >= 1
    )));

    // Verify Legato MCP Hub server protocol & built-in context tool invocation
    let init_resp = mcp::handle_mcp_request(
        &client,
        &serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    )
    .await
    .ok_or("missing init response")?;
    assert_eq!(
        init_resp
            .pointer("/result/serverInfo/name")
            .and_then(|v| v.as_str()),
        Some("legato_hub")
    );

    let tools_resp = mcp::handle_mcp_request(
        &client,
        &serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await
    .ok_or("missing tools/list response")?;
    let tools = tools_resp
        .pointer("/result/tools")
        .and_then(|v| v.as_array())
        .ok_or("missing tools array")?;
    assert_eq!(tools.len(), 12);
    assert!(
        tools
            .iter()
            .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("legato_delegate"))
    );
    assert!(
        tools
            .iter()
            .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("legato_read_artifact"))
    );
    assert!(
        tools
            .iter()
            .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("legato_remember"))
    );
    assert!(
        tools
            .iter()
            .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("legato_recall"))
    );
    assert!(
        tools
            .iter()
            .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("legato_list_memory"))
    );
    assert!(
        tools
            .iter()
            .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("skill_list"))
    );
    assert!(
        tools
            .iter()
            .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("skill_read"))
    );
    assert!(
        tools
            .iter()
            .any(|t| t.get("name").and_then(|n| n.as_str()) == Some("skill_files"))
    );

    let rules_call = mcp::handle_mcp_request(
        &client,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "legato_list_rules", "arguments": {} }
        }),
    )
    .await
    .ok_or("missing tool call response")?;
    let text = rules_call
        .pointer("/result/content/0/text")
        .and_then(|v| v.as_str())
        .ok_or("missing content text")?;
    assert!(text.contains("Zero polling"));

    // Verify Patch inline review comment + 1-click patch.dispatch_fix
    let patch = handle.state.store.create_patch(
            &r1.run.id,
            None,
            &thread.id,
            "CI update",
            "1 file changed",
            None,
            None,
            None,
            "--- a/.github/workflows/ci.yml\n+++ b/.github/workflows/ci.yml\n@@ -1,1 +1,1 @@\n-name: CI\n+name: CI v2\n",
            &[],
        )?;
    let comment: ReviewComment = client
        .call(
            "patch.comment",
            &PatchCommentParams {
                patch_id: patch.id.clone(),
                file_path: ".github/workflows/ci.yml".to_owned(),
                line_number: 1,
                body: "Please keep the original workflow name.".to_owned(),
                author: Some("user".to_owned()),
            },
        )
        .await?;
    let fix_run: RunStartResult = client
        .call(
            "patch.dispatch_fix",
            &PatchDispatchFixParams {
                patch_id: patch.id,
                comment_id: Some(comment.id),
                instruction: "Only fix this naming comment".to_owned(),
                agent: AgentSelection {
                    agent_id: "codex".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                },
            },
        )
        .await?;
    let fix_events = wait_run_succeeded(&mut events, &fix_run.run.id).await;
    assert!(fix_events.iter().any(|e| matches!(
        e,
        PushEvent::RunUpdated(r) if r.id == fix_run.run.id && r.status == RunStatus::Succeeded
    )));

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn dag_human_gate_pauses_and_resumes_on_approval() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Legato".to_owned(),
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
                workspace_id: ws.id,
                project_id: None,
                title: "DAG Gate Test".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    let yaml = r#"
name: Build Gate Deploy
description: Agent -> Command -> Gate -> Finalize
isolation: direct_snapshot
nodes:
  - id: draft
    kind: agent
    agent: claude
    prompt: Draft implementation plan
  - id: verify
    kind: command
    deps: [draft]
    command: echo "checks-green"
  - id: approve
    kind: gate
    deps: [verify]
    gate_prompt: Proceed to final summary?
  - id: wrapup
    kind: agent
    deps: [approve]
    agent: codex
    prompt: Summarize verified output
"#;

    let started: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id,
                prompt: "Execute DAG with human gate".to_owned(),
                shape: RunShape::Dag,
                agents: vec![],
                isolation_mode: IsolationMode::DirectSnapshot,
                workflow_yaml: Some(yaml.to_owned()),
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: vec![],
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(started.nodes.len(), 4);

    let mut pending_item = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while pending_item.is_none() && tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_seq, PushEvent::AttentionChanged(item)))) =
            tokio::time::timeout(Duration::from_secs(2), events.recv()).await
            && item.run_id.as_deref() == Some(started.run.id.as_str())
            && item.kind == AttentionKind::HumanGate
            && item.status == AttentionStatus::Pending
        {
            assert_eq!(item.workspace_name, "Legato");
            pending_item = Some(item);
        }
    }
    let item = pending_item.ok_or("human gate did not emit pending attention item")?;

    let resolved: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: item.id.clone(),
                expected_version: item.version,
                client_request_id: "req_gate_approve_1".to_owned(),
                action: AttentionDecisionAction::Allow,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: Some("LGTM".to_owned()),
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert!(!resolved.conflict);
    assert!(!resolved.idempotent_replay);
    assert_eq!(resolved.item.status, AttentionStatus::Resolved);

    // Idempotent replay with same client_request_id returns the exact resolved item without error.
    let replay: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: item.id.clone(),
                expected_version: item.version,
                client_request_id: "req_gate_approve_1".to_owned(),
                action: AttentionDecisionAction::Allow,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: Some("LGTM".to_owned()),
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert!(replay.idempotent_replay);
    assert_eq!(replay.item.status, AttentionStatus::Resolved);

    // Stale-version duplicate call with a new client_request_id returns conflict = true + latest item.
    let conflict: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: item.id,
                expected_version: item.version,
                client_request_id: "req_gate_approve_2".to_owned(),
                action: AttentionDecisionAction::Allow,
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
    assert!(conflict.conflict);
    assert_eq!(conflict.item.status, AttentionStatus::Resolved);

    let seen = wait_run_succeeded(&mut events, &started.run.id).await;
    assert!(seen.iter().any(|e| matches!(
        e,
        PushEvent::RunUpdated(r) if r.id == started.run.id && r.status == RunStatus::Succeeded
    )));

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn discuss_run_synthesizes_multiple_perspectives() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Design".to_owned(),
                root_path: tmp.path().display().to_string(),
                mode: WorkspaceMode::Calm,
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
                title: "Team discussion".to_owned(),
                mode: WorkspaceMode::Calm,
            },
        )
        .await?;

    let started: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id,
                prompt: "Brainstorm onboarding copy for everyday users".to_owned(),
                shape: RunShape::Discuss,
                agents: vec![
                    AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("UX".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                    AgentSelection {
                        agent_id: "codex".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("Engineer".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                ],
                isolation_mode: IsolationMode::DirectSnapshot,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: vec![],
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(started.nodes.len(), 3);
    assert_eq!(started.nodes[2].node_key, "synthesis");

    let seen = wait_run_succeeded(&mut events, &started.run.id).await;
    assert!(seen.iter().any(|e| matches!(
        e,
        PushEvent::RunUpdated(r) if r.id == started.run.id && r.status == RunStatus::Succeeded
    )));
    handle.shutdown().await;
    Ok(())
}
