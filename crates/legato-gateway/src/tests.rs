#![allow(clippy::expect_used)]
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::net::TcpListener;

use super::*;
use crate::sse::format_sse;

async fn spawn_mock_upstream<F>(handler: F) -> (String, tokio::task::JoinHandle<()>)
where
    F: Fn(Request<Incoming>) -> futures_util::future::BoxFuture<'static, Response<Full<Bytes>>>
        + Send
        + Sync
        + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock");
    let addr = listener.local_addr().expect("addr");
    let handler = Arc::new(handler);
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let io = TokioIo::new(stream);
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                let svc = service_fn(move |req| {
                    let h = Arc::clone(&h);
                    async move { Ok::<_, Infallible>(h(req).await) }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(io, svc)
                    .await;
            });
        }
    });
    (format!("http://127.0.0.1:{}", addr.port()), task)
}

#[tokio::test]
async fn anthropic_client_translates_streaming_openai_chat_reasoning_and_tool_calls() {
    let (upstream_url, mock_task) = spawn_mock_upstream(|req| {
        Box::pin(async move {
            assert_eq!(req.uri().path(), "/v1/chat/completions");
            let sse = [
                format_sse(
                    None,
                    &json!({
                        "id": "chatcmpl_1",
                        "model": "deepseek-reasoner",
                        "choices": [{"index": 0, "delta": {"reasoning_content": "Let me check files."}, "finish_reason": Value::Null}]
                    })
                    .to_string(),
                ),
                format_sse(
                    None,
                    &json!({
                        "id": "chatcmpl_1",
                        "model": "deepseek-reasoner",
                        "choices": [{"index": 0, "delta": {"content": "Running tool now."}, "finish_reason": Value::Null}]
                    })
                    .to_string(),
                ),
                format_sse(
                    None,
                    &json!({
                        "id": "chatcmpl_1",
                        "model": "deepseek-reasoner",
                        "choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "id": "call_read_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":"}}]}, "finish_reason": Value::Null}]
                    })
                    .to_string(),
                ),
                format_sse(
                    None,
                    &json!({
                        "id": "chatcmpl_1",
                        "model": "deepseek-reasoner",
                        "choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "function": {"arguments": "\"Cargo.toml\"}"}}]}, "finish_reason": "tool_calls"}]
                    })
                    .to_string(),
                ),
                format_sse(None, "[DONE]"),
            ]
            .concat();
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Full::new(Bytes::from(sse)))
                .expect("resp")
        })
    })
    .await;

    let dir = tempdir().expect("tmp");
    let vault = Arc::new(ProviderVault::open(dir.path()).expect("vault"));
    vault
        .upsert_provider(
            ProviderRecord {
                id: "ds".to_owned(),
                name: "DeepSeek".to_owned(),
                preset_id: Some("deepseek".to_owned()),
                protocol: WireProtocol::OpenAiChat,
                base_url: format!("{upstream_url}/v1"),
                enabled: true,
                models: vec!["deepseek-reasoner".to_owned()],
                default_model: Some("deepseek-reasoner".to_owned()),
                extra_headers: HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-ds-test-123456".to_owned()),
        )
        .expect("upsert");

    let gw = start_gateway(Arc::clone(&vault)).await.expect("gw");
    let client = Client::builder(TokioExecutor::new()).build(HttpConnector::new());

    // 1. Reject missing auth token
    let unauth_req = Request::builder()
        .method(Method::POST)
        .uri(format!("{}/v1/messages", gw.runtime.base_url()))
        .body(Full::new(Bytes::from_static(b"{}")))
        .expect("req");
    let unauth_resp = client.request(unauth_req).await.expect("send");
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Anthropic client sends /v1/messages -> translated to DeepSeek OpenAI Chat SSE -> Anthropic SSE!
    let payload = json!({
        "model": "ds/deepseek-reasoner",
        "max_tokens": 1024,
        "stream": true,
        "messages": [{"role": "user", "content": "Inspect Cargo.toml"}],
        "tools": [{"name": "read_file", "description": "Read a file", "input_schema": {"type": "object"}}]
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("{}/v1/messages", gw.runtime.base_url()))
        .header("content-type", "application/json")
        .header("x-api-key", &gw.runtime.token)
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&payload).expect("json"),
        )))
        .expect("req");
    let resp = client.request(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    let raw_sse =
        String::from_utf8_lossy(&resp.into_body().collect().await.expect("body").to_bytes())
            .into_owned();

    assert!(raw_sse.contains("event: message_start"));
    assert!(raw_sse.contains("\"type\":\"thinking_delta\""));
    assert!(raw_sse.contains("Let me check files."));
    assert!(raw_sse.contains("\"type\":\"text_delta\""));
    assert!(raw_sse.contains("Running tool now."));
    assert!(raw_sse.contains("\"type\":\"tool_use\""));
    assert!(raw_sse.contains("\"name\":\"read_file\""));
    assert!(raw_sse.contains("Cargo.toml"));
    assert!(raw_sse.contains("\"stop_reason\":\"tool_use\""));
    assert!(raw_sse.contains("event: message_stop"));

    gw.shutdown().await;
    mock_task.abort();
}

#[tokio::test]
async fn responses_client_handles_anthropic_redacted_thinking_and_tool_use_without_panic() {
    let (upstream_url, mock_task) = spawn_mock_upstream(|_req| {
        Box::pin(async move {
            // Reproduces Magpie #1786 edge case: tool_use immediately followed by redacted_thinking!
            let sse = [
                format_sse(
                    Some("message_start"),
                    &json!({"type": "message_start", "message": {"id": "msg_a1", "model": "claude-opus-4-6", "usage": {"input_tokens": 42}}})
                        .to_string(),
                ),
                format_sse(
                    Some("content_block_start"),
                    &json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "shell", "input": {}}})
                        .to_string(),
                ),
                format_sse(
                    Some("content_block_delta"),
                    &json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"cmd\":\"ls\"}"}})
                        .to_string(),
                ),
                format_sse(
                    Some("content_block_stop"),
                    &json!({"type": "content_block_stop", "index": 0}).to_string(),
                ),
                format_sse(
                    Some("content_block_start"),
                    &json!({"type": "content_block_start", "index": 1, "content_block": {"type": "redacted_thinking", "data": "opaque_sig"}})
                        .to_string(),
                ),
                format_sse(
                    Some("message_delta"),
                    &json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 18}})
                        .to_string(),
                ),
                format_sse(Some("message_stop"), &json!({"type": "message_stop"}).to_string()),
            ]
            .concat();
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Full::new(Bytes::from(sse)))
                .expect("resp")
        })
    })
    .await;

    let dir = tempdir().expect("tmp");
    let vault = Arc::new(ProviderVault::open(dir.path()).expect("vault"));
    vault
        .upsert_provider(
            ProviderRecord {
                id: "anth".to_owned(),
                name: "Anthropic Relay".to_owned(),
                preset_id: None,
                protocol: WireProtocol::Anthropic,
                base_url: upstream_url,
                enabled: true,
                models: vec!["claude-opus-4-6".to_owned()],
                default_model: Some("claude-opus-4-6".to_owned()),
                extra_headers: HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-ant-test-9999".to_owned()),
        )
        .expect("upsert");

    let gw = start_gateway(Arc::clone(&vault)).await.expect("gw");
    let client = Client::builder(TokioExecutor::new()).build(HttpConnector::new());

    let payload = json!({
        "model": "anth/claude-opus-4-6",
        "stream": true,
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "list files"}]}]
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("{}/v1/responses", gw.runtime.base_url()))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", gw.runtime.token))
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&payload).expect("json"),
        )))
        .expect("req");
    let resp = client.request(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    let raw_sse =
        String::from_utf8_lossy(&resp.into_body().collect().await.expect("body").to_bytes())
            .into_owned();

    assert!(raw_sse.contains("event: response.created"));
    assert!(raw_sse.contains("event: response.function_call_arguments.delta"));
    assert!(raw_sse.contains("event: response.function_call_arguments.done"));
    assert!(raw_sse.contains("event: response.completed"));
    assert!(raw_sse.contains("\"call_id\":\"toolu_1\""));

    gw.shutdown().await;
    mock_task.abort();
}

#[tokio::test]
async fn pre_first_byte_failover_recovers_invisibly_from_429_and_cools_down_primary() {
    let primary_hits = Arc::new(AtomicUsize::new(0));
    let p_hits = Arc::clone(&primary_hits);
    let (primary_url, p_task) = spawn_mock_upstream(move |_req| {
        let p_hits = Arc::clone(&p_hits);
        Box::pin(async move {
            p_hits.fetch_add(1, Ordering::SeqCst);
            Response::builder()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("retry-after", "30")
                .body(Full::new(Bytes::from_static(
                    b"{\"error\":\"rate limited\"}",
                )))
                .expect("resp")
        })
    })
    .await;

    let (backup_url, b_task) = spawn_mock_upstream(|_req| {
        Box::pin(async move {
            let body = json!({
                "id": "chatcmpl_backup",
                "object": "chat.completion",
                "model": "gpt-backup",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "served by backup"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 5, "completion_tokens": 4, "total_tokens": 9}
            });
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Full::new(Bytes::from(serde_json::to_vec(&body).expect("json"))))
                .expect("resp")
        })
    })
    .await;

    let dir = tempdir().expect("tmp");
    let vault = Arc::new(ProviderVault::open(dir.path()).expect("vault"));
    vault
        .upsert_provider(
            ProviderRecord {
                id: "p1".to_owned(),
                name: "Primary".to_owned(),
                preset_id: None,
                protocol: WireProtocol::OpenAiChat,
                base_url: format!("{primary_url}/v1"),
                enabled: true,
                models: vec!["gpt-shared".to_owned()],
                default_model: Some("gpt-shared".to_owned()),
                extra_headers: HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-p1-111111".to_owned()),
        )
        .expect("p1");
    vault
        .upsert_provider(
            ProviderRecord {
                id: "p2".to_owned(),
                name: "Backup".to_owned(),
                preset_id: None,
                protocol: WireProtocol::OpenAiChat,
                base_url: format!("{backup_url}/v1"),
                enabled: true,
                models: vec!["gpt-shared".to_owned()],
                default_model: Some("gpt-shared".to_owned()),
                extra_headers: HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-p2-222222".to_owned()),
        )
        .expect("p2");
    vault
        .upsert_routing_group(RoutingGroupRecord {
            id: "pool".to_owned(),
            name: "HA Pool".to_owned(),
            strategy: RoutingStrategy::PriorityOrder,
            members: vec![
                RoutingMember {
                    provider_id: "p1".to_owned(),
                    model: Some("gpt-shared".to_owned()),
                },
                RoutingMember {
                    provider_id: "p2".to_owned(),
                    model: Some("gpt-shared".to_owned()),
                },
            ],
        })
        .expect("group");

    let gw = start_gateway(Arc::clone(&vault)).await.expect("gw");
    let client = Client::builder(TokioExecutor::new()).build(HttpConnector::new());

    let payload = json!({
        "model": "route:pool",
        "stream": false,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("{}/v1/chat/completions", gw.runtime.base_url()))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", gw.runtime.token))
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&payload).expect("json"),
        )))
        .expect("req");
    let resp = client.request(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("x-legato-provider")
            .and_then(|v| v.to_str().ok()),
        Some("p2")
    );
    let json_body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.expect("body").to_bytes())
            .expect("json");
    assert_eq!(
        json_body
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str),
        Some("served by backup")
    );
    assert_eq!(primary_hits.load(Ordering::SeqCst), 1);

    // Second request skips cooled-down p1 completely and hits p2 directly!
    let req2 = Request::builder()
        .method(Method::POST)
        .uri(format!("{}/v1/chat/completions", gw.runtime.base_url()))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", gw.runtime.token))
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&payload).expect("json"),
        )))
        .expect("req2");
    let resp2 = client.request(req2).await.expect("send2");
    assert_eq!(resp2.status(), StatusCode::OK);
    assert_eq!(primary_hits.load(Ordering::SeqCst), 1);

    let snap = gw.runtime.status_snapshot();
    let p1_health = snap
        .health
        .iter()
        .find(|h| h.provider_id == "p1")
        .expect("p1 health");
    assert_eq!(p1_health.state, HealthState::CoolingDown);

    // Path-prefix `/t/<target_id>/...` scopes any CLI cleanly without custom headers!
    let scoped_url = format!("{}/v1/chat/completions", gw.runtime.target_base_url("p2"));
    let scoped_req = Request::builder()
        .method(Method::POST)
        .uri(&scoped_url)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", gw.runtime.token))
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&json!({
                "model": "bare-model-name",
                "stream": false,
                "messages": [{"role": "user", "content": "scoped"}]
            }))
            .expect("json"),
        )))
        .expect("scoped req");
    let scoped_resp = client.request(scoped_req).await.expect("scoped send");
    assert_eq!(scoped_resp.status(), StatusCode::OK);
    assert_eq!(
        scoped_resp
            .headers()
            .get("x-legato-provider")
            .and_then(|v| v.to_str().ok()),
        Some("p2")
    );

    // Route-group path prefix `/t/route%3Apool/v1/chat/completions` also decodes cleanly.
    let group_url = format!(
        "{}/v1/chat/completions",
        gw.runtime.target_base_url("route:pool")
    );
    let group_req = Request::builder()
        .method(Method::POST)
        .uri(&group_url)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", gw.runtime.token))
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&json!({
                "model": "gpt-shared",
                "stream": false,
                "messages": [{"role": "user", "content": "scoped-route"}]
            }))
            .expect("json"),
        )))
        .expect("group req");
    let group_resp = client.request(group_req).await.expect("group send");
    assert_eq!(group_resp.status(), StatusCode::OK);
    assert_eq!(
        group_resp
            .headers()
            .get("x-legato-provider")
            .and_then(|v| v.to_str().ok()),
        Some("p2")
    );

    gw.shutdown().await;
    p_task.abort();
    b_task.abort();
}

#[tokio::test]
async fn parallel_interleaved_tool_calls_preserve_names_across_anthropic_and_responses() {
    use crate::codecs::{StreamEncoder, decode_request, encode_request};
    use crate::ir::{
        CanonicalContentPart, CanonicalMessage, CanonicalRequest, CanonicalRole,
        CanonicalStreamEvent, CanonicalTool, WireProtocol,
    };

    // 1. Anthropic encoder preserves real tool names for interleaved parallel tool calls!
    let mut anth = StreamEncoder::new(WireProtocol::Anthropic, "claude-sonnet-4-6".to_owned());
    let mut chunks = Vec::new();
    for ev in [
        CanonicalStreamEvent::ToolCallStart {
            id: "call_a".to_owned(),
            name: "read_file".to_owned(),
        },
        CanonicalStreamEvent::ToolCallStart {
            id: "call_b".to_owned(),
            name: "grep_search".to_owned(),
        },
        CanonicalStreamEvent::ToolCallArgsDelta {
            id: "call_a".to_owned(),
            arguments_delta: "{\"path\":\"a.rs\"}".to_owned(),
        },
        CanonicalStreamEvent::ToolCallArgsDelta {
            id: "call_b".to_owned(),
            arguments_delta: "{\"q\":\"needle\"}".to_owned(),
        },
        CanonicalStreamEvent::MessageStop,
    ] {
        chunks.extend(anth.push_event(&ev));
    }
    let anth_sse = chunks.concat();
    assert!(anth_sse.contains("\"name\":\"read_file\""));
    assert!(anth_sse.contains("\"name\":\"grep_search\""));
    assert!(!anth_sse.contains("\"name\":\"tool\""));

    // 2. OpenAI Responses encoder preserves both parallel tool calls without clobbering names!
    let mut resp = StreamEncoder::new(WireProtocol::OpenAiResponses, "gpt-5.4".to_owned());
    let mut r_chunks = Vec::new();
    for ev in [
        CanonicalStreamEvent::ToolCallStart {
            id: "call_a".to_owned(),
            name: "read_file".to_owned(),
        },
        CanonicalStreamEvent::ToolCallStart {
            id: "call_b".to_owned(),
            name: "grep_search".to_owned(),
        },
        CanonicalStreamEvent::ToolCallArgsDelta {
            id: "call_a".to_owned(),
            arguments_delta: "{\"path\":\"a.rs\"}".to_owned(),
        },
        CanonicalStreamEvent::ToolCallArgsDelta {
            id: "call_b".to_owned(),
            arguments_delta: "{\"q\":\"needle\"}".to_owned(),
        },
        CanonicalStreamEvent::MessageStop,
    ] {
        r_chunks.extend(resp.push_event(&ev));
    }
    let resp_sse = r_chunks.concat();
    assert!(resp_sse.contains("\"name\":\"read_file\""));
    assert!(resp_sse.contains("\"name\":\"grep_search\""));
    assert!(!resp_sse.contains("\"name\":\"tool\""));

    // 3. Gemini bidirectional tool_call_id <-> functionResponse.name, thoughtSignature, and schema sanitization!
    let req = CanonicalRequest {
        model: "gemini-2.5-pro".to_owned(),
        system: vec![],
        messages: vec![
            CanonicalMessage {
                role: CanonicalRole::Assistant,
                parts: vec![
                    CanonicalContentPart::Thinking {
                        text: "Plan".to_owned(),
                        signature: Some("sig_xyz_123".to_owned()),
                    },
                    CanonicalContentPart::ToolCall {
                        id: "call_real_42".to_owned(),
                        name: "read_file".to_owned(),
                        arguments_json: "{\"path\":\"Cargo.toml\"}".to_owned(),
                    },
                ],
            },
            CanonicalMessage {
                role: CanonicalRole::Tool,
                parts: vec![CanonicalContentPart::ToolResult {
                    tool_call_id: "call_real_42".to_owned(),
                    content: "ok".to_owned(),
                    is_error: false,
                }],
            },
        ],
        tools: vec![CanonicalTool {
            name: "read_file".to_owned(),
            description: Some("Read file".to_owned()),
            input_schema: json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "title": {"type": ["string", "null"], "default": "hi"}
                }
            }),
        }],
        tool_choice: None,
        max_tokens: None,
        temperature: None,
        top_p: None,
        stop_sequences: vec![],
        stream: false,
        reasoning_effort: None,
    };
    let encoded = encode_request(WireProtocol::Gemini, &req);
    assert_eq!(
        encoded
            .pointer("/contents/0/parts/0/thoughtSignature")
            .and_then(Value::as_str),
        Some("sig_xyz_123")
    );
    assert_eq!(
        encoded
            .pointer("/contents/1/parts/0/functionResponse/name")
            .and_then(Value::as_str),
        Some("read_file")
    );
    let params = encoded
        .pointer("/tools/0/functionDeclarations/0/parameters")
        .expect("params");
    assert!(params.get("$schema").is_none());
    assert!(params.get("additionalProperties").is_none());
    // Property literally named "title" inside `properties` MUST survive!
    assert_eq!(
        params.pointer("/properties/title/type").and_then(Value::as_str),
        Some("string")
    );
    assert_eq!(
        params
            .pointer("/properties/title/nullable")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert!(params.pointer("/properties/title/default").is_none());

    // Round-trip decode restores matching tool_call_id between functionCall and functionResponse!
    let decoded = decode_request(WireProtocol::Gemini, &encoded).expect("decode gemini");
    let call_id = match &decoded.messages[0].parts[1] {
        CanonicalContentPart::ToolCall { id, .. } => Some(id.as_str()),
        _ => None,
    };
    let result_id = match &decoded.messages[1].parts[0] {
        CanonicalContentPart::ToolResult { tool_call_id, .. } => Some(tool_call_id.as_str()),
        _ => None,
    };
    assert!(call_id.is_some());
    assert_eq!(call_id, result_id);
}

#[tokio::test]
async fn upstream_sse_error_propagates_without_forging_message_stop() {
    let (upstream_url, mock_task) = spawn_mock_upstream(|_req| {
        Box::pin(async move {
            let sse = [
                format_sse(
                    None,
                    &json!({
                        "id": "chatcmpl_err",
                        "model": "deepseek-chat",
                        "choices": [{"index": 0, "delta": {"content": "partial"}, "finish_reason": Value::Null}]
                    })
                    .to_string(),
                ),
                format_sse(
                    Some("error"),
                    &json!({"error": {"message": "upstream overloaded mid-stream"}}).to_string(),
                ),
            ]
            .concat();
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Full::new(Bytes::from(sse)))
                .expect("resp")
        })
    })
    .await;

    let dir = tempdir().expect("tmp");
    let vault = Arc::new(ProviderVault::open(dir.path()).expect("vault"));
    vault
        .upsert_provider(
            ProviderRecord {
                id: "errp".to_owned(),
                name: "ErrProvider".to_owned(),
                preset_id: None,
                protocol: WireProtocol::OpenAiChat,
                base_url: format!("{upstream_url}/v1"),
                enabled: true,
                models: vec!["deepseek-chat".to_owned()],
                default_model: Some("deepseek-chat".to_owned()),
                extra_headers: HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-err-123456".to_owned()),
        )
        .expect("upsert");

    let gw = start_gateway(Arc::clone(&vault)).await.expect("gw");
    let client = Client::builder(TokioExecutor::new()).build(HttpConnector::new());
    let payload = json!({
        "model": "errp/deepseek-chat",
        "max_tokens": 128,
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("{}/v1/messages", gw.runtime.base_url()))
        .header("content-type", "application/json")
        .header("x-api-key", &gw.runtime.token)
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&payload).expect("json"),
        )))
        .expect("req");
    let resp = client.request(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    let raw_sse =
        String::from_utf8_lossy(&resp.into_body().collect().await.expect("body").to_bytes())
            .into_owned();
    assert!(raw_sse.contains("event: error"));
    assert!(raw_sse.contains("upstream overloaded mid-stream"));
    assert!(!raw_sse.contains("event: message_stop"));

    gw.shutdown().await;
    mock_task.abort();
}
