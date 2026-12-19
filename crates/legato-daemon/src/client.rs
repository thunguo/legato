use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use legato_protocol::{
    DaemonHelloParams, DaemonHelloResult, ErrorCode, PROTOCOL_VERSION, PushEvent, RpcError,
    RpcRequest, RpcResponse, ShutdownForUpgradeParams, ShutdownForUpgradeResult, WireFrame,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};

/// Multiplexed async client talking to `legatod` over Unix Domain Socket.
///
/// Supports concurrent RPC calls and zero-polling server push event subscriptions.
#[derive(Debug, Clone)]
pub struct DaemonClient {
    out_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<RpcResponse>>>>,
    push_tx: broadcast::Sender<(u64, PushEvent)>,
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

        let (read_half, mut write_half) = stream.into_split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<RpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (push_tx, _) = broadcast::channel(1024);

        tokio::spawn(async move {
            while let Some(mut line) = out_rx.recv().await {
                line.push('\n');
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });

        let pending_reader = Arc::clone(&pending);
        let push_reader = push_tx.clone();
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
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<(u64, PushEvent)> {
        self.push_tx.subscribe()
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
