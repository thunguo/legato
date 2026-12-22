use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, Request};
use http_body_util::{BodyExt, Full};
use legato_protocol::{ErrorCode, RpcError};
use serde_json::{Value, json};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;

use super::{
    BearerTokenProvider, HttpClient, McpClientCallbacks, build_http_client, build_reverse_response,
    post_json_raw, resolve_relative_url,
};

use super::inbound::{Frames, Framing, SseEvent, shared_message};
use super::pending::{InFlight, Pending};

pub(super) struct SseTransport {
    client: HttpClient,
    post_url: String,
    headers: BTreeMap<String, String>,
    bearer_token: Option<String>,
    token_provider: Option<BearerTokenProvider>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    reader_task: Mutex<Option<JoinHandle<()>>>,
}

impl SseTransport {
    pub(super) async fn connect(
        sse_url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        token_provider: Option<BearerTokenProvider>,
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
        let req = builder.body(Full::new(Bytes::new())).map_err(|err| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("SSE request build error: {err}"),
            )
        })?;

        let resp = tokio::time::timeout(timeout, client.request(req))
            .await
            .map_err(|_| {
                RpcError::new(ErrorCode::AgentExecutionFailed, "MCP SSE connect timed out")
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

        let pending = Pending::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (ep_tx, ep_rx) = oneshot::channel::<String>();
        let mut ep_tx = Some(ep_tx);

        let base_url = sse_url.trim().to_owned();
        let pending_reader = pending.clone();
        let closed_reader = Arc::clone(&closed);
        let client_reader = client.clone();
        let headers_reader = headers.clone();
        let bearer_reader = bearer_token.clone();
        let provider_reader = token_provider.clone();

        let reader_task = tokio::spawn(async move {
            let mut body = resp.into_body();
            let mut parser = Frames::new(Framing::Sse, Some(&pending_reader));
            let mut resolved_post_url: Option<String> = None;

            while let Some(Ok(frame)) = body.frame().await {
                if let Ok(chunk) = frame.into_data() {
                    for part in chunk.split_inclusive(|&b| b == b'\n') {
                        let Some(raw) = parser.push(part) else {
                            continue;
                        };
                        let evt = SseEvent::parse(&raw);
                        if evt.endpoint {
                            let Ok(endpoint) = std::str::from_utf8(&evt.data) else {
                                continue;
                            };
                            let target = resolve_relative_url(&base_url, endpoint.trim());
                            resolved_post_url = Some(target.clone());
                            if let Some(tx) = ep_tx.take() {
                                let _ = tx.send(target);
                            }
                            continue;
                        }
                        let Some(val) = shared_message(&pending_reader, &evt.data, raw.len())
                        else {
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
                            let prov2 = provider_reader.clone();
                            if let Some(post_u) = resolved_post_url.clone() {
                                tokio::spawn(async move {
                                    let reply =
                                        build_reverse_response(req_id, method_owned, params, &cb)
                                            .await;
                                    let active_bearer = if let Some(ref p) = prov2 {
                                        (p)().await.or(b2)
                                    } else {
                                        b2
                                    };
                                    let _ = post_json_raw(
                                        &c2,
                                        &post_u,
                                        &h2,
                                        active_bearer.as_deref(),
                                        &reply,
                                    )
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
                    }
                }
            }

            closed_reader.store(true, Ordering::Release);
            pending_reader.disconnect("MCP SSE stream closed");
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
            token_provider,
            pending,
            closed,
            reader_task: Mutex::new(Some(reader_task)),
        })
    }

    pub(super) fn is_alive(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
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

    pub(super) async fn request(
        &self,
        call: &mut InFlight<'_>,
        msg: &Value,
    ) -> Result<Value, RpcError> {
        let bearer = self.resolve_bearer().await;
        let rx = call.register(&self.pending);
        post_json_raw(
            &self.client,
            &self.post_url,
            &self.headers,
            bearer.as_deref(),
            msg,
        )
        .await?;
        rx.await.map_err(|_| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "MCP SSE stream closed while waiting for response",
            )
        })?
    }

    pub(super) async fn notify(&self, msg: &Value) -> Result<(), RpcError> {
        let bearer = self.resolve_bearer().await;
        post_json_raw(
            &self.client,
            &self.post_url,
            &self.headers,
            bearer.as_deref(),
            msg,
        )
        .await
    }

    pub(super) async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.pending.disconnect("MCP SSE stream closed");
        if let Some(t) = self.reader_task.lock().await.take() {
            t.abort();
        }
    }
}
