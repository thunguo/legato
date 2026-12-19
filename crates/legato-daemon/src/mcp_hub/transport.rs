use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, Request, Uri};
use http_body_util::{BodyExt, Full};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use legato_protocol::{ErrorCode, RpcError};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, RwLock, oneshot};
use tokio::task::JoinHandle;

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

pub type HttpClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, Full<Bytes>>;
type PendingRpcMap = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>>>;

/// Build an HTTPS+HTTP/1.1 client reusing rustls + webpki roots from the workspace.
pub fn build_http_client() -> Result<HttpClient, RpcError> {
    let https = HttpsConnectorBuilder::new()
        .with_webpki_roots()
        .https_or_http()
        .enable_http1()
        .build();
    Ok(Client::builder(TokioExecutor::new()).build(https))
}

/// Async handler for upstream server -> Legato reverse requests
/// (`roots/list`, `sampling/createMessage`, `elicitation/create`, `ping`).
pub type ReverseRequestHandler = Arc<
    dyn Fn(String, Value) -> Pin<Box<dyn Future<Output = Result<Value, (i32, String)>> + Send>>
        + Send
        + Sync,
>;

/// Sync callback for upstream server notifications
/// (`notifications/tools/list_changed`, `notifications/progress`, `notifications/message`, etc.).
pub type NotificationHandler = Arc<dyn Fn(String, Value) + Send + Sync>;

#[derive(Clone)]
pub struct McpClientCallbacks {
    pub on_server_request: ReverseRequestHandler,
    pub on_notification: NotificationHandler,
}

impl std::fmt::Debug for McpClientCallbacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpClientCallbacks").finish_non_exhaustive()
    }
}

impl Default for McpClientCallbacks {
    fn default() -> Self {
        Self {
            on_server_request: Arc::new(|method, _params| {
                Box::pin(async move {
                    if method == "ping" {
                        Ok(json!({}))
                    } else if method == "roots/list" {
                        Ok(json!({ "roots": [] }))
                    } else {
                        Err((-32601, format!("unsupported reverse request '{method}'")))
                    }
                })
            }),
            on_notification: Arc::new(|_, _| {}),
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpInitializeInfo {
    pub protocol_version: String,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub capabilities: Value,
}

enum TransportInner {
    Stdio(StdioTransport),
    StreamableHttp(StreamableHttpTransport),
    Sse(SseTransport),
}

/// Unified upstream MCP client supporting `stdio`, `Streamable HTTP`, and legacy `SSE`.
pub struct McpUpstreamClient {
    inner: TransportInner,
    timeout: Duration,
    next_id: AtomicI64,
    init_info: RwLock<Option<McpInitializeInfo>>,
}

impl std::fmt::Debug for McpUpstreamClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match &self.inner {
            TransportInner::Stdio(_) => "stdio",
            TransportInner::StreamableHttp(_) => "streamable_http",
            TransportInner::Sse(_) => "sse",
        };
        f.debug_struct("McpUpstreamClient")
            .field("transport", &kind)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl McpUpstreamClient {
    pub async fn connect_stdio(
        command: &str,
        args: &[String],
        cwd: Option<&Path>,
        env: &BTreeMap<String, String>,
        timeout: Duration,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let transport = StdioTransport::spawn(command, args, cwd, env, callbacks).await?;
        let client = Self {
            inner: TransportInner::Stdio(transport),
            timeout,
            next_id: AtomicI64::new(1),
            init_info: RwLock::new(None),
        };
        client.initialize().await?;
        Ok(client)
    }

    pub async fn connect_streamable_http(
        url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        timeout: Duration,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let transport =
            StreamableHttpTransport::new(url, headers, bearer_token, timeout, callbacks)?;
        let client = Self {
            inner: TransportInner::StreamableHttp(transport),
            timeout,
            next_id: AtomicI64::new(1),
            init_info: RwLock::new(None),
        };
        client.initialize().await?;
        Ok(client)
    }

    pub async fn connect_sse(
        url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        timeout: Duration,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let transport = SseTransport::connect(url, headers, bearer_token, timeout, callbacks).await?;
        let client = Self {
            inner: TransportInner::Sse(transport),
            timeout,
            next_id: AtomicI64::new(1),
            init_info: RwLock::new(None),
        };
        client.initialize().await?;
        Ok(client)
    }

    pub async fn initialize_info(&self) -> Option<McpInitializeInfo> {
        self.init_info.read().await.clone()
    }

    async fn initialize(&self) -> Result<McpInitializeInfo, RpcError> {
        let res = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "roots": { "listChanged": true },
                        "sampling": {},
                        "elicitation": {}
                    },
                    "clientInfo": {
                        "name": "legato",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )
            .await?;

        let info = McpInitializeInfo {
            protocol_version: res
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2024-11-05")
                .to_owned(),
            server_name: res
                .pointer("/serverInfo/name")
                .and_then(Value::as_str)
                .map(str::to_owned),
            server_version: res
                .pointer("/serverInfo/version")
                .and_then(Value::as_str)
                .map(str::to_owned),
            capabilities: res.get("capabilities").cloned().unwrap_or_else(|| json!({})),
        };

        // Best-effort `notifications/initialized`.
        let _ = self.notify("notifications/initialized", json!({})).await;

        *self.init_info.write().await = Some(info.clone());
        Ok(info)
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        match &self.inner {
            TransportInner::Stdio(t) => t.request(id, &msg, self.timeout).await,
            TransportInner::StreamableHttp(t) => t.request(id, &msg, self.timeout).await,
            TransportInner::Sse(t) => t.request(id, &msg, self.timeout).await,
        }
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        match &self.inner {
            TransportInner::Stdio(t) => t.notify(&msg).await,
            TransportInner::StreamableHttp(t) => t.notify(&msg).await,
            TransportInner::Sse(t) => t.notify(&msg).await,
        }
    }

    pub async fn list_tools(&self) -> Result<Vec<Value>, RpcError> {
        let res = self.request("tools/list", json!({})).await?;
        Ok(res
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        progress_token: Option<Value>,
    ) -> Result<Value, RpcError> {
        let mut params = json!({
            "name": name,
            "arguments": arguments
        });
        if let Some(token) = progress_token
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("_meta".to_owned(), json!({ "progressToken": token }));
        }
        self.request("tools/call", params).await
    }

    pub async fn list_resources(&self) -> Result<Vec<Value>, RpcError> {
        match self.request("resources/list", json!({})).await {
            Ok(res) => Ok(res
                .get("resources")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()),
            Err(_) => Ok(Vec::new()),
        }
    }

    pub async fn list_resource_templates(&self) -> Result<Vec<Value>, RpcError> {
        match self.request("resources/templates/list", json!({})).await {
            Ok(res) => Ok(res
                .get("resourceTemplates")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()),
            Err(_) => Ok(Vec::new()),
        }
    }

    pub async fn read_resource(&self, uri: &str) -> Result<Value, RpcError> {
        self.request("resources/read", json!({ "uri": uri })).await
    }

    pub async fn subscribe_resource(&self, uri: &str) -> Result<Value, RpcError> {
        self.request("resources/subscribe", json!({ "uri": uri }))
            .await
    }

    pub async fn unsubscribe_resource(&self, uri: &str) -> Result<Value, RpcError> {
        self.request("resources/unsubscribe", json!({ "uri": uri }))
            .await
    }

    pub async fn list_prompts(&self) -> Result<Vec<Value>, RpcError> {
        match self.request("prompts/list", json!({})).await {
            Ok(res) => Ok(res
                .get("prompts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()),
            Err(_) => Ok(Vec::new()),
        }
    }

    pub async fn get_prompt(&self, name: &str, arguments: Value) -> Result<Value, RpcError> {
        self.request(
            "prompts/get",
            json!({ "name": name, "arguments": arguments }),
        )
        .await
    }

    pub async fn set_logging_level(&self, level: &str) -> Result<Value, RpcError> {
        self.request("logging/setLevel", json!({ "level": level }))
            .await
    }

    pub async fn notify_roots_changed(&self) -> Result<(), RpcError> {
        self.notify("notifications/roots/list_changed", json!({}))
            .await
    }

    pub async fn cancel_request(&self, request_id: Value, reason: Option<&str>) -> Result<(), RpcError> {
        let mut params = json!({ "requestId": request_id });
        if let Some(r) = reason
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("reason".to_owned(), Value::String(r.to_owned()));
        }
        self.notify("notifications/cancelled", params).await
    }

    pub async fn close(&self) {
        match &self.inner {
            TransportInner::Stdio(t) => t.close().await,
            TransportInner::StreamableHttp(t) => t.close().await,
            TransportInner::Sse(t) => t.close().await,
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Stdio Transport
// ---------------------------------------------------------------------------

struct StdioTransport {
    stdin: Arc<Mutex<ChildStdin>>,
    pending: PendingRpcMap,
    child: Mutex<Option<Child>>,
    stderr_buf: Arc<Mutex<String>>,
    reader_task: Mutex<Option<JoinHandle<()>>>,
    stderr_task: Mutex<Option<JoinHandle<()>>>,
}

impl StdioTransport {
    async fn spawn(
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

        let stderr_buf_clone = Arc::clone(&stderr_buf);
        let stderr_task = tokio::spawn(async move {
            if let Some(s) = stderr {
                let mut lines = BufReader::new(s).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut guard = stderr_buf_clone.lock().await;
                    if guard.len() > 8192 {
                        let keep_from = guard.len().saturating_sub(4096);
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
                if let (Some(req_id), Some(method)) =
                    (val.get("id").cloned(), val.get("method").and_then(Value::as_str))
                {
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

            // EOF: fail all still-pending requests with stderr diagnostic.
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
            reader_task: Mutex::new(Some(reader_task)),
            stderr_task: Mutex::new(Some(stderr_task)),
        })
    }

    async fn request(&self, id: i64, msg: &Value, timeout: Duration) -> Result<Value, RpcError> {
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
                    format!("MCP stdio request timed out after {}ms", timeout.as_millis()),
                ))
            }
        }
    }

    async fn notify(&self, msg: &Value) -> Result<(), RpcError> {
        write_stdio_json(&self.stdin, msg).await
    }

    async fn close(&self) {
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

struct StreamableHttpTransport {
    client: HttpClient,
    url: String,
    headers: BTreeMap<String, String>,
    bearer_token: Option<String>,
    session_id: Arc<RwLock<Option<String>>>,
    callbacks: McpClientCallbacks,
}

impl StreamableHttpTransport {
    fn new(
        url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        _timeout: Duration,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let client = build_http_client()?;
        Ok(Self {
            client,
            url: url.trim().to_owned(),
            headers: headers.clone(),
            bearer_token,
            session_id: Arc::new(RwLock::new(None)),
            callbacks,
        })
    }

    async fn build_post(&self, body: &Value) -> Result<Request<Full<Bytes>>, RpcError> {
        let payload = serde_json::to_vec(body).map_err(|err| {
            RpcError::new(ErrorCode::InternalError, format!("JSON encode error: {err}"))
        })?;
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(&self.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", MCP_PROTOCOL_VERSION);

        if let Some(sid) = self.session_id.read().await.as_deref() {
            builder = builder.header("mcp-session-id", sid);
        }
        if let Some(token) = self.bearer_token.as_deref().filter(|t| !t.is_empty()) {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        for (k, v) in &self.headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                builder = builder.header(name, val);
            }
        }
        builder
            .body(Full::new(Bytes::from(payload)))
            .map_err(|err| RpcError::new(ErrorCode::InternalError, format!("HTTP build error: {err}")))
    }

    async fn request(&self, id: i64, msg: &Value, timeout: Duration) -> Result<Value, RpcError> {
        let req = self.build_post(msg).await?;
        let resp = tokio::time::timeout(timeout, self.client.request(req))
            .await
            .map_err(|_| {
                RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("MCP Streamable HTTP request timed out after {}ms", timeout.as_millis()),
                )
            })?
            .map_err(|err| {
                RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("MCP Streamable HTTP transport error: {err}"),
                )
            })?;

        let status = resp.status();
        if let Some(sid) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            && !sid.is_empty()
        {
            *self.session_id.write().await = Some(sid.to_owned());
        }

        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if status.as_u16() == 401 {
            return Err(RpcError::new(
                ErrorCode::Unauthorized,
                "MCP Streamable HTTP server requires OAuth / Bearer authorization (HTTP 401)",
            ));
        }
        if !status.is_success() {
            let body_bytes = resp
                .into_body()
                .collect()
                .await
                .map(|c| c.to_bytes())
                .unwrap_or_default();
            let text = String::from_utf8_lossy(&body_bytes);
            return Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("MCP Streamable HTTP returned HTTP {}: {}", status.as_u16(), text.trim()),
            ));
        }

        if content_type.contains("text/event-stream") {
            let mut body = resp.into_body();
            let mut parser = SseFrameParser::default();
            let mut matched_result: Option<Result<Value, RpcError>> = None;

            let stream_fut = async {
                while let Some(frame_res) = body.frame().await {
                    let frame = frame_res.map_err(|err| {
                        RpcError::new(
                            ErrorCode::AgentExecutionFailed,
                            format!("Streamable HTTP SSE read error: {err}"),
                        )
                    })?;
                    if let Ok(chunk) = frame.into_data() {
                        for evt in parser.push(&chunk) {
                            if evt.data.trim().is_empty() {
                                continue;
                            }
                            let Ok(val) = serde_json::from_str::<Value>(&evt.data) else {
                                continue;
                            };
                            if let (Some(req_id), Some(method)) = (
                                val.get("id").cloned(),
                                val.get("method").and_then(Value::as_str),
                            ) {
                                // Reverse server request delivered mid-stream: reply via POST!
                                let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
                                let reply = build_reverse_response(
                                    req_id,
                                    method.to_owned(),
                                    params,
                                    &self.callbacks,
                                )
                                .await;
                                if let Ok(reply_req) = self.build_post(&reply).await {
                                    let _ = self.client.request(reply_req).await;
                                }
                            } else if let Some(method) = val.get("method").and_then(Value::as_str) {
                                let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
                                (self.callbacks.on_notification)(method.to_owned(), params);
                            } else if val.get("id").and_then(Value::as_i64) == Some(id) {
                                matched_result = Some(extract_jsonrpc_result(&val));
                                return Ok(());
                            }
                        }
                    }
                }
                Ok::<(), RpcError>(())
            };

            tokio::time::timeout(timeout, stream_fut)
                .await
                .map_err(|_| {
                    RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        "MCP Streamable HTTP SSE stream timed out",
                    )
                })??;

            matched_result.unwrap_or_else(|| {
                Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "MCP Streamable HTTP SSE stream ended without matching response",
                ))
            })
        } else {
            let bytes = resp
                .into_body()
                .collect()
                .await
                .map_err(|err| {
                    RpcError::new(
                        ErrorCode::AgentExecutionFailed,
                        format!("MCP Streamable HTTP body read error: {err}"),
                    )
                })?
                .to_bytes();
            let val: Value = serde_json::from_slice(&bytes).map_err(|err| {
                RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("invalid MCP JSON response: {err}"),
                )
            })?;
            extract_jsonrpc_result(&val)
        }
    }

    async fn notify(&self, msg: &Value) -> Result<(), RpcError> {
        let req = self.build_post(msg).await?;
        let resp = self.client.request(req).await.map_err(|err| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("MCP Streamable HTTP notify failed: {err}"),
            )
        })?;
        if !resp.status().is_success() {
            return Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("MCP Streamable HTTP notify returned HTTP {}", resp.status().as_u16()),
            ));
        }
        Ok(())
    }

    async fn close(&self) {
        let Some(sid) = self.session_id.write().await.take() else {
            return;
        };
        let mut builder = Request::builder()
            .method(Method::DELETE)
            .uri(&self.url)
            .header("mcp-session-id", sid);
        if let Some(token) = self.bearer_token.as_deref().filter(|t| !t.is_empty()) {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        if let Ok(req) = builder.body(Full::new(Bytes::new())) {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.client.request(req)).await;
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Legacy HTTP+SSE Transport (MCP 2024-11-05)
// ---------------------------------------------------------------------------

struct SseTransport {
    client: HttpClient,
    post_url: String,
    headers: BTreeMap<String, String>,
    bearer_token: Option<String>,
    pending: PendingRpcMap,
    reader_task: Mutex<Option<JoinHandle<()>>>,
}

impl SseTransport {
    async fn connect(
        sse_url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        timeout: Duration,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let client = build_http_client()?;
        let mut builder = Request::builder()
            .method(Method::GET)
            .uri(sse_url.trim())
            .header("accept", "text/event-stream")
            .header("cache-control", "no-cache");
        if let Some(token) = bearer_token.as_deref().filter(|t| !t.is_empty()) {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        for (k, v) in headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                builder = builder.header(name, val);
            }
        }
        let req = builder
            .body(Full::new(Bytes::new()))
            .map_err(|err| RpcError::new(ErrorCode::InternalError, format!("SSE request build error: {err}")))?;

        let resp = tokio::time::timeout(timeout, client.request(req))
            .await
            .map_err(|_| {
                RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "MCP SSE connect timed out",
                )
            })?
            .map_err(|err| {
                RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("MCP SSE connect failed: {err}"),
                )
            })?;

        if resp.status().as_u16() == 401 {
            return Err(RpcError::new(
                ErrorCode::Unauthorized,
                "MCP SSE server requires OAuth / Bearer authorization (HTTP 401)",
            ));
        }
        if !resp.status().is_success() {
            return Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("MCP SSE returned HTTP {}", resp.status().as_u16()),
            ));
        }

        let pending: PendingRpcMap = Arc::new(Mutex::new(HashMap::new()));
        let (ep_tx, ep_rx) = oneshot::channel::<String>();
        let mut ep_tx = Some(ep_tx);

        let base_url = sse_url.trim().to_owned();
        let pending_reader = Arc::clone(&pending);
        let client_reader = client.clone();
        let headers_reader = headers.clone();
        let bearer_reader = bearer_token.clone();

        let reader_task = tokio::spawn(async move {
            let mut body = resp.into_body();
            let mut parser = SseFrameParser::default();
            let mut resolved_post_url: Option<String> = None;

            while let Some(Ok(frame)) = body.frame().await {
                if let Ok(chunk) = frame.into_data() {
                    for evt in parser.push(&chunk) {
                        if evt.event.as_deref() == Some("endpoint") {
                            let target = resolve_relative_url(&base_url, evt.data.trim());
                            resolved_post_url = Some(target.clone());
                            if let Some(tx) = ep_tx.take() {
                                let _ = tx.send(target);
                            }
                            continue;
                        }
                        if evt.data.trim().is_empty() {
                            continue;
                        }
                        let Ok(val) = serde_json::from_str::<Value>(&evt.data) else {
                            continue;
                        };
                        if let (Some(req_id), Some(method)) = (
                            val.get("id").cloned(),
                            val.get("method").and_then(Value::as_str),
                        ) {
                            let method_owned = method.to_owned();
                            let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
                            let cb = callbacks.clone();
                            let c2 = client_reader.clone();
                            let h2 = headers_reader.clone();
                            let b2 = bearer_reader.clone();
                            if let Some(post_u) = resolved_post_url.clone() {
                                tokio::spawn(async move {
                                    let reply =
                                        build_reverse_response(req_id, method_owned, params, &cb)
                                            .await;
                                    let _ = post_json_raw(&c2, &post_u, &h2, b2.as_deref(), &reply)
                                        .await;
                                });
                            }
                            continue;
                        }
                        if let Some(method) = val.get("method").and_then(Value::as_str) {
                            let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
                            (callbacks.on_notification)(method.to_owned(), params);
                            continue;
                        }
                        if let Some(id_num) = val.get("id").and_then(Value::as_i64)
                            && let Some(tx) = pending_reader.lock().await.remove(&id_num)
                        {
                            let _ = tx.send(extract_jsonrpc_result(&val));
                        }
                    }
                }
            }

            let mut map = pending_reader.lock().await;
            for (_, tx) in map.drain() {
                let _ = tx.send(Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "MCP SSE stream closed",
                )));
            }
        });

        let post_url = tokio::time::timeout(timeout, ep_rx)
            .await
            .map_err(|_| {
                reader_task.abort();
                RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "MCP SSE server did not send 'endpoint' event within timeout",
                )
            })?
            .map_err(|_| {
                reader_task.abort();
                RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "MCP SSE stream ended before sending 'endpoint' event",
                )
            })?;

        Ok(Self {
            client,
            post_url,
            headers: headers.clone(),
            bearer_token,
            pending,
            reader_task: Mutex::new(Some(reader_task)),
        })
    }

    async fn request(&self, id: i64, msg: &Value, timeout: Duration) -> Result<Value, RpcError> {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        if let Err(err) = post_json_raw(
            &self.client,
            &self.post_url,
            &self.headers,
            self.bearer_token.as_deref(),
            msg,
        )
        .await
        {
            self.pending.lock().await.remove(&id);
            return Err(err);
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "MCP SSE stream closed while waiting for response",
            )),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("MCP SSE request timed out after {}ms", timeout.as_millis()),
                ))
            }
        }
    }

    async fn notify(&self, msg: &Value) -> Result<(), RpcError> {
        post_json_raw(
            &self.client,
            &self.post_url,
            &self.headers,
            self.bearer_token.as_deref(),
            msg,
        )
        .await
    }

    async fn close(&self) {
        if let Some(t) = self.reader_task.lock().await.take() {
            t.abort();
        }
    }
}

async fn post_json_raw(
    client: &HttpClient,
    url: &str,
    headers: &BTreeMap<String, String>,
    bearer: Option<&str>,
    body: &Value,
) -> Result<(), RpcError> {
    let payload = serde_json::to_vec(body).map_err(|err| {
        RpcError::new(ErrorCode::InternalError, format!("JSON encode error: {err}"))
    })?;
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(url)
        .header("content-type", "application/json");
    if let Some(tok) = bearer.filter(|t| !t.is_empty()) {
        builder = builder.header("authorization", format!("Bearer {tok}"));
    }
    for (k, v) in headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, val);
        }
    }
    let req = builder
        .body(Full::new(Bytes::from(payload)))
        .map_err(|err| RpcError::new(ErrorCode::InternalError, format!("HTTP build error: {err}")))?;
    let resp = client.request(req).await.map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("MCP SSE POST failed: {err}"),
        )
    })?;
    if !resp.status().is_success() {
        return Err(RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("MCP SSE POST returned HTTP {}", resp.status().as_u16()),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers: JSON-RPC extraction, reverse responses, SSE parser, relative URLs
// ---------------------------------------------------------------------------

fn extract_jsonrpc_result(val: &Value) -> Result<Value, RpcError> {
    if let Some(err) = val.get("error") {
        let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32000);
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP server error");
        return Err(RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("MCP error ({code}): {msg}"),
        ));
    }
    Ok(val.get("result").cloned().unwrap_or_else(|| json!({})))
}

async fn build_reverse_response(
    id: Value,
    method: String,
    params: Value,
    callbacks: &McpClientCallbacks,
) -> Value {
    match (callbacks.on_server_request)(method, params).await {
        Ok(result) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    }
}

#[derive(Debug, Clone)]
struct SseEvent {
    event: Option<String>,
    data: String,
}

#[derive(Default)]
struct SseFrameParser {
    buf: String,
    current_event: Option<String>,
    data_lines: Vec<String>,
}

impl SseFrameParser {
    fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let text = String::from_utf8_lossy(bytes);
        self.buf.push_str(&text);
        let mut out = Vec::new();
        while let Some(idx) = self.buf.find('\n') {
            let mut line = self.buf[..idx].to_owned();
            self.buf.drain(..=idx);
            if line.ends_with('\r') {
                line.pop();
            }
            if line.is_empty() {
                if !self.data_lines.is_empty() || self.current_event.is_some() {
                    out.push(SseEvent {
                        event: self.current_event.take(),
                        data: self.data_lines.join("\n"),
                    });
                    self.data_lines.clear();
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("event:") {
                self.current_event = Some(rest.trim().to_owned());
            } else if let Some(rest) = line.strip_prefix("data:") {
                let cleaned = rest.strip_prefix(' ').unwrap_or(rest);
                self.data_lines.push(cleaned.to_owned());
            }
        }
        out
    }
}

#[must_use]
pub fn resolve_relative_url(base_url: &str, relative: &str) -> String {
    let trimmed = relative.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_owned();
    }
    if let Ok(uri) = base_url.parse::<Uri>() {
        let scheme = uri.scheme_str().unwrap_or("http");
        let authority = uri
            .authority()
            .map(|a| a.as_str())
            .unwrap_or("127.0.0.1");
        if trimmed.starts_with('/') {
            return format!("{scheme}://{authority}{trimmed}");
        }
        let base_path = uri.path();
        let dir = base_path
            .rsplit_once('/')
            .map(|(d, _)| d)
            .unwrap_or("");
        return format!("{scheme}://{authority}{dir}/{trimmed}");
    }
    trimmed.to_owned()
}
