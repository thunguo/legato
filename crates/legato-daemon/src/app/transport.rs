use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use legato_protocol::{ErrorCode, RpcError, RpcRequest, RpcResponse, WireFrame};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use super::context::DaemonState;

/// The registration belongs to the socket, even if the client disappears without
/// sending watch(false). Serialize both the flag and count under the watch lock.
pub struct PreviewWatch {
    pub(crate) boards: crate::services::run_board::Connection,
    demand: watch::Sender<usize>,
    enabled: std::sync::atomic::AtomicBool,
}

impl PreviewWatch {
    pub fn set(&self, enabled: bool) {
        self.demand.send_if_modified(|total| {
            if self
                .enabled
                .swap(enabled, std::sync::atomic::Ordering::Relaxed)
                == enabled
            {
                return false;
            }
            if enabled {
                *total += 1;
            } else {
                *total -= 1;
            }
            true
        });
    }
}

impl Drop for PreviewWatch {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// Transport-level RPC dispatcher callback supplied by the crate composition root (`lib.rs`)
/// so `app` remains strictly below `rpc` with zero cyclic dependency.
pub type RpcDispatcher = Arc<
    dyn Fn(
            Arc<DaemonState>,
            Arc<PreviewWatch>,
            RpcRequest,
        ) -> Pin<Box<dyn Future<Output = RpcResponse> + Send>>
        + Send
        + Sync,
>;

/// Bind a Unix Domain Socket, removing a stale socket file if present.
pub fn bind_uds(socket_path: &Path) -> Result<UnixListener, std::io::Error> {
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if socket_path.exists() {
        let _ = std::fs::remove_file(socket_path);
    }
    UnixListener::bind(socket_path)
}

/// Serve full-duplex NDJSON JSON-RPC 2.0 + Push Events over a Unix Domain Socket.
/// All accepted connection tasks are tracked in a `JoinSet` and cleanly drained on shutdown.
pub async fn serve_uds(
    listener: UnixListener,
    socket_path: PathBuf,
    state: Arc<DaemonState>,
    dispatcher: RpcDispatcher,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _addr)) => {
                        let st = Arc::clone(&state);
                        let disp = Arc::clone(&dispatcher);
                        let sd = shutdown_rx.clone();
                        connections.spawn(async move {
                            handle_uds_connection(stream, st, disp, sd).await;
                        });
                    }
                    Err(err) => {
                        tracing::error!("uds accept failed: {err}");
                        break;
                    }
                }
            }
        }
        while connections.try_join_next().is_some() {}
    }
    connections.abort_all();
    while connections.join_next().await.is_some() {}
    let _ = std::fs::remove_file(&socket_path);
}

/// Serve optional loopback WebSocket JSON-RPC 2.0 + Push Events authenticated by Bearer token.
pub async fn serve_ws(
    listener: TcpListener,
    bearer_token: String,
    state: Arc<DaemonState>,
    dispatcher: RpcDispatcher,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _addr)) => {
                        let st = Arc::clone(&state);
                        let disp = Arc::clone(&dispatcher);
                        let token = bearer_token.clone();
                        let sd = shutdown_rx.clone();
                        connections.spawn(async move {
                            handle_ws_connection(stream, token, st, disp, sd).await;
                        });
                    }
                    Err(err) => {
                        tracing::error!("ws accept failed: {err}");
                        break;
                    }
                }
            }
        }
        while connections.try_join_next().is_some() {}
    }
    connections.abort_all();
    while connections.join_next().await.is_some() {}
}

/// Transport-agnostic text frame source/sink bridged into one unified `run_session_loop`.
trait FrameReader: Send {
    fn next_frame(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>>;
}

trait FrameWriter: Send + 'static {
    fn write_frame(&mut self, payload: String) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;
}

struct UdsReader {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
}

impl FrameReader for UdsReader {
    fn next_frame(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        Box::pin(async move {
            loop {
                match self.lines.next_line().await {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if !trimmed.is_empty() {
                            return Some(trimmed.to_owned());
                        }
                    }
                    Ok(None) | Err(_) => return None,
                }
            }
        })
    }
}

struct UdsWriter {
    write_half: tokio::net::unix::OwnedWriteHalf,
}

impl FrameWriter for UdsWriter {
    fn write_frame(
        &mut self,
        mut payload: String,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async move {
            payload.push('\n');
            self.write_half.write_all(payload.as_bytes()).await.is_ok()
        })
    }
}

type WsSplitSink =
    futures_util::stream::SplitSink<tokio_tungstenite::WebSocketStream<TcpStream>, WsMessage>;
type WsSplitStream =
    futures_util::stream::SplitStream<tokio_tungstenite::WebSocketStream<TcpStream>>;

struct WsReader {
    source: WsSplitStream,
}

impl FrameReader for WsReader {
    fn next_frame(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        Box::pin(async move {
            loop {
                match self.source.next().await {
                    Some(Ok(WsMessage::Text(text))) => return Some(text.to_string()),
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => return None,
                    Some(Ok(_)) => continue,
                }
            }
        })
    }
}

struct WsWriter {
    sink: WsSplitSink,
}

impl FrameWriter for WsWriter {
    fn write_frame(&mut self, payload: String) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async move {
            self.sink
                .send(WsMessage::Text(payload.into()))
                .await
                .is_ok()
        })
    }
}

const UDS_SOCKET_BUF_BYTES: usize = 256 * 1024;

#[cfg(unix)]
fn tune_uds_buffers(stream: &UnixStream) {
    let sock = socket2::SockRef::from(stream);
    let _ = sock.set_recv_buffer_size(UDS_SOCKET_BUF_BYTES);
    let _ = sock.set_send_buffer_size(UDS_SOCKET_BUF_BYTES);
}

async fn handle_uds_connection(
    stream: UnixStream,
    state: Arc<DaemonState>,
    dispatcher: RpcDispatcher,
    shutdown_rx: watch::Receiver<bool>,
) {
    #[cfg(unix)]
    tune_uds_buffers(&stream);
    let (read_half, write_half) = stream.into_split();
    let reader = UdsReader {
        lines: BufReader::new(read_half).lines(),
    };
    let writer = UdsWriter { write_half };
    run_session_loop(reader, writer, state, dispatcher, shutdown_rx).await;
}

async fn handle_ws_connection(
    stream: TcpStream,
    expected_token: String,
    state: Arc<DaemonState>,
    dispatcher: RpcDispatcher,
    shutdown_rx: watch::Receiver<bool>,
) {
    let expected_header = format!("Bearer {expected_token}");
    let expected_query = format!("token={expected_token}");

    let ws_stream = match accept_hdr_async(stream, move |req: &Request, resp: Response| {
        let header_ok = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == expected_header);
        let query_ok = req
            .uri()
            .query()
            .is_some_and(|q| q.split('&').any(|part| part == expected_query));
        if header_ok || query_ok {
            Ok(resp)
        } else {
            let mut err_resp = ErrorResponse::new(Some("unauthorized".to_owned()));
            *err_resp.status_mut() = StatusCode::UNAUTHORIZED;
            Err(err_resp)
        }
    })
    .await
    {
        Ok(ws) => ws,
        Err(_) => return,
    };

    let (sink, source) = ws_stream.split();
    run_session_loop(
        WsReader { source },
        WsWriter { sink },
        state,
        dispatcher,
        shutdown_rx,
    )
    .await;
}

/// Unified full-duplex RPC + Push Event session loop shared by UDS and WebSocket transports.
/// Tracks every in-flight RPC dispatch task in a `JoinSet` so disconnect/shutdown cleanly aborts
/// and reaps orphaned tasks without leaking sockets or futures.
async fn run_session_loop<R: FrameReader, W: FrameWriter>(
    mut reader: R,
    mut writer: W,
    state: Arc<DaemonState>,
    dispatcher: RpcDispatcher,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

    let writer_task = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if !writer.write_frame(frame).await {
                break;
            }
        }
    });

    let (board_tx, mut board_rx) = mpsc::unbounded_channel();
    let mut durable_rx = state.publisher.subscribe_durable();
    let mut ephemeral_rx = state.publisher.subscribe_ephemeral();
    let push_store = state.store.clone();
    let push_out = out_tx.clone();
    let mut push_shutdown = shutdown_rx.clone();
    let mut last_durable_seq = state.publisher.latest_seq();
    let push_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = push_shutdown.changed() => {
                    if *push_shutdown.borrow() {
                        break;
                    }
                }
                event = durable_rx.recv() => {
                    match event {
                        Ok((seq, push)) => {
                            if seq > 0 && seq <= last_durable_seq {
                                continue;
                            }
                            if seq > last_durable_seq {
                                last_durable_seq = seq;
                            }
                            if let Ok(encoded) = serde_json::to_string(&WireFrame::Push {
                                seq,
                                push: Box::new(push),
                            }) && push_out.send(encoded).is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // Self-heal durable lag from SQLite `events` so no state/attention frame is silently dropped.
                            let since = last_durable_seq;
                            if let Ok(replayed) = push_store
                                .run_read(move |s| s.replay_push_events(since, 500))
                                .await
                            {
                                for item in replayed.events {
                                    if item.seq > last_durable_seq {
                                        last_durable_seq = item.seq;
                                        if let Ok(encoded) = serde_json::to_string(&WireFrame::Push {
                                            seq: item.seq,
                                            push: Box::new(item.event),
                                        }) && push_out.send(encoded).is_err()
                                        {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                Some(board) = board_rx.recv() => {
                    if let Ok(encoded) = serde_json::to_string(&WireFrame::Push {
                        seq: 0,
                        push: Box::new(legato_protocol::PushEvent::RunBoardChanged(board)),
                    }) && push_out.send(encoded).is_err() {
                        break;
                    }
                }
                event = ephemeral_rx.recv() => {
                    match event {
                        Ok(push) => {
                            if let Ok(encoded) = serde_json::to_string(&WireFrame::Push {
                                seq: 0,
                                push: Box::new(push),
                            }) && push_out.send(encoded).is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let preview = Arc::new(PreviewWatch {
        boards: crate::services::run_board::Connection::new(state.board_tx.clone(), board_tx),
        demand: state.preview_demand.clone(),
        enabled: false.into(),
    });
    let mut inflight = JoinSet::new();
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            next = reader.next_frame() => {
                match next {
                    Some(raw) => {
                        let st = Arc::clone(&state);
                        let disp = Arc::clone(&dispatcher);
                        let tx = out_tx.clone();
                        let watch=Arc::clone(&preview);
                        inflight.spawn(async move {
                            let response = match serde_json::from_str::<RpcRequest>(&raw) {
                                Ok(req) => disp(st, watch, req).await,
                                Err(err) => RpcResponse::err(
                                    "",
                                    RpcError::new(ErrorCode::InvalidParams, err.to_string()),
                                ),
                            };
                            if let Ok(encoded) = serde_json::to_string(&WireFrame::Response { response }) {
                                let _ = tx.send(encoded);
                            }
                        });
                    }
                    None => break,
                }
            }
        }
        while inflight.try_join_next().is_some() {}
    }

    inflight.abort_all();
    while inflight.join_next().await.is_some() {}
    drop(preview);
    push_task.abort();
    drop(out_tx);
    let _ = writer_task.await;
}
