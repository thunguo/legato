use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use legato_protocol::{ErrorCode, RpcError};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;

use super::{McpClientCallbacks, PendingRpcMap, build_reverse_response, extract_jsonrpc_result};

pub(super) struct StdioTransport {
    stdin: Arc<Mutex<ChildStdin>>,
    pending: PendingRpcMap,
    child: Mutex<Option<Child>>,
    stderr_buf: Arc<Mutex<String>>,
    closed: Arc<AtomicBool>,
    reader_task: Mutex<Option<JoinHandle<()>>>,
    stderr_task: Mutex<Option<JoinHandle<()>>>,
}

impl StdioTransport {
    pub(super) async fn spawn(
        command: &str,
        args: &[String],
        cwd: Option<&Path>,
        env: &BTreeMap<String, String>,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(dir) = cwd
            && dir.is_dir()
        {
            cmd.current_dir(dir);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn().map_err(|err| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("failed to spawn stdio MCP server '{command}': {err}"),
            )
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            RpcError::new(ErrorCode::InternalError, "stdio MCP stdin unavailable")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            RpcError::new(ErrorCode::InternalError, "stdio MCP stdout unavailable")
        })?;
        let stderr = child.stderr.take();

        let stdin_arc = Arc::new(Mutex::new(stdin));
        let pending: PendingRpcMap = Arc::new(Mutex::new(HashMap::new()));
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        let closed = Arc::new(AtomicBool::new(false));

        let stderr_buf_clone = Arc::clone(&stderr_buf);
        let stderr_task = tokio::spawn(async move {
            if let Some(s) = stderr {
                let mut lines = BufReader::new(s).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut guard = stderr_buf_clone.lock().await;
                    if guard.len() > 8192 {
                        let mut keep_from = guard.len().saturating_sub(4096);
                        while keep_from < guard.len() && !guard.is_char_boundary(keep_from) {
                            keep_from += 1;
                        }
                        let drained = guard[keep_from..].to_owned();
                        *guard = drained;
                    }
                    guard.push_str(&line);
                    guard.push('\n');
                }
            }
        });

        let pending_reader = Arc::clone(&pending);
        let stdin_reader = Arc::clone(&stdin_arc);
        let stderr_reader = Arc::clone(&stderr_buf);
        let closed_reader = Arc::clone(&closed);
        let reader_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() || !trimmed.starts_with('{') {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };

                // Reverse server -> client JSON-RPC request (has both `id` and `method`).
                if let (Some(req_id), Some(method)) = (
                    val.get("id").cloned(),
                    val.get("method").and_then(Value::as_str),
                ) {
                    let method_owned = method.to_owned();
                    let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
                    let cb = callbacks.clone();
                    let stdin_reply = Arc::clone(&stdin_reader);
                    tokio::spawn(async move {
                        let resp = build_reverse_response(req_id, method_owned, params, &cb).await;
                        let _ = write_stdio_json(&stdin_reply, &resp).await;
                    });
                    continue;
                }

                // Server notification (`method` without `id`).
                if let Some(method) = val.get("method").and_then(Value::as_str) {
                    let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
                    (callbacks.on_notification)(method.to_owned(), params);
                    continue;
                }

                // Response to one of our outgoing requests.
                if let Some(id_num) = val.get("id").and_then(Value::as_i64)
                    && let Some(tx) = pending_reader.lock().await.remove(&id_num)
                {
                    let _ = tx.send(extract_jsonrpc_result(&val));
                }
            }

            // EOF: mark dead and fail all still-pending requests with stderr diagnostic.
            closed_reader.store(true, Ordering::Release);
            let diag = stderr_reader.lock().await.trim().to_owned();
            let err_msg = if diag.is_empty() {
                "stdio MCP server closed stdout unexpectedly".to_owned()
            } else {
                format!("stdio MCP server exited: {diag}")
            };
            let mut map = pending_reader.lock().await;
            for (_, tx) in map.drain() {
                let _ = tx.send(Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    err_msg.clone(),
                )));
            }
        });

        Ok(Self {
            stdin: stdin_arc,
            pending,
            child: Mutex::new(Some(child)),
            stderr_buf,
            closed,
            reader_task: Mutex::new(Some(reader_task)),
            stderr_task: Mutex::new(Some(stderr_task)),
        })
    }

    pub(super) async fn is_alive(&self) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let mut guard = self.child.lock().await;
        match guard.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    pub(super) async fn request(
        &self,
        id: i64,
        msg: &Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        if let Err(err) = write_stdio_json(&self.stdin, msg).await {
            self.pending.lock().await.remove(&id);
            return Err(err);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => {
                let diag = self.stderr_buf.lock().await.trim().to_owned();
                Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    if diag.is_empty() {
                        "stdio MCP server disconnected".to_owned()
                    } else {
                        format!("stdio MCP server disconnected: {diag}")
                    },
                ))
            }
            Err(_) => {
                self.pending.lock().await.remove(&id);
                let _ = self
                    .notify(&json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/cancelled",
                        "params": { "requestId": id, "reason": "timeout" }
                    }))
                    .await;
                Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!(
                        "MCP stdio request timed out after {}ms",
                        timeout.as_millis()
                    ),
                ))
            }
        }
    }

    pub(super) async fn notify(&self, msg: &Value) -> Result<(), RpcError> {
        write_stdio_json(&self.stdin, msg).await
    }

    pub(super) async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        if let Some(t) = self.reader_task.lock().await.take() {
            t.abort();
        }
        if let Some(t) = self.stderr_task.lock().await.take() {
            t.abort();
        }
    }
}

async fn write_stdio_json(stdin: &Arc<Mutex<ChildStdin>>, val: &Value) -> Result<(), RpcError> {
    let mut encoded = serde_json::to_string(val).map_err(|err| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("failed to encode MCP JSON: {err}"),
        )
    })?;
    encoded.push('\n');
    let mut guard = stdin.lock().await;
    guard.write_all(encoded.as_bytes()).await.map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed to write MCP stdio stdin: {err}"),
        )
    })?;
    guard.flush().await.map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed to flush MCP stdio stdin: {err}"),
        )
    })
}

// ---------------------------------------------------------------------------
// 2. Streamable HTTP Transport (MCP 2025-03-26)
// ---------------------------------------------------------------------------
