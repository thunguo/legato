pub mod adapter;
pub mod auth_flow;
pub mod auto_routing;
pub mod catalog_probe;
pub mod client;
pub mod context_spine;
pub mod diff_hunks;
pub mod git_ops;
pub mod isolation;
pub mod mcp;
mod perf_tests;
pub mod router;
pub mod run_engine;
pub mod sandbox;
pub mod server;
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
        AgentSelection, ApprovalKind, ApprovalResolveParams, ApprovalResolveResult, ApprovalStatus,
        DaemonStatus, EntityReference, ErrorCode, FilePatchPick, FuseStrategy, GitCommitParams,
        GitCommitResult, GitGenerateCommitParams, GitGenerateCommitResult, GitStageParams,
        GitStatusParams, GitStatusSummary, HandoffMode, IsolationMode, PatchApplyHunksParams,
        PatchApplyStatus, PatchCommentParams, PatchDispatchFixParams, PatchGetDiffParams,
        PatchGetDiffResult, PushEvent, ReferenceKind, ReviewComment, RpcRequest, RuleCategory,
        RuleMemory, RulePromoteFromRunParams, RuleScope, RuleUpsertParams, RunCrossDiscussParams,
        RunFuseParams, RunFuseResult, RunInviteAgentParams, RunShape, RunStartParams,
        RunStartResult, RunStatus, TerminalBlock, TerminalRunParams, TerminalTroubleshootParams,
        Thread, ThreadCreateParams, ThreadGetParams, ThreadSearchParams, ThreadSearchResult,
        ThreadSnapshot, WireFrame, WorkflowDef, WorkflowNode, WorkflowRenderYamlParams,
        WorkflowRenderYamlResult, WorkflowSaveRepoParams, WorkflowSaveRepoResult,
        WorkflowTemplatesParams, WorkflowTemplatesResult, Workspace, WorkspaceCreateParams,
        WorkspaceListFilesParams, WorkspaceListFilesResult, WorkspaceMode, WorkspaceReadFileParams,
        WorkspaceReadFileResult, WorkspaceWriteFileParams, WorkspaceWriteFileResult,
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
                        role_tag: None,
                        binding_override: None,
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
                        role_tag: None,
                        binding_override: None,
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
                        role_tag: None,
                        binding_override: None,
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
                    approve_similar_in_thread: false,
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
                    approve_similar_in_thread: false,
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
                    references: vec![],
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

        // 6. Linear Shift+Cmd+Enter batch approval (`approve_similar_in_thread`)
        let a1 = handle.state.store.create_approval(
            &compare.run.id,
            None,
            &thread.id,
            ApprovalKind::Permission,
            "Run cargo test",
            "Allow running cargo test",
            "FlagshipRepo · main",
            "{}",
        )?;
        let a2 = handle.state.store.create_approval(
            &compare.run.id,
            None,
            &thread.id,
            ApprovalKind::Permission,
            "Run cargo clippy",
            "Allow running cargo clippy",
            "FlagshipRepo · main",
            "{}",
        )?;
        let batch_res: ApprovalResolveResult = client
            .call(
                "approval.resolve",
                &ApprovalResolveParams {
                    approval_id: a1.id,
                    approve: true,
                    approve_similar_in_thread: true,
                    comment: None,
                    chosen_node_id: None,
                },
            )
            .await?;
        assert_eq!(batch_res.auto_resolved_ids, vec![a2.id]);
        assert_eq!(handle.state.store.count_pending_approvals()?, 0);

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
                    workflow_yaml: Some(rendered.yaml_source),
                    workflow_def_id: None,
                    references: vec![],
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
                    references: Vec::new(),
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
                    references: Vec::new(),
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
                    references: Vec::new(),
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
                    references: Vec::new(),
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
                    references: Vec::new(),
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
                    references: Vec::new(),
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
                    references: Vec::new(),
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
}
