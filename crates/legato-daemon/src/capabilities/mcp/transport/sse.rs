use std::collections::{BTreeMap, HashMap};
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
    BearerTokenProvider, HttpClient, McpClientCallbacks, PendingRpcMap, SseFrameParser,
    build_http_client, build_reverse_response, extract_jsonrpc_result, post_json_raw,
    resolve_relative_url,
};

pub(super) struct SseTransport {
    client: HttpClient,
    post_url: String,
    headers: BTreeMap<String, String>,
    bearer_token: Option<String>,
    token_provider: Option<BearerTokenProvider>,
    pending: PendingRpcMap,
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

        let pending: PendingRpcMap = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let (ep_tx, ep_rx) = oneshot::channel::<String>();
        let mut ep_tx = Some(ep_tx);

        let base_url = sse_url.trim().to_owned();
        let pending_reader = Arc::clone(&pending);
        let closed_reader = Arc::clone(&closed);
        let client_reader = client.clone();
        let headers_reader = headers.clone();
        let bearer_reader = bearer_token.clone();
        let provider_reader = token_provider.clone();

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
                        if let Some(id_num) = val.get("id").and_then(Value::as_i64)
                            && let Some(tx) = pending_reader.lock().await.remove(&id_num)
                        {
                            let _ = tx.send(extract_jsonrpc_result(&val));
                        }
                    }
                }
            }

            closed_reader.store(true, Ordering::Release);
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
        id: i64,
        msg: &Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let bearer = self.resolve_bearer().await;
        if let Err(err) = post_json_raw(
            &self.client,
            &self.post_url,
            &self.headers,
            bearer.as_deref(),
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
        if let Some(t) = self.reader_task.lock().await.take() {
            t.abort();
        }
    }
}
