pub mod adapter;
pub mod attention_bus;
pub mod auth_flow;
pub mod auto_routing;
pub mod catalog_probe;
pub mod client;
pub mod context_spine;
pub mod diff_hunks;
pub mod git_ops;
pub mod isolation;
pub mod mcp;
pub mod mcp_hub;
pub mod memory_sync;
mod perf_tests;
pub mod protocol_bridge;
pub mod router;
pub mod run_engine;
pub mod sandbox;
pub mod server;
pub mod skill_hub;
pub mod small_model;
pub mod terminal;
pub mod transport;
pub mod workflows;

pub use client::DaemonClient;
pub use server::{DaemonConfig, DaemonHandle, ServerError, start_server};

/// Semantic version string reported by `legatod` during `daemon.hello`.
pub const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use legato_protocol::{
        AgentSelection, AttentionDecisionAction, AttentionKind, AttentionResolveParams,
        AttentionResolveResult, AttentionStatus, DaemonStatus, EntityReference, ErrorCode,
        FilePatchPick, FuseStrategy, GitCommitParams, GitCommitResult, GitGenerateCommitParams,
        GitGenerateCommitResult, GitStageParams, GitStatusParams, GitStatusSummary, HandoffMode,
        IsolationMode, PatchApplyHunksParams, PatchApplyStatus, PatchCommentParams,
        PatchDispatchFixParams, PatchGetDiffParams, PatchGetDiffResult, PushEvent, ReferenceKind,
        ReviewComment, RpcRequest, RuleCategory, RuleMemory, RulePromoteFromRunParams, RuleScope,
        RuleUpsertParams, RunCrossDiscussParams, RunFuseParams, RunFuseResult,
        RunInviteAgentParams, RunShape, RunStartParams, RunStartResult, RunStatus, TerminalBlock,
        TerminalRunParams, TerminalTroubleshootParams, Thread, ThreadCreateParams,
        ThreadGetParams, ThreadSearchParams, ThreadSearchResult, ThreadSnapshot, WireFrame,
        WorkflowDef, WorkflowNode, WorkflowRenderYamlParams, WorkflowRenderYamlResult,
        WorkflowSaveRepoParams, WorkflowSaveRepoResult, WorkflowTemplatesParams,
        WorkflowTemplatesResult, Workspace, WorkspaceCreateParams, WorkspaceListFilesParams,
        WorkspaceListFilesResult, WorkspaceMode, WorkspaceReadFileParams, WorkspaceReadFileResult,
        WorkspaceWriteFileParams, WorkspaceWriteFileResult,
    };
    use tempfile::tempdir;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    use super::*;

    fn test_config(dir: &std::path::Path, ws_port: Option<u16>) -> DaemonConfig {
        DaemonConfig {
            home_dir: dir.to_path_buf(),
            socket_path: dir.join("legatod.sock"),
            db_path: dir.join("legato.sqlite3"),
            ws_port,
            allow_mock_fallback: true,
            live_cli_execution: false,
            mock_chunk_delay: Duration::from_millis(2),
        }
    }

    async fn wait_run_succeeded(
        events: &mut tokio::sync::broadcast::Receiver<(u64, PushEvent)>,
        run_id: &str,
    ) -> Vec<PushEvent> {
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_seq, ev))) =
                tokio::time::timeout(Duration::from_secs(2), events.recv()).await
            {
                let done = matches!(
                    &ev,
                    PushEvent::RunUpdated(r) if r.id == run_id && r.status == RunStatus::Succeeded
                );
                seen.push(ev);
                if done {
                    return seen;
                }
            }
        }
        seen
    }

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
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: Some("gpt-5.3-codex".to_owned()),
                            reasoning_effort: Some("medium".to_owned()),
                            role_tag: None,
                            binding_override: None,
                        },
                    ],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: vec![],
                    excluded_memory_ids: Vec::new(),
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
                    thread_id: thread.id.clone(),
                    prompt: "Update CI workflow for Rust checks".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("claude-sonnet-4-6".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: vec![EntityReference {
                        kind: ReferenceKind::File,
                        id: ".github/workflows/ci.yml".to_owned(),
                        label: ".github/workflows/ci.yml".to_owned(),
                    }],
                    excluded_memory_ids: Vec::new(),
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
                    thread_id: thread.id.clone(),
                    prompt: "Add clippy step too".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("claude-sonnet-4-6".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: vec![],
                    excluded_memory_ids: Vec::new(),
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
                    thread_id: thread.id.clone(),
                    prompt: "Review Claude's CI workflow and fix issue #2".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "codex".to_owned(),
                        model: Some("gpt-5.3-codex".to_owned()),
                        reasoning_effort: Some("high".to_owned()),
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: vec![],
                    excluded_memory_ids: Vec::new(),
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
        assert_eq!(tools.len(), 10);
        assert!(tools.iter().any(|t| t.get("name").and_then(|n| n.as_str()) == Some("legato_remember")));
        assert!(tools.iter().any(|t| t.get("name").and_then(|n| n.as_str()) == Some("legato_recall")));
        assert!(tools.iter().any(|t| t.get("name").and_then(|n| n.as_str()) == Some("legato_list_memory")));
        assert!(tools.iter().any(|t| t.get("name").and_then(|n| n.as_str()) == Some("skill_list")));
        assert!(tools.iter().any(|t| t.get("name").and_then(|n| n.as_str()) == Some("skill_read")));
        assert!(tools.iter().any(|t| t.get("name").and_then(|n| n.as_str()) == Some("skill_files")));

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
    async fn dag_human_gate_pauses_and_resumes_on_approval()
    -> Result<(), Box<dyn std::error::Error>> {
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
                    thread_id: thread.id,
                    prompt: "Execute DAG with human gate".to_owned(),
                    shape: RunShape::Dag,
                    agents: vec![],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: Some(yaml.to_owned()),
                    workflow_def_id: None,
                    permission_mode: None,
                    references: vec![],
                    excluded_memory_ids: Vec::new(),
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
    async fn loopback_ws_requires_token_and_graceful_upgrade_shutdown_works()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let handle = start_server(test_config(tmp.path(), Some(0))).await?;
        let ws_url = handle.ws_url.clone().ok_or("missing ws_url")?;
        let ws_token = handle.ws_token.clone().ok_or("missing ws_token")?;

        let unauth = connect_async(&ws_url).await;
        assert!(unauth.is_err(), "unauthenticated WS connection must fail");

        let authed_url = format!("{ws_url}?token={ws_token}");
        let (mut ws, _resp) = connect_async(&authed_url).await?;
        let req = RpcRequest::new("ws_1", "daemon.status", serde_json::json!({}));
        ws.send(WsMessage::Text(serde_json::to_string(&req)?.into()))
            .await?;

        let frame_text = match tokio::time::timeout(Duration::from_secs(2), ws.next()).await? {
            Some(Ok(WsMessage::Text(txt))) => txt.to_string(),
            other => return Err(format!("unexpected ws frame: {other:?}").into()),
        };
        let frame: WireFrame = serde_json::from_str(&frame_text)?;
        match frame {
            WireFrame::Response { response } => {
                let status: DaemonStatus =
                    serde_json::from_value(response.result.ok_or("missing result")?)?;
                assert_eq!(status.protocol_version, 2);
            }
            WireFrame::Push { .. } => return Err("expected response frame".into()),
        }

        let client = DaemonClient::connect(&handle.socket_path).await?;
        let mismatch = client
            .call::<_, legato_protocol::DaemonHelloResult>(
                "daemon.hello",
                &legato_protocol::DaemonHelloParams {
                    client_name: "legacy-client".to_owned(),
                    client_version: "0.21.0".to_owned(),
                    protocol_version: 1,
                },
            )
            .await;
        assert!(matches!(
            mismatch,
            Err(err) if err.code == ErrorCode::ProtocolMismatch
        ));

        let shut = client
            .shutdown_for_upgrade(Some("test upgrade".to_owned()), Some(500))
            .await?;
        assert!(shut.accepted);
        tokio::time::timeout(Duration::from_secs(2), handle.wait()).await?;
        Ok(())
    }

    #[tokio::test]
    async fn discuss_run_synthesizes_multiple_perspectives()
    -> Result<(), Box<dyn std::error::Error>> {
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
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: None,
                            reasoning_effort: None,
                            role_tag: Some("Engineer".to_owned()),
                            binding_override: None,
                        },
                    ],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: vec![],
                    excluded_memory_ids: Vec::new(),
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

    #[tokio::test]
    async fn m2_compare_cross_discuss_mix_by_file_hunk_apply_and_safe_edit()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".github/workflows"))?;
        std::fs::write(
            repo.join("arch.rs"),
            "fn part_a() {\n    let x = 1;\n}\n\n\n\n\n\n\nfn part_b() {\n    let y = 1;\n}\n",
        )?;
        std::fs::write(repo.join("tests.rs"), "fn test_old() { assert!(true); }\n")?;
        std::fs::write(repo.join(".github/workflows/ci.yml"), "name: CI\n")?;
        std::fs::write(repo.join(".env"), "SECRET=keep_out\n")?;

        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "test@legato.local"],
            vec!["config", "user.name", "Legato Test"],
            vec!["add", "arch.rs", "tests.rs", ".github/workflows/ci.yml"],
            vec!["commit", "-q", "-m", "initial"],
        ] {
            let st = std::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .status()?;
            assert!(st.success());
        }

        let handle = start_server(test_config(tmp.path(), None)).await?;
        let client = DaemonClient::connect(&handle.socket_path).await?;
        let mut events = client.subscribe();

        let ws: Workspace = client
            .call(
                "workspace.create",
                &WorkspaceCreateParams {
                    name: "FlagshipRepo".to_owned(),
                    root_path: repo.display().to_string(),
                    mode: WorkspaceMode::Engineering,
                    default_isolation: IsolationMode::WorktreeCow,
                },
            )
            .await?;

        // 1. Safe workspace inline read/write allows `.github/**` and blocks `.env`
        let written: WorkspaceWriteFileResult = client
            .call(
                "workspace.write_file",
                &WorkspaceWriteFileParams {
                    workspace_id: ws.id.clone(),
                    rel_path: ".github/workflows/ci.yml".to_owned(),
                    content: "name: CI v2\n".to_owned(),
                    worktree_path: None,
                },
            )
            .await?;
        assert_eq!(written.bytes_written, 12);
        let read_back: WorkspaceReadFileResult = client
            .call(
                "workspace.read_file",
                &WorkspaceReadFileParams {
                    workspace_id: ws.id.clone(),
                    rel_path: ".github/workflows/ci.yml".to_owned(),
                    worktree_path: None,
                },
            )
            .await?;
        assert_eq!(read_back.content, "name: CI v2\n");
        let blocked = client
            .call::<_, WorkspaceReadFileResult>(
                "workspace.read_file",
                &WorkspaceReadFileParams {
                    workspace_id: ws.id.clone(),
                    rel_path: ".env".to_owned(),
                    worktree_path: None,
                },
            )
            .await;
        assert!(matches!(blocked, Err(err) if err.code == ErrorCode::Unauthorized));

        let thread: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    workspace_id: ws.id,
                    project_id: None,
                    title: "Compare -> Cross-Discuss -> MixByFile -> Hunk Apply".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;

        // 2. Compare run creates isolated per-candidate worktrees
        let compare: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thread.id.clone(),
                    prompt: "Refactor architecture and tests".to_owned(),
                    shape: RunShape::Compare,
                    agents: vec![
                        AgentSelection {
                            agent_id: "claude".to_owned(),
                            model: None,
                            reasoning_effort: None,
                            role_tag: Some("Architect".to_owned()),
                            binding_override: None,
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: None,
                            reasoning_effort: None,
                            role_tag: Some("Tester".to_owned()),
                            binding_override: None,
                        },
                    ],
                    isolation_mode: IsolationMode::WorktreeCow,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: vec![],
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &compare.run.id).await;
        let nodes = handle.state.store.list_run_nodes_for_run(&compare.run.id)?;
        assert_eq!(nodes.len(), 2);
        assert!(nodes[0].worktree_path.is_some());
        assert!(nodes[1].worktree_path.is_some());
        assert_ne!(nodes[0].worktree_path, nodes[1].worktree_path);

        // 3. One-click Cross-Discuss from Compare + Invite 3rd agent + Promote Decision
        let discussed: RunStartResult = client
            .call(
                "run.cross_discuss",
                &RunCrossDiscussParams {
                    source_run_id: compare.run.id.clone(),
                    focus_prompt: Some("Critique modularity and edge cases".to_owned()),
                    agents: vec![],
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &discussed.run.id).await;
        assert_eq!(discussed.run.shape, RunShape::Discuss);

        let invited: RunStartResult = client
            .call(
                "run.invite_agent",
                &RunInviteAgentParams {
                    source_run_id: compare.run.id.clone(),
                    agent: AgentSelection {
                        agent_id: "agy".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("Challenger".to_owned()),
                        binding_override: None,
                    },
                    prompt: None,
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &invited.run.id).await;

        let promoted: RuleMemory = client
            .call(
                "rule.promote_from_run",
                &RulePromoteFromRunParams {
                    run_id: discussed.run.id.clone(),
                    title: "Adopt modular architecture + strict tests".to_owned(),
                    scope: RuleScope::Thread,
                    scope_id: Some(thread.id.clone()),
                    excerpt: None,
                },
            )
            .await?;
        assert_eq!(promoted.category, RuleCategory::Decision);
        assert_eq!(
            promoted.source_run_id.as_deref(),
            Some(discussed.run.id.as_str())
        );

        // 4. MixByFile Fuse: pick `arch.rs` from Candidate A + `tests.rs` from Candidate B
        let diff_a = "\
diff --git a/arch.rs b/arch.rs
--- a/arch.rs
+++ b/arch.rs
@@ -1,3 +1,3 @@
 fn part_a() {
-    let x = 1;
+    let x = 10;
 }
@@ -10,3 +10,3 @@
 fn part_b() {
-    let y = 1;
+    let y = 20;
 }
";
        let diff_b = "\
diff --git a/tests.rs b/tests.rs
--- a/tests.rs
+++ b/tests.rs
@@ -1,1 +1,1 @@
-fn test_old() { assert!(true); }
+fn test_new() { assert_eq!(10 + 20, 30); }
";
        let patch_a = handle.state.store.create_patch(
            &compare.run.id,
            Some(&nodes[0].id),
            &thread.id,
            "Candidate A (Claude)",
            "arch.rs modified",
            None,
            None,
            None,
            diff_a,
            &[],
        )?;
        let patch_b = handle.state.store.create_patch(
            &compare.run.id,
            Some(&nodes[1].id),
            &thread.id,
            "Candidate B (Codex)",
            "tests.rs modified",
            None,
            None,
            None,
            diff_b,
            &[],
        )?;

        let fused: RunFuseResult = client
            .call(
                "run.fuse",
                &RunFuseParams {
                    source_run_id: compare.run.id.clone(),
                    strategy: FuseStrategy::MixByFile,
                    adopt_patch_id: None,
                    file_picks: vec![
                        FilePatchPick {
                            file_path: "arch.rs".to_owned(),
                            patch_id: patch_a.id.clone(),
                        },
                        FilePatchPick {
                            file_path: "tests.rs".to_owned(),
                            patch_id: patch_b.id.clone(),
                        },
                    ],
                    synthesizer: None,
                    instructions: None,
                    apply_immediately: false,
                },
            )
            .await?;
        let fused_patch = fused.patch.ok_or("missing fused patch")?;
        assert_eq!(fused_patch.files_changed.len(), 2);

        // 5. Hunk-level selective apply: inspect hunks and apply ONLY arch.rs#1 (y = 20) + tests.rs#0
        let diff_res: PatchGetDiffResult = client
            .call(
                "patch.get_diff",
                &PatchGetDiffParams {
                    patch_id: fused_patch.id.clone(),
                },
            )
            .await?;
        assert_eq!(diff_res.files.len(), 2);
        assert_eq!(diff_res.files[0].hunks.len(), 2);

        let hunk_applied: legato_protocol::Patch = client
            .call(
                "patch.apply_hunks",
                &PatchApplyHunksParams {
                    patch_id: fused_patch.id,
                    hunk_ids: vec!["arch.rs#1".to_owned(), "tests.rs#0".to_owned()],
                },
            )
            .await?;
        assert_eq!(hunk_applied.apply_status, PatchApplyStatus::Applied);

        let arch_final = std::fs::read_to_string(repo.join("arch.rs"))?;
        assert!(
            arch_final.contains("let x = 1;"),
            "unselected hunk #0 must remain untouched"
        );
        assert!(
            arch_final.contains("let y = 20;"),
            "selected hunk #1 must be applied"
        );
        let tests_final = std::fs::read_to_string(repo.join("tests.rs"))?;
        assert!(tests_final.contains("test_new"));

        // 6. Linear Shift+Cmd+Enter batch approval (`allow_similar` via AttentionBus two-phase waiters)
        let (a1, rx1) = handle
            .state
            .attention
            .raise_blocking_with_waiter(
                legato_db::NewAttentionItem {
                    kind: AttentionKind::Permission,
                    workspace_id: thread.workspace_id.clone(),
                    workspace_name: "FlagshipRepo".to_owned(),
                    thread_id: thread.id.clone(),
                    thread_title: thread.title.clone(),
                    run_id: Some(compare.run.id.clone()),
                    node_id: None,
                    agent_id: Some("claude".to_owned()),
                    slot_key: None,
                    slot_label: None,
                    group_key: Some(compare.run.id.clone()),
                    title: "Run cargo test".to_owned(),
                    question: "Allow running cargo test".to_owned(),
                    consequence: "Executes test suite".to_owned(),
                    evidence_json: "{}".to_owned(),
                    options: Vec::new(),
                    original_input: "Test batch".to_owned(),
                    summary: None,
                    summary_state: legato_protocol::AttentionSummaryState::None,
                    resolver_ref: None,
                },
                false,
            )
            .await?;
        let (a2, rx2) = handle
            .state
            .attention
            .raise_blocking_with_waiter(
                legato_db::NewAttentionItem {
                    kind: AttentionKind::Permission,
                    workspace_id: thread.workspace_id.clone(),
                    workspace_name: "FlagshipRepo".to_owned(),
                    thread_id: thread.id.clone(),
                    thread_title: thread.title.clone(),
                    run_id: Some(compare.run.id.clone()),
                    node_id: None,
                    agent_id: Some("claude".to_owned()),
                    slot_key: None,
                    slot_label: None,
                    group_key: Some(compare.run.id.clone()),
                    title: "Run cargo clippy".to_owned(),
                    question: "Allow running cargo clippy".to_owned(),
                    consequence: "Executes clippy".to_owned(),
                    evidence_json: "{}".to_owned(),
                    options: Vec::new(),
                    original_input: "Test batch".to_owned(),
                    summary: None,
                    summary_state: legato_protocol::AttentionSummaryState::None,
                    resolver_ref: None,
                },
                false,
            )
            .await?;
        tokio::spawn(async move {
            if let Ok(env) = rx1.await {
                let _ = env.ack_tx.send(Ok(legato_protocol::NoteDeliveryMode::None));
            }
        });
        tokio::spawn(async move {
            if let Ok(env) = rx2.await {
                let _ = env.ack_tx.send(Ok(legato_protocol::NoteDeliveryMode::None));
            }
        });

        let batch_res: AttentionResolveResult = client
            .call(
                "attention.resolve",
                &AttentionResolveParams {
                    item_id: a1.id,
                    expected_version: a1.version,
                    client_request_id: "req_batch_similar_1".to_owned(),
                    action: AttentionDecisionAction::AllowSimilar,
                    selected_option_ids: Vec::new(),
                    answer_text: None,
                    note: None,
                    chosen_node_id: None,
                    decided_by: None,
                },
            )
            .await?;
        assert_eq!(batch_res.auto_resolved_ids, vec![a2.id]);
        // Only the Compare run's CandidatePick (if still open) may remain; zero Permission items remain!
        let remaining_perms = handle
            .state
            .attention
            .list(&legato_protocol::AttentionListParams {
                lane: Some(legato_protocol::AttentionLane::Actionable),
                ..Default::default()
            })?
            .items
            .into_iter()
            .filter(|i| i.kind == AttentionKind::Permission)
            .count();
        assert_eq!(remaining_perms, 0);

        handle.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn m3_repo_workflows_parallel_dag_osc133_terminal_redaction_and_minimal_git()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo)?;
        std::fs::write(repo.join("README.md"), "# Legato Test Repo\n")?;

        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "test@legato.local"],
            vec!["config", "user.name", "Legato Test"],
            vec!["add", "README.md"],
            vec!["commit", "-q", "-m", "initial"],
        ] {
            let st = std::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .status()?;
            assert!(st.success());
        }

        let handle = start_server(test_config(tmp.path(), None)).await?;
        let client = DaemonClient::connect(&handle.socket_path).await?;
        let mut events = client.subscribe();

        let ws: Workspace = client
            .call(
                "workspace.create",
                &WorkspaceCreateParams {
                    name: "M3Repo".to_owned(),
                    root_path: repo.display().to_string(),
                    mode: WorkspaceMode::Engineering,
                    default_isolation: IsolationMode::DirectSnapshot,
                },
            )
            .await?;
        let thread: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    workspace_id: ws.id.clone(),
                    project_id: None,
                    title: "M3 Verification".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;

        // 1. Bidirectional Canvas -> YAML render + Save to `.legato/workflows/parallel-ci.yaml`
        let rendered: WorkflowRenderYamlResult = client
            .call(
                "workflow.render_yaml",
                &WorkflowRenderYamlParams {
                    workflow: WorkflowDef {
                        name: "Parallel CI".to_owned(),
                        description: "Run two sibling commands in parallel then summarize"
                            .to_owned(),
                        isolation: IsolationMode::ReadOnly,
                        nodes: vec![
                            WorkflowNode {
                                id: "check_a".to_owned(),
                                kind: legato_protocol::NodeKind::Command,
                                label: Some("Check A".to_owned()),
                                deps: vec![],
                                agent: None,
                                model: None,
                                prompt: None,
                                command: Some("echo ok-a".to_owned()),
                                gate_prompt: None,
                            },
                            WorkflowNode {
                                id: "check_b".to_owned(),
                                kind: legato_protocol::NodeKind::Command,
                                label: Some("Check B".to_owned()),
                                deps: vec![],
                                agent: None,
                                model: None,
                                prompt: None,
                                command: Some("echo ok-b".to_owned()),
                                gate_prompt: None,
                            },
                            WorkflowNode {
                                id: "summary".to_owned(),
                                kind: legato_protocol::NodeKind::Agent,
                                label: Some("Triage".to_owned()),
                                deps: vec!["check_a".to_owned(), "check_b".to_owned()],
                                agent: Some("claude".to_owned()),
                                model: None,
                                prompt: Some("Summarize parallel checks".to_owned()),
                                command: None,
                                gate_prompt: None,
                            },
                        ],
                    },
                },
            )
            .await?;
        assert!(rendered.validation.valid);

        let saved_repo: WorkflowSaveRepoResult = client
            .call(
                "workflow.save_repo",
                &WorkflowSaveRepoParams {
                    workspace_id: ws.id.clone(),
                    slug: "parallel-ci".to_owned(),
                    yaml_source: rendered.yaml_source.clone(),
                },
            )
            .await?;
        assert_eq!(saved_repo.rel_path, ".legato/workflows/parallel-ci.yaml");
        assert!(repo.join(&saved_repo.rel_path).is_file());

        let templates: WorkflowTemplatesResult = client
            .call(
                "workflow.templates",
                &WorkflowTemplatesParams {
                    workspace_id: Some(ws.id.clone()),
                },
            )
            .await?;
        assert!(templates.templates.len() >= 4);
        assert!(
            templates
                .templates
                .iter()
                .any(|t| t.source == "repo" && t.name == "Parallel CI")
        );

        // Execute parallel layer DAG
        let dag_run: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thread.id.clone(),
                    prompt: "Run Parallel CI".to_owned(),
                    shape: RunShape::Dag,
                    agents: vec![],
                    isolation_mode: IsolationMode::ReadOnly,
                    permission_mode: None,
                    workflow_yaml: Some(rendered.yaml_source),
                    workflow_def_id: None,
                    references: vec![],
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let dag_events = wait_run_succeeded(&mut events, &dag_run.run.id).await;
        assert!(dag_events.iter().any(|e| matches!(
            e,
            PushEvent::RunUpdated(r) if r.id == dag_run.run.id && r.status == RunStatus::Succeeded
        )));

        // 2. OSC-133 Terminal run with secret leak -> Troubleshoot auto-redacts API keys!
        let block: TerminalBlock = client
            .call(
                "terminal.run",
                &TerminalRunParams {
                    workspace_id: ws.id.clone(),
                    command: "echo 'OPENAI_API_KEY=sk-proj-supersecret1234567890' && echo 'compile failed at main.rs:9' && exit 2".to_owned(),
                },
            )
            .await?;

        let mut completed_block = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while completed_block.is_none() && tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_seq, PushEvent::TerminalBlockUpdated(b)))) =
                tokio::time::timeout(Duration::from_secs(2), events.recv()).await
                && b.id == block.id
                && !b.running
            {
                completed_block = Some(b);
            }
        }
        let finished = completed_block.ok_or("terminal block did not complete")?;
        assert_eq!(finished.exit_code, Some(2));

        let trouble: RunStartResult = client
            .call(
                "terminal.troubleshoot",
                &TerminalTroubleshootParams {
                    block_id: block.id,
                    thread_id: thread.id.clone(),
                    agent: AgentSelection {
                        agent_id: "codex".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    },
                    extra_note: None,
                },
            )
            .await?;
        assert!(!trouble.run.prompt.contains("sk-proj-supersecret"));
        assert!(trouble.run.prompt.contains("[REDACTED]"));
        assert!(trouble.run.prompt.contains("compile failed at main.rs:9"));
        let _ = wait_run_succeeded(&mut events, &trouble.run.id).await;

        // 3. Minimal Git: status -> stage `.legato/workflows/parallel-ci.yaml` -> silent generate commit -> commit!
        let msg_count_before = handle.state.store.list_messages(&thread.id)?.len();
        let st1: GitStatusSummary = client
            .call(
                "git.status",
                &GitStatusParams {
                    workspace_id: ws.id.clone(),
                },
            )
            .await?;
        assert!(st1.is_repo);
        assert!(
            st1.files
                .iter()
                .any(|f| f.path == ".legato/workflows/parallel-ci.yaml")
        );

        let st2: GitStatusSummary = client
            .call(
                "git.stage",
                &GitStageParams {
                    workspace_id: ws.id.clone(),
                    paths: vec![".legato/workflows/parallel-ci.yaml".to_owned()],
                    stage: true,
                },
            )
            .await?;
        assert!(
            st2.files
                .iter()
                .any(|f| f.path == ".legato/workflows/parallel-ci.yaml" && f.staged)
        );

        let generated: GitGenerateCommitResult = client
            .call(
                "git.generate_commit",
                &GitGenerateCommitParams {
                    workspace_id: ws.id.clone(),
                },
            )
            .await?;
        assert_eq!(generated.staged_files, 1);
        assert!(generated.message.contains("parallel-ci.yaml"));
        // Verify silent commit generation NEVER polluted the chat thread!
        assert_eq!(
            handle.state.store.list_messages(&thread.id)?.len(),
            msg_count_before
        );

        let committed: GitCommitResult = client
            .call(
                "git.commit",
                &GitCommitParams {
                    workspace_id: ws.id.clone(),
                    message: generated.message,
                },
            )
            .await?;
        assert!(!committed.commit_sha.is_empty());

        let st3: GitStatusSummary = client
            .call(
                "git.status",
                &GitStatusParams {
                    workspace_id: ws.id,
                },
            )
            .await?;
        assert!(st3.files.is_empty());

        handle.shutdown().await;
        Ok(())
    }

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
                    let body = r#"{"object":"list","data":[{"id":"claude-relay-pro"},{"id":"deepseek-r1"}]}"#;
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

        let listed: ProviderListResult =
            client.call("provider.list", &serde_json::json!({})).await?;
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

    impl crate::adapter::AgentAdapter for ScriptedFailAdapter {
        fn id(&self) -> &str {
            &self.info.id
        }

        fn info(&self) -> legato_protocol::AgentInfo {
            self.info.clone()
        }

        fn run_streaming(
            &self,
            req: crate::adapter::AdapterRunRequest,
            _chunks: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> crate::adapter::BoxFuture<'_, Result<crate::adapter::AdapterRunOutput, legato_protocol::RpcError>>
        {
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
            AutoRoutingResetCooldownParams, AutoRoutingSetParams, ExecutionFailureKind,
            ExecutionSlot, FailoverPolicyMode, RunHandoffContinueParams,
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
                },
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
        };
        let codex_slot = ExecutionSlot {
            id: "slot_codex".to_owned(),
            label: Some("Codex CLI · 官方登录".to_owned()),
            agent_id: "codex".to_owned(),
            binding: AgentBinding::NativeOfficial,
            model: Some("gpt-5.3-codex".to_owned()),
            enabled: true,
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
        assert_eq!(saved.config.failover_policy, FailoverPolicyMode::SmartTiered);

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
                    thread_id: thread.id.clone(),
                    prompt: "请做一次架构 review".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "auto".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
        assert!(saw_auto_handoff, "expected automatic failover handoff receipt");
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
                    thread_id: thread.id.clone(),
                    prompt: "请修改代码文件".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
        assert!(cont_done, "expected handoff_continue run to succeed on Codex");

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
                    thread_id: thread.id.clone(),
                    prompt: "Turn 1 on official subscription".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("claude-sonnet-4-6".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: Some(AgentBinding::NativeOfficial),
                    }],
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
                    thread_id: thread.id.clone(),
                    prompt: "Turn 2 still official".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("claude-sonnet-4-6".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: Some(AgentBinding::NativeOfficial),
                    }],
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
                    }],
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
                    }],
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
                    }],
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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

    #[derive(Debug)]
    struct ScriptedAttentionAdapter {
        info: legato_protocol::AgentInfo,
        allow_bypass: bool,
        summary_mode: std::sync::Arc<std::sync::atomic::AtomicU8>, // 0 = valid JSON, 1 = invalid garbage, 2 = error
    }

    impl crate::adapter::AgentAdapter for ScriptedAttentionAdapter {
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
            req: crate::adapter::AdapterRunRequest,
            chunks: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> futures_util::future::BoxFuture<
            '_,
            Result<crate::adapter::AdapterRunOutput, legato_protocol::RpcError>,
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
                    return Ok(crate::adapter::AdapterRunOutput {
                        full_text: text,
                        tokens_in: 12,
                        tokens_out: 24,
                        native_session_id: None,
                        stderr_diagnostics: None,
                    });
                }
                if req.role_label == "LegatoBypassAsk" {
                    let ans = format!("Bypass read-only answer from {}: checked safely.", self.info.id);
                    let _ = chunks.send(ans.clone());
                    return Ok(crate::adapter::AdapterRunOutput {
                        full_text: ans,
                        tokens_in: 8,
                        tokens_out: 16,
                        native_session_id: Some("bypass_session_MUST_NOT_BE_SAVED".to_owned()),
                        stderr_diagnostics: None,
                    });
                }
                let text = format!("Primary work done by {} for: {}", self.info.id, req.prompt);
                let _ = chunks.send(text.clone());
                Ok(crate::adapter::AdapterRunOutput {
                    full_text: text,
                    tokens_in: 10,
                    tokens_out: 20,
                    native_session_id: Some(format!("native_sid_{}", self.info.id)),
                    stderr_diagnostics: None,
                })
            })
        }
    }

    fn make_test_agent_info(id: &str) -> legato_protocol::AgentInfo {
        legato_protocol::AgentInfo {
            id: id.to_owned(),
            display_name: id.to_owned(),
            binary_name: id.to_owned(),
            availability: legato_protocol::AgentAvailability::Ready,
            version: Some("1.0".to_owned()),
            auth_source: Some("official_oauth".to_owned()),
            default_model: Some("test-model".to_owned()),
            models: vec!["test-model".to_owned()],
            model_catalog: Vec::new(),
            reasoning_efforts: vec!["medium".to_owned()],
            auth_methods: Vec::new(),
            active_binding: Some(legato_protocol::AgentBinding::NativeOfficial),
            capabilities: legato_protocol::AgentCapabilities {
                streaming: true,
                native_session_resume: true,
                tool_permissions: true,
                structured_diff: true,
                vision: false,
                cost_reporting: false,
            },
            install_hint: None,
            login_hint: None,
            diagnostics: None,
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
                    workspace_id: ws.id.clone(),
                    project_id: None,
                    title: "All Kinds Test".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;

        let baseline_status: DaemonStatus = client.call("daemon.status", &serde_json::json!({})).await?;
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
        assert_eq!(list_all.actionable_count, 5, "only blocking items count toward badge");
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
                        answer_text: if idx == 0 { Some("批准并选择方案 A".to_owned()) } else { None },
                        note: Some("批准（即使写批准，显式点拒绝也必须拒绝）".to_owned()),
                        chosen_node_id: None,
                        decided_by: None,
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
            assert!(ev.seq > prev_seq, "replayed events must be strictly monotonic");
            prev_seq = ev.seq;
            if matches!(ev.event, PushEvent::AttentionChanged(_)) {
                attention_events += 1;
            }
        }
        assert!(attention_events >= 10, "expected durable replay of attention events, got {attention_events}");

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
                    thread_id: thread.id.clone(),
                    prompt: "Run restartable DAG".to_owned(),
                    shape: RunShape::Dag,
                    agents: Vec::new(),
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: Some(yaml.to_owned()),
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
        handle.state.agents.register_custom(std::sync::Arc::new(ScriptedAttentionAdapter {
            info: make_test_agent_info("claude"),
            allow_bypass: true,
            summary_mode: std::sync::Arc::clone(&summary_mode),
        }));
        handle.state.agents.register_custom(std::sync::Arc::new(ScriptedAttentionAdapter {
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
                    thread_id: thread.id.clone(),
                    prompt: "Initial analysis".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("test-model".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
            .call("thread.get", &ThreadGetParams { thread_id: thread.id.clone() })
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
        handle.state.agents.register_custom(std::sync::Arc::new(ScriptedAttentionAdapter {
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
                    thread_id: thread.id,
                    prompt: "Refactor error handling".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("test-model".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
        let failed_item = failed_item.ok_or("expected summary_state == Failed when model returned non-JSON")?;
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
        let summary = ready_item.summary.ok_or("missing AttentionSummary payload")?;
        assert_eq!(summary.headline, "claude summary ready");
        assert_eq!(summary.outcome, legato_protocol::AttentionSummaryOutcome::Succeeded);
        assert_eq!(summary.generated_by_agent.as_deref(), Some("claude"));

        // Also verify failover-chain summary retry: when primary `claude` errors on summary,
        // the next slot in `auto_routing.failover_chain` (`codex`) generates the JSON summary!
        let codex_summary_mode = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        handle.state.agents.register_custom(std::sync::Arc::new(ScriptedAttentionAdapter {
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
                    thread_id: ready_item.thread_id,
                    prompt: "Add metrics endpoint".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("test-model".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::ReadOnly,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    permission_mode: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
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
                },
            )
            .await?;
        assert_eq!(
            r_queued.item.decision.as_ref().map(|d| d.note_delivery),
            Some(legato_protocol::NoteDeliveryMode::QueuedAsNextMessage)
        );

        // Verify the supplementary note was dispatched as a user message in the thread!
        let snap: ThreadSnapshot = client
            .call("thread.get", &ThreadGetParams { thread_id: thread.id })
            .await?;
        assert!(
            snap.messages
                .iter()
                .any(|m| m.content_md.contains("Follow-up instruction sent as next message")),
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

    impl crate::adapter::AgentAdapter for ParallelInteractiveAdapter {
        fn id(&self) -> &str {
            &self.info.id
        }

        fn info(&self) -> legato_protocol::AgentInfo {
            self.info.clone()
        }

        fn run_streaming(
            &self,
            req: crate::adapter::AdapterRunRequest,
            chunks: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> crate::adapter::BoxFuture<
            '_,
            Result<crate::adapter::AdapterRunOutput, legato_protocol::RpcError>,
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
                    return Ok(crate::adapter::AdapterRunOutput {
                        full_text: payload,
                        tokens_in: 12,
                        tokens_out: 18,
                        native_session_id: None,
                        stderr_diagnostics: None,
                    });
                }
                if req.role_label == "LegatoBypassAsk" {
                    assert_eq!(
                        req.isolation_mode,
                        IsolationMode::ReadOnly,
                        "bypass follow-up must strictly run read-only"
                    );
                    let reply = format!("Bypass answer from {agent_id}: only modifies {target_file}.");
                    return Ok(crate::adapter::AdapterRunOutput {
                        full_text: reply,
                        tokens_in: 8,
                        tokens_out: 10,
                        native_session_id: Some("bypass_sid_must_not_persist".to_owned()),
                        stderr_diagnostics: None,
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
                        let (decision, ack_tx) = crate::protocol_bridge::request_attention_decision(
                            &ctx,
                            AttentionKind::Permission,
                            format!("Write {target_file}"),
                            format!("{agent_id} wants to write {target_file}"),
                            "Modifies workspace file".to_owned(),
                            serde_json::json!({"tool_name":"Write","file_path":target_file}).to_string(),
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
                        Ok(crate::adapter::AdapterRunOutput {
                            full_text: reply,
                            tokens_in: 30,
                            tokens_out: 20,
                            native_session_id: Some(format!("{agent_id}_native_sid_1")),
                            stderr_diagnostics: None,
                        })
                    }
                    "question" => {
                        let (decision, ack_tx) = crate::protocol_bridge::request_attention_decision(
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
                        Ok(crate::adapter::AdapterRunOutput {
                            full_text: reply,
                            tokens_in: 25,
                            tokens_out: 15,
                            native_session_id: Some(format!("{agent_id}_native_sid_1")),
                            stderr_diagnostics: None,
                        })
                    }
                    _ => {
                        let (decision, ack_tx) = crate::protocol_bridge::request_attention_decision(
                            &ctx,
                            AttentionKind::Permission,
                            format!("Write {target_file}"),
                            format!("{agent_id} wants to write {target_file}"),
                            "Modifies workspace file".to_owned(),
                            serde_json::json!({"tool_name":"Write","file_path":target_file}).to_string(),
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
                        Ok(crate::adapter::AdapterRunOutput {
                            full_text: reply,
                            tokens_in: 18,
                            tokens_out: 9,
                            native_session_id: Some(format!("{agent_id}_native_sid_1")),
                            stderr_diagnostics: None,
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
            AttentionAskParams, AttentionAskResult, AttentionAskStatus, AttentionItem,
            AttentionLane, AttentionListParams, AttentionListResult, AttentionMarkReadParams,
            AttentionSummaryState, EventsReplayParams, EventsReplayResult, PermissionMode,
            RunStartResult,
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
            },
            install_hint: None,
            login_hint: None,
            diagnostics: None,
        };

        handle.state.agents.register_custom(Arc::new(ParallelInteractiveAdapter {
            info: mk_info("claude", "Claude Code"),
            mode: "perm_write",
            target_file: "claude_parallel.txt",
        }));
        handle.state.agents.register_custom(Arc::new(ParallelInteractiveAdapter {
            info: mk_info("codex", "Codex CLI"),
            mode: "question",
            target_file: "unused.txt",
        }));
        handle.state.agents.register_custom(Arc::new(ParallelInteractiveAdapter {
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
                        thread_id: thr.id.clone(),
                        prompt: prompt.to_owned(),
                        shape: RunShape::Single,
                        agents: vec![AgentSelection {
                            agent_id: agent.to_owned(),
                            model: Some("default".to_owned()),
                            reasoning_effort: None,
                            role_tag: None,
                            binding_override: None,
                        }],
                        isolation_mode: IsolationMode::DirectSnapshot,
                        permission_mode: Some(PermissionMode::Ask),
                        workflow_yaml: None,
                        workflow_def_id: None,
                        references: Vec::new(),
                        excluded_memory_ids: Vec::new(),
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
            .call("thread.get", &ThreadGetParams { thread_id: thr_a.id.clone() })
            .await?;
        assert!(snap_a.messages.iter().any(|m| m.tag.as_deref() == Some("followup_question")));
        assert!(snap_a.messages.iter().any(|m| m.tag.as_deref() == Some("followup_answer")));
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

    #[tokio::test]
    async fn memory_p0_workspace_isolation_all_seven_harnesses_undo_and_hot_resume_delta()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::{Arc, Mutex};

        use crate::adapter::{AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture};
        use legato_protocol::{
            AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, MemoryDeleteParams,
            MemoryDeleteResult, MemoryItem, MemoryKind, MemoryListParams, MemoryListResult,
            MemoryPreviewInjectionParams, MemoryPreviewInjectionResult,
            MemoryResolveSuggestionParams, MemoryRevisionsParams, MemoryRevisionsResult,
            MemoryScope, MemorySource, MemoryState, MemoryStorage, MemoryUndoParams,
            MemoryUndoResult, MemoryUpsertParams, RpcError,
        };

        #[derive(Debug, Clone)]
        struct CapturedCall {
            agent_id: String,
            resume_session_id: Option<String>,
            system_context: Option<String>,
        }

        #[derive(Debug)]
        struct ContextCaptureAdapter {
            info: AgentInfo,
            calls: Arc<Mutex<Vec<CapturedCall>>>,
        }

        impl AgentAdapter for ContextCaptureAdapter {
            fn id(&self) -> &str {
                &self.info.id
            }

            fn info(&self) -> AgentInfo {
                self.info.clone()
            }

            fn run_streaming(
                &self,
                req: AdapterRunRequest,
                chunk_tx: tokio::sync::mpsc::UnboundedSender<String>,
            ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
                let agent_id = self.info.id.clone();
                let calls = Arc::clone(&self.calls);
                Box::pin(async move {
                    if req.role_label == "LegatoHiddenSummary" {
                        let payload = serde_json::json!({
                            "headline": format!("{agent_id} ok"),
                            "summary": format!("summary by {agent_id}"),
                            "outcome": "succeeded",
                            "next_steps": []
                        })
                        .to_string();
                        return Ok(AdapterRunOutput {
                            full_text: payload,
                            native_session_id: None,
                            tokens_in: 4,
                            tokens_out: 4,
                            stderr_diagnostics: None,
                        });
                    }
                    if let Ok(mut guard) = calls.lock() {
                        guard.push(CapturedCall {
                            agent_id: agent_id.clone(),
                            resume_session_id: req.resume_session_id.clone(),
                            system_context: req.system_context.clone(),
                        });
                    }
                    let reply = format!("ack:{agent_id}");
                    let _ = chunk_tx.send(reply.clone());
                    Ok(AdapterRunOutput {
                        full_text: reply,
                        native_session_id: Some(format!("sid_{agent_id}")),
                        tokens_in: 12,
                        tokens_out: 6,
                        stderr_diagnostics: None,
                    })
                })
            }
        }

        let dir = tempdir()?;
        let ws_a_dir = dir.path().join("ws_alpha");
        let ws_b_dir = dir.path().join("ws_beta");
        std::fs::create_dir_all(&ws_a_dir)?;
        std::fs::create_dir_all(&ws_b_dir)?;

        let handle = start_server(test_config(dir.path(), None)).await?;

        let captured = Arc::new(Mutex::new(Vec::<CapturedCall>::new()));
        let seven_harnesses = ["claude", "codex", "agy", "kimi", "opencode", "pi", "dsh"];
        for agent_id in seven_harnesses {
            handle.state.agents.register_custom(Arc::new(ContextCaptureAdapter {
                info: AgentInfo {
                    id: agent_id.to_owned(),
                    display_name: agent_id.to_owned(),
                    binary_name: agent_id.to_owned(),
                    availability: AgentAvailability::Ready,
                    version: Some("mock-1.0".to_owned()),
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
                    },
                    install_hint: None,
                    login_hint: None,
                    diagnostics: None,
                },
                calls: Arc::clone(&captured),
            }));
        }

        let client = DaemonClient::connect(&handle.socket_path).await?;
        let mut events = client.subscribe();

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

        // Create Personal rule, Workspace A rule, Workspace B rule (strictly isolated!)
        let personal_rule: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Personal,
                    workspace_id: None,
                    kind: MemoryKind::Rule,
                    storage: Some(MemoryStorage::Local),
                    content_md: "PERSONAL_RULE_TOKEN_9001: Always answer concisely in Chinese"
                        .to_owned(),
                    source: None,
                },
            )
            .await?;
        let alpha_rule: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws_a.id.clone()),
                    kind: MemoryKind::Rule,
                    storage: Some(MemoryStorage::Local),
                    content_md: "ALPHA_RULE_TOKEN_9002: Use pnpm instead of npm".to_owned(),
                    source: None,
                },
            )
            .await?;
        let _beta_rule: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws_b.id.clone()),
                    kind: MemoryKind::Rule,
                    storage: Some(MemoryStorage::Local),
                    content_md: "BETA_SECRET_RULE_9003: Use cargo nextest only".to_owned(),
                    source: None,
                },
            )
            .await?;

        // Insert a Suggested memory in Workspace A -> MUST NOT be injected until accepted!
        let suggested = handle
            .state
            .store
            .create_suggested_memory(
                MemoryScope::Workspace,
                Some(&ws_a.id),
                MemoryKind::Rule,
                "UNACCEPTED_SUGGESTION_9004: Never inject before click",
                MemorySource::AgentSuggested {
                    agent_id: "claude".to_owned(),
                    run_id: "run_prev".to_owned(),
                    thread_id: "thr_prev".to_owned(),
                },
                Some("run_prev"),
            )?
            .ok_or("expected suggested item")?;
        assert_eq!(suggested.state, MemoryState::Suggested);

        // Verify ALL 7 Harnesses receive Personal + Alpha rules, NEVER Beta, NEVER unaccepted suggestion!
        for agent_id in seven_harnesses {
            let thr: Thread = client
                .call(
                    "thread.create",
                    &ThreadCreateParams {
                        workspace_id: ws_a.id.clone(),
                        project_id: None,
                        title: format!("Inject test {agent_id}"),
                        mode: WorkspaceMode::Engineering,
                    },
                )
                .await?;
            let started: RunStartResult = client
                .call(
                    "run.start",
                    &RunStartParams {
                        thread_id: thr.id.clone(),
                        prompt: "Check workspace setup".to_owned(),
                        shape: RunShape::Single,
                        agents: vec![AgentSelection {
                            agent_id: agent_id.to_owned(),
                            model: Some("default".to_owned()),
                            reasoning_effort: None,
                            role_tag: None,
                            binding_override: None,
                        }],
                        isolation_mode: IsolationMode::DirectSnapshot,
                        permission_mode: None,
                        workflow_yaml: None,
                        workflow_def_id: None,
                        references: Vec::new(),
                        excluded_memory_ids: Vec::new(),
                    },
                )
                .await?;
            let evs = wait_run_succeeded(&mut events, &started.run.id).await;
            let receipt = evs
                .iter()
                .find_map(|e| match e {
                    PushEvent::HandoffPrepared(h) if h.run_id == started.run.id => Some(h),
                    _ => None,
                })
                .ok_or("missing HandoffPrepared")?;
            assert!(receipt.memory_ids.contains(&personal_rule.id));
            assert!(receipt.memory_ids.contains(&alpha_rule.id));
            assert!(!receipt.memory_ids.contains(&suggested.id));

            let last_call = captured
                .lock()
                .map_err(|_| "mutex poisoned")?
                .iter()
                .rev()
                .find(|c| c.agent_id == agent_id)
                .cloned()
                .ok_or("missing captured call")?;
            let ctx = last_call.system_context.unwrap_or_default();
            assert!(
                ctx.contains("PERSONAL_RULE_TOKEN_9001"),
                "harness {agent_id} missing personal rule: {ctx}"
            );
            assert!(
                ctx.contains("ALPHA_RULE_TOKEN_9002"),
                "harness {agent_id} missing workspace A rule: {ctx}"
            );
            assert!(
                !ctx.contains("BETA_SECRET_RULE_9003"),
                "harness {agent_id} leaked workspace B rule!"
            );
            assert!(
                !ctx.contains("UNACCEPTED_SUGGESTION_9004"),
                "harness {agent_id} injected unaccepted suggestion!"
            );
        }

        // Verify Workspace B run gets Personal + Beta ONLY, NEVER Alpha!
        let thr_b: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    workspace_id: ws_b.id.clone(),
                    project_id: None,
                    title: "Beta isolation test".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;
        let run_b: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thr_b.id.clone(),
                    prompt: "Run tests".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &run_b.run.id).await;
        let beta_ctx = captured
            .lock()
            .map_err(|_| "mutex poisoned")?
            .last()
            .and_then(|c| c.system_context.clone())
            .unwrap_or_default();
        assert!(beta_ctx.contains("PERSONAL_RULE_TOKEN_9001"));
        assert!(beta_ctx.contains("BETA_SECRET_RULE_9003"));
        assert!(!beta_ctx.contains("ALPHA_RULE_TOKEN_9002"));

        // Verify HotResume delta injection (B5): mid-thread add rule -> next HotResume turn gets delta!
        let thr_hot: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    workspace_id: ws_a.id.clone(),
                    project_id: None,
                    title: "Hot resume delta test".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;
        let turn1: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thr_hot.id.clone(),
                    prompt: "Turn 1".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &turn1.run.id).await;

        // Add a brand-new rule mid-thread while session is hot!
        let mid_rule: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws_a.id.clone()),
                    kind: MemoryKind::Rule,
                    storage: Some(MemoryStorage::Local),
                    content_md: "HOT_RESUME_DELTA_RULE_9005: Do not touch runtime/".to_owned(),
                    source: None,
                },
            )
            .await?;

        // Turn 2 (same agent -> HotResume): MUST receive delta system_context!
        let turn2: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thr_hot.id.clone(),
                    prompt: "Turn 2".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let evs_t2 = wait_run_succeeded(&mut events, &turn2.run.id).await;
        assert!(evs_t2.iter().any(|e| matches!(
            e,
            PushEvent::HandoffPrepared(h) if h.run_id == turn2.run.id && h.mode == HandoffMode::HotResume
        )));
        let call_t2 = captured
            .lock()
            .map_err(|_| "mutex poisoned")?
            .last()
            .cloned()
            .ok_or("missing turn 2 call")?;
        assert_eq!(call_t2.resume_session_id.as_deref(), Some("sid_claude"));
        let delta_ctx = call_t2.system_context.unwrap_or_default();
        assert!(
            delta_ctx.contains("HOT_RESUME_DELTA_RULE_9005"),
            "HotResume turn 2 missing mid-thread delta rule: {delta_ctx}"
        );

        // Turn 3 with NO changes -> zero-overhead HotResume (system_context == None)!
        let turn3: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thr_hot.id.clone(),
                    prompt: "Turn 3".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &turn3.run.id).await;
        let call_t3 = captured
            .lock()
            .map_err(|_| "mutex poisoned")?
            .last()
            .cloned()
            .ok_or("missing turn 3 call")?;
        assert!(
            call_t3.system_context.is_none(),
            "unchanged HotResume turn should send zero system_context overhead"
        );

        // Verify edit + undo rollback, delete + undo restore, revisions, preview_injection & resolve_suggestion RPCs
        let edited: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: Some(mid_rule.id.clone()),
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws_a.id.clone()),
                    kind: MemoryKind::Rule,
                    storage: Some(MemoryStorage::Local),
                    content_md: "EDITED_CONTENT_9006".to_owned(),
                    source: None,
                },
            )
            .await?;
        assert_eq!(edited.content_md, "EDITED_CONTENT_9006");

        let revs: MemoryRevisionsResult = client
            .call(
                "memory.revisions",
                &MemoryRevisionsParams {
                    memory_id: mid_rule.id.clone(),
                },
            )
            .await?;
        assert_eq!(revs.revisions.len(), 2);

        let undone_edit: MemoryUndoResult = client
            .call(
                "memory.undo",
                &MemoryUndoParams {
                    id: mid_rule.id.clone(),
                },
            )
            .await?;
        assert!(!undone_edit.restored_from_archive);
        assert!(undone_edit.item.content_md.contains("HOT_RESUME_DELTA_RULE_9005"));

        let del: MemoryDeleteResult = client
            .call(
                "memory.delete",
                &MemoryDeleteParams {
                    id: mid_rule.id.clone(),
                },
            )
            .await?;
        assert!(del.deleted);

        let restored: MemoryUndoResult = client
            .call(
                "memory.undo",
                &MemoryUndoParams {
                    id: mid_rule.id.clone(),
                },
            )
            .await?;
        assert!(restored.restored_from_archive);
        assert_eq!(restored.item.state, MemoryState::Active);

        // Accept suggestion -> now appears in preview_injection!
        let accepted: MemoryItem = client
            .call(
                "memory.resolve_suggestion",
                &MemoryResolveSuggestionParams {
                    id: suggested.id.clone(),
                    accept: true,
                    scope: None,
                    workspace_id: None,
                    kind: None,
                    storage: None,
                    content_md: None,
                    replace_memory_id: None,
                },
            )
            .await?;
        assert_eq!(accepted.state, MemoryState::Active);

        let preview: MemoryPreviewInjectionResult = client
            .call(
                "memory.preview_injection",
                &MemoryPreviewInjectionParams {
                    thread_id: Some(thr_hot.id.clone()),
                    workspace_id: None,
                    agent_id: Some("claude".to_owned()),
                    prompt: "Check setup".to_owned(),
                    excluded_memory_ids: vec![alpha_rule.id.clone()],
                },
            )
            .await?;
        assert!(preview.rules.iter().any(|r| r.id == accepted.id));
        assert!(!preview.rules.iter().any(|r| r.id == alpha_rule.id));

        let listed: MemoryListResult = client
            .call(
                "memory.list",
                &MemoryListParams {
                    scope: Some(MemoryScope::Workspace),
                    workspace_id: Some(ws_a.id.clone()),
                    kind: None,
                    state: Some(MemoryState::Active),
                    query: Some("pnpm".to_owned()),
                },
            )
            .await?;
        assert_eq!(listed.items.len(), 1);
        assert_eq!(listed.items[0].id, alpha_rule.id);

        handle.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn memory_p1_agents_md_sync_watcher_dual_docs_budget_and_import_scan()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::{Arc, Mutex};

        use crate::adapter::{AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture};
        use crate::memory_sync::{LEGATO_BLOCK_BEGIN_LINE, LEGATO_BLOCK_END_LINE};
        use legato_protocol::{
            AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, MemoryImportApplyItem,
            MemoryImportApplyParams, MemoryImportApplyResult, MemoryImportScanParams,
            MemoryImportScanResult, MemoryItem, MemoryKind, MemoryListParams, MemoryListResult,
            MemoryPreviewInjectionParams, MemoryPreviewInjectionResult, MemoryScope, MemoryState,
            MemoryStorage, MemoryUpsertParams, RpcError,
        };

        type CapturedCtxLog = Arc<Mutex<Vec<(String, Option<String>)>>>;

        #[derive(Debug)]
        struct CaptureCtx {
            info: AgentInfo,
            last_ctx: CapturedCtxLog,
        }

        impl AgentAdapter for CaptureCtx {
            fn id(&self) -> &str {
                &self.info.id
            }
            fn info(&self) -> AgentInfo {
                self.info.clone()
            }
            fn run_streaming(
                &self,
                req: AdapterRunRequest,
                chunk_tx: tokio::sync::mpsc::UnboundedSender<String>,
            ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
                let id = self.info.id.clone();
                let store = Arc::clone(&self.last_ctx);
                Box::pin(async move {
                    if req.role_label == "LegatoHiddenSummary" {
                        return Ok(AdapterRunOutput {
                            full_text: r#"{"headline":"ok","summary":"ok","outcome":"succeeded","next_steps":[]}"#.to_owned(),
                            native_session_id: None,
                            tokens_in: 2,
                            tokens_out: 2,
                            stderr_diagnostics: None,
                        });
                    }
                    if let Ok(mut g) = store.lock() {
                        g.push((id.clone(), req.system_context.clone()));
                    }
                    let _ = chunk_tx.send("done".to_owned());
                    Ok(AdapterRunOutput {
                        full_text: "done".to_owned(),
                        native_session_id: Some(format!("s_{id}")),
                        tokens_in: 5,
                        tokens_out: 5,
                        stderr_diagnostics: None,
                    })
                })
            }
        }

        let dir = tempdir()?;
        let ws_dir = dir.path().join("repo_p1");
        std::fs::create_dir_all(ws_dir.join(".cursor/rules"))?;
        let agents_header = "# Hand-Written Repo Guide\n\nKeep this header byte-for-byte intact!\n";
        std::fs::write(ws_dir.join("AGENTS.md"), agents_header)?;
        std::fs::write(
            ws_dir.join("CLAUDE.md"),
            "# Claude Notes\n- CLAUDE_DOC_SENTINEL_777: Keep modules small\n",
        )?;
        std::fs::write(
            ws_dir.join(".cursor/rules/style.mdc"),
            "---\ndescription: Style\n---\n- CURSOR_IMPORT_SENTINEL_888: Always format SQL\n",
        )?;

        let handle = start_server(test_config(dir.path(), None)).await?;
        let captured = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
        for id in ["claude", "codex"] {
            handle.state.agents.register_custom(Arc::new(CaptureCtx {
                info: AgentInfo {
                    id: id.to_owned(),
                    display_name: id.to_owned(),
                    binary_name: id.to_owned(),
                    availability: AgentAvailability::Ready,
                    version: Some("1.0".to_owned()),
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
                    },
                    install_hint: None,
                    login_hint: None,
                    diagnostics: None,
                },
                last_ctx: Arc::clone(&captured),
            }));
        }

        let client = DaemonClient::connect(&handle.socket_path).await?;
        let mut events = client.subscribe();

        let ws: Workspace = client
            .call(
                "workspace.create",
                &WorkspaceCreateParams {
                    name: "RepoP1".to_owned(),
                    root_path: ws_dir.display().to_string(),
                    mode: WorkspaceMode::Engineering,
                    default_isolation: IsolationMode::DirectSnapshot,
                },
            )
            .await?;

        // 1. Save SharedAgentsMd rule -> written into AGENTS.md managed block, outside header byte-identical!
        let shared_rule: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws.id.clone()),
                    kind: MemoryKind::Rule,
                    storage: Some(MemoryStorage::SharedAgentsMd),
                    content_md: "SHARED_BLOCK_RULE_101: Use pnpm everywhere".to_owned(),
                    source: None,
                },
            )
            .await?;
        assert_eq!(shared_rule.storage, MemoryStorage::SharedAgentsMd);
        let on_disk = std::fs::read_to_string(ws_dir.join("AGENTS.md"))?;
        assert!(on_disk.starts_with(agents_header));
        assert!(on_disk.contains(LEGATO_BLOCK_BEGIN_LINE));
        assert!(on_disk.contains("- SHARED_BLOCK_RULE_101: Use pnpm everywhere"));
        assert!(on_disk.contains(LEGATO_BLOCK_END_LINE));

        // 2. Verify BOTH AGENTS.md and CLAUDE.md are discovered, and SharedAgentsMd isn't duplicated for Codex
        let thr_claude: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    workspace_id: ws.id.clone(),
                    project_id: None,
                    title: "Claude dual doc".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;
        let run_c: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thr_claude.id.clone(),
                    prompt: "Check docs".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &run_c.run.id).await;
        let claude_ctx = captured
            .lock()
            .map_err(|_| "poison")?
            .last()
            .and_then(|(_, c)| c.clone())
            .unwrap_or_default();
        assert!(claude_ctx.contains("SHARED_BLOCK_RULE_101"));
        assert!(claude_ctx.contains("Keep this header byte-for-byte intact!"));
        assert!(claude_ctx.contains("CLAUDE_DOC_SENTINEL_777"));

        let thr_codex: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    workspace_id: ws.id.clone(),
                    project_id: None,
                    title: "Codex dedup".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;
        let run_x: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thr_codex.id.clone(),
                    prompt: "Check docs".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "codex".to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let evs_x = wait_run_succeeded(&mut events, &run_x.run.id).await;
        let codex_receipt = evs_x
            .iter()
            .find_map(|e| match e {
                PushEvent::HandoffPrepared(h) if h.run_id == run_x.run.id => Some(h),
                _ => None,
            })
            .ok_or("missing codex receipt")?;
        // Receipt still reports the shared rule as active for UI visibility
        assert!(codex_receipt.memory_ids.contains(&shared_rule.id));
        let codex_ctx = captured
            .lock()
            .map_err(|_| "poison")?
            .last()
            .and_then(|(_, c)| c.clone())
            .unwrap_or_default();
        // Codex reads AGENTS.md natively -> no duplicate under "## Rules (Always Apply)"
        assert!(!codex_ctx.contains("## Rules (Always Apply)"));

        // 3. External edit to AGENTS.md managed block -> watcher pushes MemoryUpdated and memory.list reflects it!
        let edited_disk = on_disk.replace(
            "- SHARED_BLOCK_RULE_101: Use pnpm everywhere",
            "- SHARED_BLOCK_RULE_101: Use pnpm everywhere\n- EXTERNAL_GIT_PULL_RULE_202: Never touch legacy/",
        );
        std::fs::write(ws_dir.join("AGENTS.md"), &edited_disk)?;
        let mut saw_memory_push = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_, PushEvent::MemoryUpdated(ev)))) =
                tokio::time::timeout(Duration::from_millis(200), events.recv()).await
                && ev.workspace_id.as_deref() == Some(ws.id.as_str())
            {
                saw_memory_push = true;
                break;
            }
        }
        assert!(
            saw_memory_push,
            "external edit to AGENTS.md must emit PushEvent::MemoryUpdated"
        );
        let after_sync: MemoryListResult = client
            .call(
                "memory.list",
                &MemoryListParams {
                    scope: Some(MemoryScope::Workspace),
                    workspace_id: Some(ws.id.clone()),
                    kind: Some(MemoryKind::Rule),
                    state: Some(MemoryState::Active),
                    query: None,
                },
            )
            .await?;
        assert!(
            after_sync
                .items
                .iter()
                .any(|i| i.content_md.contains("EXTERNAL_GIT_PULL_RULE_202"))
        );

        // 4. First-run import scan & apply (read-only on source files!)
        let scan: MemoryImportScanResult = client
            .call(
                "memory.import_scan",
                &MemoryImportScanParams {
                    workspace_id: Some(ws.id.clone()),
                },
            )
            .await?;
        let cursor_cand = scan
            .candidates
            .iter()
            .find(|c| c.content_md.contains("CURSOR_IMPORT_SENTINEL_888"))
            .cloned()
            .ok_or("missing cursor import candidate")?;
        let applied: MemoryImportApplyResult = client
            .call(
                "memory.import_apply",
                &MemoryImportApplyParams {
                    workspace_id: Some(ws.id.clone()),
                    items: vec![MemoryImportApplyItem {
                        scope: cursor_cand.scope,
                        workspace_id: Some(ws.id.clone()),
                        kind: cursor_cand.kind,
                        storage: Some(MemoryStorage::Local),
                        content_md: cursor_cand.content_md.clone(),
                        source_path: cursor_cand.source_path.clone(),
                    }],
                },
            )
            .await?;
        assert_eq!(applied.imported.len(), 1);

        // 5. 55+ memories -> preview_injection stays within budget and ranks prompt-relevant first!
        for idx in 0..55 {
            let _: MemoryItem = client
                .call(
                    "memory.upsert",
                    &MemoryUpsertParams {
                        id: None,
                        scope: MemoryScope::Workspace,
                        workspace_id: Some(ws.id.clone()),
                        kind: MemoryKind::Memory,
                        storage: Some(MemoryStorage::Local),
                        content_md: format!("Background memo #{idx} regarding unrelated CSS spacing"),
                        source: None,
                    },
                )
                .await?;
        }
        let target: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws.id.clone()),
                    kind: MemoryKind::Memory,
                    storage: Some(MemoryStorage::Local),
                    content_md: "Daemon database migrations live in crates/legato-db/src/store.rs"
                        .to_owned(),
                    source: None,
                },
            )
            .await?;
        let preview: MemoryPreviewInjectionResult = client
            .call(
                "memory.preview_injection",
                &MemoryPreviewInjectionParams {
                    thread_id: None,
                    workspace_id: Some(ws.id.clone()),
                    agent_id: Some("claude".to_owned()),
                    prompt: "Where do legato-db database migrations live?".to_owned(),
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        assert!(preview.memories.len() <= 8);
        assert!(preview.memories_tokens_est <= 1500);
        assert_eq!(preview.memories.first().map(|m| m.id.as_str()), Some(target.id.as_str()));

        handle.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn memory_p3_mcp_remember_recall_no_silent_activation_and_cli_export()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::adapter::{AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture};
        use crate::mcp_hub::RunMcpRegistration;
        use crate::memory_sync::export_memory_to_cli;
        use legato_protocol::{
            AgentInfo, McpBridgeRpcParams, McpBridgeRpcResult, MemoryExportToCliParams, MemoryItem,
            MemoryKind, MemoryResolveSuggestionParams, MemoryScope, MemoryState, MemoryStorage,
            MemoryUpsertParams, RpcError,
        };
        use std::sync::{Arc, Mutex};

        type CapturedCtxLog = Arc<Mutex<Vec<(String, Option<String>)>>>;

        #[derive(Debug)]
        struct CaptureCtxP3 {
            info: AgentInfo,
            last_ctx: CapturedCtxLog,
        }

        impl AgentAdapter for CaptureCtxP3 {
            fn id(&self) -> &str {
                &self.info.id
            }
            fn info(&self) -> AgentInfo {
                self.info.clone()
            }
            fn run_streaming(
                &self,
                req: AdapterRunRequest,
                chunk_tx: tokio::sync::mpsc::UnboundedSender<String>,
            ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
                let id = self.info.id.clone();
                let store = Arc::clone(&self.last_ctx);
                Box::pin(async move {
                    if req.role_label == "LegatoHiddenSummary" {
                        return Ok(AdapterRunOutput {
                            full_text: r#"{"headline":"ok","summary":"ok","outcome":"succeeded","next_steps":[]}"#.to_owned(),
                            native_session_id: None,
                            tokens_in: 2,
                            tokens_out: 2,
                            stderr_diagnostics: None,
                        });
                    }
                    if let Ok(mut g) = store.lock() {
                        g.push((id.clone(), req.system_context.clone()));
                    }
                    let _ = chunk_tx.send("done".to_owned());
                    Ok(AdapterRunOutput {
                        full_text: "done".to_owned(),
                        native_session_id: Some(format!("s_p3_{id}")),
                        tokens_in: 5,
                        tokens_out: 5,
                        stderr_diagnostics: None,
                    })
                })
            }
        }

        let tmp = tempdir()?;
        let ws_a_dir = tmp.path().join("ws_a");
        let ws_b_dir = tmp.path().join("ws_b");
        let fake_home = tmp.path().join("fake_home");
        std::fs::create_dir_all(&ws_a_dir)?;
        std::fs::create_dir_all(&ws_b_dir)?;
        std::fs::create_dir_all(fake_home.join(".claude"))?;
        std::fs::create_dir_all(fake_home.join(".codex"))?;
        let orig_claude_md = "# User Claude Global Notes\nKeep verbatim!\n";
        std::fs::write(fake_home.join(".claude/CLAUDE.md"), orig_claude_md)?;

        let cfg = DaemonConfig {
            home_dir: tmp.path().join("legato_home"),
            socket_path: tmp.path().join("legatod.sock"),
            db_path: tmp.path().join("legato.sqlite3"),
            ws_port: None,
            allow_mock_fallback: true,
            live_cli_execution: false,
            mock_chunk_delay: Duration::ZERO,
        };
        let handle = start_server(cfg).await?;
        let mut events = handle.state.events_tx.subscribe();

        let captured: CapturedCtxLog = Arc::new(Mutex::new(Vec::new()));
        let harnesses = ["claude", "codex", "agy", "kimi", "opencode", "pi", "dsh"];
        for h in harnesses {
            handle.state.agents.register_custom(Arc::new(CaptureCtxP3 {
                info: make_test_agent_info(h),
                last_ctx: Arc::clone(&captured),
            }));
        }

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
                    workspace_id: ws_a.id.clone(),
                    project_id: None,
                    title: "Alpha MCP".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;
        let thr_b: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    workspace_id: ws_b.id.clone(),
                    project_id: None,
                    title: "Beta MCP".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;

        // Seed an active workspace A rule (which will later be replaced on conflict) and a personal rule.
        let old_pkg_rule: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws_a.id.clone()),
                    kind: MemoryKind::Rule,
                    storage: Some(MemoryStorage::Local),
                    content_md: "OLD_PKG_RULE: Use npm for builds".to_owned(),
                    source: None,
                },
            )
            .await?;
        let personal_rule: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Personal,
                    workspace_id: None,
                    kind: MemoryKind::Rule,
                    storage: Some(MemoryStorage::Local),
                    content_md: "PERSONAL_STYLE_RULE: Reply concisely".to_owned(),
                    source: None,
                },
            )
            .await?;

        // Register run sessions for Workspace A and Workspace B inside McpHub.
        let inj_a = handle
            .state
            .mcp_hub
            .prepare_run_injection(RunMcpRegistration {
                workspace_id: ws_a.id.clone(),
                workspace_name: ws_a.name.clone(),
                workspace_root: ws_a_dir.clone(),
                thread_id: thr_a.id.clone(),
                thread_title: thr_a.title.clone(),
                run_id: "run_mcp_a_1".to_owned(),
                node_id: "node_a_1".to_owned(),
                agent_id: "claude".to_owned(),
                slot_key: None,
                slot_label: None,
                original_input: "Investigate package manager".to_owned(),
                gateway_target_id: None,
                gateway_model: None,
                socket_path: handle.socket_path.clone(),
                hub_binary_override: None,
                user_home_override: Some(fake_home.clone()),
                carry_over_grants: None,
            })
            .await;
        let inj_b = handle
            .state
            .mcp_hub
            .prepare_run_injection(RunMcpRegistration {
                workspace_id: ws_b.id.clone(),
                workspace_name: ws_b.name.clone(),
                workspace_root: ws_b_dir.clone(),
                thread_id: thr_b.id.clone(),
                thread_title: thr_b.title.clone(),
                run_id: "run_mcp_b_1".to_owned(),
                node_id: "node_b_1".to_owned(),
                agent_id: "codex".to_owned(),
                slot_key: None,
                slot_label: None,
                original_input: "Inspect beta".to_owned(),
                gateway_target_id: None,
                gateway_model: None,
                socket_path: handle.socket_path.clone(),
                hub_binary_override: None,
                user_home_override: Some(fake_home.clone()),
                carry_over_grants: None,
            })
            .await;

        // 1. tools/list exposes legato_remember, legato_recall, legato_list_memory, legato_list_rules
        let list_res: McpBridgeRpcResult = client
            .call(
                "mcp.bridge_rpc",
                &McpBridgeRpcParams {
                    run_token: Some(inj_a.run_token.clone()),
                    request: serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/list",
                        "params": {}
                    }),
                },
            )
            .await?;
        let tools_arr = list_res
            .response
            .as_ref()
            .and_then(|r| r.pointer("/result/tools"))
            .and_then(serde_json::Value::as_array)
            .ok_or("missing tools/list array")?;
        let tool_names: Vec<&str> = tools_arr
            .iter()
            .filter_map(|t| t.get("name").and_then(serde_json::Value::as_str))
            .collect();
        assert!(tool_names.contains(&"legato_remember"));
        assert!(tool_names.contains(&"legato_recall"));
        assert!(tool_names.contains(&"legato_list_memory"));
        assert!(tool_names.contains(&"legato_list_rules"));

        // 2. legato_remember creates ONLY Suggested (NEVER Active), emits MemorySuggested, deduplicates & caps at 3/run.
        let remember_call = |id: u64, content: &str, kind: &str| McpBridgeRpcParams {
            run_token: Some(inj_a.run_token.clone()),
            request: serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": "legato_remember",
                    "arguments": {
                        "content": content,
                        "scope_hint": "workspace",
                        "kind_hint": kind
                    }
                }
            }),
        };

        let parse_tool_json = |res: &McpBridgeRpcResult| -> Result<serde_json::Value, Box<dyn std::error::Error>> {
            let txt = res
                .response
                .as_ref()
                .and_then(|r| r.pointer("/result/content/0/text"))
                .and_then(serde_json::Value::as_str)
                .ok_or("missing MCP tool text content")?;
            Ok(serde_json::from_str(txt)?)
        };

        let r1: McpBridgeRpcResult = client
            .call(
                "mcp.bridge_rpc",
                &remember_call(2, "SUGGESTED_PNPM_SECRET_999: Use pnpm instead of npm", "rule"),
            )
            .await?;
        let r1_json = parse_tool_json(&r1)?;
        assert_eq!(r1_json.get("status").and_then(serde_json::Value::as_str), Some("suggested"));
        assert_eq!(r1_json.get("active").and_then(serde_json::Value::as_bool), Some(false));
        let suggested_id = r1_json
            .pointer("/item/id")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing suggested item id")?
            .to_owned();
        assert_eq!(
            r1_json.pointer("/item/state").and_then(serde_json::Value::as_str),
            Some("suggested")
        );

        // Verify PushEvent::MemorySuggested arrived on the event bus.
        let mut saw_suggested_push = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_, PushEvent::MemorySuggested(item)))) =
                tokio::time::timeout(Duration::from_millis(150), events.recv()).await
                && item.id == suggested_id
            {
                assert_eq!(item.state, MemoryState::Suggested);
                saw_suggested_push = true;
                break;
            }
        }
        assert!(saw_suggested_push, "legato_remember must emit PushEvent::MemorySuggested");

        // Duplicate suggestion is skipped.
        let r_dup: McpBridgeRpcResult = client
            .call(
                "mcp.bridge_rpc",
                &remember_call(3, "SUGGESTED_PNPM_SECRET_999: Use pnpm instead of npm", "rule"),
            )
            .await?;
        assert_eq!(
            parse_tool_json(&r_dup)?.get("status").and_then(serde_json::Value::as_str),
            Some("skipped")
        );

        // 2nd and 3rd suggestions succeed; 4th hits per-run cap of 3.
        let r2: McpBridgeRpcResult = client
            .call("mcp.bridge_rpc", &remember_call(4, "Second repo fact", "memory"))
            .await?;
        assert_eq!(
            parse_tool_json(&r2)?.get("status").and_then(serde_json::Value::as_str),
            Some("suggested")
        );
        let r3: McpBridgeRpcResult = client
            .call("mcp.bridge_rpc", &remember_call(5, "Third repo fact", "memory"))
            .await?;
        assert_eq!(
            parse_tool_json(&r3)?.get("status").and_then(serde_json::Value::as_str),
            Some("suggested")
        );
        let r4: McpBridgeRpcResult = client
            .call("mcp.bridge_rpc", &remember_call(6, "Fourth fact exceeds cap", "memory"))
            .await?;
        assert_eq!(
            parse_tool_json(&r4)?.get("status").and_then(serde_json::Value::as_str),
            Some("skipped")
        );

        // 3. Unconfirmed Suggested items NEVER appear in legato_recall, legato_list_memory, OR ANY of the 7 Harnesses!
        let recall_before: McpBridgeRpcResult = client
            .call(
                "mcp.bridge_rpc",
                &McpBridgeRpcParams {
                    run_token: Some(inj_a.run_token.clone()),
                    request: serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 7,
                        "method": "tools/call",
                        "params": {
                            "name": "legato_recall",
                            "arguments": { "query": "SUGGESTED_PNPM_SECRET_999" }
                        }
                    }),
                },
            )
            .await?;
        let recall_before_txt = recall_before
            .response
            .as_ref()
            .and_then(|r| r.pointer("/result/content/0/text"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        assert!(
            !recall_before_txt.contains("SUGGESTED_PNPM_SECRET_999"),
            "Suggested item must NEVER appear in legato_recall before acceptance"
        );

        let list_b: McpBridgeRpcResult = client
            .call(
                "mcp.bridge_rpc",
                &McpBridgeRpcParams {
                    run_token: Some(inj_b.run_token.clone()),
                    request: serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 8,
                        "method": "tools/call",
                        "params": {
                            "name": "legato_list_memory",
                            "arguments": {}
                        }
                    }),
                },
            )
            .await?;
        let list_b_txt = list_b
            .response
            .as_ref()
            .and_then(|r| r.pointer("/result/content/0/text"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        assert!(list_b_txt.contains(&personal_rule.content_md));
        assert!(
            !list_b_txt.contains("OLD_PKG_RULE"),
            "Workspace B legato_list_memory must NEVER see Workspace A's items"
        );

        for h in harnesses {
            let t_check: Thread = client
                .call(
                    "thread.create",
                    &ThreadCreateParams {
                        workspace_id: ws_a.id.clone(),
                        project_id: None,
                        title: format!("No-silent {h}"),
                        mode: WorkspaceMode::Engineering,
                    },
                )
                .await?;
            let run: RunStartResult = client
                .call(
                    "run.start",
                    &RunStartParams {
                        thread_id: t_check.id,
                        prompt: "Which package manager should we use?".to_owned(),
                        shape: RunShape::Single,
                        agents: vec![AgentSelection {
                            agent_id: h.to_owned(),
                            model: Some("default".to_owned()),
                            reasoning_effort: None,
                            role_tag: None,
                            binding_override: None,
                        }],
                        isolation_mode: IsolationMode::DirectSnapshot,
                        permission_mode: None,
                        workflow_yaml: None,
                        workflow_def_id: None,
                        references: Vec::new(),
                        excluded_memory_ids: Vec::new(),
                    },
                )
                .await?;
            let _ = wait_run_succeeded(&mut events, &run.run.id).await;
            let ctx = captured
                .lock()
                .map_err(|_| "poison")?
                .last()
                .and_then(|(_, c)| c.clone())
                .unwrap_or_default();
            assert!(
                !ctx.contains("SUGGESTED_PNPM_SECRET_999"),
                "Harness {h} must NEVER receive unconfirmed Suggested memory"
            );
            assert!(ctx.contains("OLD_PKG_RULE"));
        }

        // 4. User clicks Accept with conflict replacement -> old rule archived, new rule active immediately!
        let accepted: MemoryItem = client
            .call(
                "memory.resolve_suggestion",
                &MemoryResolveSuggestionParams {
                    id: suggested_id.clone(),
                    accept: true,
                    scope: Some(MemoryScope::Workspace),
                    workspace_id: Some(ws_a.id.clone()),
                    kind: Some(MemoryKind::Rule),
                    storage: Some(MemoryStorage::Local),
                    content_md: None,
                    replace_memory_id: Some(old_pkg_rule.id.clone()),
                },
            )
            .await?;
        assert_eq!(accepted.state, MemoryState::Active);

        let recall_after: McpBridgeRpcResult = client
            .call(
                "mcp.bridge_rpc",
                &McpBridgeRpcParams {
                    run_token: Some(inj_a.run_token.clone()),
                    request: serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 9,
                        "method": "tools/call",
                        "params": {
                            "name": "legato_recall",
                            "arguments": { "query": "SUGGESTED_PNPM_SECRET_999" }
                        }
                    }),
                },
            )
            .await?;
        let recall_after_txt = recall_after
            .response
            .as_ref()
            .and_then(|r| r.pointer("/result/content/0/text"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        assert!(recall_after_txt.contains("SUGGESTED_PNPM_SECRET_999"));
        assert!(!recall_after_txt.contains("OLD_PKG_RULE"));

        let t_after: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    workspace_id: ws_a.id.clone(),
                    project_id: None,
                    title: "After accept".to_owned(),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;
        let run_after: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: t_after.id,
                    prompt: "Build the repo".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &run_after.run.id).await;
        let ctx_after = captured
            .lock()
            .map_err(|_| "poison")?
            .last()
            .and_then(|(_, c)| c.clone())
            .unwrap_or_default();
        assert!(ctx_after.contains("SUGGESTED_PNPM_SECRET_999"));
        assert!(!ctx_after.contains("OLD_PKG_RULE"));

        // 5. Verify D4: default usage NEVER touched fake_home CLI files; explicit export writes managed block + backup!
        assert_eq!(
            std::fs::read_to_string(fake_home.join(".claude/CLAUDE.md"))?,
            orig_claude_md
        );
        assert!(!fake_home.join(".codex/AGENTS.md").exists());

        let exported = export_memory_to_cli(
            &handle.state.store,
            &MemoryExportToCliParams {
                agent_id: "claude".to_owned(),
                scope: MemoryScope::Personal,
                workspace_id: None,
            },
            Some(&fake_home),
        )?;
        assert_eq!(exported.exported_count, 1);
        let backup_path = exported.backup_path.ok_or("expected backup before write")?;
        assert_eq!(std::fs::read_to_string(backup_path)?, orig_claude_md);
        let updated_claude_md = std::fs::read_to_string(fake_home.join(".claude/CLAUDE.md"))?;
        assert!(updated_claude_md.starts_with(orig_claude_md));
        assert!(updated_claude_md.contains("PERSONAL_STYLE_RULE: Reply concisely"));

        handle.state.mcp_hub.release_run_session(&inj_a.run_token).await;
        handle.state.mcp_hub.release_run_session(&inj_b.run_token).await;
        handle.shutdown().await;
        Ok(())
    }
}
