pub mod adapter;
pub mod client;
pub mod router;
pub mod run_engine;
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
        ErrorCode, IsolationMode, PushEvent, RpcRequest, RunShape, RunStartParams, RunStartResult,
        RunStatus, Thread, ThreadCreateParams, ThreadGetParams, ThreadSearchParams,
        ThreadSearchResult, ThreadSnapshot, WireFrame, Workspace, WorkspaceCreateParams,
        WorkspaceMode,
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
            mock_chunk_delay: Duration::from_millis(2),
        }
    }

    #[tokio::test]
    async fn uds_handshake_streaming_single_compare_discuss_and_search()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let handle = start_server(test_config(tmp.path(), None)).await?;
        let client = DaemonClient::connect(&handle.socket_path).await?;
        let mut events = client.subscribe();

        // 1. Handshake
        let hello = client.hello("legato-test", "2.0.0-alpha.1").await?;
        assert!(hello.compatible);
        assert_eq!(hello.protocol_version, 2);

        // 2. Create Workspace & Thread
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

        // 3. Start a Compare run across 2 agents and observe live PushEvent::RunDelta frames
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
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: Some("gpt-5.3-codex".to_owned()),
                        },
                    ],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                },
            )
            .await?;
        assert_eq!(started.nodes.len(), 2);

        let mut delta_chunks = 0usize;
        let mut run_succeeded = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !run_succeeded && tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_seq, ev))) =
                tokio::time::timeout(Duration::from_secs(2), events.recv()).await
            {
                match ev {
                    PushEvent::RunDelta(d) if d.run_id == started.run.id && !d.chunk.is_empty() => {
                        delta_chunks += 1;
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
            delta_chunks >= 4,
            "expected streaming deltas, got {delta_chunks}"
        );
        assert!(run_succeeded, "compare run did not complete");

        // 4. Verify ThreadSnapshot & FTS5 search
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
                    default_isolation: IsolationMode::WorktreeCow,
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
                },
            )
            .await?;
        assert_eq!(started.nodes.len(), 4);

        // Wait for ApprovalChanged push event for the HumanGate.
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

        // Approve the gate and verify idempotency on duplicate call.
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

        // Wait for the DAG run to finish Succeeded after wrapup node executes.
        let mut finished = false;
        let end_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !finished && tokio::time::Instant::now() < end_deadline {
            if let Ok(Ok((_seq, PushEvent::RunUpdated(r)))) =
                tokio::time::timeout(Duration::from_secs(2), events.recv()).await
                && r.id == started.run.id
                && r.status == RunStatus::Succeeded
            {
                finished = true;
            }
        }
        assert!(finished, "DAG did not finish after gate approval");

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

        // 1. Unauthenticated WS attempt must be rejected.
        let unauth = connect_async(&ws_url).await;
        assert!(unauth.is_err(), "unauthenticated WS connection must fail");

        // 2. Authenticated WS connection succeeds and answers daemon.status.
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

        // 3. Request graceful upgrade shutdown over UDS and verify handle finishes cleanly.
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
                        },
                        AgentSelection {
                            agent_id: "codex".to_owned(),
                            model: None,
                        },
                    ],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    workflow_yaml: None,
                    workflow_def_id: None,
                },
            )
            .await?;
        // 2 perspectives + 1 synthesis node
        assert_eq!(started.nodes.len(), 3);
        assert_eq!(started.nodes[2].node_key, "synthesis");

        let mut finished = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !finished && tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_seq, PushEvent::RunUpdated(r)))) =
                tokio::time::timeout(Duration::from_secs(2), events.recv()).await
                && r.id == started.run.id
                && r.status == RunStatus::Succeeded
            {
                finished = true;
            }
        }
        assert!(finished, "discuss run did not finish");
        handle.shutdown().await;
        Ok(())
    }
}
