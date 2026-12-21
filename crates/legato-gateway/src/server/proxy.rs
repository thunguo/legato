use std::convert::Infallible;
use std::sync::Arc;
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use futures_util::StreamExt;
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use http_body::Frame;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::Incoming;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{GatewayBody, GatewayRuntime, UPSTREAM_FIRST_BYTE_TIMEOUT};
use crate::codecs::{
    StreamDecoder, StreamEncoder, decode_request, decode_response, encode_request, encode_response,
};
use crate::config::{ProviderRecord, extract_host};
use crate::ir::{CanonicalStreamEvent, WireProtocol};
use crate::resilience::{HealthState, ResilienceTracker, UpstreamErrorKind, classify_http_error};
use crate::sse::SseParser;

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

pub(super) async fn handle_request(
    rt: Arc<GatewayRuntime>,
    req: Request<Incoming>,
) -> Response<GatewayBody> {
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
    // Fail fast immediately if every candidate is AuthFailed or behind an open host circuit.
    let cand_keys: Vec<(String, String)> = raw_candidates
        .iter()
        .map(|(p, _, _)| (p.id.clone(), extract_host(&p.base_url)))
        .collect();
    let attempt_order = rt
        .resilience
        .order_eligible_candidates(&cand_keys, strategy);
    if attempt_order.is_empty() {
        let mut all_auth_failed = true;
        let mut min_cooldown = u64::MAX;
        for (pid, host) in &cand_keys {
            let snap = rt.resilience.snapshot(pid, host);
            if snap.state != HealthState::AuthFailed {
                all_auth_failed = false;
            }
            if snap.cooldown_remaining_secs > 0 {
                min_cooldown = min_cooldown.min(snap.cooldown_remaining_secs);
            }
        }
        let wait_secs = if min_cooldown == u64::MAX { 15 } else { min_cooldown };
        let (status, err_type, message) = if all_auth_failed {
            (
                StatusCode::UNAUTHORIZED,
                "authentication_error",
                format!(
                    "All matching upstream providers failed authentication (retry in {wait_secs}s or reset provider health)"
                ),
            )
        } else {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "circuit_open",
                format!(
                    "Upstream host circuit breaker is open (fail-fast for {wait_secs}s; reset provider health to retry immediately)"
                ),
            )
        };
        return json_response(status, &json!({"error": {"type": err_type, "message": message}}));
    }

    let mut last_error_status = StatusCode::BAD_GATEWAY;
    let mut last_error_body =
        json!({"error": {"type": "upstream_error", "message": "all upstream providers failed"}});

    // Pre-decode CanonicalRequest lazily only when cross-protocol translation is needed.
    let mut cached_canonical = None;

    for idx in attempt_order {
        let (provider, api_key, upstream_model) = &raw_candidates[idx];
        let host = extract_host(&provider.base_url);
        if rt.resilience.is_host_circuit_open(&host) {
            continue;
        }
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
            let body = stream_passthrough(
                upstream_resp.into_body(),
                Arc::clone(&rt.resilience),
                provider.id.clone(),
                host.clone(),
                is_stream,
                inbound_proto,
            );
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
            Arc::clone(&rt.resilience),
            provider.id.clone(),
            host.clone(),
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

pub(super) fn build_upstream_request(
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

fn stream_passthrough(
    mut incoming: Incoming,
    resilience: Arc<ResilienceTracker>,
    provider_id: String,
    host: String,
    is_stream: bool,
    proto: WireProtocol,
) -> GatewayBody {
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
                Err(err) => {
                    let msg = format!("upstream stream interrupted: {err}");
                    resilience.record_failure(
                        &provider_id,
                        &host,
                        &UpstreamErrorKind::TransportFailure,
                        msg.clone(),
                    );
                    if is_stream {
                        let err_frame = StreamEncoder::format_error_frame(proto, &msg);
                        let _ = tx.send(Ok(Frame::data(Bytes::from(err_frame)))).await;
                    }
                    break;
                }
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
    resilience: Arc<ResilienceTracker>,
    provider_id: String,
    host: String,
) -> GatewayBody {
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(64);
    tokio::spawn(async move {
        let mut parser = SseParser::new();
        let mut decoder = StreamDecoder::new(upstream_proto, model.clone());
        let mut encoder = StreamEncoder::new(downstream_proto, model);
        let mut aborted_with_error = false;

        'stream_loop: while let Some(next) = incoming.frame().await {
            match next {
                Ok(frame) => {
                    if let Ok(data) = frame.into_data() {
                        for sse_frame in parser.push(&data) {
                            for ev in decoder.push_frame(&sse_frame) {
                                if let CanonicalStreamEvent::Error { ref message } = ev {
                                    resilience.record_failure(
                                        &provider_id,
                                        &host,
                                        &UpstreamErrorKind::ServerError,
                                        format!("upstream SSE error: {message}"),
                                    );
                                    for out_chunk in encoder.push_event(&ev) {
                                        let _ =
                                            tx.send(Ok(Frame::data(Bytes::from(out_chunk)))).await;
                                    }
                                    aborted_with_error = true;
                                    break 'stream_loop;
                                }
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
                Err(err) => {
                    let msg = format!("upstream stream interrupted: {err}");
                    resilience.record_failure(
                        &provider_id,
                        &host,
                        &UpstreamErrorKind::TransportFailure,
                        msg.clone(),
                    );
                    for out_chunk in encoder.emit_error(&msg) {
                        let _ = tx.send(Ok(Frame::data(Bytes::from(out_chunk)))).await;
                    }
                    aborted_with_error = true;
                    break;
                }
            }
        }

        if aborted_with_error {
            return;
        }

        for sse_frame in parser.finish() {
            for ev in decoder.push_frame(&sse_frame) {
                if let CanonicalStreamEvent::Error { ref message } = ev {
                    resilience.record_failure(
                        &provider_id,
                        &host,
                        &UpstreamErrorKind::ServerError,
                        format!("upstream SSE error: {message}"),
                    );
                    for out_chunk in encoder.push_event(&ev) {
                        let _ = tx.send(Ok(Frame::data(Bytes::from(out_chunk)))).await;
                    }
                    return;
                }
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
