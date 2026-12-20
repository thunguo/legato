use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use futures_util::StreamExt;
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use http_body::Frame;
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::codecs::{
    StreamDecoder, StreamEncoder, decode_request, decode_response, encode_request, encode_response,
};
use crate::ir::WireProtocol;
use crate::resilience::{
    ProviderHealthSnapshot, ResilienceTracker, SlotCooldownTracker, UpstreamErrorKind,
    classify_http_error,
};
use crate::sse::SseParser;
use crate::vault::{ProviderRecord, ProviderVault, extract_host};

mod completion;
pub use completion::CompletionError;

type HttpClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, Full<Bytes>>;
type GatewayBody = BoxBody<Bytes, Infallible>;

const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const UPSTREAM_FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("vault error: {0}")]
    Vault(#[from] crate::vault::VaultError),
}

/// Live result of probing an upstream third-party/unofficial provider (`/v1/models`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub status_code: Option<u16>,
    pub models: Vec<String>,
    pub error: Option<String>,
}

/// Live status summary of the independent Legato loopback gateway.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatewayStatusSnapshot {
    pub running: bool,
    pub listen_url: String,
    pub port: u16,
    pub provider_count: usize,
    pub enabled_provider_count: usize,
    pub routing_group_count: usize,
    pub health: Vec<ProviderHealthSnapshot>,
}

/// Live probe result for a local OpenAI-compatible inference engine (Ollama / LM Studio).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalEngineSnapshot {
    pub preset_id: String,
    pub name: String,
    pub base_url: String,
    pub protocol: WireProtocol,
    pub running: bool,
    pub latency_ms: u64,
    pub models: Vec<String>,
}

/// Shared runtime state of the embedded Legato loopback gateway.
#[derive(Debug)]
pub struct GatewayRuntime {
    pub vault: Arc<ProviderVault>,
    pub resilience: Arc<ResilienceTracker>,
    pub slot_cooldowns: Arc<SlotCooldownTracker>,
    pub listen_addr: SocketAddr,
    pub token: String,
    client: HttpClient,
}

impl GatewayRuntime {
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.listen_addr.port())
    }

    /// Scoped per-agent base URL encoding the bound target (`provider_id` or `route:<group_id>`)
    /// directly in the path (`/t/<target_id>`), so every CLI (`claude`, `codex`, `agy`, etc.)
    /// routes deterministically without custom headers or global config mutation.
    #[must_use]
    pub fn target_base_url(&self, target_id: &str) -> String {
        self.target_base_url_with_model(target_id, None)
    }

    /// Scoped per-agent base URL with an optional upstream model override encoded as `/m/<b64>`,
    /// used by harnesses (like Antigravity `agy`) that enforce a fixed wire model ID on outbound requests.
    #[must_use]
    pub fn target_base_url_with_model(&self, target_id: &str, model: Option<&str>) -> String {
        let encoded = target_id.replace(':', "%3A");
        if let Some(m) = model.filter(|s| !s.is_empty() && *s != "default") {
            let m_enc = URL_SAFE_NO_PAD.encode(m.as_bytes());
            format!("{}/t/{encoded}/m/{m_enc}", self.base_url())
        } else {
            format!("{}/t/{encoded}", self.base_url())
        }
    }

    #[must_use]
    pub fn status_snapshot(&self) -> GatewayStatusSnapshot {
        let providers = self.vault.list_providers();
        let groups = self.vault.list_routing_groups();
        let health = providers
            .iter()
            .map(|p| self.resilience.snapshot(&p.id, &extract_host(&p.base_url)))
            .collect();
        GatewayStatusSnapshot {
            running: true,
            listen_url: self.base_url(),
            port: self.listen_addr.port(),
            provider_count: providers.len(),
            enabled_provider_count: providers.iter().filter(|p| p.enabled).count(),
            routing_group_count: groups.len(),
            health,
        }
    }

    /// Test connectivity and discover live models from an upstream provider URL + key.
    pub async fn probe_provider_models(
        &self,
        protocol: WireProtocol,
        base_url: &str,
        api_key: Option<&str>,
        extra_headers: &std::collections::HashMap<String, String>,
    ) -> ProviderTestResult {
        let started = Instant::now();
        let base = base_url.trim().trim_end_matches('/');
        let url = match protocol {
            WireProtocol::Anthropic => {
                if base.ends_with("/v1") {
                    format!("{base}/models")
                } else {
                    format!("{base}/v1/models")
                }
            }
            WireProtocol::OpenAiChat | WireProtocol::OpenAiResponses => {
                if base.ends_with("/v1") || base.ends_with("/v3") || base.ends_with("/v4") {
                    format!("{base}/models")
                } else {
                    format!("{base}/v1/models")
                }
            }
            WireProtocol::Gemini => {
                let mut u = if base.ends_with("/v1beta") {
                    format!("{base}/models")
                } else {
                    format!("{base}/v1beta/models")
                };
                if let Some(k) = api_key.filter(|s| !s.is_empty()) {
                    u.push_str("?key=");
                    u.push_str(k);
                }
                u
            }
        };

        let mut req_builder = Request::builder().method(Method::GET).uri(&url);
        req_builder = req_builder.header("accept", "application/json");
        req_builder = req_builder.header(
            "user-agent",
            format!("legato-gateway/{}", env!("CARGO_PKG_VERSION")),
        );
        if let Some(k) = api_key.filter(|s| !s.is_empty()) {
            match protocol {
                WireProtocol::Anthropic => {
                    req_builder = req_builder
                        .header("x-api-key", k)
                        .header("anthropic-version", "2023-06-01");
                }
                WireProtocol::OpenAiChat | WireProtocol::OpenAiResponses => {
                    req_builder = req_builder.header("authorization", format!("Bearer {k}"));
                }
                WireProtocol::Gemini => {}
            }
        }
        for (hk, hv) in extra_headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(hk.as_bytes()),
                HeaderValue::from_str(hv),
            ) {
                req_builder = req_builder.header(name, val);
            }
        }

        let req = match req_builder.body(Full::new(Bytes::new())) {
            Ok(r) => r,
            Err(err) => {
                return ProviderTestResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    status_code: None,
                    models: Vec::new(),
                    error: Some(format!("invalid provider URL: {err}")),
                };
            }
        };

        let resp =
            match tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, self.client.request(req)).await {
                Ok(Ok(r)) => r,
                Ok(Err(err)) => {
                    return ProviderTestResult {
                        ok: false,
                        latency_ms: started.elapsed().as_millis() as u64,
                        status_code: None,
                        models: Vec::new(),
                        error: Some(format!("connection failed: {err}")),
                    };
                }
                Err(_) => {
                    return ProviderTestResult {
                        ok: false,
                        latency_ms: started.elapsed().as_millis() as u64,
                        status_code: None,
                        models: Vec::new(),
                        error: Some("connection timed out".to_owned()),
                    };
                }
            };

        let status = resp.status().as_u16();
        let body_bytes = resp
            .into_body()
            .collect()
            .await
            .map(|c| c.to_bytes())
            .unwrap_or_default();
        let latency_ms = started.elapsed().as_millis() as u64;

        if !(200..300).contains(&status) {
            let snippet = String::from_utf8_lossy(&body_bytes)
                .chars()
                .take(240)
                .collect::<String>();
            return ProviderTestResult {
                ok: false,
                latency_ms,
                status_code: Some(status),
                models: Vec::new(),
                error: Some(format!("HTTP {status}: {snippet}")),
            };
        }

        let models = parse_models_list_response(&body_bytes);
        ProviderTestResult {
            ok: true,
            latency_ms,
            status_code: Some(status),
            models,
            error: None,
        }
    }

    /// Concurrently probe well-known local inference engines (`Ollama` on 11434 and `LM Studio`
    /// on 1234) with a short loopback timeout so users can attach local models in 1 click.
    pub async fn detect_local_engines(&self) -> Vec<LocalEngineSnapshot> {
        let targets = [
            ("ollama", "Ollama", "http://127.0.0.1:11434/v1"),
            ("lmstudio", "LM Studio", "http://127.0.0.1:1234/v1"),
        ];
        let futs = targets.into_iter().map(|(preset_id, name, base_url)| async move {
            let started = Instant::now();
            let models_url = format!("{base_url}/models");
            let req = Request::builder()
                .method(Method::GET)
                .uri(&models_url)
                .header("accept", "application/json")
                .body(Full::new(Bytes::new()));
            let Ok(req) = req else {
                return LocalEngineSnapshot {
                    preset_id: preset_id.to_owned(),
                    name: name.to_owned(),
                    base_url: base_url.to_owned(),
                    protocol: WireProtocol::OpenAiChat,
                    running: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    models: Vec::new(),
                };
            };
            match tokio::time::timeout(Duration::from_millis(650), self.client.request(req)).await {
                Ok(Ok(resp)) if resp.status().is_success() => {
                    let bytes = resp
                        .into_body()
                        .collect()
                        .await
                        .map(|c| c.to_bytes())
                        .unwrap_or_default();
                    let models = parse_models_list_response(&bytes);
                    LocalEngineSnapshot {
                        preset_id: preset_id.to_owned(),
                        name: name.to_owned(),
                        base_url: base_url.to_owned(),
                        protocol: WireProtocol::OpenAiChat,
                        running: true,
                        latency_ms: started.elapsed().as_millis() as u64,
                        models,
                    }
                }
                _ => LocalEngineSnapshot {
                    preset_id: preset_id.to_owned(),
                    name: name.to_owned(),
                    base_url: base_url.to_owned(),
                    protocol: WireProtocol::OpenAiChat,
                    running: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    models: Vec::new(),
                },
            }
        });
        futures_util::future::join_all(futs).await
    }
}

/// Running handle for the independent Legato loopback HTTP gateway.
#[derive(Debug)]
pub struct GatewayHandle {
    pub runtime: Arc<GatewayRuntime>,
    shutdown_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl GatewayHandle {
    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.task.await;
    }
}

/// Start Legato's independent loopback HTTP gateway on `127.0.0.1:0` (ephemeral port).
/// Completely isolated from Magpie (`3425`) and authenticated with a per-boot random token.
pub async fn start_gateway(vault: Arc<ProviderVault>) -> Result<GatewayHandle, GatewayError> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let listen_addr = listener.local_addr()?;

    let mut raw_tok = [0u8; 24];
    rand::rng().fill_bytes(&mut raw_tok);
    let token = format!("lgw_{}", URL_SAFE_NO_PAD.encode(raw_tok));

    let client = build_https_client();
    let runtime = Arc::new(GatewayRuntime {
        vault,
        resilience: Arc::new(ResilienceTracker::new()),
        slot_cooldowns: Arc::new(SlotCooldownTracker::new()),
        listen_addr,
        token,
        client,
    });

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let rt = Arc::clone(&runtime);
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let io = TokioIo::new(stream);
                            let rt_conn = Arc::clone(&rt);
                            tokio::spawn(async move {
                                let svc = service_fn(move |req| {
                                    let rt_req = Arc::clone(&rt_conn);
                                    async move { Ok::<_, Infallible>(handle_request(rt_req, req).await) }
                                });
                                if let Err(err) = AutoServerBuilder::new(TokioExecutor::new())
                                    .serve_connection(io, svc)
                                    .await
                                {
                                    debug!("legato-gateway connection ended: {err}");
                                }
                            });
                        }
                        Err(err) => {
                            warn!("legato-gateway accept error: {err}");
                        }
                    }
                }
            }
        }
    });

    Ok(GatewayHandle {
        runtime,
        shutdown_tx,
        task,
    })
}

fn build_https_client() -> HttpClient {
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_nodelay(true);
    http.set_connect_timeout(Some(UPSTREAM_CONNECT_TIMEOUT));

    let https = HttpsConnectorBuilder::new()
        .with_webpki_roots()
        .https_or_http()
        .enable_http1()
        .enable_http2()
        .wrap_connector(http);

    Client::builder(TokioExecutor::new())
        .pool_idle_timeout(Duration::from_secs(60))
        .build(https)
}

fn verify_gateway_auth(headers: &HeaderMap, query: Option<&str>, expected: &str) -> bool {
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok())
        && let Some(tok) = auth.strip_prefix("Bearer ")
        && tok.trim() == expected
    {
        return true;
    }
    if let Some(key) = headers.get("x-api-key").and_then(|v| v.to_str().ok())
        && key.trim() == expected
    {
        return true;
    }
    if let Some(key) = headers.get("x-goog-api-key").and_then(|v| v.to_str().ok())
        && key.trim() == expected
    {
        return true;
    }
    if let Some(q) = query {
        for pair in q.split('&') {
            if let Some(v) = pair.strip_prefix("key=")
                && v == expected
            {
                return true;
            }
        }
    }
    false
}

fn json_response(status: StatusCode, body: &Value) -> Response<GatewayBody> {
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(bytes)).boxed())
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::from_static(b"{}")).boxed()))
}

fn strip_target_prefix(raw_path: &str) -> (Option<String>, Option<String>, String) {
    if let Some(rest) = raw_path.strip_prefix("/t/")
        && let Some((seg, tail)) = rest.split_once('/')
        && !seg.is_empty()
    {
        let decoded_target = seg.replace("%3A", ":").replace("%3a", ":");
        if let Some(after_m) = tail.strip_prefix("m/")
            && let Some((m_seg, m_tail)) = after_m.split_once('/')
            && !m_seg.is_empty()
            && let Ok(bytes) = URL_SAFE_NO_PAD.decode(m_seg)
            && let Ok(model) = String::from_utf8(bytes)
        {
            return (Some(decoded_target), Some(model), format!("/{m_tail}"));
        }
        return (Some(decoded_target), None, format!("/{tail}"));
    }
    (None, None, raw_path.to_owned())
}

async fn handle_request(rt: Arc<GatewayRuntime>, req: Request<Incoming>) -> Response<GatewayBody> {
    let raw_path = req.uri().path().to_owned();
    let (path_target, path_model_override, path) = strip_target_prefix(&raw_path);
    let query = req.uri().query().map(ToOwned::to_owned);
    let method = req.method().clone();

    if method == Method::GET && path == "/health" {
        return json_response(
            StatusCode::OK,
            &json!({"ok": true, "service": "legato-gateway"}),
        );
    }

    if !verify_gateway_auth(req.headers(), query.as_deref(), &rt.token) {
        return json_response(
            StatusCode::UNAUTHORIZED,
            &json!({"error": {"type": "authentication_error", "message": "Invalid Legato gateway token"}}),
        );
    }

    // Optional per-agent scoped routing hint injected by Legato child process URL prefix or header.
    let hint_target = path_target.or_else(|| {
        req.headers()
            .get("x-legato-target")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned)
    });

    if method == Method::GET && (path == "/v1/models" || path == "/models") {
        return handle_list_models(&rt);
    }

    if method == Method::POST && path == "/v1/messages/count_tokens" {
        let bytes = req
            .into_body()
            .collect()
            .await
            .map(|c| c.to_bytes())
            .unwrap_or_default();
        let est = (bytes.len() / 4).max(1);
        return json_response(StatusCode::OK, &json!({"input_tokens": est}));
    }

    // Identify inbound protocol from path.
    let (inbound_proto, path_model, path_stream_hint) = if path == "/v1/messages"
        || path == "/messages"
    {
        (WireProtocol::Anthropic, None, None)
    } else if path == "/v1/chat/completions" || path == "/chat/completions" {
        (WireProtocol::OpenAiChat, None, None)
    } else if path == "/v1/responses" || path == "/responses" {
        (WireProtocol::OpenAiResponses, None, None)
    } else if let Some(rest) = path.strip_prefix("/v1beta/models/") {
        let (mdl, action) = rest.split_once(':').unwrap_or((rest, "generateContent"));
        let is_stream = action.contains("stream");
        (WireProtocol::Gemini, Some(mdl.to_owned()), Some(is_stream))
    } else {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({"error": {"type": "not_found", "message": format!("unsupported gateway path: {path}")}}),
        );
    };

    if method != Method::POST {
        return json_response(
            StatusCode::METHOD_NOT_ALLOWED,
            &json!({"error": {"type": "invalid_request", "message": "POST required"}}),
        );
    }

    let raw_bytes = match req.into_body().collect().await {
        Ok(c) => c.to_bytes(),
        Err(err) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &json!({"error": {"type": "invalid_request", "message": err.to_string()}}),
            );
        }
    };

    let mut inbound_json: Value = match serde_json::from_slice(&raw_bytes) {
        Ok(v) => v,
        Err(err) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &json!({"error": {"type": "invalid_request", "message": format!("invalid JSON: {err}")}}),
            );
        }
    };
    if let Some(pm) = &path_model
        && inbound_json.get("model").is_none()
        && let Some(obj) = inbound_json.as_object_mut()
    {
        obj.insert("model".to_owned(), json!(pm));
    }

    let requested_model = path_model_override
        .or(path_model)
        .or_else(|| inbound_json["model"].as_str().map(ToOwned::to_owned))
        .unwrap_or_default();
    let is_stream =
        path_stream_hint.unwrap_or_else(|| inbound_json["stream"].as_bool().unwrap_or(false));

    let (strategy, raw_candidates) = rt
        .vault
        .resolve_route(&requested_model, hint_target.as_deref());
    if raw_candidates.is_empty() {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({
                "error": {
                    "type": "no_provider",
                    "message": "No enabled Legato API provider configured for this model"
                }
            }),
        );
    }

    // Order candidates using Magpie-aligned health, cooldowns, and host circuit breakers.
    let cand_keys: Vec<(String, String)> = raw_candidates
        .iter()
        .map(|(p, _, _)| (p.id.clone(), extract_host(&p.base_url)))
        .collect();
    let attempt_order = rt.resilience.order_candidates(&cand_keys, strategy);

    let mut last_error_status = StatusCode::BAD_GATEWAY;
    let mut last_error_body =
        json!({"error": {"type": "upstream_error", "message": "all upstream providers failed"}});

    // Pre-decode CanonicalRequest lazily only when cross-protocol translation is needed.
    let mut cached_canonical = None;

    for idx in attempt_order {
        let (provider, api_key, upstream_model) = &raw_candidates[idx];
        let host = extract_host(&provider.base_url);
        let started = Instant::now();

        let same_protocol = inbound_proto == provider.protocol;
        let upstream_payload = if same_protocol {
            let mut cloned = inbound_json.clone();
            if let Some(obj) = cloned.as_object_mut() {
                if inbound_proto == WireProtocol::Gemini {
                    // Gemini REST API takes model in URL path, never in the JSON request body.
                    obj.remove("model");
                } else if !upstream_model.is_empty() {
                    obj.insert("model".to_owned(), json!(upstream_model));
                }
            }
            cloned
        } else {
            if cached_canonical.is_none() {
                match decode_request(inbound_proto, &inbound_json) {
                    Ok(mut c) => {
                        c.stream = is_stream;
                        cached_canonical = Some(c);
                    }
                    Err(err) => {
                        return json_response(
                            StatusCode::BAD_REQUEST,
                            &json!({"error": {"type": "invalid_request", "message": err.to_string()}}),
                        );
                    }
                }
            }
            let Some(mut canonical) = cached_canonical.clone() else {
                continue;
            };
            canonical.model = upstream_model.clone();
            canonical.stream = is_stream;
            encode_request(provider.protocol, &canonical)
        };

        let upstream_req = match build_upstream_request(
            provider,
            api_key.as_deref(),
            upstream_model,
            is_stream,
            &upstream_payload,
        ) {
            Ok(r) => r,
            Err(err) => {
                rt.resilience.record_failure(
                    &provider.id,
                    &host,
                    &UpstreamErrorKind::ClientError {
                        allow_next_candidate: true,
                    },
                    err,
                );
                continue;
            }
        };

        // Pre-first-byte invisible failover: await HTTP response headers BEFORE committing downstream!
        let upstream_resp = match tokio::time::timeout(
            UPSTREAM_FIRST_BYTE_TIMEOUT,
            rt.client.request(upstream_req),
        )
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(err)) => {
                let msg = format!("upstream transport error ({}): {err}", provider.name);
                rt.resilience.record_failure(
                    &provider.id,
                    &host,
                    &UpstreamErrorKind::TransportFailure,
                    msg.clone(),
                );
                last_error_status = StatusCode::BAD_GATEWAY;
                last_error_body =
                    json!({"error": {"type": "upstream_transport_error", "message": msg}});
                continue;
            }
            Err(_) => {
                let msg = format!("upstream timed out ({})", provider.name);
                rt.resilience.record_failure(
                    &provider.id,
                    &host,
                    &UpstreamErrorKind::TransportFailure,
                    msg.clone(),
                );
                last_error_status = StatusCode::GATEWAY_TIMEOUT;
                last_error_body = json!({"error": {"type": "upstream_timeout", "message": msg}});
                continue;
            }
        };

        let status = upstream_resp.status();
        if !status.is_success() {
            let retry_after = upstream_resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned);
            let err_bytes = upstream_resp
                .into_body()
                .collect()
                .await
                .map(|c| c.to_bytes())
                .unwrap_or_default();
            let err_text = String::from_utf8_lossy(&err_bytes).into_owned();
            let kind = classify_http_error(status.as_u16(), retry_after.as_deref(), &err_text);
            rt.resilience.record_failure(
                &provider.id,
                &host,
                &kind,
                format!(
                    "HTTP {}: {}",
                    status.as_u16(),
                    err_text.chars().take(200).collect::<String>()
                ),
            );
            last_error_status = status;
            last_error_body = serde_json::from_slice(&err_bytes).unwrap_or_else(
                |_| json!({"error": {"type": "upstream_error", "message": err_text}}),
            );
            if kind.should_failover() {
                continue;
            }
            return json_response(last_error_status, &last_error_body);
        }

        // Upstream returned HTTP 200! Record success & TTFB.
        rt.resilience
            .record_success(&provider.id, &host, started.elapsed());

        if same_protocol {
            // Zero-loss pass-through!
            let ct = upstream_resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or(if is_stream {
                    "text/event-stream; charset=utf-8"
                } else {
                    "application/json"
                })
                .to_owned();
            let body = stream_passthrough(upstream_resp.into_body());
            return Response::builder()
                .status(StatusCode::OK)
                .header("content-type", ct)
                .header("x-legato-provider", &provider.id)
                .header("cache-control", "no-cache")
                .body(body)
                .unwrap_or_else(|_| json_response(StatusCode::INTERNAL_SERVER_ERROR, &json!({})));
        }

        if !is_stream {
            let body_bytes = match upstream_resp.into_body().collect().await {
                Ok(c) => c.to_bytes(),
                Err(err) => {
                    return json_response(
                        StatusCode::BAD_GATEWAY,
                        &json!({"error": {"type": "upstream_read_error", "message": err.to_string()}}),
                    );
                }
            };
            let up_json: Value = match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(err) => {
                    return json_response(
                        StatusCode::BAD_GATEWAY,
                        &json!({"error": {"type": "upstream_parse_error", "message": err.to_string()}}),
                    );
                }
            };
            match decode_response(provider.protocol, &up_json) {
                Ok(mut canonical_resp) => {
                    if !requested_model.is_empty() {
                        canonical_resp.model = requested_model.clone();
                    }
                    let encoded = encode_response(inbound_proto, &canonical_resp);
                    return Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/json")
                        .header("x-legato-provider", &provider.id)
                        .body(
                            Full::new(Bytes::from(
                                serde_json::to_vec(&encoded).unwrap_or_else(|_| b"{}".to_vec()),
                            ))
                            .boxed(),
                        )
                        .unwrap_or_else(|_| json_response(StatusCode::OK, &encoded));
                }
                Err(err) => {
                    return json_response(
                        StatusCode::BAD_GATEWAY,
                        &json!({"error": {"type": "translation_error", "message": err.to_string()}}),
                    );
                }
            }
        }

        // Cross-protocol stateful SSE streaming translation!
        let translated_body = stream_translate_sse(
            upstream_resp.into_body(),
            provider.protocol,
            inbound_proto,
            if requested_model.is_empty() {
                upstream_model.clone()
            } else {
                requested_model.clone()
            },
        );
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream; charset=utf-8")
            .header("cache-control", "no-cache")
            .header("x-legato-provider", &provider.id)
            .body(translated_body)
            .unwrap_or_else(|_| json_response(StatusCode::INTERNAL_SERVER_ERROR, &json!({})));
    }

    json_response(last_error_status, &last_error_body)
}

fn handle_list_models(rt: &GatewayRuntime) -> Response<GatewayBody> {
    let mut data = Vec::new();
    for p in rt.vault.list_providers().into_iter().filter(|p| p.enabled) {
        for m in &p.models {
            data.push(json!({
                "id": format!("{}/{}", p.id, m),
                "object": "model",
                "created": p.updated_at,
                "owned_by": p.name
            }));
        }
    }
    for grp in rt.vault.list_routing_groups() {
        data.push(json!({
            "id": format!("route:{}", grp.id),
            "object": "model",
            "created": chrono::Utc::now().timestamp(),
            "owned_by": format!("Legato Route · {}", grp.name)
        }));
    }
    json_response(StatusCode::OK, &json!({"object": "list", "data": data}))
}

fn build_upstream_request(
    provider: &ProviderRecord,
    api_key: Option<&str>,
    upstream_model: &str,
    is_stream: bool,
    payload: &Value,
) -> Result<Request<Full<Bytes>>, String> {
    let base = provider.base_url.trim_end_matches('/');
    let url = match provider.protocol {
        WireProtocol::Anthropic => {
            if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            }
        }
        WireProtocol::OpenAiChat => {
            if base.ends_with("/v1") || base.ends_with("/v3") || base.ends_with("/v4") {
                format!("{base}/chat/completions")
            } else {
                format!("{base}/v1/chat/completions")
            }
        }
        WireProtocol::OpenAiResponses => {
            if base.ends_with("/v1") {
                format!("{base}/responses")
            } else {
                format!("{base}/v1/responses")
            }
        }
        WireProtocol::Gemini => {
            let action = if is_stream {
                "streamGenerateContent?alt=sse"
            } else {
                "generateContent"
            };
            let prefix = if base.ends_with("/v1beta") {
                base.to_owned()
            } else {
                format!("{base}/v1beta")
            };
            let mut u = format!("{prefix}/models/{upstream_model}:{action}");
            if let Some(k) = api_key.filter(|s| !s.is_empty()) {
                u.push(if u.contains('?') { '&' } else { '?' });
                u.push_str("key=");
                u.push_str(k);
            }
            u
        }
    };

    let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let mut b = Request::builder()
        .method(Method::POST)
        .uri(&url)
        .header("content-type", "application/json")
        .header(
            "user-agent",
            format!("legato-gateway/{}", env!("CARGO_PKG_VERSION")),
        );
    if is_stream {
        b = b.header("accept", "text/event-stream");
    }

    if let Some(k) = api_key.filter(|s| !s.is_empty()) {
        match provider.protocol {
            WireProtocol::Anthropic => {
                b = b
                    .header("x-api-key", k)
                    .header("anthropic-version", "2023-06-01");
            }
            WireProtocol::OpenAiChat | WireProtocol::OpenAiResponses => {
                b = b.header("authorization", format!("Bearer {k}"));
            }
            WireProtocol::Gemini => {}
        }
    }

    for (hk, hv) in &provider.extra_headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(hk.as_bytes()),
            HeaderValue::from_str(hv),
        ) {
            b = b.header(name, val);
        }
    }

    b.body(Full::new(Bytes::from(bytes)))
        .map_err(|e| e.to_string())
}

fn stream_passthrough(mut incoming: Incoming) -> GatewayBody {
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(32);
    tokio::spawn(async move {
        while let Some(next) = incoming.frame().await {
            match next {
                Ok(frame) => {
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                        && tx.send(Ok(Frame::data(data))).await.is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    BodyExt::boxed(StreamBody::new(stream))
}

fn stream_translate_sse(
    mut incoming: Incoming,
    upstream_proto: WireProtocol,
    downstream_proto: WireProtocol,
    model: String,
) -> GatewayBody {
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(64);
    tokio::spawn(async move {
        let mut parser = SseParser::new();
        let mut decoder = StreamDecoder::new(upstream_proto, model.clone());
        let mut encoder = StreamEncoder::new(downstream_proto, model);

        while let Some(next) = incoming.frame().await {
            match next {
                Ok(frame) => {
                    if let Ok(data) = frame.into_data() {
                        for sse_frame in parser.push(&data) {
                            for ev in decoder.push_frame(&sse_frame) {
                                for out_chunk in encoder.push_event(&ev) {
                                    if tx
                                        .send(Ok(Frame::data(Bytes::from(out_chunk))))
                                        .await
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
                Err(_) => break,
            }
        }

        for sse_frame in parser.finish() {
            for ev in decoder.push_frame(&sse_frame) {
                for out_chunk in encoder.push_event(&ev) {
                    let _ = tx.send(Ok(Frame::data(Bytes::from(out_chunk)))).await;
                }
            }
        }
        for ev in decoder.finish() {
            for out_chunk in encoder.push_event(&ev) {
                let _ = tx.send(Ok(Frame::data(Bytes::from(out_chunk)))).await;
            }
        }
        for out_chunk in encoder.finish() {
            let _ = tx.send(Ok(Frame::data(Bytes::from(out_chunk)))).await;
        }
    });

    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    })
    .fuse();
    BodyExt::boxed(StreamBody::new(stream))
}

fn parse_models_list_response(body: &[u8]) -> Vec<String> {
    let Ok(val) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // OpenAI / Anthropic `/v1/models`: `{ "data": [{ "id": "..." }] }`
    if let Some(arr) = val["data"].as_array() {
        for item in arr {
            if let Some(id) = item["id"].as_str().filter(|s| !s.is_empty())
                && !out.iter().any(|x| x == id)
            {
                out.push(id.to_owned());
            }
        }
    }
    // Gemini `/v1beta/models`: `{ "models": [{ "name": "models/gemini-2.5-pro" }] }`
    if let Some(arr) = val["models"].as_array() {
        for item in arr {
            if let Some(name) = item["name"].as_str() {
                let id = name.strip_prefix("models/").unwrap_or(name);
                if !id.is_empty() && !out.iter().any(|x| x == id) {
                    out.push(id.to_owned());
                }
            }
        }
    }
    out
}
