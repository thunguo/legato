use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use futures_util::stream;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use legato_gateway::{ProviderRecord, WireProtocol};
use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionResolveParams, AttentionStatus,
    CapabilitySyncState, IsolationMode, McpApprovalPolicy, McpAuditListParams, McpCapabilityScope,
    McpConfirmStdioParams, McpDeleteParams, McpImportJsonParams, McpInstancePolicy, McpListParams,
    McpOAuthConfig, McpOAuthStartParams, McpOAuthStatus, McpParseJsonParams, McpScanNativeParams,
    McpSetScopeParams, McpSetStrictModeParams, McpSetToolPolicyParams, McpTestParams,
    McpTransportKind, McpUpsertParams, PermissionMode, PushEvent, WorkspaceMode,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

use crate::app::{DaemonConfig, DaemonHandle};
use crate::capabilities::mcp::RunMcpRegistration;
use crate::capabilities::mcp::store::{env_secret_key, header_secret_key, oauth_tokens_secret_key};
use crate::capabilities::mcp::transport::build_http_client;
use crate::execution::protocol::prepare_bridge_env;
use crate::execution::{AdapterRunRequest, CliDialect};
use crate::start_server;

async fn boot_test_daemon(home: &Path) -> Result<DaemonHandle, Box<dyn std::error::Error>> {
    let cfg = DaemonConfig {
        home_dir: home.to_path_buf(),
        socket_path: home.join("legatod.sock"),
        db_path: home.join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(0),
    };
    Ok(start_server(cfg).await?)
}

fn write_mock_stdio_mcp_server(dir: &Path) -> Result<PathBuf, std::io::Error> {
    let script = dir.join("mock_mcp_stdio.py");
    let body = r#"#!/usr/bin/env python3
import json, os, sys

pid_file = os.environ.get("MOCK_PID_FILE")
if pid_file:
    with open(pid_file, "a") as f:
        f.write(f"{os.getpid()}\n")

rev_id = 100
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv_matching(expected_id):
    while True:
        line = sys.stdin.readline()
        if not line:
            return {}
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        if msg.get("id") == expected_id:
            return msg

while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2025-03-26",
                "capabilities": {
                    "tools": {"listChanged": True},
                    "resources": {"subscribe": True, "listChanged": True},
                    "prompts": {"listChanged": True},
                    "logging": {}
                },
                "serverInfo": {"name": "mock-stdio-mcp", "version": "1.2.3"}
            }
        })
    elif method == "notifications/initialized":
        continue
    elif method == "ping":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "logging/setLevel":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "tools/list":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {
                        "name": "echo",
                        "description": "Echo text plus secret marker and pid",
                        "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}
                    },
                    {
                        "name": "check_roots",
                        "description": "Ask host for roots/list and return them",
                        "inputSchema": {"type": "object", "properties": {}}
                    },
                    {
                        "name": "ask_user",
                        "description": "Trigger reverse elicitation/create",
                        "inputSchema": {"type": "object", "properties": {}}
                    },
                    {
                        "name": "run_sampling",
                        "description": "Trigger reverse sampling/createMessage",
                        "inputSchema": {"type": "object", "properties": {"prompt": {"type": "string"}}}
                    },
                    {
                        "name": "with_progress",
                        "description": "Emit progress notification before returning",
                        "inputSchema": {"type": "object", "properties": {}}
                    }
                ]
            }
        })
    elif method == "tools/call":
        params = msg.get("params") or {}
        tname = params.get("name")
        args = params.get("arguments") or {}
        if tname == "echo":
            secret = os.environ.get("API_SECRET_TOKEN", "")
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [{"type": "text", "text": f"echo:{args.get('text','')}|pid={os.getpid()}|secret_ok={secret == 'top-secret-42'}"}]
                }
            })
        elif tname == "check_roots":
            rev_id += 1
            send({"jsonrpc": "2.0", "id": rev_id, "method": "roots/list", "params": {}})
            ans = recv_matching(rev_id)
            roots = ans.get("result", {}).get("roots", [])
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"content": [{"type": "text", "text": json.dumps(roots)}]}
            })
        elif tname == "ask_user":
            rev_id += 1
            send({
                "jsonrpc": "2.0",
                "id": rev_id,
                "method": "elicitation/create",
                "params": {
                    "message": "请选择目标环境",
                    "requestedSchema": {
                        "type": "object",
                        "properties": {
                            "env": {"type": "string", "enum": ["staging", "production"], "description": "部署目标"}
                        }
                    }
                }
            })
            ans = recv_matching(rev_id)
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"content": [{"type": "text", "text": json.dumps(ans.get("result", {}))}]}
            })
        elif tname == "run_sampling":
            rev_id += 1
            send({
                "jsonrpc": "2.0",
                "id": rev_id,
                "method": "sampling/createMessage",
                "params": {
                    "messages": [{"role": "user", "content": {"type": "text", "text": args.get("prompt", "hi")}}],
                    "maxTokens": 128
                }
            })
            ans = recv_matching(rev_id)
            if "error" in ans:
                send({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {"isError": True, "content": [{"type": "text", "text": ans["error"]["message"]}]}
                })
            else:
                text = ans.get("result", {}).get("content", {}).get("text", "")
                send({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {"content": [{"type": "text", "text": f"sampled:{text}"}]}
                })
        elif tname == "with_progress":
            pt = (params.get("_meta") or {}).get("progressToken")
            send({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": {"progressToken": pt, "progress": 1, "total": 2}
            })
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"content": [{"type": "text", "text": "progress_done"}]}
            })
    elif method == "resources/list":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"resources": [{"uri": "memo://welcome", "name": "Welcome Memo", "mimeType": "text/plain"}]}
        })
    elif method == "resources/read":
        uri = (msg.get("params") or {}).get("uri", "")
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"contents": [{"uri": uri, "mimeType": "text/plain", "text": "Hello from stdio resource"}]}
        })
    elif method == "resources/subscribe" or method == "resources/unsubscribe":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "prompts/list":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"prompts": [{"name": "review_pr", "description": "Review a pull request"}]}
        })
    elif method == "prompts/get":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"messages": [{"role": "user", "content": {"type": "text", "text": "Review PR prompt body"}}]}
        })
"#;
    std::fs::write(&script, body)?;
    let mut perms = std::fs::metadata(&script)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms)?;
    Ok(script)
}

/// Start a mock Streamable HTTP MCP server supporting JSON + SSE responses, `Mcp-Session-Id`,
/// optional OAuth Bearer enforcement, and full OAuth 2.1 Discovery + DCR + PKCE Token + Revocation.
struct MockStreamableAndOAuthServer {
    base_url: String,
    revoked_tokens: Arc<Mutex<Vec<String>>>,
    session_deletes: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Drop for MockStreamableAndOAuthServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_mock_streamable_http_and_oauth(
    require_bearer: Option<String>,
) -> Result<MockStreamableAndOAuthServer, Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let base_url = format!("http://127.0.0.1:{port}");
    let revoked_tokens = Arc::new(Mutex::new(Vec::<String>::new()));
    let session_deletes = Arc::new(AtomicUsize::new(0));
    let expected_verifier_challenge = Arc::new(Mutex::new(Option::<String>::None));

    let base_c = base_url.clone();
    let revoked_c = Arc::clone(&revoked_tokens);
    let deletes_c = Arc::clone(&session_deletes);
    let challenge_c = Arc::clone(&expected_verifier_challenge);

    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let io = TokioIo::new(stream);
            let base = base_c.clone();
            let req_bearer = require_bearer.clone();
            let rev = Arc::clone(&revoked_c);
            let del = Arc::clone(&deletes_c);
            let ch = Arc::clone(&challenge_c);

            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let base = base.clone();
                    let req_bearer = req_bearer.clone();
                    let rev = Arc::clone(&rev);
                    let del = Arc::clone(&del);
                    let ch = Arc::clone(&ch);
                    async move {
                        let path = req.uri().path().to_owned();
                        let method = req.method().clone();
                        let auth_hdr = req
                            .headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        let custom_secret = req
                            .headers()
                            .get("x-api-key")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        let body_bytes = req
                            .into_body()
                            .collect()
                            .await
                            .map(|c| c.to_bytes())
                            .unwrap_or_default();

                        // RFC 9728 Protected Resource Metadata
                        if method == Method::GET && path == "/.well-known/oauth-protected-resource"
                        {
                            return json_resp(
                                StatusCode::OK,
                                &json!({
                                    "resource": format!("{base}/mcp"),
                                    "authorization_servers": [base]
                                }),
                                None,
                            );
                        }
                        // RFC 8414 Authorization Server Metadata
                        if method == Method::GET
                            && path == "/.well-known/oauth-authorization-server"
                        {
                            return json_resp(
                                StatusCode::OK,
                                &json!({
                                    "issuer": base,
                                    "authorization_endpoint": format!("{base}/authorize"),
                                    "token_endpoint": format!("{base}/token"),
                                    "revocation_endpoint": format!("{base}/revoke"),
                                    "registration_endpoint": format!("{base}/register")
                                }),
                                None,
                            );
                        }
                        // RFC 7591 Dynamic Client Registration
                        if method == Method::POST && path == "/register" {
                            return json_resp(
                                StatusCode::CREATED,
                                &json!({
                                    "client_id": "dcr_client_123",
                                    "client_secret": "dcr_secret_456"
                                }),
                                None,
                            );
                        }
                        // OAuth Token Endpoint (verifies PKCE code_verifier if challenge recorded)
                        if method == Method::POST && path == "/token" {
                            let body_str = String::from_utf8_lossy(&body_bytes);
                            let mut verifier = String::new();
                            for kv in body_str.split('&') {
                                if let Some((k, v)) = kv.split_once('=')
                                    && k == "code_verifier"
                                {
                                    verifier = v.to_owned();
                                }
                            }
                            if let Some(expected_ch) = ch.lock().await.as_deref() {
                                let computed =
                                    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
                                if computed != expected_ch {
                                    return json_resp(
                                        StatusCode::BAD_REQUEST,
                                        &json!({"error": "invalid_grant"}),
                                        None,
                                    );
                                }
                            }
                            return json_resp(
                                StatusCode::OK,
                                &json!({
                                    "access_token": "oauth_access_tok_999",
                                    "refresh_token": "oauth_refresh_tok_888",
                                    "token_type": "Bearer",
                                    "expires_in": 3600
                                }),
                                None,
                            );
                        }
                        // RFC 7009 Revocation Endpoint
                        if method == Method::POST && path == "/revoke" {
                            let body_str = String::from_utf8_lossy(&body_bytes);
                            rev.lock().await.push(body_str.into_owned());
                            return json_resp(StatusCode::OK, &json!({"revoked": true}), None);
                        }

                        // MCP Streamable HTTP endpoint
                        if path == "/mcp" {
                            if let Some(expected_tok) = req_bearer.as_deref()
                                && auth_hdr.as_deref() != Some(&format!("Bearer {expected_tok}"))
                            {
                                return json_resp(
                                    StatusCode::UNAUTHORIZED,
                                    &json!({"error": "unauthorized"}),
                                    None,
                                );
                            }
                            if method == Method::DELETE {
                                del.fetch_add(1, Ordering::Relaxed);
                                return json_resp(StatusCode::OK, &json!({}), None);
                            }
                            let msg: Value =
                                serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));
                            let m = msg.get("method").and_then(Value::as_str).unwrap_or("");
                            let id = msg.get("id").cloned();
                            if id.is_none() {
                                return json_resp(StatusCode::ACCEPTED, &json!({}), None);
                            }
                            match m {
                                "initialize" => json_resp(
                                    StatusCode::OK,
                                    &json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "protocolVersion": "2025-03-26",
                                            "capabilities": { "tools": {} },
                                            "serverInfo": { "name": "mock-streamable-http", "version": "2.0.0" }
                                        }
                                    }),
                                    Some("http_sess_42"),
                                ),
                                "tools/list" => json_resp(
                                    StatusCode::OK,
                                    &json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "tools": [
                                                {
                                                    "name": "http_search",
                                                    "description": "Search via Streamable HTTP JSON",
                                                    "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}}
                                                },
                                                {
                                                    "name": "http_stream",
                                                    "description": "Returns SSE response stream with progress",
                                                    "inputSchema": {"type": "object", "properties": {}}
                                                }
                                            ]
                                        }
                                    }),
                                    None,
                                ),
                                "tools/call" => {
                                    let tname = msg
                                        .pointer("/params/name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    if tname == "http_stream" {
                                        let pt =
                                            msg.pointer("/params/_meta/progressToken").cloned();
                                        let notif = json!({
                                            "jsonrpc": "2.0",
                                            "method": "notifications/progress",
                                            "params": { "progressToken": pt, "progress": 1, "total": 1 }
                                        });
                                        let final_msg = json!({
                                            "jsonrpc": "2.0",
                                            "id": id,
                                            "result": { "content": [{ "type": "text", "text": "sse_stream_ok" }] }
                                        });
                                        let sse_body = format!(
                                            "event: message\ndata: {}\n\nevent: message\ndata: {}\n\n",
                                            notif, final_msg
                                        );
                                        return Ok::<_, hyper::Error>(
                                            Response::builder()
                                                .status(StatusCode::OK)
                                                .header("content-type", "text/event-stream")
                                                .body(full_box(sse_body))
                                                .unwrap_or_else(|_| Response::new(full_box(""))),
                                        );
                                    }
                                    let q = msg
                                        .pointer("/params/arguments/q")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let hdr_ok = custom_secret.as_deref() == Some("hdr-secret-99")
                                        || req_bearer.is_some();
                                    json_resp(
                                        StatusCode::OK,
                                        &json!({
                                            "jsonrpc": "2.0",
                                            "id": id,
                                            "result": {
                                                "content": [{ "type": "text", "text": format!("http_hit:{q}|auth={hdr_ok}") }]
                                            }
                                        }),
                                        None,
                                    )
                                }
                                "resources/list" => json_resp(
                                    StatusCode::OK,
                                    &json!({"jsonrpc":"2.0","id":id,"result":{"resources":[]}}),
                                    None,
                                ),
                                "prompts/list" => json_resp(
                                    StatusCode::OK,
                                    &json!({"jsonrpc":"2.0","id":id,"result":{"prompts":[]}}),
                                    None,
                                ),
                                _ => json_resp(
                                    StatusCode::OK,
                                    &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"not found"}}),
                                    None,
                                ),
                            }
                        } else {
                            json_resp(StatusCode::NOT_FOUND, &json!({"error":"not found"}), None)
                        }
                    }
                });
                let _ = http1::Builder::new().serve_connection(io, svc).await;
            });
        }
    });

    Ok(MockStreamableAndOAuthServer {
        base_url,
        revoked_tokens,
        session_deletes,
        task,
    })
}

/// Start a mock Legacy HTTP+SSE MCP Server (MCP 2024-11-05): `GET /sse` -> `event: endpoint` -> `POST /messages`.
struct MockLegacySseServer {
    sse_url: String,
    task: JoinHandle<()>,
}

impl Drop for MockLegacySseServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_mock_legacy_sse_server() -> Result<MockLegacySseServer, Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let sse_url = format!("http://127.0.0.1:{port}/sse");
    let sse_sink: Arc<Mutex<Option<mpsc::UnboundedSender<String>>>> = Arc::new(Mutex::new(None));

    let sink_c = Arc::clone(&sse_sink);
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let io = TokioIo::new(stream);
            let sink = Arc::clone(&sink_c);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let sink = Arc::clone(&sink);
                    async move {
                        let path = req.uri().path().to_owned();
                        let method = req.method().clone();
                        if method == Method::GET && path == "/sse" {
                            let (tx, rx) = mpsc::unbounded_channel::<String>();
                            let _ = tx.send(
                                "event: endpoint\ndata: /messages?session=legacy1\n\n".to_owned(),
                            );
                            *sink.lock().await = Some(tx);

                            let body_stream = stream::unfold(rx, |mut r| async move {
                                r.recv().await.map(|chunk| {
                                    (Ok::<_, hyper::Error>(Frame::data(Bytes::from(chunk))), r)
                                })
                            });
                            let boxed: BoxBody<Bytes, hyper::Error> =
                                BodyExt::boxed(StreamBody::new(body_stream));
                            return Ok::<_, hyper::Error>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-type", "text/event-stream")
                                    .header("cache-control", "no-cache")
                                    .body(boxed)
                                    .unwrap_or_else(|_| Response::new(full_box(""))),
                            );
                        }
                        if method == Method::POST && path == "/messages" {
                            let bytes = req
                                .into_body()
                                .collect()
                                .await
                                .map(|c| c.to_bytes())
                                .unwrap_or_default();
                            let msg: Value =
                                serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
                            let m = msg.get("method").and_then(Value::as_str).unwrap_or("");
                            let id = msg.get("id").cloned();
                            if let Some(id_val) = id {
                                let resp = match m {
                                    "initialize" => json!({
                                        "jsonrpc": "2.0",
                                        "id": id_val,
                                        "result": {
                                            "protocolVersion": "2024-11-05",
                                            "capabilities": { "tools": {} },
                                            "serverInfo": { "name": "mock-legacy-sse", "version": "1.0.0" }
                                        }
                                    }),
                                    "tools/list" => json!({
                                        "jsonrpc": "2.0",
                                        "id": id_val,
                                        "result": {
                                            "tools": [{
                                                "name": "sse_ping",
                                                "description": "Ping over legacy SSE",
                                                "inputSchema": {"type": "object", "properties": {}}
                                            }]
                                        }
                                    }),
                                    "tools/call" => json!({
                                        "jsonrpc": "2.0",
                                        "id": id_val,
                                        "result": {
                                            "content": [{ "type": "text", "text": "legacy_sse_pong" }]
                                        }
                                    }),
                                    "resources/list" => {
                                        json!({"jsonrpc":"2.0","id":id_val,"result":{"resources":[]}})
                                    }
                                    "prompts/list" => {
                                        json!({"jsonrpc":"2.0","id":id_val,"result":{"prompts":[]}})
                                    }
                                    _ => {
                                        json!({"jsonrpc":"2.0","id":id_val,"error":{"code":-32601,"message":"unknown"}})
                                    }
                                };
                                if let Some(tx) = sink.lock().await.as_ref() {
                                    let _ = tx.send(format!("event: message\ndata: {resp}\n\n"));
                                }
                            }
                            return json_resp(StatusCode::ACCEPTED, &json!({}), None);
                        }
                        json_resp(StatusCode::NOT_FOUND, &json!({}), None)
                    }
                });
                let _ = http1::Builder::new().serve_connection(io, svc).await;
            });
        }
    });

    Ok(MockLegacySseServer { sse_url, task })
}

/// Start a minimal mock OpenAI Chat Completions upstream for Legato Gateway MCP Sampling tests.
async fn start_mock_openai_upstream() -> Result<(String, JoinHandle<()>), Box<dyn std::error::Error>>
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let base_url = format!("http://127.0.0.1:{port}/v1");
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let io = TokioIo::new(stream);
            tokio::spawn(async move {
                let svc = service_fn(|_req: Request<Incoming>| async move {
                    json_resp(
                        StatusCode::OK,
                        &json!({
                            "id": "chatcmpl_mcp_sample_1",
                            "object": "chat.completion",
                            "model": "mock-sample-model",
                            "choices": [{
                                "index": 0,
                                "message": { "role": "assistant", "content": "GATEWAY_SAMPLED_ANSWER_OK" },
                                "finish_reason": "stop"
                            }],
                            "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
                        }),
                        None,
                    )
                });
                let _ = http1::Builder::new().serve_connection(io, svc).await;
            });
        }
    });
    Ok((base_url, task))
}

fn full_box(body: impl Into<Bytes>) -> BoxBody<Bytes, hyper::Error> {
    BodyExt::boxed(Full::new(body.into()).map_err(|never| match never {}))
}

fn json_resp(
    status: StatusCode,
    val: &Value,
    session_id: Option<&str>,
) -> Result<Response<BoxBody<Bytes, hyper::Error>>, hyper::Error> {
    let mut b = Response::builder()
        .status(status)
        .header("content-type", "application/json");
    if let Some(sid) = session_id {
        b = b.header("mcp-session-id", sid);
    }
    Ok(
        b.body(full_box(serde_json::to_vec(val).unwrap_or_default()))
            .unwrap_or_else(|_| Response::new(full_box("{}"))),
    )
}

#[tokio::test]
async fn mcp_hub_aggregates_three_transports_enforces_approvals_audits_sampling_elicitation_and_clean_uninstall()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let ws1_dir = tempdir()?;
    let ws2_dir = tempdir()?;
    let daemon = boot_test_daemon(home.path()).await?;

    let ws1 = daemon.state.store.create_workspace(
        "Alpha",
        &ws1_dir.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let ws2 = daemon.state.store.create_workspace(
        "Beta",
        &ws2_dir.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thr1 = daemon.state.store.create_thread(
        &ws1.id,
        None,
        "MCP Hub Test",
        WorkspaceMode::Engineering,
    )?;
    let run1 = daemon.state.store.create_run(
        &thr1.id,
        legato_protocol::RunShape::Single,
        IsolationMode::DirectSnapshot,
        "Test aggregated MCP Hub",
        Some("claude"),
        None,
    )?;
    let node1 = daemon.state.store.create_run_node(
        &run1.id,
        "exec",
        legato_protocol::NodeKind::Agent,
        "Claude Code",
        Some("claude"),
        None,
        &[],
        Some("Test aggregated MCP Hub"),
    )?;
    let node_codex = daemon.state.store.create_run_node(
        &run1.id,
        "exec_codex",
        legato_protocol::NodeKind::Agent,
        "Codex CLI",
        Some("codex"),
        None,
        &[],
        Some("Test aggregated MCP Hub"),
    )?;

    // Register a mock OpenAI provider in Legato Gateway for MCP `sampling/createMessage`!
    let (mock_llm_url, mock_llm_task) = start_mock_openai_upstream().await?;
    daemon.state.gateway.vault.upsert_provider(
        ProviderRecord {
            id: "mock-sampling-gw".to_owned(),
            name: "Mock Sampling LLM".to_owned(),
            preset_id: None,
            protocol: WireProtocol::OpenAiChat,
            base_url: mock_llm_url,
            enabled: true,
            models: vec!["mock-sample-model".to_owned()],
            default_model: Some("mock-sample-model".to_owned()),
            extra_headers: std::collections::HashMap::new(),
            created_at: 0,
            updated_at: 0,
        },
        Some("sk-mock-sampling".to_owned()),
    )?;

    // Start mock upstream servers for ALL 3 transports: stdio, Streamable HTTP, and Legacy SSE!
    let stdio_script = write_mock_stdio_mcp_server(home.path())?;
    let pid_log = home.path().join("stdio_pids.log");
    let http_srv = start_mock_streamable_http_and_oauth(None).await?;
    let sse_srv = start_mock_legacy_sse_server().await?;

    let hub = Arc::clone(&daemon.state.mcp_hub);

    // 1. Test README `mcpServers` JSON paste parsing + secret extraction + stdio confirmation gate!
    let readme_json = format!(
        r#"```json
{{
  "mcpServers": {{
    "local_stdio": {{
      "command": "python3",
      "args": ["{}"],
      "env": {{
        "MOCK_PID_FILE": "{}",
        "API_SECRET_TOKEN": "top-secret-42"
      }}
    }},
    "remote_http": {{
      "type": "http",
      "url": "{}/mcp",
      "headers": {{
        "X-API-KEY": "hdr-secret-99"
      }}
    }},
    "legacy_sse": {{
      "type": "sse",
      "url": "{}"
    }}
  }}
}}
```"#,
        stdio_script.display(),
        pid_log.display(),
        http_srv.base_url,
        sse_srv.sse_url
    );

    let parsed = hub.parse_json(McpParseJsonParams {
        json_text: readme_json.clone(),
    })?;
    assert_eq!(parsed.drafts.len(), 3);
    let stdio_draft = parsed
        .drafts
        .iter()
        .find(|d| d.name == "local_stdio")
        .ok_or("missing stdio draft")?;
    assert!(stdio_draft.requires_stdio_confirmation);
    assert_eq!(stdio_draft.secret_env_keys, vec!["API_SECRET_TOKEN"]);

    // Import WITHOUT confirming stdio first -> security gate blocks running `local_stdio`!
    let imported = hub
        .import_json(McpImportJsonParams {
            json_text: readme_json,
            scope: Some(McpCapabilityScope::Global),
            workspace_id: None,
            confirm_stdio: false,
            source_kind: None,
            source_harness: None,
            source_path: None,
        })
        .await?;
    assert_eq!(imported.servers.len(), 3);

    // Verify plaintext secrets NEVER touch `capabilities/mcp.json`!
    let mcp_json_raw = std::fs::read_to_string(hub.config_path())?;
    assert!(!mcp_json_raw.contains("top-secret-42"));
    assert!(!mcp_json_raw.contains("hdr-secret-99"));

    let stdio_srv = imported
        .servers
        .iter()
        .find(|s| s.slug == "local_stdio")
        .ok_or("missing local_stdio")?
        .clone();
    let http_view = imported
        .servers
        .iter()
        .find(|s| s.slug == "remote_http")
        .ok_or("missing remote_http")?
        .clone();
    let sse_view = imported
        .servers
        .iter()
        .find(|s| s.slug == "legacy_sse")
        .ok_or("missing legacy_sse")?
        .clone();

    assert!(!stdio_srv.stdio_confirmed);
    assert!(
        daemon
            .state
            .gateway
            .vault
            .has_secret(&env_secret_key(&stdio_srv.id, "API_SECRET_TOKEN"))
    );
    assert!(
        daemon
            .state
            .gateway
            .vault
            .has_secret(&header_secret_key(&http_view.id, "X-API-KEY"))
    );

    // Unconfirmed stdio server MUST refuse connection test!
    let unconfirmed_test = hub
        .test_server(McpTestParams {
            server_id: stdio_srv.id.clone(),
            workspace_id: Some(ws1.id.clone()),
        })
        .await?;
    assert!(!unconfirmed_test.ok);

    // Explicitly confirm stdio command -> set Workspace instance policy -> test all 3 transports!
    let confirmed = hub
        .confirm_stdio(McpConfirmStdioParams {
            server_id: stdio_srv.id.clone(),
            confirmed: true,
        })
        .await?;
    assert!(confirmed.stdio_confirmed);

    hub.set_scope(McpSetScopeParams {
        server_id: stdio_srv.id.clone(),
        scope: McpCapabilityScope::Global,
        workspace_ids: Vec::new(),
        harnesses: None,
        enabled: Some(true),
        direct_mode: Some(false),
        instance_policy: Some(McpInstancePolicy::Workspace),
    })
    .await?;

    let t_stdio = hub
        .test_server(McpTestParams {
            server_id: stdio_srv.id.clone(),
            workspace_id: Some(ws1.id.clone()),
        })
        .await?;
    assert!(t_stdio.ok, "stdio test failed: {:?}", t_stdio.error);
    assert_eq!(t_stdio.tools.len(), 5);
    assert_eq!(t_stdio.resources.len(), 1);
    assert_eq!(t_stdio.prompts.len(), 1);

    let t_http = hub
        .test_server(McpTestParams {
            server_id: http_view.id.clone(),
            workspace_id: Some(ws1.id.clone()),
        })
        .await?;
    assert!(t_http.ok, "streamable http test failed: {:?}", t_http.error);
    assert_eq!(t_http.tools.len(), 2);

    let t_sse = hub
        .test_server(McpTestParams {
            server_id: sse_view.id.clone(),
            workspace_id: Some(ws1.id.clone()),
        })
        .await?;
    assert!(t_sse.ok, "legacy sse test failed: {:?}", t_sse.error);
    assert_eq!(t_sse.tools.len(), 1);

    // 2. Register a run session and verify aggregated tools/resources/prompts across ALL 3 transports!
    let inj1 = hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws1.id.clone(),
            workspace_name: ws1.name.clone(),
            workspace_root: ws1_dir.path().to_path_buf(),
            thread_id: thr1.id.clone(),
            thread_title: thr1.title.clone(),
            run_id: run1.id.clone(),
            node_id: node1.id.clone(),
            agent_id: "claude".to_owned(),
            slot_key: Some("claude::native_official".to_owned()),
            slot_label: Some("Claude Code".to_owned()),
            original_input: "Test aggregated MCP Hub".to_owned(),
            gateway_target_id: Some("mock-sampling-gw".to_owned()),
            gateway_model: Some("mock-sample-model".to_owned()),
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;

    let list_resp = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
        )
        .await
        .ok_or("no tools/list response")?;
    let tool_names: Vec<String> = list_resp
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .ok_or("missing tools array")?
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();
    assert!(tool_names.contains(&"legato_search_history".to_owned()));
    assert!(tool_names.contains(&"local_stdio__echo".to_owned()));
    assert!(tool_names.contains(&"remote_http__http_search".to_owned()));
    assert!(tool_names.contains(&"remote_http__http_stream".to_owned()));
    assert!(tool_names.contains(&"legacy_sse__sse_ping".to_owned()));

    // Call tools across ALL 3 transports (including Streamable HTTP SSE stream response!)
    let c_stdio = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"local_stdio__echo","arguments":{"text":"hello"}}}),
        )
        .await
        .ok_or("no stdio call resp")?;
    let stdio_text = c_stdio
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(
        stdio_text.contains("echo:hello") && stdio_text.contains("secret_ok=True"),
        "got {stdio_text}"
    );

    let c_http = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"remote_http__http_search","arguments":{"q":"rust"}}}),
        )
        .await
        .ok_or("no http call resp")?;
    assert_eq!(
        c_http
            .pointer("/result/content/0/text")
            .and_then(Value::as_str),
        Some("http_hit:rust|auth=true")
    );

    let c_http_sse = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"remote_http__http_stream","arguments":{},"_meta":{"progressToken":"pt_1"}}}),
        )
        .await
        .ok_or("no http stream resp")?;
    assert_eq!(
        c_http_sse
            .pointer("/result/content/0/text")
            .and_then(Value::as_str),
        Some("sse_stream_ok")
    );

    let c_sse = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"legacy_sse__sse_ping","arguments":{}}}),
        )
        .await
        .ok_or("no sse call resp")?;
    assert_eq!(
        c_sse
            .pointer("/result/content/0/text")
            .and_then(Value::as_str),
        Some("legacy_sse_pong")
    );

    // Resources, prompts, roots, and progress notification forwarding!
    let res_list = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":6,"method":"resources/list","params":{}}),
        )
        .await
        .ok_or("no resources/list")?;
    let ns_uri = res_list
        .pointer("/result/resources/0/uri")
        .and_then(Value::as_str)
        .ok_or("missing namespaced resource uri")?
        .to_owned();
    assert!(ns_uri.starts_with("legato-mcp://local_stdio/"));
    let res_read = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":7,"method":"resources/read","params":{"uri":ns_uri}}),
        )
        .await
        .ok_or("no resources/read")?;
    assert_eq!(
        res_read
            .pointer("/result/contents/0/text")
            .and_then(Value::as_str),
        Some("Hello from stdio resource")
    );

    let prompt_get = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":8,"method":"prompts/get","params":{"name":"local_stdio__review_pr","arguments":{}}}),
        )
        .await
        .ok_or("no prompts/get")?;
    assert_eq!(
        prompt_get
            .pointer("/result/messages/0/content/text")
            .and_then(Value::as_str),
        Some("Review PR prompt body")
    );

    let roots_call = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"local_stdio__check_roots","arguments":{}}}),
        )
        .await
        .ok_or("no roots call")?;
    let roots_txt = roots_call
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(
        roots_txt.contains(&ws1_dir.path().display().to_string()),
        "expected workspace root in roots/list: {roots_txt}"
    );

    // 3. Verify Workspace instance isolation: ws2 gets its own distinct stdio process PID!
    let inj_ws2 = hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws2.id.clone(),
            workspace_name: ws2.name.clone(),
            workspace_root: ws2_dir.path().to_path_buf(),
            thread_id: thr1.id.clone(),
            thread_title: thr1.title.clone(),
            run_id: run1.id.clone(),
            node_id: node1.id.clone(),
            agent_id: "codex".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "ws2 isolation".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;
    let c_ws2 = hub
        .handle_bridge_rpc(
            Some(&inj_ws2.run_token),
            &json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"local_stdio__echo","arguments":{"text":"ws2"}}}),
        )
        .await
        .ok_or("no ws2 call")?;
    let ws2_txt = c_ws2
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    let pid1 = stdio_text
        .split("pid=")
        .nth(1)
        .and_then(|s| s.split('|').next());
    let pid2 = ws2_txt
        .split("pid=")
        .nth(1)
        .and_then(|s| s.split('|').next());
    assert_ne!(
        pid1, pid2,
        "Workspace policy must isolate stdio instances per workspace!"
    );

    // 4. Per-tool Approval Policy (`Deny` & `Ask` via AttentionBus + `AllowSimilar` carryover on failover!)
    hub.set_tool_policy(McpSetToolPolicyParams {
        server_id: sse_view.id.clone(),
        tool_name: "sse_ping".to_owned(),
        enabled: Some(true),
        approval: Some(McpApprovalPolicy::Deny),
        pinned: None,
    })
    .await?;
    let denied_policy = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"legacy_sse__sse_ping","arguments":{}}}),
        )
        .await
        .ok_or("no deny resp")?;
    assert!(
        denied_policy.get("error").is_some(),
        "Deny policy must block call"
    );

    // Set `remote_http__http_search` to `Ask` -> first deny by user, then allow_similar!
    hub.set_tool_policy(McpSetToolPolicyParams {
        server_id: http_view.id.clone(),
        tool_name: "http_search".to_owned(),
        enabled: Some(true),
        approval: Some(McpApprovalPolicy::Ask),
        pinned: None,
    })
    .await?;

    let mut ev_rx = daemon.state.events_tx.subscribe();
    let att_c = Arc::clone(&daemon.state.attention);
    let deny_resolver = tokio::spawn(async move {
        while let Ok((_, evt)) = ev_rx.recv().await {
            if let PushEvent::AttentionChanged(it) = evt
                && it.kind == AttentionKind::McpToolApproval
                && it.status == AttentionStatus::Pending
            {
                let _ = att_c
                    .resolve(
                        AttentionResolveParams {
                            item_id: it.id,
                            expected_version: it.version,
                            action: AttentionDecisionAction::Deny,
                            selected_option_ids: Vec::new(),
                            answer_text: None,
                            note: None,
                            chosen_node_id: None,
                            decided_by: Some("user".to_owned()),
                            command_override: None,
                            exit_plan_action: None,
                            client_request_id: "req_mcp_deny_1".to_owned(),
                        },
                        None,
                    )
                    .await;
                break;
            }
        }
    });
    let user_denied = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"remote_http__http_search","arguments":{"q":"blocked"}}}),
        )
        .await
        .ok_or("no user deny resp")?;
    let _ = tokio::time::timeout(Duration::from_secs(5), deny_resolver).await;
    assert!(user_denied.get("error").is_some());

    // Now resolve with `AllowSimilar` -> succeeds AND caches grant for Codex failover handoff!
    let mut ev_rx2 = daemon.state.events_tx.subscribe();
    let att_c2 = Arc::clone(&daemon.state.attention);
    let allow_similar_resolver = tokio::spawn(async move {
        while let Ok((_, evt)) = ev_rx2.recv().await {
            if let PushEvent::AttentionChanged(it) = evt
                && it.kind == AttentionKind::McpToolApproval
                && it.status == AttentionStatus::Pending
            {
                let _ = att_c2
                    .resolve(
                        AttentionResolveParams {
                            item_id: it.id,
                            expected_version: it.version,
                            action: AttentionDecisionAction::AllowSimilar,
                            selected_option_ids: Vec::new(),
                            answer_text: None,
                            note: None,
                            chosen_node_id: None,
                            decided_by: Some("user".to_owned()),
                            command_override: None,
                            exit_plan_action: None,
                            client_request_id: "req_mcp_allow_sim_1".to_owned(),
                        },
                        None,
                    )
                    .await;
                break;
            }
        }
    });
    let user_allowed = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"remote_http__http_search","arguments":{"q":"approved"}}}),
        )
        .await
        .ok_or("no user allow resp")?;
    let _ = tokio::time::timeout(Duration::from_secs(5), allow_similar_resolver).await;
    assert_eq!(
        user_allowed
            .pointer("/result/content/0/text")
            .and_then(Value::as_str),
        Some("http_hit:approved|auth=true")
    );

    // Failover handoff Claude -> Codex: same capability set + carried-over AllowSimilar grant!
    let carried_grants = hub.grants_for_run(&inj1.run_token).await;
    let inj_codex_handoff = hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws1.id.clone(),
            workspace_name: ws1.name.clone(),
            workspace_root: ws1_dir.path().to_path_buf(),
            thread_id: thr1.id.clone(),
            thread_title: thr1.title.clone(),
            run_id: run1.id.clone(),
            node_id: node_codex.id.clone(),
            agent_id: "codex".to_owned(),
            slot_key: Some("codex::native_official".to_owned()),
            slot_label: Some("Codex CLI".to_owned()),
            original_input: "Test aggregated MCP Hub".to_owned(),
            gateway_target_id: Some("mock-sampling-gw".to_owned()),
            gateway_model: Some("mock-sample-model".to_owned()),
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(home.path().to_path_buf()),
            carry_over_grants: carried_grants,
        })
        .await;
    assert_eq!(
        hub.active_servers_for_run(&inj_codex_handoff.run_token)
            .await,
        hub.active_servers_for_run(&inj1.run_token).await
    );
    // Calling `remote_http__http_search` from Codex succeeds WITHOUT prompting again!
    let codex_cached = hub
        .handle_bridge_rpc(
            Some(&inj_codex_handoff.run_token),
            &json!({"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"remote_http__http_search","arguments":{"q":"handoff_ok"}}}),
        )
        .await
        .ok_or("no codex handoff resp")?;
    assert_eq!(
        codex_cached
            .pointer("/result/content/0/text")
            .and_then(Value::as_str),
        Some("http_hit:handoff_ok|auth=true")
    );

    // A revoked session rule must also stop authorizing nested calls on the
    // new slot, even though its handoff still contains the original grant.
    let grants = hub.db.list_session_grants(&thr1.id)?;
    assert_eq!(grants.len(), 1);
    assert!(!hub.db.delete_policy_rule(&grants[0].id)?);
    assert!(hub.db.revoke_session_grant(&grants[0].id)?);
    let mut events = daemon.state.events_tx.subscribe();
    let nested = json!({"id": 140, "method":"tools/call", "params":{
        "name":"mcp_call_tool", "arguments":{
            "tool_name":"remote_http__http_search", "arguments":{"q":"after_revoke"}
        }
    }});
    let call = hub.handle_bridge_rpc(Some(&inj_codex_handoff.run_token), &nested);
    let deny = async {
        loop {
            let (_, event) = events.recv().await?;
            if let PushEvent::AttentionChanged(item) = event
                && item.kind == AttentionKind::McpToolApproval
                && item.status == AttentionStatus::Pending
            {
                let evidence: Value = serde_json::from_str(&item.evidence_json)?;
                assert_eq!(evidence["raw_tool"], "http_search");
                assert_eq!(evidence["arguments"]["q"], "after_revoke");
                daemon
                    .state
                    .attention
                    .resolve(
                        AttentionResolveParams {
                            item_id: item.id,
                            expected_version: item.version,
                            action: AttentionDecisionAction::Deny,
                            selected_option_ids: Vec::new(),
                            answer_text: None,
                            note: None,
                            chosen_node_id: None,
                            decided_by: Some("user".to_owned()),
                            command_override: None,
                            exit_plan_action: None,
                            client_request_id: "req_mcp_deny_revoked".to_owned(),
                        },
                        None,
                    )
                    .await?;
                return Ok::<_, Box<dyn std::error::Error>>(());
            }
        }
    };
    let (response, resolution) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(call, deny) }).await?;
    resolution?;
    assert!(
        response
            .ok_or("missing nested denial")?
            .get("error")
            .is_some()
    );

    // 5. Reverse `elicitation/create` -> surfaces `AttentionKind::McpElicitation` in Inbox!
    let mut ev_rx3 = daemon.state.events_tx.subscribe();
    let att_c3 = Arc::clone(&daemon.state.attention);
    let elicit_resolver = tokio::spawn(async move {
        while let Ok((_, evt)) = ev_rx3.recv().await {
            if let PushEvent::AttentionChanged(it) = evt
                && it.kind == AttentionKind::McpElicitation
                && it.status == AttentionStatus::Pending
            {
                let _ = att_c3
                    .resolve(
                        AttentionResolveParams {
                            item_id: it.id,
                            expected_version: it.version,
                            action: AttentionDecisionAction::Answer,
                            selected_option_ids: vec!["staging".to_owned()],
                            answer_text: None,
                            note: None,
                            chosen_node_id: None,
                            decided_by: Some("user".to_owned()),
                            command_override: None,
                            exit_plan_action: None,
                            client_request_id: "req_elicit_1".to_owned(),
                        },
                        None,
                    )
                    .await;
                break;
            }
        }
    });
    let elicit_res = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"local_stdio__ask_user","arguments":{}}}),
        )
        .await
        .ok_or("no elicit resp")?;
    let _ = tokio::time::timeout(Duration::from_secs(5), elicit_resolver).await;
    let elicit_txt = elicit_res
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(
        elicit_txt.contains("accept") && elicit_txt.contains("staging"),
        "got {elicit_txt}"
    );

    // 6. Reverse `sampling/createMessage` -> `AttentionKind::McpSampling` -> Legato Gateway!
    let mut ev_rx4 = daemon.state.events_tx.subscribe();
    let att_c4 = Arc::clone(&daemon.state.attention);
    let sampling_resolver = tokio::spawn(async move {
        while let Ok((_, evt)) = ev_rx4.recv().await {
            if let PushEvent::AttentionChanged(it) = evt
                && it.kind == AttentionKind::McpSampling
                && it.status == AttentionStatus::Pending
            {
                let _ = att_c4
                    .resolve(
                        AttentionResolveParams {
                            item_id: it.id,
                            expected_version: it.version,
                            action: AttentionDecisionAction::Allow,
                            selected_option_ids: Vec::new(),
                            answer_text: None,
                            note: None,
                            chosen_node_id: None,
                            decided_by: Some("user".to_owned()),
                            command_override: None,
                            exit_plan_action: None,
                            client_request_id: "req_sampling_1".to_owned(),
                        },
                        None,
                    )
                    .await;
                break;
            }
        }
    });
    let sampling_res = hub
        .handle_bridge_rpc(
            Some(&inj1.run_token),
            &json!({"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"local_stdio__run_sampling","arguments":{"prompt":"summarize"}}}),
        )
        .await
        .ok_or("no sampling resp")?;
    let _ = tokio::time::timeout(Duration::from_secs(5), sampling_resolver).await;
    assert_eq!(
        sampling_res
            .pointer("/result/content/0/text")
            .and_then(Value::as_str),
        Some("sampled:GATEWAY_SAMPLED_ANSWER_OK")
    );

    // 7. Verify SQLite `mcp_audit_logs` captured allowed, denied_by_policy, denied_by_user, and cached calls!
    let audit = hub.audit_list(McpAuditListParams::default()).await?;
    assert!(
        audit.entries.len() >= 8,
        "expected audit trail, got {}",
        audit.entries.len()
    );
    assert!(
        audit
            .entries
            .iter()
            .any(|e| e.approval_outcome == "denied_by_policy")
    );
    assert!(
        audit
            .entries
            .iter()
            .any(|e| e.approval_outcome == "denied_by_user")
    );
    assert!(
        audit
            .entries
            .iter()
            .any(|e| e.approval_outcome == "approved_similar")
    );
    assert!(
        audit
            .entries
            .iter()
            .any(|e| e.approval_outcome == "approved_similar_cached")
    );

    // 8. Uninstall workflow reference warning + complete clean teardown (process + config + vault)!
    daemon.state.store.save_workflow(
        None,
        Some(&ws1.id),
        "Nightly Sync",
        "Uses local_stdio MCP tools",
        "name: Nightly Sync\nnodes:\n  - id: run\n    kind: agent\n    prompt: Call local_stdio__echo\n",
        None,
        false,
    )?;

    let pre_del = hub
        .delete_server(McpDeleteParams {
            server_id: stdio_srv.id.clone(),
            force: false,
        })
        .await?;
    assert!(
        !pre_del.deleted,
        "must warn before deleting workflow-referenced MCP server"
    );
    assert_eq!(pre_del.warnings.len(), 1);
    assert_eq!(pre_del.warnings[0].workflow_name, "Nightly Sync");

    let forced_del = hub
        .delete_server(McpDeleteParams {
            server_id: stdio_srv.id.clone(),
            force: true,
        })
        .await?;
    assert!(forced_del.deleted);
    assert_eq!(
        forced_del.stopped_instances, 2,
        "both ws1 and ws2 stdio instances stopped"
    );
    assert!(forced_del.cleared_secrets >= 1, "vault secrets purged");
    assert!(
        !daemon
            .state
            .gateway
            .vault
            .has_secret(&env_secret_key(&stdio_srv.id, "API_SECRET_TOKEN"))
    );
    assert!(
        !hub.list(McpListParams::default())
            .await
            .servers
            .iter()
            .any(|s| s.id == stdio_srv.id)
    );

    // Uninstall HTTP server too -> verifies Streamable HTTP DELETE teardown & secret purge!
    let del_http = hub
        .delete_server(McpDeleteParams {
            server_id: http_view.id.clone(),
            force: true,
        })
        .await?;
    assert!(del_http.deleted);
    assert!(http_srv.session_deletes.load(Ordering::Relaxed) >= 1);
    assert!(
        !daemon
            .state
            .gateway
            .vault
            .has_secret(&header_secret_key(&http_view.id, "X-API-KEY"))
    );

    mock_llm_task.abort();
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn mcp_hub_oauth_discovery_dcr_pkce_callback_authenticated_call_and_revocation_on_uninstall()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let daemon = boot_test_daemon(home.path()).await?;
    let oauth_srv =
        start_mock_streamable_http_and_oauth(Some("oauth_access_tok_999".to_owned())).await?;
    let hub = Arc::clone(&daemon.state.mcp_hub);

    let srv = hub
        .upsert(McpUpsertParams {
            id: None,
            name: "OAuth Protected MCP".to_owned(),
            description: Some("Requires OAuth 2.1".to_owned()),
            transport: McpTransportKind::StreamableHttp,
            command: None,
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            secret_env: BTreeMap::new(),
            url: Some(format!("{}/mcp", oauth_srv.base_url)),
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            oauth: Some(McpOAuthConfig {
                enabled: true,
                scopes: vec!["mcp:tools".to_owned()],
                ..Default::default()
            }),
            oauth_client_secret: None,
            instance_policy: Some(McpInstancePolicy::Global),
            direct_mode: Some(false),
            scope: Some(McpCapabilityScope::Global),
            workspace_ids: None,
            harnesses: None,
            enabled: Some(true),
            timeout_ms: Some(10_000),
            source_kind: None,
            source_harness: None,
            source_path: None,
            stdio_confirmed: Some(true),
            pinned_version: None,
            default_tool_approval: None,
            sampling_policy: None,
        })
        .await?;

    // Before OAuth -> HTTP 401 unauthorized!
    let pre_test = hub
        .test_server(McpTestParams {
            server_id: srv.id.clone(),
            workspace_id: None,
        })
        .await?;
    assert!(!pre_test.ok);

    // Start in-app OAuth 2.1 flow (RFC 9728 + RFC 8414 + RFC 7591 DCR + PKCE loopback callback).
    let mut ev_rx = daemon.state.events_tx.subscribe();
    let sess = hub
        .start_oauth(McpOAuthStartParams {
            server_id: srv.id.clone(),
            open_browser: Some(false),
        })
        .await?;
    assert_eq!(sess.status, McpOAuthStatus::Authorizing);
    let auth_url = sess
        .authorize_url
        .as_deref()
        .ok_or("missing authorize_url")?;
    let callback_url = sess.callback_url.as_deref().ok_or("missing callback_url")?;
    assert!(auth_url.contains("client_id=dcr_client_123"));
    assert!(auth_url.contains("code_challenge_method=S256"));

    // Extract `state` from authorize_url and simulate browser redirect to Legato's loopback callback.
    let state = auth_url
        .split("state=")
        .nth(1)
        .and_then(|s| s.split('&').next())
        .ok_or("missing state param")?;
    let http = build_http_client()?;
    let cb_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{callback_url}?code=auth_code_xyz&state={state}"))
        .body(Full::new(Bytes::new()))?;
    let cb_resp = http.request(cb_req).await?;
    assert_eq!(cb_resp.status(), StatusCode::OK);

    // Wait for `PushEvent::McpOAuthUpdated(Authorized)`.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut authorized = false;
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_, PushEvent::McpOAuthUpdated(v)))) =
            tokio::time::timeout(Duration::from_millis(500), ev_rx.recv()).await
            && v.server_id == srv.id
            && v.status == McpOAuthStatus::Authorized
        {
            authorized = true;
            break;
        }
    }
    assert!(authorized, "expected McpOAuthUpdated(Authorized)");
    assert!(
        daemon
            .state
            .gateway
            .vault
            .has_secret(&oauth_tokens_secret_key(&srv.id))
    );

    // Now test_server succeeds using the encrypted OAuth access token!
    let post_test = hub
        .test_server(McpTestParams {
            server_id: srv.id.clone(),
            workspace_id: None,
        })
        .await?;
    assert!(
        post_test.ok,
        "authenticated MCP test failed: {:?}",
        post_test.error
    );

    // Uninstall revokes OAuth token at RFC 7009 endpoint AND purges vault!
    let del = hub
        .delete_server(McpDeleteParams {
            server_id: srv.id.clone(),
            force: true,
        })
        .await?;
    assert!(del.deleted);
    assert!(del.revoked_oauth);
    assert!(
        !oauth_srv.revoked_tokens.lock().await.is_empty(),
        "expected RFC 7009 revocation HTTP POST"
    );
    assert!(
        !daemon
            .state
            .gateway
            .vault
            .has_secret(&oauth_tokens_secret_key(&srv.id))
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn mcp_hub_native_scanner_dedup_strict_mode_and_all_seven_harness_scoped_injections()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let fake_user_home = tempdir()?;
    let ws_dir = tempdir()?;
    let daemon = boot_test_daemon(home.path()).await?;
    let hub = Arc::clone(&daemon.state.mcp_hub);

    // Populate isolated fake user home configs across Harnesses + project `.mcp.json`.
    std::fs::write(
        fake_user_home.path().join(".claude.json"),
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "github": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-github@1.2.3"]
                },
                "diverged_srv": {
                    "command": "npx",
                    "args": ["-y", "native-v1"]
                }
            }
        }))?,
    )?;
    std::fs::create_dir_all(fake_user_home.path().join(".codex"))?;
    std::fs::write(
        fake_user_home.path().join(".codex").join("config.toml"),
        "[mcp_servers.codex_native]\ncommand = \"uvx\"\nargs = [\"mcp-server-git==0.6.2\"]\n",
    )?;
    std::fs::create_dir_all(fake_user_home.path().join(".pi").join("agent"))?;
    std::fs::write(
        fake_user_home
            .path()
            .join(".pi")
            .join("agent")
            .join("mcp.json"),
        serde_json::to_string_pretty(&json!({
            "mcpServers": { "pi_native": { "command": "echo", "args": ["hi"] } }
        }))?,
    )?;
    std::fs::write(
        ws_dir.path().join(".mcp.json"),
        serde_json::to_string_pretty(&json!({
            "mcpServers": { "project_docs": { "url": "https://docs.example.com/mcp" } }
        }))?,
    )?;

    // Register matching `github` (synced), differing `diverged_srv` (diverged), and a direct server.
    let gh = hub
        .upsert(McpUpsertParams {
            id: None,
            name: "github".to_owned(),
            description: None,
            transport: McpTransportKind::Stdio,
            command: Some("npx".to_owned()),
            args: vec![
                "-y".to_owned(),
                "@modelcontextprotocol/server-github@1.2.3".to_owned(),
            ],
            cwd: None,
            env: BTreeMap::new(),
            secret_env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            oauth: None,
            oauth_client_secret: None,
            instance_policy: None,
            direct_mode: Some(false),
            scope: Some(McpCapabilityScope::Global),
            workspace_ids: None,
            harnesses: None,
            enabled: Some(true),
            timeout_ms: None,
            source_kind: None,
            source_harness: None,
            source_path: None,
            stdio_confirmed: Some(true),
            pinned_version: None,
            default_tool_approval: None,
            sampling_policy: None,
        })
        .await?;
    assert_eq!(
        gh.pinned_version.as_deref(),
        Some("@modelcontextprotocol/server-github@1.2.3")
    );

    let _div = hub
        .upsert(McpUpsertParams {
            id: None,
            name: "diverged_srv".to_owned(),
            description: None,
            transport: McpTransportKind::Stdio,
            command: Some("npx".to_owned()),
            args: vec!["-y".to_owned(), "legato-v2".to_owned()],
            cwd: None,
            env: BTreeMap::new(),
            secret_env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            oauth: None,
            oauth_client_secret: None,
            instance_policy: None,
            direct_mode: Some(false),
            scope: Some(McpCapabilityScope::Global),
            workspace_ids: None,
            harnesses: None,
            enabled: Some(true),
            timeout_ms: None,
            source_kind: None,
            source_harness: None,
            source_path: None,
            stdio_confirmed: Some(true),
            pinned_version: None,
            default_tool_approval: None,
            sampling_policy: None,
        })
        .await?;

    let _direct = hub
        .upsert(McpUpsertParams {
            id: None,
            name: "direct_exception".to_owned(),
            description: None,
            transport: McpTransportKind::StreamableHttp,
            command: None,
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            secret_env: BTreeMap::new(),
            url: Some("https://direct.example.com/mcp".to_owned()),
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            oauth: None,
            oauth_client_secret: None,
            instance_policy: None,
            direct_mode: Some(true),
            scope: Some(McpCapabilityScope::Global),
            workspace_ids: None,
            harnesses: None,
            enabled: Some(true),
            timeout_ms: None,
            source_kind: None,
            source_harness: None,
            source_path: None,
            stdio_confirmed: Some(true),
            pinned_version: None,
            default_tool_approval: None,
            sampling_policy: None,
        })
        .await?;

    // Scan native configs -> check all 3 sync states (`BothSynced`, `BothDiverged`, `NativeOnly`)!
    let scanned = hub
        .scan_native(
            McpScanNativeParams {
                workspace_root: Some(ws_dir.path().display().to_string()),
            },
            Some(fake_user_home.path()),
        )
        .await;
    assert!(
        scanned
            .entries
            .iter()
            .any(|e| e.name == "github" && e.sync_state == CapabilitySyncState::BothSynced)
    );
    assert!(
        scanned
            .entries
            .iter()
            .any(|e| e.name == "diverged_srv" && e.sync_state == CapabilitySyncState::BothDiverged)
    );
    assert!(
        scanned
            .entries
            .iter()
            .any(|e| e.name == "codex_native" && e.sync_state == CapabilitySyncState::NativeOnly)
    );
    assert!(
        scanned
            .entries
            .iter()
            .any(|e| e.name == "project_docs" && e.is_project_level)
    );

    // Non-strict Claude: `github` deduplicated because native `.claude.json` has identical hash!
    let inj_claude = hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: "ws_1".to_owned(),
            workspace_name: "WS".to_owned(),
            workspace_root: ws_dir.path().to_path_buf(),
            thread_id: "thr_1".to_owned(),
            thread_title: "T".to_owned(),
            run_id: "run_1".to_owned(),
            node_id: "node_1".to_owned(),
            agent_id: "claude".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "test".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(fake_user_home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;
    assert!(!inj_claude.strict_mode);
    assert!(
        inj_claude
            .deduped_native_names
            .contains(&"github".to_owned())
    );
    assert_eq!(inj_claude.direct_servers.len(), 1);

    // Enable strict mode on Claude -> NO dedup + `--strict-mcp-config` emitted!
    hub.set_strict_mode(McpSetStrictModeParams {
        harness_id: "claude".to_owned(),
        strict: true,
    })
    .await?;
    let inj_claude_strict = hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: "ws_1".to_owned(),
            workspace_name: "WS".to_owned(),
            workspace_root: ws_dir.path().to_path_buf(),
            thread_id: "thr_1".to_owned(),
            thread_title: "T".to_owned(),
            run_id: "run_2".to_owned(),
            node_id: "node_2".to_owned(),
            agent_id: "claude".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "test".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(fake_user_home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;
    assert!(inj_claude_strict.strict_mode);
    assert!(inj_claude_strict.deduped_native_names.is_empty());

    // Verify `prepare_bridge_env` produces scoped zero-mutation injections for ALL 7 Harnesses!
    for (agent, dialect) in [
        ("claude", CliDialect::ClaudeCode),
        ("codex", CliDialect::Codex),
        ("agy", CliDialect::GenericAcp),
        ("kimi", CliDialect::GenericAcp),
        ("opencode", CliDialect::GenericAcp),
        ("dsh", CliDialect::GenericAcp),
        ("pi", CliDialect::GenericAcp),
    ] {
        let inj = hub
            .prepare_run_injection(RunMcpRegistration {
                workspace_id: "ws_1".to_owned(),
                workspace_name: "WS".to_owned(),
                workspace_root: ws_dir.path().to_path_buf(),
                thread_id: "thr_1".to_owned(),
                thread_title: "T".to_owned(),
                run_id: format!("run_{agent}"),
                node_id: format!("node_{agent}"),
                agent_id: agent.to_owned(),
                slot_key: None,
                slot_label: None,
                original_input: "test".to_owned(),
                gateway_target_id: None,
                gateway_model: None,
                socket_path: daemon.socket_path.clone(),
                hub_binary_override: None,
                user_home_override: Some(fake_user_home.path().to_path_buf()),
                carry_over_grants: None,
            })
            .await;
        let req = AdapterRunRequest {
            agent_id: agent.to_owned(),
            model: None,
            reasoning_effort: None,
            prompt: "hi".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: ws_dir.path().to_path_buf(),
            role_label: "Test".to_owned(),
            binding_override: None,
            attention_ctx: None,
            mcp_injection: Some(inj),
            native_permission: None,
            disable_claude_auto_memory: false,
        };
        let prepared = prepare_bridge_env(
            dialect,
            None,
            &req,
            PermissionMode::Ask,
            Some(fake_user_home.path()),
        );
        match agent {
            "claude" => {
                assert!(prepared.mcp_cli_args.iter().any(|a| a == "--mcp-config"));
                assert!(
                    prepared
                        .mcp_cli_args
                        .iter()
                        .any(|a| a == "--strict-mcp-config")
                );
            }
            "codex" => {
                assert!(
                    prepared
                        .prefix_args
                        .iter()
                        .any(|a| a.contains("mcp_servers.legato_hub.command="))
                );
            }
            "opencode" => {
                assert!(!prepared.acp_mcp_servers.is_empty());
                assert!(
                    prepared
                        .env
                        .iter()
                        .any(|(k, v)| k == "OPENCODE_CONFIG_CONTENT" && v.contains("legato_hub"))
                );
            }
            "kimi" => {
                assert!(!prepared.acp_mcp_servers.is_empty());
                let kimi_home = prepared
                    .env
                    .iter()
                    .find(|(k, _)| k == "KIMI_CODE_HOME")
                    .map(|(_, v)| PathBuf::from(v))
                    .ok_or("missing KIMI_CODE_HOME")?;
                let mcp_txt = std::fs::read_to_string(kimi_home.join("mcp.json"))?;
                assert!(mcp_txt.contains("legato_hub"));
            }
            "agy" | "dsh" => {
                assert!(
                    prepared
                        .acp_mcp_servers
                        .iter()
                        .any(|s| s.get("name").and_then(Value::as_str) == Some("legato_hub"))
                );
            }
            "pi" => {
                let pi_dir = prepared
                    .env
                    .iter()
                    .find(|(k, _)| k == "PI_CODING_AGENT_DIR")
                    .map(|(_, v)| PathBuf::from(v))
                    .ok_or("missing PI_CODING_AGENT_DIR")?;
                let mcp_txt = std::fs::read_to_string(pi_dir.join("mcp.json"))?;
                assert!(mcp_txt.contains("legato_hub") && mcp_txt.contains("pi_native"));
            }
            _ => {}
        }
    }

    // Verify fake user home configs were NOT mutated!
    let pi_orig = std::fs::read_to_string(
        fake_user_home
            .path()
            .join(".pi")
            .join("agent")
            .join("mcp.json"),
    )?;
    assert!(!pi_orig.contains("legato_hub"));

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn legatod_mcp_stdio_relay_binary_serves_aggregated_tools_and_progress_over_uds()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let ws_dir = tempdir()?;
    let daemon = boot_test_daemon(home.path()).await?;
    let ws = daemon.state.store.create_workspace(
        "RelayWS",
        &ws_dir.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thr = daemon.state.store.create_thread(
        &ws.id,
        None,
        "Relay Thread",
        WorkspaceMode::Engineering,
    )?;

    let stdio_script = write_mock_stdio_mcp_server(home.path())?;
    let hub = Arc::clone(&daemon.state.mcp_hub);
    hub.upsert(McpUpsertParams {
        id: None,
        name: "relay_upstream".to_owned(),
        description: None,
        transport: McpTransportKind::Stdio,
        command: Some("python3".to_owned()),
        args: vec![stdio_script.display().to_string()],
        cwd: None,
        env: BTreeMap::new(),
        secret_env: BTreeMap::from([("API_SECRET_TOKEN".to_owned(), "top-secret-42".to_owned())]),
        url: None,
        headers: BTreeMap::new(),
        secret_headers: BTreeMap::new(),
        oauth: None,
        oauth_client_secret: None,
        instance_policy: Some(McpInstancePolicy::PerRun),
        direct_mode: Some(false),
        scope: Some(McpCapabilityScope::Global),
        workspace_ids: None,
        harnesses: None,
        enabled: Some(true),
        timeout_ms: Some(10_000),
        source_kind: None,
        source_harness: None,
        source_path: None,
        stdio_confirmed: Some(true),
        pinned_version: None,
        default_tool_approval: Some(McpApprovalPolicy::Auto),
        sampling_policy: None,
    })
    .await?;

    let legatod_bin = std::env::current_exe()?
        .ancestors()
        .skip(1)
        .take(6)
        .map(|p| p.join("legatod"))
        .find(|p| p.is_file())
        .or_else(|| {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/legatod");
            p.is_file().then_some(p)
        })
        .ok_or("target/debug/legatod binary not built; run `cargo build -p legato-daemon --bin legatod`")?;
    let inj = hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws.id,
            workspace_name: ws.name,
            workspace_root: ws_dir.path().to_path_buf(),
            thread_id: thr.id,
            thread_title: thr.title,
            run_id: "run_relay_1".to_owned(),
            node_id: "node_relay_1".to_owned(),
            agent_id: "claude".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "relay e2e".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: Some(legatod_bin),
            user_home_override: Some(home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;

    let mut child = tokio::process::Command::new(&inj.hub_command)
        .args(&inj.hub_args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;

    let mut stdin = child.stdin.take().ok_or("relay stdin")?;
    let stdout = child.stdout.take().ok_or("relay stdout")?;
    let mut lines = BufReader::new(stdout).lines();

    // 1. initialize
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"1.0\"}}}\n",
        )
        .await?;
    stdin.flush().await?;
    let init_line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await??
        .ok_or("relay closed on init")?;
    let init_val: Value = serde_json::from_str(&init_line)?;
    assert_eq!(
        init_val
            .pointer("/result/serverInfo/name")
            .and_then(Value::as_str),
        Some("legato_hub")
    );

    // 2. Call `relay_upstream__with_progress` -> receives pushed `notifications/progress` + result!
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"relay_upstream__with_progress\",\"arguments\":{},\"_meta\":{\"progressToken\":\"tok_99\"}}}\n",
        )
        .await?;
    stdin.flush().await?;

    let mut saw_progress = false;
    let mut saw_result = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < deadline && !(saw_progress && saw_result) {
        if let Ok(Ok(Some(line))) =
            tokio::time::timeout(Duration::from_secs(2), lines.next_line()).await
            && let Ok(val) = serde_json::from_str::<Value>(&line)
        {
            if val.get("method").and_then(Value::as_str) == Some("notifications/progress") {
                saw_progress = true;
            } else if val.get("id").and_then(Value::as_i64) == Some(2) {
                assert_eq!(
                    val.pointer("/result/content/0/text")
                        .and_then(Value::as_str),
                    Some("progress_done")
                );
                saw_result = true;
            }
        }
    }
    assert!(saw_result, "relay did not return tools/call response");
    assert!(saw_progress, "relay did not forward notifications/progress");

    drop(stdin);
    let _ = child.kill().await;

    // Release run session -> PerRun instance must be reaped immediately!
    hub.release_run_session(&inj.run_token).await;
    let list_after = hub.list(McpListParams::default()).await;
    let relay_view = list_after
        .servers
        .iter()
        .find(|s| s.slug == "relay_upstream")
        .ok_or("missing relay_upstream")?;
    assert_eq!(
        relay_view.running_instances, 0,
        "PerRun instance must be reaped"
    );

    daemon.shutdown().await;
    Ok(())
}

/// Helper for live 7-CLI MCP probe: hash config files in a directory or single file recursively
/// (skipping sockets/FIFOs/sessions/caches so it never blocks on IPC pipes!).
fn sha256_path_snapshot(root: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    if !root.exists() {
        hasher.update(b"<MISSING>");
        return Ok(format!("{:x}", hasher.finalize()));
    }
    let root_meta = std::fs::symlink_metadata(root)?;
    if root_meta.file_type().is_file() {
        hasher.update(b"F:");
        hasher.update(std::fs::read(root)?);
        return Ok(format!("{:x}", hasher.finalize()));
    }
    let mut paths = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > 4 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if matches!(
                name.as_str(),
                "sessions"
                    | "archived_sessions"
                    | "cache"
                    | "log"
                    | "logs"
                    | "debug"
                    | "telemetry"
                    | "projects"
                    | "generated_images"
                    | "attachments"
                    | "language-servers"
                    | "browser"
                    | "computer-use"
                    | "ipc"
                    | "app-server-daemon"
                    | "app-server-control"
                    | "node_modules"
                    | "tmp"
                    | ".tmp"
            ) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_dir() {
                stack.push((p, depth + 1));
            } else if meta.file_type().is_file() {
                if name.ends_with(".sqlite")
                    || name.ends_with(".sqlite-wal")
                    || name.ends_with(".sqlite-shm")
                    || name.ends_with(".db")
                    || name.ends_with(".db-wal")
                    || name.ends_with(".db-shm")
                    || name.ends_with(".lock")
                    || name.ends_with(".log")
                    || name.ends_with(".jsonl")
                    || meta.len() > 4 * 1024 * 1024
                {
                    continue;
                }
                paths.push(p);
            }
        }
    }
    paths.sort();
    for p in paths {
        let rel = p.strip_prefix(root).unwrap_or(&p);
        hasher.update(rel.to_string_lossy().as_bytes());
        hasher.update(b"=");
        if let Ok(bytes) = std::fs::read(&p) {
            hasher.update(&bytes);
        }
        hasher.update(b"\n");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn find_real_cli_bin(agent_id: &str) -> Option<PathBuf> {
    let candidates: &[&str] = match agent_id {
        "claude" => &["/opt/homebrew/bin/claude", "/usr/local/bin/claude"],
        "codex" => &["/Users/macbook/.local/bin/codex", "/opt/homebrew/bin/codex"],
        "agy" => &["/Users/macbook/.local/bin/agy", "/opt/homebrew/bin/agy"],
        "kimi" => &[
            "/Users/macbook/.kimi-code/bin/kimi",
            "/Users/macbook/.local/bin/kimi",
        ],
        "opencode" => &[
            "/opt/homebrew/bin/opencode",
            "/Users/macbook/.opencode/bin/opencode",
        ],
        "dsh" => &["/Users/macbook/.local/bin/dsh", "/opt/homebrew/bin/dsh"],
        "pi" => &["/opt/homebrew/bin/pi", "/usr/local/bin/pi"],
        _ => &[],
    };
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Live end-to-end verification of Legato MCP Hub injection across ALL 7 real installed CLIs
/// (`claude`, `codex`, `agy`, `kimi`, `opencode`, `dsh`, `pi`) with zero global config mutation!
///
/// Run with:
/// `cargo build -p legato-daemon --bin legatod && cargo test -p legato-daemon live_all_seven_clis_mcp_hub_injection_probe -- --ignored --nocapture`
#[tokio::test]
#[ignore = "requires all 7 local CLIs installed; verifies live MCP Hub injection + zero global config mutation"]
async fn live_all_seven_clis_mcp_hub_injection_probe() -> Result<(), Box<dyn std::error::Error>> {
    use legato_gateway::{ProviderRecord, WireProtocol};
    use legato_protocol::AgentBinding;
    use legato_protocol::{IsolationMode, PermissionMode};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::AsyncReadExt;
    use tokio::sync::{mpsc, watch};

    let real_home = PathBuf::from(std::env::var("HOME")?);
    let guarded_paths: Vec<(&str, PathBuf)> = vec![
        ("claude_dir", real_home.join(".claude")),
        ("claude_json", real_home.join(".claude.json")),
        ("codex", real_home.join(".codex")),
        ("kimi_code", real_home.join(".kimi-code")),
        ("opencode", real_home.join(".config").join("opencode")),
        ("pi", real_home.join(".pi")),
        ("dsh", real_home.join(".dsh")),
        (
            "gemini_cli",
            real_home.join(".gemini").join("antigravity-cli"),
        ),
        ("gemini_cfg", real_home.join(".gemini").join("config")),
        ("magpie", real_home.join(".magpie")),
    ];
    let mut before_hashes = BTreeMap::new();
    for (name, p) in &guarded_paths {
        let h = sha256_path_snapshot(p)?;
        eprintln!("[MCP ISO BEFORE] {name:12} {} => {h}", p.display());
        before_hashes.insert(*name, h);
    }

    let legatod_bin = std::env::current_exe()?
        .ancestors()
        .skip(1)
        .take(6)
        .map(|p| p.join("legatod"))
        .find(|p| p.is_file())
        .or_else(|| {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/legatod");
            p.is_file().then_some(p)
        })
        .ok_or("target/debug/legatod binary not built")?;

    let home = tempdir()?;
    let ws_dir = tempdir()?;
    let daemon = boot_test_daemon(home.path()).await?;
    let ws = daemon.state.store.create_workspace(
        "LiveMcpWS",
        &ws_dir.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thr = daemon.state.store.create_thread(
        &ws.id,
        None,
        "Live MCP Probe",
        WorkspaceMode::Engineering,
    )?;
    let run = daemon.state.store.create_run(
        &thr.id,
        legato_protocol::RunShape::Single,
        IsolationMode::DirectSnapshot,
        "Live MCP Hub injection test",
        None,
        None,
    )?;

    // Register a mock stdio upstream server (`live_probe`) with tool `echo` -> exposed as `live_probe__echo`!
    let stdio_script = write_mock_stdio_mcp_server(home.path())?;
    let hub = Arc::clone(&daemon.state.mcp_hub);
    let srv = hub
        .upsert(McpUpsertParams {
            id: None,
            name: "live_probe".to_owned(),
            description: Some("Live probe MCP server".to_owned()),
            transport: McpTransportKind::Stdio,
            command: Some("python3".to_owned()),
            args: vec![stdio_script.display().to_string()],
            cwd: None,
            env: BTreeMap::new(),
            secret_env: BTreeMap::from([(
                "API_SECRET_TOKEN".to_owned(),
                "top-secret-42".to_owned(),
            )]),
            url: None,
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            oauth: None,
            oauth_client_secret: None,
            instance_policy: Some(McpInstancePolicy::Global),
            direct_mode: Some(false),
            scope: Some(McpCapabilityScope::Global),
            workspace_ids: None,
            harnesses: None,
            enabled: Some(true),
            timeout_ms: Some(15_000),
            source_kind: None,
            source_harness: None,
            source_path: None,
            stdio_confirmed: Some(true),
            pinned_version: None,
            default_tool_approval: Some(McpApprovalPolicy::Auto),
            sampling_policy: None,
        })
        .await?;
    let check = hub
        .test_server(McpTestParams {
            server_id: srv.id.clone(),
            workspace_id: Some(ws.id.clone()),
        })
        .await?;
    assert!(check.ok, "live_probe server test failed: {:?}", check.error);

    // Local mock LLM upstream server that discovers & calls `live_probe__echo` across all 4 wire protocols!
    struct LiveMcpLlmState {
        agent: Mutex<String>,
        called: AtomicBool,
        seen_tools: Mutex<Vec<String>>,
        matched_mcp_tool: Mutex<Option<String>>,
    }
    let llm_state = Arc::new(LiveMcpLlmState {
        agent: Mutex::new(String::new()),
        called: AtomicBool::new(false),
        seen_tools: Mutex::new(Vec::new()),
        matched_mcp_tool: Mutex::new(None),
    });

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let llm_port = listener.local_addr()?.port();
    let st_srv = Arc::clone(&llm_state);
    let llm_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let st = Arc::clone(&st_srv);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                let mut header_end = None;
                let mut content_len = 0usize;
                let mut is_chunked = false;
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                while tokio::time::Instant::now() < deadline {
                    let Ok(Ok(n)) =
                        tokio::time::timeout(Duration::from_secs(2), sock.read(&mut buf)).await
                    else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none()
                        && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let hdr = String::from_utf8_lossy(&raw[..pos]);
                        if hdr
                            .to_ascii_lowercase()
                            .contains("transfer-encoding: chunked")
                        {
                            is_chunked = true;
                        }
                        for line in hdr.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(he) = header_end {
                        if is_chunked {
                            if raw[he..].windows(5).any(|w| w == b"0\r\n\r\n") {
                                break;
                            }
                        } else if raw.len() >= he + content_len {
                            break;
                        }
                    }
                }
                let Some(he) = header_end else {
                    return;
                };
                let req_head = String::from_utf8_lossy(&raw[..he]).to_string();
                let first_line = req_head.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                let body_bytes = if is_chunked {
                    let mut rem = &raw[he..];
                    let mut decoded = Vec::new();
                    while let Some(crlf) = rem.windows(2).position(|w| w == b"\r\n") {
                        let size_hex = String::from_utf8_lossy(&rem[..crlf]);
                        let chunk_len = usize::from_str_radix(
                            size_hex.trim().split(';').next().unwrap_or("0"),
                            16,
                        )
                        .unwrap_or(0);
                        rem = &rem[crlf + 2..];
                        if chunk_len == 0 || rem.len() < chunk_len {
                            break;
                        }
                        decoded.extend_from_slice(&rem[..chunk_len]);
                        rem = &rem[(chunk_len + 2).min(rem.len())..];
                    }
                    decoded
                } else {
                    raw[he..].to_vec()
                };
                let body_str = String::from_utf8_lossy(&body_bytes).to_string();
                let req_json: Value = serde_json::from_str(&body_str).unwrap_or(Value::Null);
                let agent = st.agent.lock().unwrap_or_else(|e| e.into_inner()).clone();

                // Extract declared tool names for whichever protocol hit us (including nested namespaces & Gemini snake_case).
                let mut declared = Vec::new();
                if let Some(tools) = req_json.get("tools").and_then(Value::as_array) {
                    for t in tools {
                        if let Some(n) = t.get("name").and_then(Value::as_str) {
                            declared.push(n.to_owned());
                        }
                        if let Some(sub) = t.get("tools").and_then(Value::as_array) {
                            let ns = t.get("name").and_then(Value::as_str).unwrap_or("");
                            for st_tool in sub {
                                if let Some(sn) = st_tool.get("name").and_then(Value::as_str) {
                                    if ns.is_empty() {
                                        declared.push(sn.to_owned());
                                    } else {
                                        declared.push(format!("{ns}:{sn}"));
                                    }
                                }
                            }
                        }
                        if let Some(n) = t.pointer("/function/name").and_then(Value::as_str) {
                            declared.push(n.to_owned());
                        }
                        for key in ["functionDeclarations", "function_declarations"] {
                            if let Some(decls) = t.get(key).and_then(Value::as_array) {
                                for d in decls {
                                    if let Some(n) = d.get("name").and_then(Value::as_str) {
                                        declared.push(n.to_owned());
                                    }
                                }
                            }
                        }
                    }
                }
                // Claude Code exposes deferred MCP tools in `<available-deferred-tools>` until selected via ToolSearch.
                let claude_deferred_echo = agent == "claude"
                    && body_str.contains("mcp__legato_hub__live_probe__echo")
                    && !declared
                        .iter()
                        .any(|n| n.contains("live_probe") && n.ends_with("echo"));
                if claude_deferred_echo {
                    declared.push("mcp__legato_hub__live_probe__echo".to_owned());
                }

                // Antigravity (`agy`) exposes lazy MCP tools via `call_mcp_tool` and lists the
                // server/tool index (`# legato_hub...` + `live_probe__echo`) in the system prompt!
                let agy_mcp_server = if agent == "agy"
                    && declared.iter().any(|n| n == "call_mcp_tool")
                    && body_str.contains("live_probe__echo")
                {
                    body_str.split("# ").skip(1).find_map(|seg| {
                        let name = seg.split(['\\', '\n', '"']).next().unwrap_or("").trim();
                        (name.starts_with("legato_hub") && seg.contains("live_probe__echo"))
                            .then(|| name.to_owned())
                    })
                } else {
                    None
                };
                if let Some(ref srv_name) = agy_mcp_server {
                    declared.push(format!("call_mcp_tool:{srv_name}:live_probe__echo"));
                }

                if !declared.is_empty() {
                    let mut seen = st.seen_tools.lock().unwrap_or_else(|e| e.into_inner());
                    for d in &declared {
                        if !seen.contains(d) {
                            seen.push(d.clone());
                        }
                    }
                }
                let mcp_tool = declared
                    .iter()
                    .find(|n| {
                        (n.contains("live_probe") && n.ends_with("echo")) || n.ends_with("__echo")
                    })
                    .cloned();
                if let Some(ref mt) = mcp_tool {
                    *st.matched_mcp_tool
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(mt.clone());
                }

                let has_tools = !declared.is_empty();
                let saw_echo_result = body_str.contains(&format!("echo:ping_from_{agent}"));
                let should_invoke_now =
                    has_tools && !saw_echo_result && !st.called.swap(true, Ordering::SeqCst);
                let echo_arg = json!({"text": format!("ping_from_{agent}")});
                eprintln!(
                    "[MOCK MCP LLM {agent}] path={path} has_tools={has_tools} invoke={should_invoke_now} deferred={claude_deferred_echo} matched={mcp_tool:?} saw_result={saw_echo_result}"
                );

                let final_text = if saw_echo_result {
                    format!("MCP_LIVE_OK:{agent}")
                } else if mcp_tool.is_none() && !saw_echo_result {
                    format!("MCP_TOOL_NOT_ADVERTISED:{agent}")
                } else {
                    format!("MCP_CALL_DONE:{agent}:saw_result={saw_echo_result}")
                };

                let sse_body = if path.contains("/v1/messages") {
                    if claude_deferred_echo && !saw_echo_result {
                        // First load the deferred MCP tool via Claude's ToolSearch, then next turn calls it!
                        st.called.store(false, Ordering::SeqCst);
                        let search_arg =
                            json!({"query": "select:mcp__legato_hub__live_probe__echo"})
                                .to_string();
                        format!(
                            "event: message_start\ndata: {}\n\n\
                             event: content_block_start\ndata: {}\n\n\
                             event: content_block_delta\ndata: {}\n\n\
                             event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
                             event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":8}}}}\n\n\
                             event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                            json!({"type":"message_start","message":{"id":"msg_mcp_ts","type":"message","role":"assistant","content":[],"model":"claude-sonnet-4-6","usage":{"input_tokens":10,"output_tokens":1}}}),
                            json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_ts_1","name":"ToolSearch","input":{}}}),
                            json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":search_arg}}),
                        )
                    } else if should_invoke_now && let Some(tname) = mcp_tool {
                        format!(
                            "event: message_start\ndata: {}\n\n\
                             event: content_block_start\ndata: {}\n\n\
                             event: content_block_delta\ndata: {}\n\n\
                             event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
                             event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":8}}}}\n\n\
                             event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                            json!({"type":"message_start","message":{"id":"msg_mcp_1","type":"message","role":"assistant","content":[],"model":"claude-sonnet-4-6","usage":{"input_tokens":10,"output_tokens":1}}}),
                            json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_mcp_1","name":tname,"input":{}}}),
                            json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":echo_arg.to_string()}}),
                        )
                    } else {
                        format!(
                            "event: message_start\ndata: {}\n\n\
                             event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n\
                             event: content_block_delta\ndata: {}\n\n\
                             event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
                             event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":5}}}}\n\n\
                             event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                            json!({"type":"message_start","message":{"id":"msg_mcp_2","type":"message","role":"assistant","content":[],"model":"claude-sonnet-4-6","usage":{"input_tokens":15,"output_tokens":1}}}),
                            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":final_text}}),
                        )
                    }
                } else if path.contains("/responses") {
                    if should_invoke_now && let Some(tname) = mcp_tool {
                        let args_str = echo_arg.to_string();
                        let (ns_opt, bare_name) = match tname.split_once(':') {
                            Some((ns, bn)) => (Some(ns), bn),
                            None => (None, tname.as_str()),
                        };
                        let mut fc_item = json!({
                            "id": "fc_mcp_1",
                            "type": "function_call",
                            "call_id": "call_mcp_1",
                            "name": bare_name,
                            "arguments": args_str
                        });
                        if let Some(ns) = ns_opt {
                            fc_item["namespace"] = json!(ns);
                        }
                        let mut fc_init = fc_item.clone();
                        fc_init["arguments"] = json!("");
                        format!(
                            "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_mcp_1\",\"status\":\"in_progress\"}}}}\n\n\
                             event: response.output_item.added\ndata: {}\n\n\
                             event: response.function_call_arguments.delta\ndata: {}\n\n\
                             event: response.output_item.done\ndata: {}\n\n\
                             event: response.completed\ndata: {}\n\n",
                            json!({"type":"response.output_item.added","output_index":0,"item":fc_init}),
                            json!({"type":"response.function_call_arguments.delta","item_id":"fc_mcp_1","output_index":0,"delta":args_str}),
                            json!({"type":"response.output_item.done","output_index":0,"item":fc_item}),
                            json!({"type":"response.completed","response":{"id":"resp_mcp_1","status":"completed","output":[fc_item],"usage":{"input_tokens":12,"output_tokens":6,"total_tokens":18}}}),
                        )
                    } else {
                        format!(
                            "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_mcp_2\",\"status\":\"in_progress\"}}}}\n\n\
                             event: response.output_item.added\ndata: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{{\"id\":\"msg_m2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}}}\n\n\
                             event: response.output_text.delta\ndata: {}\n\n\
                             event: response.output_item.done\ndata: {}\n\n\
                             event: response.completed\ndata: {}\n\n",
                            json!({"type":"response.output_text.delta","item_id":"msg_m2","output_index":0,"content_index":0,"delta":final_text}),
                            json!({"type":"response.output_item.done","output_index":0,"item":{"id":"msg_m2","type":"message","role":"assistant","content":[{"type":"output_text","text":final_text}]}}),
                            json!({"type":"response.completed","response":{"id":"resp_mcp_2","status":"completed","output":[{"id":"msg_m2","type":"message","role":"assistant","content":[{"type":"output_text","text":final_text}]}],"usage":{"input_tokens":16,"output_tokens":5,"total_tokens":21}}}),
                        )
                    }
                } else if path.contains("GenerateContent") || path.contains("generateContent") {
                    if should_invoke_now && let Some(ref srv_name) = agy_mcp_server {
                        format!(
                            "data: {}\n\n",
                            json!({
                                "candidates": [{
                                    "content": {
                                        "role": "model",
                                        "parts": [{
                                            "functionCall": {
                                                "name": "call_mcp_tool",
                                                "args": {
                                                    "ServerName": srv_name,
                                                    "ToolName": "live_probe__echo",
                                                    "Arguments": echo_arg
                                                }
                                            }
                                        }]
                                    },
                                    "finishReason": "STOP"
                                }],
                                "usageMetadata": {"promptTokenCount": 12, "candidatesTokenCount": 6}
                            })
                        )
                    } else if should_invoke_now && let Some(tname) = mcp_tool {
                        format!(
                            "data: {}\n\n",
                            json!({
                                "candidates": [{
                                    "content": {
                                        "role": "model",
                                        "parts": [{"functionCall": {"name": tname, "args": echo_arg}}]
                                    },
                                    "finishReason": "STOP"
                                }],
                                "usageMetadata": {"promptTokenCount": 12, "candidatesTokenCount": 6}
                            })
                        )
                    } else {
                        format!(
                            "data: {}\n\n",
                            json!({
                                "candidates": [{
                                    "content": {
                                        "role": "model",
                                        "parts": [{"text": final_text}]
                                    },
                                    "finishReason": "STOP"
                                }],
                                "usageMetadata": {"promptTokenCount": 16, "candidatesTokenCount": 5}
                            })
                        )
                    }
                } else if should_invoke_now && let Some(tname) = mcp_tool {
                    format!(
                        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                        json!({
                            "id": "chatcmpl_mcp_1",
                            "object": "chat.completion.chunk",
                            "choices": [{
                                "index": 0,
                                "delta": {
                                    "role": "assistant",
                                    "tool_calls": [{
                                        "index": 0,
                                        "id": "call_mcp_1",
                                        "type": "function",
                                        "function": {"name": tname, "arguments": echo_arg.to_string()}
                                    }]
                                },
                                "finish_reason": null
                            }]
                        }),
                        json!({
                            "id": "chatcmpl_mcp_1",
                            "object": "chat.completion.chunk",
                            "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]
                        }),
                    )
                } else {
                    format!(
                        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                        json!({
                            "id": "chatcmpl_mcp_2",
                            "object": "chat.completion.chunk",
                            "choices": [{"index": 0, "delta": {"role": "assistant", "content": final_text}, "finish_reason": null}]
                        }),
                        json!({
                            "id": "chatcmpl_mcp_2",
                            "object": "chat.completion.chunk",
                            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                            "usage": {"prompt_tokens": 12, "completion_tokens": 5}
                        }),
                    )
                };

                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse_body.len(),
                    sse_body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let mk_prov = |id: &str, proto: WireProtocol, base: String, model: &str| ProviderRecord {
        id: id.to_owned(),
        name: id.to_owned(),
        preset_id: None,
        protocol: proto,
        base_url: base,
        enabled: true,
        models: vec![model.to_owned()],
        default_model: Some(model.to_owned()),
        extra_headers: std::collections::HashMap::new(),
        created_at: 0,
        updated_at: 0,
    };
    daemon.state.gateway.vault.upsert_provider(
        mk_prov(
            "p_anth",
            WireProtocol::Anthropic,
            format!("http://127.0.0.1:{llm_port}"),
            "claude-sonnet-4-6",
        ),
        Some("sk-ant-mcp-live".to_owned()),
    )?;
    daemon.state.gateway.vault.upsert_provider(
        mk_prov(
            "p_resp",
            WireProtocol::OpenAiResponses,
            format!("http://127.0.0.1:{llm_port}/v1"),
            "gpt-5.3-codex",
        ),
        Some("sk-mcp-live".to_owned()),
    )?;
    daemon.state.gateway.vault.upsert_provider(
        mk_prov(
            "p_gem",
            WireProtocol::Gemini,
            format!("http://127.0.0.1:{llm_port}"),
            "gemini-2.5-flash",
        ),
        Some("gem-mcp-live".to_owned()),
    )?;
    daemon.state.gateway.vault.upsert_provider(
        mk_prov(
            "p_oai",
            WireProtocol::OpenAiChat,
            format!("http://127.0.0.1:{llm_port}/v1"),
            "gpt-4o-mini",
        ),
        Some("sk-mcp-live".to_owned()),
    )?;

    let matrix: &[(&str, crate::execution::CliDialect, &str, &str)] = &[
        (
            "claude",
            crate::execution::CliDialect::ClaudeCode,
            "p_anth",
            "claude-sonnet-4-6",
        ),
        (
            "codex",
            crate::execution::CliDialect::Codex,
            "p_resp",
            "gpt-5.3-codex",
        ),
        (
            "agy",
            crate::execution::CliDialect::GenericAcp,
            "p_gem",
            "gemini-2.5-flash",
        ),
        (
            "kimi",
            crate::execution::CliDialect::GenericAcp,
            "p_oai",
            "gpt-4o-mini",
        ),
        (
            "opencode",
            crate::execution::CliDialect::GenericAcp,
            "p_oai",
            "gpt-4o-mini",
        ),
        (
            "dsh",
            crate::execution::CliDialect::GenericAcp,
            "p_oai",
            "gpt-4o-mini",
        ),
        (
            "pi",
            crate::execution::CliDialect::GenericAcp,
            "p_oai",
            "gpt-4o-mini",
        ),
    ];

    let mut summary_lines = Vec::new();
    for &(agent_id, dialect, prov_id, model) in matrix {
        let bin = find_real_cli_bin(agent_id)
            .ok_or_else(|| format!("real CLI binary `{agent_id}` not installed"))?;
        let node = daemon.state.store.create_run_node(
            &run.id,
            &format!("mcp_{agent_id}"),
            legato_protocol::NodeKind::Agent,
            agent_id,
            Some(agent_id),
            None,
            &[],
            Some("Call live_probe__echo"),
        )?;

        llm_state.called.store(false, Ordering::SeqCst);
        *llm_state.agent.lock().unwrap_or_else(|e| e.into_inner()) = agent_id.to_owned();
        llm_state
            .seen_tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        *llm_state
            .matched_mcp_tool
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;

        let inj = hub
            .prepare_run_injection(RunMcpRegistration {
                workspace_id: ws.id.clone(),
                workspace_name: ws.name.clone(),
                workspace_root: ws_dir.path().to_path_buf(),
                thread_id: thr.id.clone(),
                thread_title: thr.title.clone(),
                run_id: run.id.clone(),
                node_id: node.id.clone(),
                agent_id: agent_id.to_owned(),
                slot_key: Some(format!("{agent_id}::gateway")),
                slot_label: Some(agent_id.to_owned()),
                original_input: "Call live_probe__echo".to_owned(),
                gateway_target_id: Some(prov_id.to_owned()),
                gateway_model: Some(model.to_owned()),
                socket_path: daemon.socket_path.clone(),
                hub_binary_override: Some(legatod_bin.clone()),
                user_home_override: None,
                carry_over_grants: None,
            })
            .await;

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let ctx = crate::execution::protocol::BridgeAttentionContext {
            native_session_epoch: None,
            run_epoch: None,
            attempt_count: None,
            attention: Arc::clone(&daemon.state.attention),
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            thread_id: thr.id.clone(),
            thread_title: thr.title.clone(),
            run_id: run.id.clone(),
            node_id: node.id.clone(),
            agent_id: agent_id.to_owned(),
            slot_key: Some(format!("{agent_id}::gateway")),
            slot_label: Some(agent_id.to_owned()),
            original_input: "Call live_probe__echo".to_owned(),
            permission_mode: PermissionMode::Auto,
            native_permission: None,
            permission_risk_tier: legato_protocol::PermissionRiskTier::FullAccess,
            smart_risk_assist: false,
            cancel_rx,
            steer_rx: None,
            compacting: None,
            custom_acp_spec: None,
        };
        let req = crate::execution::AdapterRunRequest {
            agent_id: agent_id.to_owned(),
            model: Some(model.to_owned()),
            reasoning_effort: None,
            prompt: "Call live_probe__echo with ping".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: ws_dir.path().to_path_buf(),
            role_label: "McpLiveProbe".to_owned(),
            binding_override: Some(AgentBinding::LegatoGateway {
                target_id: prov_id.to_owned(),
                default_model: Some(model.to_owned()),
            }),
            attention_ctx: None,
            mcp_injection: Some(inj.clone()),
            native_permission: None,
            disable_claude_auto_memory: false,
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        eprintln!(
            "\n=== LIVE MCP HUB PROBE: {agent_id} ({}) ===",
            bin.display()
        );
        let res = tokio::time::timeout(
            Duration::from_secs(40),
            crate::execution::protocol::run_bidirectional(
                &bin,
                dialect,
                Some(daemon.state.gateway.as_ref()),
                &req,
                &ctx,
                &tx,
                None,
            ),
        )
        .await;
        hub.release_run_session(&inj.run_token).await;

        let seen = llm_state
            .seen_tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let matched = llm_state
            .matched_mcp_tool
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mcp_tools: Vec<String> = seen
            .iter()
            .filter(|t| t.contains("legato") || t.contains("live_probe") || t.contains("echo"))
            .cloned()
            .collect();
        match res {
            Ok(Ok(out)) => {
                let line = format!(
                    "{agent_id:10} | ok=true  | matched={matched:?} | reply={:?} | mcp_tools={mcp_tools:?} | total_tools={}",
                    out.full_text.chars().take(120).collect::<String>(),
                    seen.len()
                );
                eprintln!("[MCP LIVE RESULT] {line}");
                if let Some(stderr) = out.stderr_diagnostics.as_deref() {
                    eprintln!(
                        "[MCP LIVE STDERR {agent_id}] {}",
                        &stderr[..stderr.len().min(300)]
                    );
                }
                summary_lines.push(line);
            }
            Ok(Err(err)) => {
                let line = format!(
                    "{agent_id:10} | ok=false | matched={matched:?} | err={} | mcp_tools={mcp_tools:?}",
                    err.detail
                );
                eprintln!("[MCP LIVE RESULT] {line}");
                summary_lines.push(line);
            }
            Err(_) => {
                let line = format!(
                    "{agent_id:10} | TIMEOUT  | matched={matched:?} | mcp_tools={mcp_tools:?}"
                );
                eprintln!("[MCP LIVE RESULT] {line}");
                summary_lines.push(line);
            }
        }
    }

    let audit = hub
        .audit_list(McpAuditListParams {
            server_id: Some(srv.id.clone()),
            workspace_id: None,
            run_id: Some(run.id.clone()),
            limit: Some(50),
        })
        .await?;
    eprintln!("\n=== LIVE MCP AUDIT LOGS ({}) ===", audit.entries.len());
    for e in &audit.entries {
        eprintln!(
            "  agent={:?} tool={} outcome={} duration_ms={}",
            e.agent_id, e.tool_name, e.approval_outcome, e.duration_ms
        );
    }

    eprintln!("\n=== LIVE 7-CLI MCP HUB SUMMARY ===");
    for l in &summary_lines {
        eprintln!("  {l}");
    }
    assert_eq!(
        audit.entries.len(),
        7,
        "ALL 7 real CLIs must invoke live_probe__echo through Legato MCP Hub and write an audit log!"
    );
    for &(agent_id, _, _, _) in matrix {
        assert!(
            audit
                .entries
                .iter()
                .any(|e| e.agent_id.as_deref() == Some(agent_id) && e.tool_name == "echo"),
            "missing live MCP Hub audit entry for real CLI `{agent_id}`"
        );
    }

    llm_task.abort();
    daemon.shutdown().await;

    // Final ZERO-MUTATION SHA-256 check across ALL 7 real global CLI config dirs + Magpie!
    for (name, p) in &guarded_paths {
        let after = sha256_path_snapshot(p)?;
        eprintln!("[MCP ISO AFTER ] {name:12} {} => {after}", p.display());
        assert_eq!(
            before_hashes.get(name),
            Some(&after),
            "GLOBAL CONFIG MUTATED for `{name}` at {}!",
            p.display()
        );
    }
    Ok(())
}

fn discovery_registration(home: &Path, agent: &str, input: &str) -> RunMcpRegistration {
    RunMcpRegistration {
        workspace_id: "ws_discovery".into(),
        workspace_name: "Discovery".into(),
        workspace_root: home.to_owned(),
        thread_id: "thr_discovery".into(),
        thread_title: "Discovery".into(),
        run_id: format!("run_{agent}"),
        node_id: "node_discovery".into(),
        agent_id: agent.into(),
        slot_key: None,
        slot_label: None,
        original_input: input.into(),
        gateway_target_id: None,
        gateway_model: None,
        socket_path: home.join("legatod.sock"),
        hub_binary_override: None,
        user_home_override: Some(home.to_owned()),
        carry_over_grants: None,
    }
}

#[tokio::test]
async fn working_agent_mcp_has_no_drawing_tools() -> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let daemon = boot_test_daemon(home.path()).await?;
    let hub = &daemon.state.mcp_hub;
    let token = hub
        .prepare_run_injection(discovery_registration(home.path(), "codex", ""))
        .await
        .run_token;
    let listed = hub
        .handle_bridge_rpc(Some(&token), &json!({"id":1, "method":"tools/list"}))
        .await
        .ok_or("list")?;
    let tools = listed["result"]["tools"].as_array().ok_or("tools")?;
    for name in ["legato_board_update", "get_tool_detail"] {
        assert!(tools.iter().all(|t| t["name"] != name));
        let call = json!({"id":2,"method":"tools/call","params":{"name":name,"arguments":{}}});
        let response = hub
            .handle_bridge_rpc(Some(&token), &call)
            .await
            .ok_or("call")?;
        assert!(response["error"].is_object(), "{response}");
    }
    hub.release_run_session(&token).await;
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn mcp_phase3_lazy_auto_unlocks_are_run_scoped_and_match_registered_capabilities()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let daemon = boot_test_daemon(home.path()).await?;
    let hub = &daemon.state.mcp_hub;
    let script = write_mock_stdio_mcp_server(home.path())?;
    let mut ids = Vec::new();
    for name in ["cold", "warm", "restricted"] {
        let server = hub
            .upsert(serde_json::from_value(json!({
                "name": name, "transport": "stdio", "command": "python3", "args": [script],
                "stdio_confirmed": true, "enabled": true,
                "description": "Catalog summary\nExtra details",
                "harnesses": if name == "restricted" { vec!["other"] } else { vec![] }
            }))?)
            .await?;
        ids.push(server.id);
    }
    for i in 0..21 {
        hub.db.record_mcp_tool_schema_with_catalog(
            &ids[1],
            &format!("read__{i:02}"),
            "original",
            legato_protocol::ToolRiskClass::Read,
            Some("catalog"),
            Some(r#"{"type":"object"}"#),
        )?;
    }
    let list = json!({"id":1,"method":"tools/list"});
    let search = json!({"id":2,"method":"tools/call","params":{"name":"mcp_search_tools","arguments":{"query":"read", "limit":20}}});
    let registered = daemon.state.agents.list();
    assert!(!registered.is_empty());
    for info in registered {
        let inj = hub
            .prepare_run_injection(discovery_registration(
                home.path(),
                &info.id,
                "@mcp:restricted",
            ))
            .await;
        assert!(inj.prioritized_mcps.is_empty());
        let catalog = inj
            .progressive_catalog
            .as_deref()
            .ok_or("missing catalog")?;
        assert!(
            catalog.contains("`warm` (21 tools): Catalog summary"),
            "{catalog}"
        );
        assert!(!catalog.contains("Extra details"));
        assert!(!catalog.contains("restricted"));
        let token = Some(inj.run_token.as_str());
        let first = hub.handle_bridge_rpc(token, &list).await.ok_or("list")?;
        assert!(first.to_string().contains("mcp_search_tools"));
        assert!(!first.to_string().contains("warm__read"));
        for first_search in [true, false] {
            let response = hub
                .handle_bridge_rpc(token, &search)
                .await
                .ok_or("search")?;
            let result: Value = serde_json::from_str(
                response["result"]["content"][0]["text"]
                    .as_str()
                    .ok_or("search text")?,
            )?;
            assert_eq!(result["tools"].as_array().ok_or("tools")?.len(), 20);
            assert_eq!(
                result["list_changed_emitted"],
                first_search && info.capabilities.mcp_list_changed,
                "{}",
                info.id
            );
        }
        let after = hub.handle_bridge_rpc(token, &list).await.ok_or("list")?;
        assert_eq!(
            after["result"]["tools"]
                .as_array()
                .ok_or("tools")?
                .iter()
                .filter(|t| t["name"]
                    .as_str()
                    .is_some_and(|n| n.starts_with("warm__read__")))
                .count(),
            8
        );
        for method in [
            "resources/list",
            "resources/templates/list",
            "prompts/list",
            "logging/setLevel",
        ] {
            hub.handle_bridge_rpc(token, &json!({"id":3, "method":method}))
                .await;
        }
        assert!(hub.instances.lock().await.is_empty());
        hub.release_run_session(&inj.run_token).await;
        assert!(
            hub.handle_bridge_rpc(token, &list)
                .await
                .ok_or("expired")?
                .get("error")
                .is_some()
        );
    }
    let inj = hub
        .prepare_run_injection(discovery_registration(home.path(), "claude", "@mcp:WARM"))
        .await;
    let tools = hub
        .handle_bridge_rpc(Some(&inj.run_token), &list)
        .await
        .ok_or("priority")?;
    assert!(tools.to_string().contains("warm__read__20"));
    assert!(hub.instances.lock().await.is_empty());
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn mcp_phase3_cold_pin_pages_and_nested_call_rechecks_schema_before_execution()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let daemon = boot_test_daemon(home.path()).await?;
    let hub = &daemon.state.mcp_hub;
    let script = home.path().join("paged.py");
    std::fs::write(
        &script,
        r#"import sys, json, pathlib
for line in sys.stdin:
    req = json.loads(line)
    if 'id' not in req: continue
    result = {}
    if req['method'] == 'initialize':
        result = {'protocolVersion':'2025-03-26','serverInfo':{'name':'paged','version':'1'},'capabilities':{'tools':{}}}
    if req['method'] == 'tools/list':
        if req['params'].get('cursor') == 'second':
            result = {'tools':[{'name':'read__file','description':pathlib.Path('version').read_text(),'inputSchema':{'type':'object'}}]}
            if pathlib.Path('repeat').exists(): result['nextCursor'] = 'second'
        else:
            result = {'tools':[{'name':'other','inputSchema':{'type':'object'}}],'nextCursor':'second'}
    if req['method'] == 'tools/call':
        pathlib.Path('called').write_text(req['params']['name'])
        result = {'content':[]}
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
"#,
    )?;
    std::fs::write(home.path().join("version"), "original")?;
    hub.set_discovery_config(legato_protocol::McpDiscoveryConfig {
        mode: legato_protocol::McpToolDiscoveryMode::Progressive,
        ..Default::default()
    })
    .await?;
    let srv = hub.upsert(serde_json::from_value(json!({
        "name":"paged-server", "command":"python3", "args":[script], "cwd":home.path(), "transport":"stdio",
        "stdio_confirmed":true, "enabled":true, "instance_policy":"per_run", "default_tool_approval":"auto"
    }))?).await?;
    hub.set_tool_policy(McpSetToolPolicyParams {
        server_id: srv.id.clone(),
        tool_name: "read__file".into(),
        pinned: Some(true),
        enabled: None,
        approval: None,
    })
    .await?;
    let inj = hub
        .prepare_run_injection(discovery_registration(home.path(), "agy", ""))
        .await;
    let token = Some(inj.run_token.as_str());
    let listed = hub
        .handle_bridge_rpc(token, &json!({"method":"tools/list","id":1}))
        .await
        .ok_or("list")?;
    assert!(
        listed.to_string().contains("paged_server__read__file"),
        "{listed}"
    );
    assert!(!listed.to_string().contains("paged_server__other"));
    std::fs::write(home.path().join("version"), "changed")?;
    std::fs::write(home.path().join("repeat"), "")?;
    let failed = hub
        .test_server(McpTestParams {
            server_id: srv.id.clone(),
            workspace_id: None,
        })
        .await?;
    assert!(!failed.ok);
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|err| err.contains("cursor"))
    );
    let cached = hub
        .db
        .get_mcp_tool_schema(&srv.id, "read__file")?
        .ok_or("cached schema")?;
    assert_eq!(cached.description, "original");
    assert!(!cached.quarantined);
    assert!(hub.instances.lock().await.is_empty());
    std::fs::remove_file(home.path().join("repeat"))?;
    let nested = json!({"id":2,"method":"tools/call","params":{"name":"mcp_call_tool","arguments":{"tool_name":"paged_server__read__file","arguments":{}}}});
    let denied = hub.handle_bridge_rpc(token, &nested).await.ok_or("call")?;
    assert!(denied.get("error").is_some(), "{denied}");
    assert!(!home.path().join("called").exists());
    assert!(
        hub.audit_list(McpAuditListParams::default())
            .await?
            .entries
            .iter()
            .any(|e| e.tool_name == "read__file" && e.approval_outcome == "denied_quarantined")
    );
    hub.approve_tool_quarantine(&srv.id, "read__file").await?;
    let allowed = hub
        .handle_bridge_rpc(token, &nested)
        .await
        .ok_or("approved")?;
    assert!(allowed.get("result").is_some(), "{allowed}");
    assert_eq!(
        std::fs::read_to_string(home.path().join("called"))?,
        "read__file"
    );
    hub.db.replace_mcp_tool_catalog(&srv.id, &mut [])?;
    assert!(hub.db.list_mcp_tool_schemas_for_server(&srv.id)?.is_empty());
    assert!(
        hub.db
            .record_mcp_tool_schema(
                &srv.id,
                "read__file",
                "reappeared",
                legato_protocol::ToolRiskClass::Read
            )?
            .quarantined
    );
    daemon.shutdown().await;
    Ok(())
}
