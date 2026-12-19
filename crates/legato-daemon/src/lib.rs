pub mod adapter;
pub mod client;
pub mod context_spine;
pub mod isolation;
pub mod mcp;
pub mod router;
pub mod run_engine;
pub mod sandbox;
pub mod server;
pub mod transport;

pub use client::DaemonClient;
pub use server::{DaemonConfig, DaemonHandle, ServerError, start_server};

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use legato_protocol::{
        AgentSelection, ApprovalResolveParams, ApprovalResolveResult, ApprovalStatus, DaemonStatus,
        EntityReference, ErrorCode, HandoffMode, IsolationMode, PatchCommentParams,
        PatchDispatchFixParams, PushEvent, ReferenceKind, ReviewComment, RpcRequest, RuleCategory,
        RuleMemory, RuleScope, RuleUpsertParams, RunShape, RunStartParams, RunStartResult,
        RunStatus, Thread, ThreadCreateParams, ThreadGetParams, ThreadSearchParams,
        ThreadSearchResult, ThreadSnapshot, WireFrame, Workspace, WorkspaceCreateParams,
        WorkspaceListFilesParams, WorkspaceListFilesResult, WorkspaceMode,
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
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: Some("gpt-5.3-codex".to_owned()),
                            reasoning_effort: Some("medium".to_owned()),
                        },
                    ],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: vec![],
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
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: vec![EntityReference {
                        kind: ReferenceKind::File,
                        id: ".github/workflows/ci.yml".to_owned(),
                        label: ".github/workflows/ci.yml".to_owned(),
                    }],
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
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: vec![],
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
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: vec![],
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

        // Verify legato_context MCP server protocol & tool invocation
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
            Some("legato_context")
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
        assert_eq!(tools.len(), 4);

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
                    references: vec![],
                },
            )
            .await?;
        assert_eq!(started.nodes.len(), 4);

        let mut pending_approval_id = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while pending_approval_id.is_none() && tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_seq, PushEvent::ApprovalChanged(appr)))) =
                tokio::time::timeout(Duration::from_secs(2), events.recv()).await
                && appr.run_id == started.run.id
                && appr.status == ApprovalStatus::Pending
            {
                assert_eq!(appr.workspace_label, "Legato");
                pending_approval_id = Some(appr.id);
            }
        }
        let approval_id = pending_approval_id.ok_or("human gate did not emit pending approval")?;

        let resolved: ApprovalResolveResult = client
            .call(
                "approval.resolve",
                &ApprovalResolveParams {
                    approval_id: approval_id.clone(),
                    approve: true,
                    comment: Some("LGTM".to_owned()),
                    chosen_node_id: None,
                },
            )
            .await?;
        assert_eq!(resolved.approval.status, ApprovalStatus::Approved);

        let dup_err = client
            .call::<_, ApprovalResolveResult>(
                "approval.resolve",
                &ApprovalResolveParams {
                    approval_id,
                    approve: true,
                    comment: None,
                    chosen_node_id: None,
                },
            )
            .await;
        assert!(matches!(
            dup_err,
            Err(err) if err.code == ErrorCode::ApprovalAlreadyResolved
        ));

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
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: None,
                            reasoning_effort: None,
                        },
                    ],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: vec![],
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
}
