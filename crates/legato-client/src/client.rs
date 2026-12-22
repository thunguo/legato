use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use legato_protocol::{
    DaemonHelloParams, DaemonHelloResult, DaemonStatus, ErrorCode, PROTOCOL_VERSION, PushEvent,
    RpcError, RpcRequest, RpcResponse, ShutdownForUpgradeParams, ShutdownForUpgradeResult,
    WireFrame,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};

/// Result of negotiating version compatibility with an already-running `legatod`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeNegotiation {
    /// Connected daemon already matches protocol and version.
    Ready(DaemonHelloResult),
    /// Older idle daemon was gracefully drained and exited; caller should start the new daemon.
    DrainedForRestart { previous_version: String },
}

async fn wait_for_socket_cleared(socket_path: &Path, timeout: Duration) {
    let deadline = tokio::time::Instant::now() + timeout;
    while socket_path.exists() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

type SharedPushSender = Arc<std::sync::Mutex<Option<broadcast::Sender<(u64, PushEvent)>>>>;

/// Multiplexed async client talking to `legatod` over Unix Domain Socket.
///
/// Supports concurrent RPC calls and zero-polling server push event subscriptions.
#[derive(Debug, Clone)]
pub struct DaemonClient {
    out_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<RpcResponse>>>>,
    /// Shared slot cleared immediately by the UDS reader task on EOF so every
    /// `broadcast::Receiver` wakes up with `RecvError::Closed` instead of deadlocking!
    push_tx: SharedPushSender,
    next_id: Arc<AtomicU64>,
}

impl DaemonClient {
    /// Connect to a running `legatod` instance via Unix Domain Socket.
    pub async fn connect(socket_path: impl AsRef<Path>) -> Result<Self, RpcError> {
        let stream = UnixStream::connect(socket_path.as_ref())
            .await
            .map_err(|err| {
                RpcError::new(
                    ErrorCode::DaemonUnavailable,
                    format!(
                        "failed to connect to {}: {err}",
                        socket_path.as_ref().display()
                    ),
                )
                .retryable(true)
            })?;

        #[cfg(unix)]
        {
            const UDS_SOCKET_BUF_BYTES: usize = 256 * 1024;
            let sock = socket2::SockRef::from(&stream);
            let _ = sock.set_recv_buffer_size(UDS_SOCKET_BUF_BYTES);
            let _ = sock.set_send_buffer_size(UDS_SOCKET_BUF_BYTES);
        }

        let (read_half, mut write_half) = stream.into_split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<RpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (push_sender, _) = broadcast::channel(2048);
        let push_tx = Arc::new(std::sync::Mutex::new(Some(push_sender.clone())));

        tokio::spawn(async move {
            while let Some(mut line) = out_rx.recv().await {
                line.push('\n');
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });

        let pending_reader = Arc::clone(&pending);
        let push_slot_reader = Arc::clone(&push_tx);
        let push_reader = push_sender;
        tokio::spawn(async move {
            let mut lines = BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(frame) = serde_json::from_str::<WireFrame>(&line) else {
                    continue;
                };
                match frame {
                    WireFrame::Response { response } => {
                        let waiter = pending_reader.lock().await.remove(&response.id);
                        if let Some(tx) = waiter {
                            let _ = tx.send(response);
                        }
                    }
                    WireFrame::Push { seq, push } => {
                        let _ = push_reader.send((seq, *push));
                    }
                }
            }
            // Drop BOTH sender clones on EOF so every subscriber receives `RecvError::Closed` immediately.
            if let Ok(mut guard) = push_slot_reader.lock() {
                let _ = guard.take();
            }
            drop(push_reader);
            // Fail all remaining in-flight RPCs cleanly on disconnect.
            let mut guard = pending_reader.lock().await;
            for (id, tx) in guard.drain() {
                let _ = tx.send(RpcResponse::err(
                    id,
                    RpcError::new(ErrorCode::DaemonUnavailable, "daemon connection closed")
                        .retryable(true),
                ));
            }
        });

        Ok(Self {
            out_tx,
            pending,
            push_tx,
            next_id: Arc::new(AtomicU64::new(1)),
        })
    }

    /// Subscribe to real-time server push events (zero polling).
    /// Returns an already-closed receiver if the UDS reader has already disconnected.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<(u64, PushEvent)> {
        if let Ok(guard) = self.push_tx.lock()
            && let Some(tx) = guard.as_ref()
        {
            return tx.subscribe();
        }
        let (tx, rx) = broadcast::channel(1);
        drop(tx);
        rx
    }

    /// Perform protocol version handshake with `legatod`.
    pub async fn hello(
        &self,
        client_name: &str,
        client_version: &str,
    ) -> Result<DaemonHelloResult, RpcError> {
        self.call(
            "daemon.hello",
            &DaemonHelloParams {
                client_name: client_name.to_owned(),
                client_version: client_version.to_owned(),
                protocol_version: PROTOCOL_VERSION,
            },
        )
        .await
    }

    /// Request graceful daemon drain and shutdown for hot-upgrade handoff.
    pub async fn shutdown_for_upgrade(
        &self,
        reason: Option<String>,
        grace_period_ms: Option<u64>,
    ) -> Result<ShutdownForUpgradeResult, RpcError> {
        self.call(
            "daemon.shutdown_for_upgrade",
            &ShutdownForUpgradeParams {
                reason,
                grace_period_ms,
            },
        )
        .await
    }

    /// Negotiate handshake and seamlessly upgrade an older daemon when idle.
    ///
    /// - If `daemon.hello` succeeds and `daemon_version == expected_version`, returns `Ready`.
    /// - If `ProtocolMismatch` or `daemon_version != expected_version`:
    ///   - Checks `daemon.status`: when `active_runs == 0`, issues `daemon.shutdown_for_upgrade`
    ///     and waits for the old socket to clear so the caller can spawn the new daemon cleanly.
    ///   - When `active_runs > 0`, returns `Err(ErrorCode::DaemonUpgrading)` without disrupting
    ///     in-flight runs.
    pub async fn negotiate_or_drain_for_upgrade(
        &self,
        socket_path: &Path,
        client_name: &str,
        expected_version: &str,
    ) -> Result<UpgradeNegotiation, RpcError> {
        match self.hello(client_name, expected_version).await {
            Ok(hello) if hello.compatible && hello.daemon_version == expected_version => {
                Ok(UpgradeNegotiation::Ready(hello))
            }
            Ok(hello) => {
                if hello.status.active_runs > 0 {
                    return Err(RpcError::new(
                        ErrorCode::DaemonUpgrading,
                        format!(
                            "daemon v{} has {} active run(s); will upgrade automatically once idle",
                            hello.daemon_version, hello.status.active_runs
                        ),
                    )
                    .retryable(true));
                }
                let _ = self
                    .shutdown_for_upgrade(
                        Some(format!(
                            "auto-upgrade {} -> {expected_version}",
                            hello.daemon_version
                        )),
                        Some(15_000),
                    )
                    .await?;
                wait_for_socket_cleared(socket_path, Duration::from_secs(15)).await;
                Ok(UpgradeNegotiation::DrainedForRestart {
                    previous_version: hello.daemon_version,
                })
            }
            Err(err) if err.code == ErrorCode::ProtocolMismatch => {
                // Check if idle before requesting graceful upgrade stop.
                let active_runs = self
                    .call::<_, DaemonStatus>("daemon.status", &serde_json::json!({}))
                    .await
                    .map(|s| s.active_runs)
                    .unwrap_or(0);
                if active_runs > 0 {
                    return Err(RpcError::new(
                        ErrorCode::DaemonUpgrading,
                        format!(
                            "legacy daemon has {active_runs} active run(s); waiting to finish before upgrade"
                        ),
                    )
                    .retryable(true));
                }
                let _ = self
                    .shutdown_for_upgrade(
                        Some("protocol mismatch auto-upgrade".to_owned()),
                        Some(15_000),
                    )
                    .await?;
                wait_for_socket_cleared(socket_path, Duration::from_secs(15)).await;
                Ok(UpgradeNegotiation::DrainedForRestart {
                    previous_version: "legacy".to_owned(),
                })
            }
            Err(err) => Err(err),
        }
    }

    /// Typed RPC invocation.
    pub async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R, RpcError> {
        let params_val = serde_json::to_value(params)
            .map_err(|err| RpcError::new(ErrorCode::InvalidParams, err.to_string()))?;
        let raw_result = self.raw_call(method, params_val).await?;
        serde_json::from_value(raw_result)
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))
    }

    /// Untyped JSON value RPC invocation (used by the thin NSH native bridge).
    pub async fn raw_call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = format!("req_{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let req = RpcRequest::new(id.clone(), method, params);
        let encoded = serde_json::to_string(&req)
            .map_err(|err| RpcError::new(ErrorCode::InvalidParams, err.to_string()))?;

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);

        if self.out_tx.send(encoded).is_err() {
            self.pending.lock().await.remove(&id);
            return Err(
                RpcError::new(ErrorCode::DaemonUnavailable, "daemon channel closed")
                    .retryable(true),
            );
        }

        let response = rx.await.map_err(|_| {
            RpcError::new(ErrorCode::DaemonUnavailable, "daemon response dropped").retryable(true)
        })?;

        if let Some(err) = response.error {
            return Err(err);
        }
        Ok(response.result.unwrap_or(Value::Null))
    }
}
