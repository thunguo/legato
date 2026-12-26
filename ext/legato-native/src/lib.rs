//! Thin NSH 0.10.0 native bridge between the Legato UI and `legatod`.
//!
//! Architecture boundary:
//! - ZERO direct SQLite access
//! - ZERO polling timers (`next_event` asynchronously awaits real server push frames)
//! - Structured `ErrorCode` JSON responses (never localized prose)

#[cfg(not(unix))]
use legato_protocol::ErrorCode;
use legato_protocol::RpcError;
use nsh_core::prelude::*;
use serde_json::{Value, json};

#[native_module("legato-native")]
fn native(registry: &mut Registry) {
    registry.module::<Daemon>();
}

/// Asynchronous client bridge to the local Legato v2 daemon (`legatod`).
#[derive(Debug)]
#[module]
pub struct Daemon;

fn encode_ok(value: Value) -> String {
    serde_json::to_string(&json!({ "ok": true, "data": value }))
        .unwrap_or_else(|_| r#"{"ok":false,"error":{"code":"INTERNAL_ERROR","jsonrpc_code":-32603,"detail":"encode failed"}}"#.to_owned())
}

fn encode_err(err: RpcError) -> String {
    serde_json::to_string(&json!({ "ok": false, "error": err }))
        .unwrap_or_else(|_| r#"{"ok":false,"error":{"code":"INTERNAL_ERROR","jsonrpc_code":-32603,"detail":"encode failed"}}"#.to_owned())
}

#[cfg(unix)]
mod desktop {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, OnceLock};

    use futures_channel::oneshot;
    use legato_client::{DaemonClient, UpgradeNegotiation};
    use legato_daemon::{DaemonConfig, DaemonHandle, start_server};
    use legato_protocol::{ErrorCode, PushEvent, RpcError};
    use serde_json::{Value, json};
    use tokio::runtime::Runtime;
    use tokio::sync::{Mutex, broadcast};
    use uuid::Uuid;

    use super::{encode_err, encode_ok};

    type PushReceiver = Arc<Mutex<broadcast::Receiver<(u64, PushEvent)>>>;

    pub(super) struct ConnectionSlot {
        init_lock: Mutex<()>,
        pub(super) client: Mutex<Option<DaemonClient>>,
        pub(super) embedded: Mutex<Option<DaemonHandle>>,
    }

    impl ConnectionSlot {
        pub(super) fn new() -> Self {
            Self {
                init_lock: Mutex::new(()),
                client: Mutex::new(None),
                embedded: Mutex::new(None),
            }
        }
    }

    struct BridgeState {
        runtime: Runtime,
        conn: ConnectionSlot,
        subscriptions: Mutex<HashMap<String, PushReceiver>>,
        preview_windows: Mutex<HashSet<String>>,
        board_windows: Mutex<HashMap<String, HashSet<String>>>,
    }

    static BRIDGE: OnceLock<Result<Arc<BridgeState>, String>> = OnceLock::new();

    fn state() -> Result<Arc<BridgeState>, RpcError> {
        let initialized = BRIDGE.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("legato-native")
                .build()
                .map(|runtime| {
                    Arc::new(BridgeState {
                        runtime,
                        conn: ConnectionSlot::new(),
                        subscriptions: Mutex::new(HashMap::new()),
                        preview_windows: Mutex::new(HashSet::new()),
                        board_windows: Mutex::new(HashMap::new()),
                    })
                })
                .map_err(|err| err.to_string())
        });
        match initialized {
            Ok(st) => Ok(Arc::clone(st)),
            Err(msg) => Err(RpcError::new(ErrorCode::DaemonUnavailable, msg.clone())),
        }
    }

    async fn ensure_client(st: &BridgeState) -> Result<DaemonClient, RpcError> {
        let config = DaemonConfig::default_home();
        ensure_client_with_config(&st.conn, &config).await
    }

    pub(super) async fn ensure_client_with_config(
        conn: &ConnectionSlot,
        config: &DaemonConfig,
    ) -> Result<DaemonClient, RpcError> {
        // Fast path: already connected.
        if let Some(existing) = conn.client.lock().await.as_ref() {
            return Ok(existing.clone());
        }

        // Serialize cold-start connect / upgrade negotiation / embedded boot so concurrent
        // startup RPCs never race to double-connect or double-spawn `legatod`.
        let _init_guard = conn.init_lock.lock().await;
        if let Some(existing) = conn.client.lock().await.as_ref() {
            return Ok(existing.clone());
        }

        let expected_version = legato_daemon::DAEMON_VERSION;

        let client = match DaemonClient::connect(&config.socket_path).await {
            Ok(existing) => match existing
                .negotiate_or_drain_for_upgrade(
                    &config.socket_path,
                    "legato-desktop",
                    expected_version,
                )
                .await?
            {
                UpgradeNegotiation::Ready(_) => existing,
                UpgradeNegotiation::DrainedForRestart { .. } => {
                    let mut emb_guard = conn.embedded.lock().await;
                    let handle = start_server(config.clone()).await.map_err(|err| {
                        RpcError::new(ErrorCode::DaemonUnavailable, err.to_string())
                    })?;
                    *emb_guard = Some(handle);
                    let fresh = DaemonClient::connect(&config.socket_path).await?;
                    let _ = fresh.hello("legato-desktop", expected_version).await?;
                    fresh
                }
            },
            Err(_) => {
                // Start an in-process legatod server listening on the standard UDS socket
                // so desktop UI always boots cleanly without manual daemon setup.
                let mut emb_guard = conn.embedded.lock().await;
                if emb_guard.is_none() {
                    let handle = start_server(config.clone()).await.map_err(|err| {
                        RpcError::new(ErrorCode::DaemonUnavailable, err.to_string())
                    })?;
                    *emb_guard = Some(handle);
                }
                let fresh = DaemonClient::connect(&config.socket_path).await?;
                let _ = fresh.hello("legato-desktop", expected_version).await?;
                fresh
            }
        };

        let mut guard = conn.client.lock().await;
        *guard = Some(client.clone());
        Ok(client)
    }

    pub async fn call(method: String, params_json: String) -> String {
        let st = match state() {
            Ok(s) => s,
            Err(err) => return encode_err(err),
        };
        let params: Value = if params_json.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str(&params_json) {
                Ok(v) => v,
                Err(err) => {
                    return encode_err(RpcError::new(ErrorCode::InvalidParams, err.to_string()));
                }
            }
        };

        let (tx, rx) = oneshot::channel();
        st.runtime.spawn({
            let st = Arc::clone(&st);
            async move {
                let res = async {
                    let client = ensure_client(&st).await?;
                    if method == "run.board.watch"
                        && let Some(id) = params["subscription_id"].as_str()
                    {
                        let run = params["run_id"].as_str().ok_or_else(|| {
                            RpcError::new(ErrorCode::InvalidParams, "missing run")
                        })?;
                        let enabled = params["enabled"].as_bool().ok_or_else(|| {
                            RpcError::new(ErrorCode::InvalidParams, "missing enabled")
                        })?;
                        // All desktop windows share the socket. Serialize changes to its run set.
                        let mut boards = st.board_windows.lock().await;
                        if enabled {
                            if !st.subscriptions.lock().await.contains_key(id) {
                                return Ok(json!({"board":null}));
                            }
                            let result = client
                                .raw_call(&method, json!({"run_id":run,"enabled":true}))
                                .await?;
                            boards
                                .entry(run.to_owned())
                                .or_default()
                                .insert(id.to_owned());
                            return Ok(result);
                        }
                        if let Some(windows) = boards.get_mut(run)
                            && windows.remove(id)
                            && windows.is_empty()
                        {
                            boards.remove(run);
                            client
                                .raw_call(&method, json!({"run_id":run,"enabled":false}))
                                .await?;
                        }
                        return Ok(json!({"board":null}));
                    }
                    if method == "thread.preview.watch"
                        && let Some(id) = params["subscription_id"].as_str()
                    {
                        let enabled = params["enabled"].as_bool().ok_or_else(|| {
                            RpcError::new(ErrorCode::InvalidParams, "missing enabled")
                        })?;
                        let mut windows = st.preview_windows.lock().await;
                        if enabled && st.subscriptions.lock().await.contains_key(id) {
                            windows.insert(id.to_owned());
                        } else {
                            windows.remove(id);
                        }
                        client
                            .raw_call(&method, json!({"enabled":!windows.is_empty()}))
                            .await?;
                        return Ok(json!({"enabled":enabled}));
                    }
                    client.raw_call(&method, params).await
                }
                .await;
                let _ = tx.send(match res {
                    Ok(v) => encode_ok(v),
                    Err(err) => {
                        if err.code == ErrorCode::DaemonUnavailable {
                            *st.conn.client.lock().await = None;
                        }
                        encode_err(err)
                    }
                });
            }
        });

        rx.await.unwrap_or_else(|_| {
            encode_err(RpcError::new(
                ErrorCode::DaemonUnavailable,
                "native call channel dropped",
            ))
        })
    }

    pub async fn subscribe() -> String {
        let st = match state() {
            Ok(s) => s,
            Err(err) => return encode_err(err),
        };
        let (tx, rx) = oneshot::channel();
        st.runtime.spawn({
            let st = Arc::clone(&st);
            async move {
                let res = async {
                    let client = ensure_client(&st).await?;
                    let sub_id = format!("sub_{}", Uuid::new_v4().simple());
                    let receiver = Arc::new(Mutex::new(client.subscribe()));
                    st.subscriptions
                        .lock()
                        .await
                        .insert(sub_id.clone(), receiver);
                    Ok::<_, RpcError>(json!({ "subscription_id": sub_id }))
                }
                .await;
                let _ = tx.send(match res {
                    Ok(v) => encode_ok(v),
                    Err(err) => encode_err(err),
                });
            }
        });
        rx.await.unwrap_or_else(|_| {
            encode_err(RpcError::new(
                ErrorCode::DaemonUnavailable,
                "subscribe channel dropped",
            ))
        })
    }

    /// Zero-polling push wait: suspends asynchronously until `legatod` emits a PushEvent.
    pub async fn next_event(subscription_id: String) -> String {
        let st = match state() {
            Ok(s) => s,
            Err(err) => return encode_err(err),
        };
        let (tx, rx) = oneshot::channel();
        st.runtime.spawn({
            let st = Arc::clone(&st);
            async move {
                let receiver = st.subscriptions.lock().await.get(&subscription_id).cloned();
                let Some(receiver) = receiver else {
                    let _ = tx.send(encode_ok(json!({ "closed": true })));
                    return;
                };
                let mut guard = receiver.lock().await;
                let payload = match guard.recv().await {
                    Ok((seq, push)) => {
                        encode_ok(json!({ "closed": false, "seq": seq, "push": push }))
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        encode_ok(json!({"closed":false,"resync":true}))
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        st.subscriptions.lock().await.remove(&subscription_id);
                        // Clear stale client slot so the next RPC/subscribe immediately reconnects.
                        *st.conn.client.lock().await = None;
                        encode_ok(json!({ "closed": true }))
                    }
                };
                let _ = tx.send(payload);
            }
        });
        rx.await
            .unwrap_or_else(|_| encode_ok(json!({ "closed": true })))
    }

    pub async fn unsubscribe(subscription_id: String) -> String {
        let st = match state() {
            Ok(s) => s,
            Err(err) => return encode_err(err),
        };
        let (tx, rx) = oneshot::channel();
        st.runtime.spawn({
            let st = Arc::clone(&st);
            async move {
                let removed = st
                    .subscriptions
                    .lock()
                    .await
                    .remove(&subscription_id)
                    .is_some();
                {
                    let mut boards = st.board_windows.lock().await;
                    let mut releases = Vec::new();
                    boards.retain(|run, windows| {
                        windows.remove(&subscription_id);
                        if windows.is_empty() {
                            releases.push(run.clone());
                            false
                        } else {
                            true
                        }
                    });
                    let client = st.conn.client.lock().await.clone();
                    if let Some(client) = client {
                        for run in releases {
                            let _ = client
                                .raw_call("run.board.watch", json!({"run_id":run,"enabled":false}))
                                .await;
                        }
                    }
                }
                let mut windows = st.preview_windows.lock().await;
                if windows.remove(&subscription_id)
                    && windows.is_empty()
                    && let Some(client) = st.conn.client.lock().await.clone()
                {
                    let _ = client
                        .raw_call("thread.preview.watch", json!({"enabled":false}))
                        .await;
                }
                let _ = tx.send(encode_ok(json!({ "removed": removed })));
            }
        });
        rx.await
            .unwrap_or_else(|_| encode_ok(json!({ "removed": false })))
    }

    pub async fn shutdown() -> String {
        let Ok(st) = state() else {
            return encode_ok(json!({ "shutdown": false }));
        };
        let (tx, rx) = oneshot::channel();
        st.runtime.spawn({
            let st = Arc::clone(&st);
            async move {
                *st.conn.client.lock().await = None;
                st.subscriptions.lock().await.clear();
                st.preview_windows.lock().await.clear();
                st.board_windows.lock().await.clear();
                let handle = st.conn.embedded.lock().await.take();
                let did = if let Some(h) = handle {
                    h.shutdown().await;
                    true
                } else {
                    false
                };
                let _ = tx.send(encode_ok(json!({ "shutdown": did })));
            }
        });
        rx.await
            .unwrap_or_else(|_| encode_ok(json!({ "shutdown": false })))
    }

    pub async fn pick_folder() -> String {
        #[cfg(target_os = "macos")]
        {
            let st = match state() {
                Ok(s) => s,
                Err(err) => return encode_err(err),
            };
            let (tx, rx) = oneshot::channel();
            st.runtime.spawn(async move {
                let output = tokio::task::spawn_blocking(|| {
                    std::process::Command::new("osascript")
                        .args([
                            "-e",
                            "POSIX path of (choose folder with prompt \"Select Workspace Folder\")",
                        ])
                        .output()
                })
                .await;
                let response = match output {
                    Ok(Ok(out)) if out.status.success() => {
                        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                        encode_ok(json!({ "path": path }))
                    }
                    Ok(Ok(_)) => encode_ok(json!({ "path": Value::Null })),
                    Ok(Err(err)) => encode_err(RpcError::new(ErrorCode::IoError, err.to_string())),
                    Err(err) => {
                        encode_err(RpcError::new(ErrorCode::InternalError, err.to_string()))
                    }
                };
                let _ = tx.send(response);
            });
            rx.await
                .unwrap_or_else(|_| encode_ok(json!({ "path": Value::Null })))
        }
        #[cfg(not(target_os = "macos"))]
        {
            encode_err(RpcError::new(
                ErrorCode::UnsupportedPlatform,
                "native folder picker is currently implemented for macOS",
            ))
        }
    }
}

#[cfg(all(test, unix))]
mod tests;

#[module]
impl Daemon {
    /// Invoke a typed JSON-RPC 2.0 method on `legatod`.
    pub async fn call(method: String, params_json: String) -> String {
        #[cfg(unix)]
        {
            desktop::call(method, params_json).await
        }
        #[cfg(not(unix))]
        {
            let _ = (method, params_json);
            encode_err(RpcError::new(
                ErrorCode::UnsupportedPlatform,
                "use WebSocket transport on non-desktop platforms",
            ))
        }
    }

    /// Open a zero-polling push event subscription on `legatod`.
    pub async fn subscribe() -> String {
        #[cfg(unix)]
        {
            desktop::subscribe().await
        }
        #[cfg(not(unix))]
        {
            encode_err(RpcError::new(
                ErrorCode::UnsupportedPlatform,
                "use WebSocket transport on non-desktop platforms",
            ))
        }
    }

    /// Await the next real-time push event for `subscription_id` (zero polling).
    pub async fn next_event(subscription_id: String) -> String {
        #[cfg(unix)]
        {
            desktop::next_event(subscription_id).await
        }
        #[cfg(not(unix))]
        {
            let _ = subscription_id;
            encode_err(RpcError::new(
                ErrorCode::UnsupportedPlatform,
                "use WebSocket transport on non-desktop platforms",
            ))
        }
    }

    /// Close an active push subscription.
    pub async fn unsubscribe(subscription_id: String) -> String {
        #[cfg(unix)]
        {
            desktop::unsubscribe(subscription_id).await
        }
        #[cfg(not(unix))]
        {
            let _ = subscription_id;
            encode_ok(json!({ "removed": false }))
        }
    }

    /// Gracefully tear down the embedded `legatod` instance on desktop exit.
    pub async fn shutdown() -> String {
        #[cfg(unix)]
        {
            desktop::shutdown().await
        }
        #[cfg(not(unix))]
        {
            encode_ok(json!({ "shutdown": false }))
        }
    }

    /// Open the OS native workspace folder chooser.
    pub async fn pick_folder() -> String {
        #[cfg(unix)]
        {
            desktop::pick_folder().await
        }
        #[cfg(not(unix))]
        {
            encode_err(RpcError::new(
                ErrorCode::UnsupportedPlatform,
                "folder picker unavailable on this platform",
            ))
        }
    }
}
