use std::time::Duration;

use legato_client::DaemonClient;
use legato_daemon::{DaemonConfig, start_server};
use legato_protocol::{
    AgentSelection, IsolationMode, MessageRole, NodeStatus, PushEvent, RunResumeParams, RunShape,
    RunStartParams, RunStartResult, RunStatus, WorkspaceMode,
};
use tokio::time::timeout;

#[tokio::test]
async fn resume_restores_the_inflight_session_even_if_the_thread_binding_changed()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempfile::tempdir()?;
    let root = tempfile::tempdir()?;
    let config = |delay| DaemonConfig {
        home_dir: home.path().to_owned(),
        socket_path: home.path().join("legatod.sock"),
        db_path: home.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: delay,
    };
    let server = start_server(config(Duration::from_secs(5))).await?;
    let db = &server.state.store;
    let cwd = root.path().display().to_string();
    let mode = WorkspaceMode::Engineering;
    let isolation = IsolationMode::ReadOnly;
    let ws = db.create_workspace("test", &cwd, mode, isolation)?;
    let thread = db.create_thread(&ws.id, None, "session recovery", mode)?;
    let agent = "legato-demo";
    let client = DaemonClient::connect(&server.socket_path).await?;
    let mut events = server.state.events_tx.subscribe();
    let start = RunStartParams {
        thread_id: thread.id.clone(),
        prompt: "Review the workspace".into(),
        shape: RunShape::Single,
        agents: vec![AgentSelection {
            agent_id: agent.into(),
            model: None,
            reasoning_effort: None,
            role_tag: None,
            binding_override: None,
            native_permission: None,
            smart_risk_assist: None,
        }],
        isolation_mode: isolation,
        ..Default::default()
    };
    let started: RunStartResult = client.call("run.start", &start).await?;
    let run_id = started.run.id;
    let node_id = &started.nodes[0].id;
    timeout(Duration::from_secs(8), async {
        loop {
            if let (_, PushEvent::RunActivity(activity)) = events.recv().await?
                && activity.run_id == run_id
            {
                break Ok::<_, tokio::sync::broadcast::error::RecvError>(());
            }
        }
    })
    .await??;
    assert_eq!(db.get_run_node(node_id)?.status, NodeStatus::Running);
    let sid = db
        .run_node_native_session(node_id)?
        .ok_or("missing in-flight ID")?;
    assert_eq!(db.get_native_session_id(&thread.id, agent)?, None);
    server.state.run_engine.drain(Duration::ZERO).await?;
    let saved = db.resume_checkpoint(&run_id)?.ok_or("missing checkpoint")?;
    assert_eq!(saved.nodes[0].native_session_id.as_ref(), Some(&sid));
    drop(client);
    server.shutdown().await;

    let server = start_server(config(Duration::ZERO)).await?;
    let db = &server.state.store;
    db.append_message(
        &thread.id,
        None,
        None,
        MessageRole::Assistant,
        Some(agent),
        "another turn",
    )?;
    db.upsert_native_binding(&thread.id, agent, "another-session", &cwd, "{}")?;
    let mut events = server.state.events_tx.subscribe();
    let client = DaemonClient::connect(&server.socket_path).await?;
    let resumed: RunStartResult = client
        .call("run.resume", &RunResumeParams { run_id })
        .await?;
    timeout(Duration::from_secs(8), async {
        loop {
            if let (_, PushEvent::RunUpdated(run)) = events.recv().await?
                && run.id == resumed.run.id
                && matches!(run.status, RunStatus::Succeeded | RunStatus::Failed)
            {
                assert_eq!(run.status, RunStatus::Succeeded, "{run:?}");
                break Ok::<_, tokio::sync::broadcast::error::RecvError>(());
            }
        }
    })
    .await??;
    let node = db.get_run_node(node_id)?;
    assert!(node.output_md.contains(&sid), "{}", node.output_md);
    assert_eq!(db.get_native_session_id(&thread.id, agent)?, Some(sid));
    server.shutdown().await;
    Ok(())
}
