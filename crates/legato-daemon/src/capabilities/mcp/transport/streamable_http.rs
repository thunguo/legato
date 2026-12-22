use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, Request};
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Incoming};
use legato_protocol::{ErrorCode, RpcError};
use serde_json::{Value, json};
use tokio::sync::RwLock;

use super::{
    BearerTokenProvider, HttpClient, MCP_PROTOCOL_VERSION, McpClientCallbacks, build_http_client,
    build_reverse_response, extract_jsonrpc_result,
};

use super::inbound::{Frames, Framing, SseEvent, decode};
use super::pending::{CallMode, InFlight};

struct ResponseBody {
    body: Incoming,
    mode: CallMode,
    remaining: usize,
}

impl ResponseBody {
    fn new(body: Incoming, mode: CallMode) -> Result<Self, RpcError> {
        if body.size_hint().lower() > mode.limit() as u64 {
            return Err(mode.too_large());
        }
        Ok(Self {
            body,
            mode,
            remaining: mode.limit(),
        })
    }

    async fn next_chunk(&mut self) -> Result<Option<Bytes>, RpcError> {
        while let Some(frame) = self.body.frame().await {
            let frame = frame.map_err(|err| {
                RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!("MCP Streamable HTTP body read error: {err}"),
                )
            })?;
            if let Ok(chunk) = frame.into_data() {
                self.remaining = self
                    .remaining
                    .checked_sub(chunk.len())
                    .ok_or_else(|| self.mode.too_large())?;
                return Ok(Some(chunk));
            }
        }
        Ok(None)
    }

    async fn read(mut self, retain: usize) -> Result<Vec<u8>, RpcError> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.next_chunk().await? {
            let keep = chunk.len().min(retain - bytes.len());
            bytes.extend_from_slice(&chunk[..keep]);
        }
        Ok(bytes)
    }
}

pub(super) struct StreamableHttpTransport {
    client: HttpClient,
    url: String,
    headers: BTreeMap<String, String>,
    bearer_token: Option<String>,
    token_provider: Option<BearerTokenProvider>,
    session_id: Arc<RwLock<Option<String>>>,
    callbacks: McpClientCallbacks,
}

impl StreamableHttpTransport {
    pub(super) fn new(
        url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        token_provider: Option<BearerTokenProvider>,
        _timeout: Duration,
        callbacks: McpClientCallbacks,
    ) -> Result<Self, RpcError> {
        let client = build_http_client()?;
        Ok(Self {
            client,
            url: url.trim().to_owned(),
            headers: headers.clone(),
            bearer_token,
            token_provider,
            session_id: Arc::new(RwLock::new(None)),
            callbacks,
        })
    }

    async fn resolve_bearer(&self) -> Option<String> {
        if let Some(ref prov) = self.token_provider
            && let Some(fresh) = (prov)().await
            && !fresh.is_empty()
        {
            return Some(fresh);
        }
        self.bearer_token.clone().filter(|t| !t.is_empty())
    }

    async fn build_post(&self, body: &Value) -> Result<Request<Full<Bytes>>, RpcError> {
        let payload = serde_json::to_vec(body).map_err(|err| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("JSON encode error: {err}"),
            )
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
        if let Some(token) = self.resolve_bearer().await {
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
            .map_err(|err| {
                RpcError::new(ErrorCode::InternalError, format!("HTTP build error: {err}"))
            })
    }

    pub(super) async fn request(
        &self,
        call: &mut InFlight<'_>,
        msg: &Value,
    ) -> Result<Value, RpcError> {
        let mut req = self.build_post(msg).await?;
        super::apply_idempotency_key(req.headers_mut(), msg)?;
        call.dispatched(req.headers().get("mcp-session-id"));
        let resp = self.client.request(req).await.map_err(|err| {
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
        let mut body = ResponseBody::new(resp.into_body(), call.mode)?;
        if !status.is_success() {
            let body_bytes = body.read(8192).await?;
            let text = String::from_utf8_lossy(&body_bytes);
            return Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!(
                    "MCP Streamable HTTP returned HTTP {}: {}",
                    status.as_u16(),
                    text.trim()
                ),
            ));
        }

        if content_type.contains("text/event-stream") {
            let mut parser = Frames::new(Framing::Sse, None);
            while let Some(chunk) = body.next_chunk().await? {
                for part in chunk.split_inclusive(|&b| b == b'\n') {
                    let Some(raw) = parser.push(part) else {
                        continue;
                    };
                    let evt = SseEvent::parse(&raw);
                    if evt.data.trim_ascii().is_empty() {
                        continue;
                    }
                    let val = match decode(&evt.data, call.mode) {
                        Ok(val) => val,
                        Err(err) if err.retryable == Some(false) => return Err(err),
                        Err(_) => continue,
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
                    } else if val.get("id").and_then(Value::as_i64) == Some(call.id) {
                        return extract_jsonrpc_result(val);
                    }
                }
            }
            Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "MCP Streamable HTTP SSE stream ended without matching response",
            ))
        } else {
            let bytes = body.read(call.mode.limit()).await?;
            let val = decode(&bytes, call.mode)?;
            if val.get("id").and_then(Value::as_i64) != Some(call.id) {
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "MCP Streamable HTTP response id mismatch",
                ));
            }
            extract_jsonrpc_result(val)
        }
    }

    pub(super) async fn notify(&self, msg: &Value) -> Result<(), RpcError> {
        self.send_notification(self.build_post(msg).await?).await
    }

    pub(super) async fn cancel(
        &self,
        msg: &Value,
        session: Option<HeaderValue>,
    ) -> Result<(), RpcError> {
        // Another response may have changed the pooled session since dispatch.
        let mut req = self.build_post(msg).await?;
        req.headers_mut().remove("mcp-session-id");
        if let Some(session) = session {
            req.headers_mut().insert("mcp-session-id", session);
        }
        self.send_notification(req).await
    }

    async fn send_notification(&self, req: Request<Full<Bytes>>) -> Result<(), RpcError> {
        let resp = self.client.request(req).await.map_err(|err| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("MCP Streamable HTTP notify failed: {err}"),
            )
        })?;
        if !resp.status().is_success() {
            return Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!(
                    "MCP Streamable HTTP notify returned HTTP {}",
                    resp.status().as_u16()
                ),
            ));
        }
        Ok(())
    }

    pub(super) async fn close(&self) {
        let Some(sid) = self.session_id.write().await.take() else {
            return;
        };
        let mut builder = Request::builder()
            .method(Method::DELETE)
            .uri(&self.url)
            .header("mcp-session-id", sid);
        if let Some(token) = self.resolve_bearer().await {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        if let Ok(req) = builder.body(Full::new(Bytes::new())) {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.client.request(req)).await;
        }
    }
}
