use std::path::Path;
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use legato_protocol::{ErrorCode, RpcError, RpcRequest, RpcResponse, WireFrame};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::router::DaemonState;

/// Serve full-duplex NDJSON JSON-RPC 2.0 + Push Events over a Unix Domain Socket.
pub async fn serve_uds(
    listener: UnixListener,
    socket_path: std::path::PathBuf,
    state: Arc<DaemonState>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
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
                        let sd = shutdown_rx.clone();
                        tokio::spawn(async move {
                            handle_uds_connection(stream, st, sd).await;
                        });
                    }
                    Err(err) => {
                        tracing::error!("uds accept failed: {err}");
                        break;
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_file(&socket_path);
}

async fn handle_uds_connection(
    stream: UnixStream,
    state: Arc<DaemonState>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half).lines();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

    // Writer task serializes responses and push frames onto the socket.
    let writer_task = tokio::spawn(async move {
        while let Some(mut line) = out_rx.recv().await {
            line.push('\n');
            if write_half.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });

    // Push-event forwarder task (zero polling!).
    let mut push_rx = state.events_tx.subscribe();
    let push_out = out_tx.clone();
    let mut push_shutdown = shutdown_rx.clone();
    let push_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = push_shutdown.changed() => {
                    if *push_shutdown.borrow() {
                        break;
                    }
                }
                event = push_rx.recv() => {
                    match event {
                        Ok((seq, push)) => {
                            if let Ok(encoded) = serde_json::to_string(&WireFrame::Push {
                                seq,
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

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            next = reader.next_line() => {
                match next {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let st = Arc::clone(&state);
                        let tx = out_tx.clone();
                        let raw = trimmed.to_owned();
                        tokio::spawn(async move {
                            let response = match serde_json::from_str::<RpcRequest>(&raw) {
                                Ok(req) => st.dispatch(req).await,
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
                    Ok(None) | Err(_) => break,
                }
            }
        }
    }

    push_task.abort();
    drop(out_tx);
    let _ = writer_task.await;
}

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

/// Serve optional loopback WebSocket JSON-RPC 2.0 + Push Events authenticated by Bearer token.
pub async fn serve_ws(
    listener: TcpListener,
    bearer_token: String,
    state: Arc<DaemonState>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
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
                        let token = bearer_token.clone();
                        let sd = shutdown_rx.clone();
                        tokio::spawn(async move {
                            handle_ws_connection(stream, token, st, sd).await;
                        });
                    }
                    Err(err) => {
                        tracing::error!("ws accept failed: {err}");
                        break;
                    }
                }
            }
        }
    }
}

async fn handle_ws_connection(
    stream: TcpStream,
    expected_token: String,
    state: Arc<DaemonState>,
    mut shutdown_rx: watch::Receiver<bool>,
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

    let (mut ws_sink, mut ws_source) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

    let writer_task = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if ws_sink.send(WsMessage::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    let mut push_rx = state.events_tx.subscribe();
    let push_out = out_tx.clone();
    let mut push_shutdown = shutdown_rx.clone();
    let push_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = push_shutdown.changed() => {
                    if *push_shutdown.borrow() {
                        break;
                    }
                }
                event = push_rx.recv() => {
                    match event {
                        Ok((seq, push)) => {
                            if let Ok(encoded) = serde_json::to_string(&WireFrame::Push {
                                seq,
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

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            msg = ws_source.next() => {
                match msg {
                    Some(Ok(WsMessage::Text(text))) => {
                        let st = Arc::clone(&state);
                        let tx = out_tx.clone();
                        let raw = text.to_string();
                        tokio::spawn(async move {
                            let response = match serde_json::from_str::<RpcRequest>(&raw) {
                                Ok(req) => st.dispatch(req).await,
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
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }

    push_task.abort();
    drop(out_tx);
    let _ = writer_task.await;
}
