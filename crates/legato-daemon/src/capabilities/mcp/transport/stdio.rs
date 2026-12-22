use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use legato_protocol::{ErrorCode, RpcError};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use super::inbound::{Frames, Framing, shared_message};
use super::pending::{InFlight, Pending};
use super::{McpClientCallbacks, build_reverse_response};

pub(super) struct StdioTransport {
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Pending,
    child: Mutex<Option<Child>>,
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
        let mut stdout = child.stdout.take().ok_or_else(|| {
            RpcError::new(ErrorCode::InternalError, "stdio MCP stdout unavailable")
        })?;
        let stderr = child.stderr.take();

        let stdin_arc = Arc::new(Mutex::new(stdin));
        let pending = Pending::default();
        let stderr_buf = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));

        let stderr_buf_clone = Arc::clone(&stderr_buf);
        let stderr_task = tokio::spawn(async move {
            if let Some(mut stderr) = stderr {
                let mut chunk = [0; 4096];
                while let Ok(n @ 1..) = stderr.read(&mut chunk).await {
                    let mut tail = stderr_buf_clone.lock().await;
                    let excess = (tail.len() + n).saturating_sub(8192);
                    tail.drain(..excess);
                    tail.extend_from_slice(&chunk[..n]);
                }
            }
        });

        let pending_reader = pending.clone();
        let stdin_reader = Arc::clone(&stdin_arc);
        let stderr_reader = Arc::clone(&stderr_buf);
        let closed_reader = Arc::clone(&closed);
        let reader_task = tokio::spawn(async move {
            let mut lines = Frames::new(Framing::Stdio, Some(&pending_reader));
            let mut chunk = [0; 8192];
            while let Ok(n) = stdout.read(&mut chunk).await {
                // EOF terminates a final line even without a trailing LF.
                let bytes = if n == 0 {
                    b"\n".as_slice()
                } else {
                    &chunk[..n]
                };
                for part in bytes.split_inclusive(|&b| b == b'\n') {
                    let Some(line) = lines.push(part) else {
                        continue;
                    };
                    let Some(val) = shared_message(&pending_reader, &line, line.len()) else {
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
                            let resp =
                                build_reverse_response(req_id, method_owned, params, &cb).await;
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
                }
                if n == 0 {
                    break;
                }
            }

            // EOF: mark dead and fail all still-pending requests with stderr diagnostic.
            closed_reader.store(true, Ordering::Release);
            let diag = String::from_utf8_lossy(&stderr_reader.lock().await)
                .trim()
                .to_owned();
            let err_msg = if diag.is_empty() {
                "stdio MCP server closed stdout unexpectedly".to_owned()
            } else {
                format!("stdio MCP server exited: {diag}")
            };
            pending_reader.disconnect(&err_msg);
        });

        Ok(Self {
            stdin: stdin_arc,
            pending,
            child: Mutex::new(Some(child)),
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
        call: &mut InFlight<'_>,
        msg: &Value,
    ) -> Result<Value, RpcError> {
        let stdin = Arc::clone(&self.stdin).lock_owned().await;
        let rx = call.register(&self.pending);
        write_line(stdin, msg).await?;
        rx.await.map_err(|_| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "stdio MCP server disconnected",
            )
        })?
    }

    pub(super) async fn notify(&self, msg: &Value) -> Result<(), RpcError> {
        write_stdio_json(&self.stdin, msg).await
    }

    pub(super) async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.pending.disconnect("stdio MCP server disconnected");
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
    write_line(Arc::clone(stdin).lock_owned().await, val).await
}

async fn write_line(
    mut guard: tokio::sync::OwnedMutexGuard<ChildStdin>,
    val: &Value,
) -> Result<(), RpcError> {
    let mut encoded = serde_json::to_string(val).map_err(|err| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("failed to encode MCP JSON: {err}"),
        )
    })?;
    encoded.push('\n');
    // Once started, finish this line before a cancellation can acquire stdin.
    // Dropping write_all mid-frame would corrupt the next JSON-RPC message.
    tokio::spawn(async move {
        guard.write_all(encoded.as_bytes()).await?;
        guard.flush().await
    })
    .await
    .map_err(|err| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("MCP stdio writer failed: {err}"),
        )
    })?
    .map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("failed to write MCP stdio stdin: {err}"),
        )
    })
}
