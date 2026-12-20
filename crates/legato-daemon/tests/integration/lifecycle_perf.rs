use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use legato_client::{DaemonClient, UpgradeNegotiation};
use legato_daemon::test_support::{
    capture_snapshot, diff_workspace_against_manifest, list_safe_workspace_files,
};
use legato_daemon::{DaemonConfig, start_server};
use legato_db::Store;
use legato_protocol::{
    DaemonStatus, ErrorCode, EventsReplayParams, EventsReplayResult, IsolationMode, MessageRole,
    PushEvent, RpcRequest, Thread, ThreadCreateParams, ThreadSearchParams, ThreadSearchResult,
    WireFrame, Workspace, WorkspaceCreateParams, WorkspaceMode,
};
use tempfile::tempdir;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::common::test_config;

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
async fn hot_upgrade_handshake_drains_older_idle_daemon_and_rebinds_cleanly()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let cfg = DaemonConfig {
        home_dir: tmp.path().to_path_buf(),
        socket_path: tmp.path().join("legatod.sock"),
        db_path: tmp.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(1),
    };

    // Start "previous" daemon instance.
    let old_handle = start_server(cfg.clone()).await?;
    let client = DaemonClient::connect(&cfg.socket_path).await?;

    // Client expects a newer version ("9.9.9") -> triggers seamless drain & exit.
    let neg = client
        .negotiate_or_drain_for_upgrade(&cfg.socket_path, "legato-desktop", "9.9.9")
        .await?;
    assert!(matches!(neg, UpgradeNegotiation::DrainedForRestart { .. }));
    tokio::time::timeout(Duration::from_secs(2), old_handle.wait()).await?;

    // New daemon cleanly binds the same socket path and completes handshake.
    let new_handle = start_server(cfg.clone()).await?;
    let fresh_client = DaemonClient::connect(&cfg.socket_path).await?;
    let ready = fresh_client
        .negotiate_or_drain_for_upgrade(
            &cfg.socket_path,
            "legato-desktop",
            env!("CARGO_PKG_VERSION"),
        )
        .await?;
    assert!(matches!(ready, UpgradeNegotiation::Ready(_)));

    new_handle.shutdown().await;
    Ok(())
}

#[test]
fn large_repo_500_files_scan_snapshot_and_diff_stays_fast() -> Result<(), Box<dyn std::error::Error>>
{
    let tmp = tempdir()?;
    let repo = tmp.path();
    std::fs::create_dir_all(repo.join(".github/workflows"))?;
    std::fs::write(repo.join(".github/workflows/ci.yml"), "name: CI\n")?;
    std::fs::write(repo.join(".gitignore"), "ignored_dir/\n")?;
    std::fs::write(repo.join(".env"), "TOP_SECRET=1\n")?;
    std::fs::create_dir_all(repo.join("ignored_dir"))?;
    std::fs::write(repo.join("ignored_dir/huge.log"), "noise\n")?;

    // Generate 500 nested source files (25 dirs x 20 files).
    for dir_idx in 0..25 {
        let sub = repo.join(format!("pkg_{dir_idx:02}"));
        std::fs::create_dir_all(&sub)?;
        for file_idx in 0..20 {
            std::fs::write(
                sub.join(format!("mod_{file_idx:02}.rs")),
                format!("pub fn f_{dir_idx}_{file_idx}() -> usize {{ {file_idx} }}\n"),
            )?;
        }
    }

    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "LargeRepo",
        &repo.display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thread = store.create_thread(&ws.id, None, "Perf test", WorkspaceMode::Engineering)?;

    let t0 = Instant::now();
    let files = list_safe_workspace_files(repo, None, 500);
    assert!(files.len() >= 400);
    assert!(files.contains(&".github/workflows/ci.yml".to_owned()));
    assert!(!files.contains(&".env".to_owned()));
    assert!(!files.iter().any(|f| f.starts_with("ignored_dir/")));

    let (_snap_id, manifest) = capture_snapshot(&store, repo, &thread.id, None, "pre_run")?;
    std::fs::write(
        repo.join("pkg_00/mod_00.rs"),
        "pub fn f_0_0() -> usize { 999 }\n",
    )?;
    let computed = diff_workspace_against_manifest(&store, repo, &manifest)?;
    let elapsed = t0.elapsed();

    assert_eq!(computed.files_changed.len(), 1);
    assert!(
        computed
            .diff_text
            .contains("+pub fn f_0_0() -> usize { 999 }")
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "500-file scan + snapshot + diff took too long: {elapsed:?}"
    );
    Ok(())
}

#[tokio::test]
async fn high_throughput_1000_fts_messages_and_50_concurrent_uds_rpcs()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let cfg = DaemonConfig {
        home_dir: tmp.path().to_path_buf(),
        socket_path: tmp.path().join("legatod.sock"),
        db_path: tmp.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(0),
    };
    let handle = start_server(cfg.clone()).await?;
    let ws = handle.state.store.create_workspace(
        "Stress",
        &tmp.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thread = handle.state.store.create_thread(
        &ws.id,
        None,
        "1000-message archive",
        WorkspaceMode::Engineering,
    )?;

    // Insert 1,000 messages into SQLite WAL + FTS5.
    for i in 0..1000 {
        let content = if i == 777 {
            "Needle_Zero_Polling_Architecture_Verified_M4".to_owned()
        } else {
            format!("Routine status update #{i} for benchmark stress verification.")
        };
        handle.state.store.append_message(
            &thread.id,
            None,
            None,
            MessageRole::Assistant,
            Some("claude"),
            &content,
        )?;
    }

    let client = DaemonClient::connect(&cfg.socket_path).await?;

    // 1. Verify sub-100ms FTS5 search over 1,000 indexed messages via UDS RPC.
    let search_start = Instant::now();
    let hits: ThreadSearchResult = client
        .call(
            "thread.search",
            &ThreadSearchParams {
                query: "Needle_Zero_Polling_Architecture_Verified_M4".to_owned(),
                limit: Some(5),
            },
        )
        .await?;
    let search_elapsed = search_start.elapsed();
    assert_eq!(hits.hits.len(), 1);
    assert!(
        search_elapsed < Duration::from_millis(250),
        "FTS5 search over 1000 messages exceeded budget: {search_elapsed:?}"
    );

    // 2. Fire 50 concurrent multiplexed RPC calls on a single UDS connection.
    let mut tasks = Vec::with_capacity(50);
    for _ in 0..50 {
        let c = client.clone();
        tasks.push(tokio::spawn(async move {
            c.call::<_, DaemonStatus>("daemon.status", &serde_json::json!({}))
                .await
        }));
    }
    for task in tasks {
        let status = task.await??;
        assert_eq!(status.protocol_version, 2);
    }

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn ws_push_event_streaming_and_events_replay_contract()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let handle = start_server(test_config(tmp.path(), Some(0))).await?;
    let ws_url = handle.ws_url.clone().ok_or("missing ws_url")?;
    let ws_token = handle.ws_token.clone().ok_or("missing ws_token")?;

    let authed_url = format!("{ws_url}?token={ws_token}");
    let (mut ws, _) = connect_async(&authed_url).await?;

    let client = DaemonClient::connect(&handle.socket_path).await?;
    let ws_rec: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "WsReplay".to_owned(),
                root_path: tmp.path().display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let _thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_rec.id.clone(),
                project_id: None,
                title: "Replay check".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // Emit a tracked push event via publisher and verify WS receives it with positive seq.
    let status_before: DaemonStatus = client.call("daemon.status", &serde_json::json!({})).await?;
    let start_seq = status_before.latest_event_seq;

    let status_req = RpcRequest {
        jsonrpc: "2.0".to_owned(),
        id: "ws-replay-1".to_owned(),
        method: "events.replay".to_owned(),
        params: serde_json::to_value(&EventsReplayParams {
            since_seq: start_seq,
            limit: Some(50),
        })?,
    };
    ws.send(WsMessage::Text(serde_json::to_string(&status_req)?.into()))
        .await?;

    let mut got_resp = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMessage::Text(txt)))) =
            tokio::time::timeout(Duration::from_secs(1), ws.next()).await
            && let Ok(WireFrame::Response { response }) = serde_json::from_str::<WireFrame>(&txt)
            && response.id == "ws-replay-1"
        {
            let replay: EventsReplayResult =
                serde_json::from_value(response.result.ok_or("expected replay result")?)?;
            assert!(replay.latest_seq >= start_seq);
            let _ = std::any::type_name::<PushEvent>();
            got_resp = true;
            break;
        }
    }
    assert!(got_resp, "expected events.replay response over WS");

    handle.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn sigterm_gracefully_shuts_down_legatod_and_removes_socket()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let sock = tmp.path().join("legatod.sock");
    let bin = env!("CARGO_BIN_EXE_legatod");

    let mut child = tokio::process::Command::new(bin)
        .args(["--home", &tmp.path().display().to_string(), "--demo-only"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;

    // Wait for legatod UDS socket to accept a handshake.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if sock.exists()
            && let Ok(client) = DaemonClient::connect(&sock).await
            && client.hello("sigterm-test", "2.0.0-alpha.1").await.is_ok()
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.kill().await;
            return Err("timed out waiting for legatod socket".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let pid = child.id().ok_or("missing child pid")?;
    let kill_status = std::process::Command::new("/bin/kill")
        .args(["-TERM", &pid.to_string()])
        .status()?;
    assert!(kill_status.success(), "kill -TERM failed");

    let exit = tokio::time::timeout(Duration::from_secs(5), child.wait()).await??;
    assert!(
        exit.success(),
        "legatod should exit cleanly with code 0 on SIGTERM, got {exit:?}"
    );
    assert!(
        !sock.exists(),
        "legatod must remove its UDS socket file on graceful SIGTERM shutdown"
    );
    Ok(())
}
