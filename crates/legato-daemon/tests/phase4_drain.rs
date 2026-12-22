//! Isolated, mock-only upgrade and signal lifecycle tests.
use std::{path::Path, time::Duration};

use legato_client::DaemonClient;
use legato_daemon::{DaemonConfig, DaemonHandle, start_server};
use legato_protocol::{
    AgentSelection, AttentionDecisionAction, AttentionKind, AttentionResolveParams,
    AttentionResolveResult, AttentionStatus, ErrorCode, IsolationMode, MessageRole, NodeStatus,
    PushEvent, RunShape, RunStartParams, RunStatus, WorkspaceMode,
};
use tempfile::tempdir;
use tokio::time::timeout;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const LIMIT: Duration = Duration::from_secs(5);

async fn start(home: &Path, delay: Duration) -> TestResult<DaemonHandle> {
    Ok(start_server(DaemonConfig {
        home_dir: home.to_owned(),
        socket_path: home.join("legatod.sock"),
        db_path: home.join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: delay,
    })
    .await?)
}

fn params(handle: &DaemonHandle, root: &Path) -> TestResult<RunStartParams> {
    let store = &handle.state.store;
    let ws = store.create_workspace(
        "Drain",
        &root.display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thread = store.create_thread(&ws.id, None, "drain", WorkspaceMode::Engineering)?;
    Ok(RunStartParams {
        thread_id: thread.id,
        prompt: "Check pending changes".to_owned(),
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
        ..Default::default()
    })
}

#[tokio::test]
async fn forced_upgrade_fences_attempts_before_cancel_and_checkpoints_once() -> TestResult {
    let home = tempdir()?;
    let root = tempdir()?;
    let handle = start(home.path(), Duration::from_secs(60)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();
    let engine = handle.state.run_engine.clone();
    let store = handle.state.store.clone();
    let mut request = params(&handle, root.path())?;
    request.isolation_mode = IsolationMode::WorktreeCow;
    let started = engine.start_run(request).await?;
    let id = &started.run.id;
    let node = timeout(LIMIT, async {
        loop {
            if let Ok((_, PushEvent::RunNodeUpdated(n))) = events.recv().await
                && n.run_id == *id
                && n.status == NodeStatus::Running
            {
                break n;
            }
        }
    })
    .await?;
    let worktree = node.worktree_path.as_deref().ok_or("missing worktree")?;
    let changed = Path::new(worktree).join("partial.txt");
    std::fs::write(&changed, "pending edits")?;
    let result = timeout(LIMIT, client.shutdown_for_upgrade(None, Some(0))).await??;
    assert!(result.accepted);
    assert_eq!(result.drained_runs, 1);
    assert_eq!(engine.active_run_count().await, 0);
    let run = store.get_run(id)?;
    assert_eq!(run.status, RunStatus::Interrupted);
    assert!(run.run_epoch > started.run.run_epoch);
    let interrupted = store.get_run_node(&node.id)?;
    assert_eq!(interrupted.status, NodeStatus::Interrupted);
    assert!(interrupted.attempt_epoch > node.attempt_epoch);
    assert!(store.get_thread(&run.thread_id)?.active_run_id.is_none());
    assert!(
        !store
            .list_messages(&run.thread_id)?
            .iter()
            .any(|m| m.role == MessageRole::Assistant)
    );
    let checkpoint = store.resume_checkpoint(id)?.ok_or("missing checkpoint")?;
    assert_eq!(checkpoint.run_epoch, run.run_epoch);
    assert!(checkpoint.interrupted_node_keys.contains(&node.node_key));
    assert!(checkpoint.partial_diff_blob_hash.is_some());
    assert_eq!(checkpoint.worktree_path.as_deref(), Some(worktree));
    assert_eq!(std::fs::read_to_string(&changed)?, "pending edits");
    assert!(!root.path().join("partial.txt").exists());
    assert!(store.interruption_notice_id(id, run.run_epoch)?.is_some());
    timeout(LIMIT, handle.wait()).await?;
    assert_eq!(store.get_run(id)?.status, RunStatus::Interrupted);
    assert_eq!(store.resume_checkpoint(id)?, Some(checkpoint));
    Ok(())
}

#[tokio::test]
async fn drain_closes_admission_and_allows_active_turn_to_finish() -> TestResult {
    let home = tempdir()?;
    let root = tempdir()?;
    let handle = start(home.path(), Duration::from_millis(40)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();
    let engine = handle.state.run_engine.clone();
    let request = params(&handle, root.path())?;
    let started = engine.start_run(request.clone()).await?;
    timeout(LIMIT, async {
        loop {
            if let Ok((_, PushEvent::RunNodeUpdated(n))) = events.recv().await
                && n.run_id == started.run.id
                && n.status == NodeStatus::Running
            {
                break;
            }
        }
    })
    .await?;
    let admitting = engine.admission().await?;
    let copy = engine.clone();
    let draining = tokio::spawn(async move { copy.drain(Duration::from_secs(15)).await });
    timeout(LIMIT, async {
        while !engine.is_draining() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert!(!draining.is_finished());
    let err = engine
        .start_run(request)
        .await
        .err()
        .ok_or("late admission succeeded")?;
    assert_eq!(
        engine
            .resume_interrupted(started.run.id.clone())
            .await
            .err()
            .ok_or("late resume succeeded")?
            .code,
        ErrorCode::DaemonUpgrading
    );
    assert_eq!(
        engine
            .resume_reattached_dag_gate(&started.run.id, "gate", true, None)
            .await
            .err()
            .ok_or("late approval succeeded")?
            .code,
        ErrorCode::DaemonUpgrading
    );
    assert_eq!(err.code, ErrorCode::DaemonUpgrading);
    assert_eq!(err.retryable, Some(true));
    drop(admitting);
    let (first, second) = timeout(LIMIT, async {
        tokio::join!(draining, engine.drain(Duration::ZERO))
    })
    .await?;
    assert_eq!(first??, 1);
    assert_eq!(second?, 1);
    let store = &handle.state.store;
    assert_eq!(store.get_run(&started.run.id)?.status, RunStatus::Succeeded);
    assert!(store.resume_checkpoint(&started.run.id)?.is_none());
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn signal_detaches_durable_gate_and_restart_allows_approval() -> TestResult {
    let home = tempdir()?;
    let root = tempdir()?;
    let handle = start(home.path(), Duration::ZERO).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();
    let mut request = params(&handle, root.path())?;
    request.shape = RunShape::Dag;
    request.agents.clear();
    request.workflow_yaml = Some(
        r#"
name: Review
description: Review before proceeding
isolation: direct_snapshot
nodes:
  - id: review
    kind: gate
    gate_prompt: Proceed?
  - id: sibling
    kind: agent
    agent: claude
    prompt: Check inputs
  - id: finish
    kind: agent
    agent: claude
    deps: [review, sibling]
    prompt: Summarize
"#
        .to_owned(),
    );
    let started = handle.state.run_engine.start_run(request).await?;
    let item = timeout(LIMIT, async {
        loop {
            if let Ok((_, PushEvent::AttentionChanged(item))) = events.recv().await
                && item.kind == AttentionKind::HumanGate
                && item.status == AttentionStatus::Pending
            {
                break item;
            }
        }
    })
    .await?;
    let nodes = handle.state.store.list_run_nodes_for_run(&started.run.id)?;
    assert!(
        nodes
            .iter()
            .any(|n| n.node_key == "sibling" && n.status == NodeStatus::Pending)
    );
    handle.shutdown_handle().send(true)?;
    timeout(LIMIT, handle.wait()).await?;
    drop(client);
    let handle = start(home.path(), Duration::ZERO).await?;
    let store = &handle.state.store;
    assert_eq!(
        store.get_run(&started.run.id)?.status,
        RunStatus::WaitingApproval
    );
    assert!(store.resume_checkpoint(&started.run.id)?.is_none());
    assert_eq!(
        store.get_attention_item(&item.id)?.status,
        AttentionStatus::Pending
    );
    assert_eq!(
        store
            .get_thread(&started.run.thread_id)?
            .active_run_id
            .as_ref(),
        Some(&started.run.id)
    );
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();
    let resolved: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: item.id,
                expected_version: item.version,
                client_request_id: "post_restart".to_owned(),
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
    assert_eq!(resolved.item.status, AttentionStatus::Resolved);
    timeout(LIMIT, async {
        loop {
            if let Ok((_, PushEvent::RunUpdated(r))) = events.recv().await
                && r.id == started.run.id
                && r.status == RunStatus::Succeeded
            {
                break;
            }
        }
    })
    .await?;
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn queued_run_cannot_start_when_drain_wins_admission() -> TestResult {
    let home = tempdir()?;
    let root = tempdir()?;
    let handle = start(home.path(), Duration::from_secs(60)).await?;
    let engine = handle.state.run_engine.clone();
    let store = &handle.state.store;
    // On this current-thread runtime the newly spawned worker has not been polled yet.
    let started = engine.start_run(params(&handle, root.path())?).await?;
    timeout(LIMIT, engine.drain(Duration::from_secs(15))).await??;
    let run = store.get_run(&started.run.id)?;
    assert_eq!(run.status, RunStatus::Interrupted);
    assert!(run.base_snapshot_id.is_none());
    assert!(store.resume_checkpoint(&run.id)?.is_some());
    assert_eq!(engine.active_run_count().await, 0);
    handle.shutdown().await;
    Ok(())
}
