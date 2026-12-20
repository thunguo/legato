use std::sync::Arc;
use std::time::Duration;

use legato_daemon::DaemonConfig;
use legato_protocol::{ErrorCode, RpcError};
use serde_json::{Value, json};
use tokio::sync::Barrier;

use super::desktop::{ConnectionSlot, ensure_client_with_config};
use super::{encode_err, encode_ok};

#[tokio::test]
async fn concurrent_ensure_client_serializes_cold_start_without_double_spawn()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let config = Arc::new(DaemonConfig {
        home_dir: dir.path().to_path_buf(),
        socket_path: dir.path().join("legato.sock"),
        db_path: dir.path().join("legato.db"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::ZERO,
    });
    let slot = Arc::new(ConnectionSlot::new());
    let barrier = Arc::new(Barrier::new(16));

    let mut tasks = Vec::with_capacity(16);
    for _ in 0..16 {
        let slot = Arc::clone(&slot);
        let config = Arc::clone(&config);
        let barrier = Arc::clone(&barrier);
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            let client = ensure_client_with_config(&slot, &config).await?;
            let status = client.raw_call("daemon.status", json!({})).await?;
            Ok::<_, RpcError>(status)
        }));
    }

    let mut observed_pids = Vec::with_capacity(16);
    for task in tasks {
        let status = task.await??;
        let pid = status
            .get("pid")
            .and_then(Value::as_u64)
            .ok_or("missing pid in daemon.status")?;
        observed_pids.push(pid);
    }

    assert_eq!(observed_pids.len(), 16);
    assert!(
        observed_pids.iter().all(|&p| p == observed_pids[0]),
        "all 16 concurrent callers must share one daemon instance: {observed_pids:?}"
    );
    assert!(
        slot.embedded.lock().await.is_some(),
        "embedded daemon handle must be initialized once"
    );

    // Clean shutdown removes UDS socket cleanly.
    *slot.client.lock().await = None;
    if let Some(handle) = slot.embedded.lock().await.take() {
        handle.shutdown().await;
    }
    assert!(!config.socket_path.exists());
    Ok(())
}

#[test]
fn encode_ok_and_encode_err_preserve_structured_envelope() -> Result<(), Box<dyn std::error::Error>>
{
    let ok: Value = serde_json::from_str(&encode_ok(json!({ "ready": true })))?;
    assert_eq!(ok["ok"], json!(true));
    assert_eq!(ok["data"]["ready"], json!(true));

    let err: Value = serde_json::from_str(&encode_err(RpcError::new(
        ErrorCode::InvalidParams,
        "missing workspace_id",
    )))?;
    assert_eq!(err["ok"], json!(false));
    assert_eq!(err["error"]["code"], json!("INVALID_PARAMS"));
    assert_eq!(err["error"]["detail"], json!("missing workspace_id"));
    Ok(())
}
