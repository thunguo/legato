//! Exercise the service and execution boundaries against real persisted checkpoints.
use std::time::Duration;

use legato_daemon::{DaemonConfig, DaemonHandle, start_server};
use legato_protocol::{
    ErrorCode, IsolationMode, NodeKind, NodeStatus, PolicyEffect, PolicyOrigin, PolicyScope,
    PolicyTarget, PolicyUpsertParams, Run, RunDagResumeAfterChatParams, RunDagReworkParams,
    RunShape, RunStatus, WorkflowDef, WorkflowResumeParams, WorkflowSaveParams,
    WorkflowSaveRepoParams, WorkflowValidateParams, Workspace, WorkspaceMode,
};
use tempfile::{TempDir, tempdir};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const UNGATED: &str =
    "name: Inspect\nnodes:\n  - id: check\n    kind: command\n    command: echo inspect\n";
const GATED: &str = "name: Inspect\nnodes:\n  - id: review\n    kind: gate\n  - id: check\n    kind: command\n    deps: [review]\n    command: echo inspect\n";

async fn setup() -> TestResult<(TempDir, DaemonHandle, Workspace)> {
    let home = tempdir()?;
    let root = home.path().join("repo");
    std::fs::create_dir(&root)?;
    let daemon = start_server(DaemonConfig {
        home_dir: home.path().into(),
        socket_path: home.path().join("legatod.sock"),
        db_path: home.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::ZERO,
    })
    .await?;
    let workspace = daemon.state.store.create_workspace(
        "workflow",
        &root.to_string_lossy(),
        WorkspaceMode::Engineering,
        IsolationMode::ReadOnly,
    )?;
    Ok((home, daemon, workspace))
}

fn install_rule(daemon: &DaemonHandle, ws: &Workspace, effect: PolicyEffect) -> TestResult {
    daemon.state.store.upsert_policy_rule(&PolicyUpsertParams {
        id: None,
        name: "Inspect".into(),
        effect,
        scope: PolicyScope::Workspace {
            workspace_id: ws.id.clone(),
        },
        origin: PolicyOrigin::UserConfigured,
        target: PolicyTarget::CommandExec {
            command_pattern: "echo inspect".into(),
            cwd_glob: None,
            harness_id: None,
        },
        enabled: true,
        reason: None,
    })?;
    Ok(())
}

// Populate the SQLite state that a restarted daemon sees, without a cached definition.
fn checkpoint(daemon: &DaemonHandle, ws: &Workspace, yaml: &str) -> TestResult<Run> {
    let store = &daemon.state.store;
    let thread = store.create_thread(&ws.id, None, "inspect", WorkspaceMode::Engineering)?;
    let run = store.create_run(
        &thread.id,
        RunShape::Dag,
        IsolationMode::ReadOnly,
        "inspect",
        None,
        None,
    )?;
    let def = WorkflowDef::from_yaml(yaml)?;
    store.save_workflow_frozen_def(&run.id, yaml, &def.compute_fingerprint())?;
    let mut status = RunStatus::Failed;
    for step in &def.nodes {
        let node = store.create_run_node(
            &run.id,
            &step.id,
            step.kind,
            &step.id,
            None,
            None,
            &step.deps,
            step.command.as_deref(),
        )?;
        if step.kind == NodeKind::Gate {
            status = RunStatus::WaitingApproval;
            store.update_run_node(
                &node.id,
                NodeStatus::WaitingApproval,
                None,
                None,
                None,
                None,
                None,
            )?;
        } else if step.deps.is_empty() {
            store.update_run_node(
                &node.id,
                NodeStatus::Failed,
                Some("previous output"),
                Some(1),
                None,
                None,
                None,
            )?;
        }
    }
    Ok(store.update_run_status(&run.id, status, None, None, None)?)
}

#[tokio::test]
async fn missing_workspace_is_an_error_while_unscoped_workflows_remain_valid() -> TestResult {
    let (_home, daemon, _) = setup().await?;
    let service = &daemon.state.run_service;
    let validate = |workspace_id| {
        service.workflow_validate(WorkflowValidateParams {
            yaml_source: UNGATED.into(),
            workspace_id,
        })
    };
    assert!(validate(None).validation.valid);
    let result = validate(Some("missing".into()));
    assert!(result.parsed.is_some());
    assert!(!result.validation.valid);
    assert!(result.validation.topological_order.is_empty());
    assert_eq!(result.validation.issues[0].code, ErrorCode::NotFound);
    let err = service
        .workflow_save(WorkflowSaveParams {
            id: None,
            workspace_id: Some("missing".into()),
            yaml_source: UNGATED.into(),
            schedule_cron: None,
            schedule_enabled: false,
        })
        .await
        .err()
        .ok_or("saved unresolvable workspace")?;
    assert_eq!(err.code, ErrorCode::NotFound);
    assert!(daemon.state.store.list_workflows()?.is_empty());
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn repo_save_enforces_strict_and_deny_before_creating_or_overwriting_files() -> TestResult {
    let (home, daemon, ws) = setup().await?;
    let root = home.path().join("repo/.legato/workflows");
    let save = |source: &str| {
        daemon
            .state
            .run_service
            .workflow_save_repo(WorkflowSaveRepoParams {
                workspace_id: ws.id.clone(),
                slug: "inspect".into(),
                yaml_source: source.into(),
            })
    };
    install_rule(&daemon, &ws, PolicyEffect::Ask)?;
    daemon
        .state
        .store
        .set_workspace_strict_workflow_safety(&ws.id, true)?;
    assert!(save(UNGATED).await.is_err());
    assert!(!root.exists());
    save(GATED).await?;
    install_rule(&daemon, &ws, PolicyEffect::Deny)?;
    assert!(save(&GATED.replace("Inspect", "Changed")).await.is_err());
    assert_eq!(std::fs::read_to_string(root.join("inspect.yaml"))?, GATED);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn mismatched_frozen_snapshot_cannot_reset_nodes() -> TestResult {
    let (_home, daemon, ws) = setup().await?;
    let store = &daemon.state.store;
    let run = checkpoint(&daemon, &ws, UNGATED)?;
    let nodes = store.list_run_nodes_for_run(&run.id)?;
    let fingerprint = WorkflowDef::from_yaml(UNGATED)?.compute_fingerprint();
    for yaml in [
        UNGATED.replace("echo inspect", "echo changed"),
        format!("frozen_fingerprint: stale\n{UNGATED}"),
    ] {
        store.save_workflow_frozen_def(&run.id, &yaml, &fingerprint)?;
        let err = daemon
            .state
            .run_engine
            .resume_workflow_from_node(WorkflowResumeParams {
                run_id: run.id.clone(),
                from_node_key: "check".into(),
                override_prompt: None,
            })
            .await
            .err()
            .ok_or("resumed a mismatched snapshot")?;
        assert_eq!(err.code, ErrorCode::WorkflowInvalid);
        assert!(err.detail.contains("fingerprint"));
        assert_eq!(store.get_run(&run.id)?, run);
        assert_eq!(store.list_run_nodes_for_run(&run.id)?, nodes);
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn stricter_policy_preserves_checkpoint_rework_and_chat_state() -> TestResult {
    let (_home, daemon, ws) = setup().await?;
    let store = &daemon.state.store;
    let engine = &daemon.state.run_engine;
    install_rule(&daemon, &ws, PolicyEffect::Ask)?;
    let run = checkpoint(&daemon, &ws, UNGATED)?;
    store.set_workflow_borrowed_for_chat(&run.id, true, Some("check"))?;
    let nodes = store.list_run_nodes_for_run(&run.id)?;
    let thread = store.get_thread(&run.thread_id)?;
    let frozen = store.get_workflow_frozen_def(&run.id)?;
    store.set_workspace_strict_workflow_safety(&ws.id, true)?;
    let err = engine
        .resume_workflow_from_node(WorkflowResumeParams {
            run_id: run.id.clone(),
            from_node_key: "check".into(),
            override_prompt: Some("echo harmless".into()),
        })
        .await
        .err()
        .ok_or("resumed invalid frozen workflow")?;
    assert_eq!(err.code, ErrorCode::WorkflowInvalid);
    assert!(err.detail.contains("Gate"));
    assert!(
        engine
            .rework_dag_node(RunDagReworkParams {
                run_id: run.id.clone(),
                target_node_key: "check".into(),
                feedback: None,
                rollback_workspace: true,
            })
            .await
            .is_err()
    );
    assert!(
        engine
            .resume_dag_after_chat(RunDagResumeAfterChatParams {
                run_id: run.id.clone(),
                from_node_key: "check".into(),
                note: None,
            })
            .await
            .is_err()
    );
    assert_eq!(store.get_run(&run.id)?, run);
    assert_eq!(store.list_run_nodes_for_run(&run.id)?, nodes);
    assert_eq!(store.get_thread(&run.thread_id)?, thread);
    assert_eq!(store.get_workflow_frozen_def(&run.id)?, frozen);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn command_overrides_are_checked_before_reset_including_persisted_inputs() -> TestResult {
    let (_home, daemon, ws) = setup().await?;
    let store = &daemon.state.store;
    let run = checkpoint(&daemon, &ws, &UNGATED.replace("echo inspect", "echo safe"))?;
    let node = store.list_run_nodes_for_run(&run.id)?.remove(0);
    install_rule(&daemon, &ws, PolicyEffect::Deny)?;
    for persisted in [false, true] {
        if persisted {
            store.reset_run_node_for_resume(&node.id, Some("echo inspect"))?;
        }
        let before = store.get_run_node(&node.id)?;
        let err = daemon
            .state
            .run_engine
            .resume_workflow_from_node(WorkflowResumeParams {
                run_id: run.id.clone(),
                from_node_key: "check".into(),
                override_prompt: (!persisted).then(|| "echo inspect".into()),
            })
            .await
            .err()
            .ok_or("resumed denied command override")?;
        assert_eq!(err.code, ErrorCode::Unauthorized);
        assert_eq!(store.get_run_node(&node.id)?, before);
        assert_eq!(store.get_run(&run.id)?, run);
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn reattached_gate_rechecks_approval_but_allows_rejection() -> TestResult {
    let (_home, daemon, ws) = setup().await?;
    let store = &daemon.state.store;
    let run = checkpoint(&daemon, &ws, GATED)?;
    let nodes = store.list_run_nodes_for_run(&run.id)?;
    let gate = nodes
        .iter()
        .find(|n| n.kind == NodeKind::Gate)
        .ok_or("missing gate")?;
    install_rule(&daemon, &ws, PolicyEffect::Deny)?;
    let decide = |approved| {
        daemon
            .state
            .run_engine
            .resume_reattached_dag_gate(&run.id, &gate.id, approved, None)
    };
    let err = decide(true).await.err().ok_or("approved denied workflow")?;
    assert_eq!(err.code, ErrorCode::Unauthorized);
    assert_eq!(store.get_run(&run.id)?, run);
    assert_eq!(store.list_run_nodes_for_run(&run.id)?, nodes);
    assert!(store.list_node_artifacts_for_run(&run.id)?.is_empty());
    decide(false).await?;
    assert_eq!(store.get_run_node(&gate.id)?.status, NodeStatus::Skipped);
    daemon.shutdown().await;
    Ok(())
}
