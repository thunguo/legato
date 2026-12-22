use std::time::Duration;

use legato_client::DaemonClient;
use legato_db::Store;
use legato_protocol::{
    AttentionStatus, IsolationMode, NodeKind, NodeStatus, PushEvent, RunResumeParams, RunShape,
    RunStartParams, RunStartResult, RunStatus, WorkspaceMode,
};
use tempfile::tempdir;

use super::common::{test_config, wait_run_succeeded};
use super::four_shapes::{init_git_repo, setup_workspace_and_thread};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn restart_retains_partial_diff_and_only_one_resume_can_claim_the_attempt() -> TestResult {
    let home = tempdir()?;
    let repo = tempdir()?;
    init_git_repo(repo.path())?;
    let mut config = test_config(home.path(), None);
    config.mock_chunk_delay = Duration::from_millis(350);
    let handle = legato_daemon::start_server(config).await?;
    let mut events = handle.state.events_tx.subscribe();
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let (_, thread) = setup_workspace_and_thread(&client, repo.path(), "Interrupted").await?;
    let start = RunStartParams {
        thread_id: thread.id.clone(),
        prompt: "Inspect app.txt".into(),
        shape: RunShape::Single,
        agents: vec![serde_json::from_str(
            r#"{"agent_id":"legato-demo","smart_risk_assist":true}"#,
        )?],
        isolation_mode: IsolationMode::WorktreeCow,
        ..Default::default()
    };
    let started: RunStartResult = client.call("run.start", &start).await?;
    let id = started.run.id;
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let (_, PushEvent::RunActivity(act)) = events.recv().await?
                && act.run_id == id
            {
                break;
            }
        }
        Ok::<_, tokio::sync::broadcast::error::RecvError>(())
    })
    .await??;
    let store = &handle.state.store;
    let node = store.get_run_node(&started.nodes[0].id)?;
    let dir = node.worktree_path.as_deref().ok_or("missing slot")?;
    let path = std::path::Path::new(dir).join("app.txt");
    std::fs::write(&path, "in-flight edit\n")?;
    store.set_run_node_native_session(
        &node.id,
        node.attempt_epoch,
        "demo",
        dir,
        Some("session-42"),
    )?;
    handle.state.run_engine.drain(Duration::ZERO).await?;
    assert!(
        client
            .call::<_, RunStartResult>("run.start", &start)
            .await
            .is_err()
    );
    let saved = store.resume_checkpoint(&id)?.ok_or("missing checkpoint")?;
    assert_eq!(saved.worktree_path.as_deref(), Some(dir));
    assert_eq!(saved.native_session_id.as_deref(), Some("session-42"));
    assert_eq!(saved.interrupted_node_keys, [node.node_key]);
    let diff = store.get_blob(saved.partial_diff_blob_hash.as_deref().ok_or("no diff")?)?;
    assert!(String::from_utf8(diff)?.contains("in-flight edit"));
    let notice = store
        .interruption_notice_id(&id, saved.run_epoch)?
        .ok_or("no notice")?;
    assert_eq!(
        store.get_attention_item(&notice)?.status,
        AttentionStatus::Unread
    );
    assert_eq!(
        store.get_run_node(&node.id)?.status,
        NodeStatus::Interrupted
    );
    assert!(store.get_thread(&thread.id)?.active_run_id.is_none());
    drop(client);
    handle.shutdown().await;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let store = &handle.state.store;
    assert_eq!(store.resume_checkpoint(&id)?, Some(saved.clone()));
    assert_eq!(
        store.interruption_notice_id(&id, saved.run_epoch)?.as_ref(),
        Some(&notice)
    );
    assert_eq!(std::fs::read_to_string(path)?, "in-flight edit\n");
    assert_eq!(
        store.run_context(&id)?.ok_or("missing context")?.agents,
        start.agents
    );
    let mut events = handle.state.events_tx.subscribe();
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let p = RunResumeParams { run_id: id.clone() };
    // A missing retained slot must fail before claiming the thread or bumping its epoch.
    let aside = home.path().join("moved-slot");
    std::fs::rename(dir, &aside)?;
    assert!(
        client
            .call::<_, RunStartResult>("run.resume", &p)
            .await
            .is_err()
    );
    assert_eq!(store.get_run(&id)?.run_epoch, saved.run_epoch);
    assert!(store.get_thread(&thread.id)?.active_run_id.is_none());
    std::fs::rename(aside, dir)?;
    let (a, b) = tokio::join!(
        client.call::<_, RunStartResult>("run.resume", &p),
        client.call::<_, RunStartResult>("run.resume", &p)
    );
    assert_ne!(a.is_ok(), b.is_ok(), "{a:?} {b:?}");
    let claimed = a.or(b)?;
    assert_eq!(claimed.run.run_epoch, saved.run_epoch + 1);
    assert!(claimed.nodes[0].attempt_epoch > node.attempt_epoch);
    assert_eq!(
        store.get_attention_item(&notice)?.status,
        AttentionStatus::Read
    );
    let seen = wait_run_succeeded(&mut events, &id).await;
    assert_eq!(store.get_run(&id)?.status, RunStatus::Succeeded, "{seen:?}");
    assert!(!std::fs::read_to_string(repo.path().join("app.txt"))?.contains("in-flight edit"));
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn crash_recovery_rejects_borrowed_or_mismatched_workflow_before_claim() -> TestResult {
    let home = tempdir()?;
    let repo = tempdir()?;
    let config = test_config(home.path(), None);
    let db = Store::open(&config.db_path)?;
    let ws = db.create_workspace(
        "recovery",
        &repo.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::ReadOnly,
    )?;
    let thread = db.create_thread(&ws.id, None, "frozen", WorkspaceMode::Engineering)?;
    let run = db.create_run(
        &thread.id,
        RunShape::Dag,
        IsolationMode::ReadOnly,
        "resume",
        Some("claude"),
        None,
    )?;
    let node = db.create_run_node(
        &run.id,
        "review",
        NodeKind::Agent,
        "Review",
        Some("claude"),
        None,
        &[],
        None,
    )?;
    db.claim_thread_active_run(&thread.id, &run.id)?;
    db.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    let yaml = "name: Review\nisolation: read_only\nnodes:\n  - id: review\n    kind: agent\n    label: Review\n    agent: claude\n    prompt: Review code\n";
    let fp = legato_protocol::WorkflowDef::from_yaml(yaml)?.compute_fingerprint();
    db.save_workflow_frozen_def(&run.id, yaml, &fp)?;
    db.set_workflow_borrowed_for_chat(&run.id, true, Some("review"))?;
    drop(db);
    let handle = legato_daemon::start_server(config).await?;
    let db = &handle.state.store;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let p = RunResumeParams {
        run_id: run.id.clone(),
    };
    let before = db.get_run(&run.id)?;
    assert_eq!(before.status, RunStatus::Interrupted);
    assert!(
        client
            .call::<_, RunStartResult>("run.resume", &p)
            .await
            .is_err()
    );
    db.set_workflow_borrowed_for_chat(&run.id, false, None)?;
    db.save_workflow_frozen_def(&run.id, yaml, "stale")?;
    assert!(
        client
            .call::<_, RunStartResult>("run.resume", &p)
            .await
            .is_err()
    );
    assert_eq!(db.get_run(&run.id)?.run_epoch, before.run_epoch);
    assert_eq!(db.get_run_node(&node.id)?.status, NodeStatus::Interrupted);
    assert!(db.get_thread(&thread.id)?.active_run_id.is_none());
    db.save_workflow_frozen_def(&run.id, yaml, &fp)?;
    let mut events = handle.state.events_tx.subscribe();
    let resumed: RunStartResult = client.call("run.resume", &p).await?;
    assert_eq!(resumed.run.id, run.id);
    let seen = wait_run_succeeded(&mut events, &run.id).await;
    assert_eq!(
        db.get_run(&run.id)?.status,
        RunStatus::Succeeded,
        "{seen:?}"
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn compare_reopens_both_candidate_leases_and_their_own_diffs() -> TestResult {
    let home = tempdir()?;
    let repo = tempdir()?;
    init_git_repo(repo.path())?;
    let mut config = test_config(home.path(), None);
    config.mock_chunk_delay = Duration::from_millis(750);
    let handle = legato_daemon::start_server(config).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();
    let (_, thread) =
        setup_workspace_and_thread(&client, repo.path(), "Interrupted Compare").await?;
    let started: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id,
                prompt: "Review app.txt".into(),
                shape: RunShape::Compare,
                agents: serde_json::from_str(r#"[{"agent_id":"claude"},{"agent_id":"codex"}]"#)?,
                isolation_mode: IsolationMode::WorktreeCow,
                auto_verify: Some(false),
                ..Default::default()
            },
        )
        .await?;
    let id = started.run.id;
    let store = &handle.state.store;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (_, ev) = events.recv().await?;
            if matches!(ev,PushEvent::RunNodeUpdated(ref n) if n.run_id==id)
                && store
                    .list_run_nodes_for_run(&id)?
                    .iter()
                    .all(|n| n.status == NodeStatus::Running && n.worktree_path.is_some())
            {
                break;
            }
        }
        Ok::<_, Box<dyn std::error::Error>>(())
    })
    .await??;
    let nodes = store.list_run_nodes_for_run(&id)?;
    assert_eq!(nodes.len(), 2);
    assert_ne!(nodes[0].worktree_path, nodes[1].worktree_path);
    for n in &nodes {
        let slot = std::path::Path::new(n.worktree_path.as_deref().ok_or("no slot")?);
        std::fs::write(slot.join("app.txt"), format!("partial {}\n", n.node_key))?;
    }
    handle.state.run_engine.drain(Duration::ZERO).await?;
    let checkpoint = store.resume_checkpoint(&id)?.ok_or("no checkpoint")?;
    assert_eq!(checkpoint.nodes.len(), 2);
    for n in checkpoint.nodes {
        let diff = store.get_blob(
            n.partial_diff_blob_hash
                .as_deref()
                .ok_or("no branch diff")?,
        )?;
        assert!(String::from_utf8(diff)?.contains(&format!("partial {}", n.node_key)));
    }
    drop(client);
    handle.shutdown().await;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let mut events = handle.state.events_tx.subscribe();
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let _: RunStartResult = client
        .call("run.resume", &RunResumeParams { run_id: id.clone() })
        .await?;
    let seen = wait_run_succeeded(&mut events, &id).await;
    let store = &handle.state.store;
    assert_eq!(store.get_run(&id)?.status, RunStatus::Succeeded, "{seen:?}");
    assert_eq!(store.list_worktree_leases_for_run(&id)?.len(), 2);
    assert_eq!(store.list_patches_for_run(&id)?.len(), 2);
    for node in nodes {
        assert_eq!(
            store.get_run_node(&node.id)?.worktree_path,
            node.worktree_path
        );
    }
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn queued_fusion_cannot_turn_into_a_chat_request_after_restart() -> TestResult {
    let home = tempdir()?;
    let repo = tempdir()?;
    let config = test_config(home.path(), None);
    let db = Store::open(&config.db_path)?;
    let ws = db.create_workspace(
        "Fusion",
        &repo.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    let thread = db.create_thread(&ws.id, None, "Fusion", WorkspaceMode::Engineering)?;
    let run = db.create_run(
        &thread.id,
        RunShape::Single,
        IsolationMode::WorktreeCow,
        "Fuse",
        Some("claude"),
        None,
    )?;
    db.create_run_node(
        &run.id,
        "fusion_chef",
        NodeKind::Agent,
        "Fusion Chef",
        Some("claude"),
        None,
        &[],
        None,
    )?;
    db.claim_thread_active_run(&thread.id, &run.id)?;
    drop(db);
    let handle = legato_daemon::start_server(config).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let db = &handle.state.store;
    let before = db.get_run(&run.id)?;
    assert_eq!(before.status, RunStatus::Interrupted);
    assert!(
        db.interruption_notice_id(&run.id, before.run_epoch)?
            .is_none()
    );
    let result = client
        .call::<_, RunStartResult>(
            "run.resume",
            &RunResumeParams {
                run_id: run.id.clone(),
            },
        )
        .await;
    assert!(result.is_err_and(|err| err.detail.contains("retry fusion")));
    assert_eq!(db.get_run(&run.id)?.run_epoch, before.run_epoch);
    assert!(db.get_thread(&thread.id)?.active_run_id.is_none());
    handle.shutdown().await;
    Ok(())
}
