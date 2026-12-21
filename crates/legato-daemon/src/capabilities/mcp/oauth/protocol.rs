use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use chrono::Utc;
use http::{Method, Request, Response, StatusCode, Uri};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use legato_protocol::{ErrorCode, McpOAuthConfig, RpcError};
use rand::RngCore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, oneshot};

use super::{DiscoveredOAuthMetadata, McpOAuthTokenBundle};
use crate::capabilities::mcp::transport::HttpClient;

pub async fn discover_oauth_metadata(
    http: &HttpClient,
    server_url: &str,
    manual: &McpOAuthConfig,
) -> DiscoveredOAuthMetadata {
    let mut out = DiscoveredOAuthMetadata {
        authorization_endpoint: manual.authorization_url.clone(),
        token_endpoint: manual.token_url.clone(),
        revocation_endpoint: manual.revocation_url.clone(),
        registration_endpoint: manual.registration_url.clone(),
    };
    if out.authorization_endpoint.is_some() && out.token_endpoint.is_some() {
        return out;
    }

    let Some(origin) = extract_origin(server_url) else {
        return out;
    };

    // 1. RFC 9728 Protected Resource Metadata -> `authorization_servers[0]`
    let mut auth_server_base = origin.clone();
    if let Some(prm) = fetch_json(
        http,
        &format!("{origin}/.well-known/oauth-protected-resource"),
    )
    .await
        && let Some(first_as) = prm
            .get("authorization_servers")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
    {
        auth_server_base = first_as.trim_end_matches('/').to_owned();
    }

    // 2. RFC 8414 Authorization Server Metadata
    if let Some(asm) = fetch_json(
        http,
        &format!("{auth_server_base}/.well-known/oauth-authorization-server"),
    )
    .await
    {
        if out.authorization_endpoint.is_none() {
            out.authorization_endpoint = asm
                .get("authorization_endpoint")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if out.token_endpoint.is_none() {
            out.token_endpoint = asm
                .get("token_endpoint")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if out.revocation_endpoint.is_none() {
            out.revocation_endpoint = asm
                .get("revocation_endpoint")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if out.registration_endpoint.is_none() {
            out.registration_endpoint = asm
                .get("registration_endpoint")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    }

    out
}

pub(super) async fn register_dynamic_client(
    http: &HttpClient,
    registration_url: &str,
    redirect_uri: &str,
) -> Result<(String, Option<String>), RpcError> {
    let payload = serde_json::to_vec(&json!({
        "client_name": "Legato",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    }))
    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;

    let req = Request::builder()
        .method(Method::POST)
        .uri(registration_url)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(payload)))
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;

    let resp = tokio::time::timeout(Duration::from_secs(10), http.request(req))
        .await
        .map_err(|_| RpcError::new(ErrorCode::AgentExecutionFailed, "OAuth DCR timed out"))?
        .map_err(|err| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("OAuth DCR request failed: {err}"),
            )
        })?;
    if !resp.status().is_success() {
        return Err(RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("OAuth DCR returned HTTP {}", resp.status().as_u16()),
        ));
    }
    let bytes = resp
        .into_body()
        .collect()
        .await
        .map_err(|err| RpcError::new(ErrorCode::AgentExecutionFailed, err.to_string()))?
        .to_bytes();
    let val: Value = serde_json::from_slice(&bytes)
        .map_err(|err| RpcError::new(ErrorCode::AgentExecutionFailed, err.to_string()))?;
    let client_id = val
        .get("client_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "OAuth DCR response missing client_id",
            )
        })?
        .to_owned();
    let client_secret = val
        .get("client_secret")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok((client_id, client_secret))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn await_oauth_callback(
    listener: TcpListener,
    expected_state: &str,
    http: &HttpClient,
    token_endpoint: &str,
    revocation_endpoint: Option<&str>,
    client_id: &str,
    client_secret: Option<&str>,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<McpOAuthTokenBundle, String> {
    let expected = expected_state.to_owned();
    let (code_tx, mut code_rx) = oneshot::channel::<Result<String, String>>();
    let code_tx = Arc::new(Mutex::new(Some(code_tx)));

    // Loop accept() so stray browser requests like `/favicon.ico` or preconnects return 404
    // and NEVER abort the real `/callback?code=...&state=...` redirect!
    let code = loop {
        tokio::select! {
            res = &mut code_rx => {
                break res.map_err(|_| "OAuth callback channel closed".to_owned())??;
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted
                    .map_err(|err| format!("OAuth callback accept error: {err}"))?;
                let io = TokioIo::new(stream);
                let expected = expected.clone();
                let code_tx = Arc::clone(&code_tx);
                let svc = service_fn(move |req: Request<Incoming>| {
                    let expected = expected.clone();
                    let code_tx = Arc::clone(&code_tx);
                    async move {
                        let path = req.uri().path();
                        let query_str = req.uri().query().unwrap_or("");
                        let is_callback = path == "/callback"
                            || (path == "/"
                                && (query_str.contains("code=") || query_str.contains("error=")));
                        if !is_callback {
                            return Ok::<_, hyper::Error>(
                                Response::builder()
                                    .status(StatusCode::NOT_FOUND)
                                    .header("content-type", "text/plain; charset=utf-8")
                                    .body(Full::new(Bytes::from("not found")))
                                    .unwrap_or_else(|_| Response::new(Full::new(Bytes::from("not found")))),
                            );
                        }

                        let query_map = parse_query(query_str);
                        let outcome = if let Some(err_str) = query_map.get("error") {
                            Err(format!("authorization denied: {err_str}"))
                        } else if query_map.get("state").map(String::as_str) != Some(expected.as_str()) {
                            Err("OAuth state verification failed".to_owned())
                        } else if let Some(code) = query_map.get("code").filter(|c| !c.is_empty()) {
                            Ok(code.clone())
                        } else {
                            Err("OAuth callback missing authorization code".to_owned())
                        };

                        let ok = outcome.is_ok();
                        if let Some(tx) = code_tx.lock().await.take() {
                            let _ = tx.send(outcome);
                        }

                        let html = if ok {
                            "<!doctype html><html><body style='font-family:-apple-system,sans-serif;padding:40px;text-align:center'><h2>授权已完成</h2><p>可以关闭此页面并返回 Legato。</p></body></html>"
                        } else {
                            "<!doctype html><html><body style='font-family:-apple-system,sans-serif;padding:40px;text-align:center'><h2>授权未完成</h2><p>请返回 Legato 查看详情或重试。</p></body></html>"
                        };
                        Ok::<_, hyper::Error>(
                            Response::builder()
                                .status(if ok {
                                    StatusCode::OK
                                } else {
                                    StatusCode::BAD_REQUEST
                                })
                                .header("content-type", "text/html; charset=utf-8")
                                .body(Full::new(Bytes::from(html)))
                                .unwrap_or_else(|_| Response::new(Full::new(Bytes::from("ok")))),
                        )
                    }
                });
                tokio::spawn(async move {
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        }
    };
    tokio::time::sleep(Duration::from_millis(50)).await;

    let mut form = vec![
        ("grant_type", "authorization_code".to_owned()),
        ("code", code),
        ("redirect_uri", redirect_uri.to_owned()),
        ("client_id", client_id.to_owned()),
        ("code_verifier", code_verifier.to_owned()),
    ];
    if let Some(sec) = client_secret {
        form.push(("client_secret", sec.to_owned()));
    }

    let mut bundle = post_token_form(http, token_endpoint, &form)
        .await
        .map_err(|e| e.detail)?;
    bundle.token_endpoint = Some(token_endpoint.to_owned());
    bundle.revocation_endpoint = revocation_endpoint.map(str::to_owned);
    bundle.client_id = Some(client_id.to_owned());
    Ok(bundle)
}

pub(super) async fn post_token_form(
    http: &HttpClient,
    token_endpoint: &str,
    form: &[(&str, String)],
) -> Result<McpOAuthTokenBundle, RpcError> {
    let body = form_urlencoded(form);
    let req = Request::builder()
        .method(Method::POST)
        .uri(token_endpoint)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept", "application/json")
        .body(Full::new(Bytes::from(body)))
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;

    let resp = tokio::time::timeout(Duration::from_secs(15), http.request(req))
        .await
        .map_err(|_| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "OAuth token exchange timed out",
            )
        })?
        .map_err(|err| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("OAuth token request failed: {err}"),
            )
        })?;
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .map_err(|err| RpcError::new(ErrorCode::AgentExecutionFailed, err.to_string()))?
        .to_bytes();
    if !status.is_success() {
        return Err(RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!(
                "OAuth token endpoint returned HTTP {}: {}",
                status.as_u16(),
                String::from_utf8_lossy(&bytes).trim()
            ),
        ));
    }

    let val: Value = serde_json::from_slice(&bytes)
        .map_err(|err| RpcError::new(ErrorCode::AgentExecutionFailed, err.to_string()))?;
    let access_token = val
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::AgentExecutionFailed,
                "OAuth token response missing access_token",
            )
        })?
        .to_owned();
    let refresh_token = val
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let token_type = val
        .get("token_type")
        .and_then(Value::as_str)
        .unwrap_or("Bearer")
        .to_owned();
    let expires_at_ms = val
        .get("expires_in")
        .and_then(Value::as_i64)
        .map(|secs| Utc::now().timestamp_millis() + secs.saturating_mul(1000));
    let scope = val.get("scope").and_then(Value::as_str).map(str::to_owned);

    Ok(McpOAuthTokenBundle {
        access_token,
        refresh_token,
        token_type,
        expires_at_ms,
        scope,
        token_endpoint: None,
        revocation_endpoint: None,
        client_id: None,
    })
}

async fn fetch_json(http: &HttpClient, url: &str) -> Option<Value> {
    let req = Request::builder()
        .method(Method::GET)
        .uri(url)
        .header("accept", "application/json")
        .body(Full::new(Bytes::new()))
        .ok()?;
    let resp = tokio::time::timeout(Duration::from_secs(5), http.request(req))
        .await
        .ok()?
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.into_body().collect().await.ok()?.to_bytes();
    serde_json::from_slice::<Value>(&bytes).ok()
}

fn extract_origin(url: &str) -> Option<String> {
    let uri = url.trim().parse::<Uri>().ok()?;
    let scheme = uri.scheme_str()?;
    let auth = uri.authority()?.as_str();
    Some(format!("{scheme}://{auth}"))
}

pub(super) fn random_urlsafe(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(super) fn pkce_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn pct_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn pct_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn form_urlencoded(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", pct_encode(k), pct_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(pct_decode(k), pct_decode(v));
    }
    map
}

pub(super) fn open_system_browser(url: &str) {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") && !trimmed.starts_with("http://") {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(trimmed).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(trimmed).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .spawn();
    }
}
