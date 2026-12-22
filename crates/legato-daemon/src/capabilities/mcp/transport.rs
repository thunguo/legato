#[cfg(test)]
mod p4_effects_http;
mod sse;
mod stdio;
mod streamable_http;

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, Request, Uri};
use http_body_util::Full;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use legato_protocol::{ErrorCode, RpcError};
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock, oneshot};

use self::sse::SseTransport;
use self::stdio::StdioTransport;
use self::streamable_http::StreamableHttpTransport;
use crate::infra::error::McpRpcError;

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

pub type HttpClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, Full<Bytes>>;
pub(super) type PendingRpcMap = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>>>;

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
    dyn Fn(String, Value) -> Pin<Box<dyn Future<Output = Result<Value, McpRpcError>> + Send>>
        + Send
        + Sync,
>;

/// Dynamic bearer token provider evaluated per HTTP/SSE request so refreshed OAuth tokens
/// take effect immediately without rebuilding pooled transport connections.
pub type BearerTokenProvider =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync>;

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
                        Err(McpRpcError::MethodNotFound(format!(
                            "unsupported reverse request '{method}'"
                        )))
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
    pub(super) tool_hashes: Mutex<Option<HashMap<String, String>>>,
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
            tool_hashes: Mutex::new(None),
        };
        client.initialize().await?;
        Ok(client)
    }

    pub async fn connect_streamable_http(
        url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        token_provider: Option<BearerTokenProvider>,
        timeout: Duration,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let transport = StreamableHttpTransport::new(
            url,
            headers,
            bearer_token,
            token_provider,
            timeout,
            callbacks,
        )?;
        let client = Self {
            inner: TransportInner::StreamableHttp(transport),
            timeout,
            next_id: AtomicI64::new(1),
            init_info: RwLock::new(None),
            tool_hashes: Mutex::new(None),
        };
        client.initialize().await?;
        Ok(client)
    }

    pub async fn connect_sse(
        url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        token_provider: Option<BearerTokenProvider>,
        timeout: Duration,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let transport = SseTransport::connect(
            url,
            headers,
            bearer_token,
            token_provider,
            timeout,
            callbacks,
        )
        .await?;
        let client = Self {
            inner: TransportInner::Sse(transport),
            timeout,
            next_id: AtomicI64::new(1),
            init_info: RwLock::new(None),
            tool_hashes: Mutex::new(None),
        };
        client.initialize().await?;
        Ok(client)
    }

    pub async fn is_alive(&self) -> bool {
        match &self.inner {
            TransportInner::Stdio(t) => t.is_alive().await,
            TransportInner::Sse(t) => t.is_alive(),
            TransportInner::StreamableHttp(_) => true,
        }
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
        let mut tools = Vec::new();
        let mut cursors = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        let mut params = json!({});
        loop {
            let res = match self.request("tools/list", params).await {
                // A resource-only or prompt-only server may omit tools/list.
                Err(err) if err.code == ErrorCode::MethodNotFound && cursors.is_empty() => {
                    return Ok(Vec::new());
                }
                result => result?,
            };
            let page = res.get("tools").and_then(Value::as_array).ok_or_else(|| {
                RpcError::new(ErrorCode::InvalidParams, "missing MCP tools/list array")
            })?;
            for tool in page {
                let name = tool.get("name").and_then(Value::as_str).unwrap_or_default();
                if name.is_empty() || !names.insert(name.to_owned()) {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "missing or duplicate MCP tool name",
                    ));
                }
                tools.push(tool.clone());
            }
            match res.get("nextCursor") {
                None | Some(Value::Null) => return Ok(tools),
                Some(Value::String(cursor))
                    if !cursor.is_empty()
                        && cursors.len() < 1024
                        && cursors.insert(cursor.clone()) =>
                {
                    params = json!({"cursor": cursor});
                }
                _ => {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "invalid or repeated MCP tools/list pagination cursor",
                    ));
                }
            }
        }
    }

    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        progress_token: Option<Value>,
        idempotency_key: Option<&str>,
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
        if let Some(key) = idempotency_key {
            params["_meta"]["legato.dev/idempotencyKey"] = json!(key);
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

    pub async fn cancel_request(
        &self,
        request_id: Value,
        reason: Option<&str>,
    ) -> Result<(), RpcError> {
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

/// Both HTTP transports use only the metadata assembled by call_tool, never
/// tool arguments or ambient pooled connection state. Replace static headers.
fn apply_idempotency_key(headers: &mut http::HeaderMap, body: &Value) -> Result<(), RpcError> {
    if body["method"] == "tools/call"
        && let Some(key) = body["params"]["_meta"]["legato.dev/idempotencyKey"].as_str()
    {
        let value = HeaderValue::from_str(key)
            .map_err(|_| RpcError::new(ErrorCode::InvalidParams, "invalid idempotency key"))?;
        headers.insert("idempotency-key", value);
    }
    Ok(())
}

pub(super) async fn post_json_raw(
    client: &HttpClient,
    url: &str,
    headers: &BTreeMap<String, String>,
    bearer: Option<&str>,
    body: &Value,
) -> Result<(), RpcError> {
    let payload = serde_json::to_vec(body).map_err(|err| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("JSON encode error: {err}"),
        )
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
    let mut req = builder
        .body(Full::new(Bytes::from(payload)))
        .map_err(|err| {
            RpcError::new(ErrorCode::InternalError, format!("HTTP build error: {err}"))
        })?;
    apply_idempotency_key(req.headers_mut(), body)?;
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

pub(super) fn extract_jsonrpc_result(val: &Value) -> Result<Value, RpcError> {
    if let Some(err) = val.get("error") {
        let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32000);
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP server error");
        return Err(RpcError::new(
            if code == -32601 {
                ErrorCode::MethodNotFound
            } else {
                ErrorCode::AgentExecutionFailed
            },
            format!("MCP error ({code}): {msg}"),
        ));
    }
    Ok(val.get("result").cloned().unwrap_or_else(|| json!({})))
}

pub(super) async fn build_reverse_response(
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
        Err(err) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": err.to_json_error()
        }),
    }
}

#[derive(Debug, Clone)]
pub(super) struct SseEvent {
    pub(super) event: Option<String>,
    pub(super) data: String,
}

#[derive(Default)]
pub(super) struct SseFrameParser {
    raw_buf: Vec<u8>,
    buf: String,
    current_event: Option<String>,
    data_lines: Vec<String>,
}

impl SseFrameParser {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.raw_buf.extend_from_slice(bytes);
        loop {
            match std::str::from_utf8(&self.raw_buf) {
                Ok(valid) => {
                    self.buf.push_str(valid);
                    self.raw_buf.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        if let Ok(prefix) = std::str::from_utf8(&self.raw_buf[..valid_up_to]) {
                            self.buf.push_str(prefix);
                        }
                        self.raw_buf.drain(..valid_up_to);
                    }
                    if let Some(invalid_len) = err.error_len() {
                        self.buf.push('\u{FFFD}');
                        self.raw_buf.drain(..invalid_len);
                    } else {
                        break;
                    }
                }
            }
        }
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
        let authority = uri.authority().map(|a| a.as_str()).unwrap_or("127.0.0.1");
        if trimmed.starts_with('/') {
            return format!("{scheme}://{authority}{trimmed}");
        }
        let base_path = uri.path();
        let dir = base_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        return format!("{scheme}://{authority}{dir}/{trimmed}");
    }
    trimmed.to_owned()
}
