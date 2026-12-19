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
use legato_gateway::ProviderVault;
use legato_protocol::{
    ErrorCode, McpOAuthConfig, McpOAuthSessionView, McpOAuthStatus, PushEvent, RpcError,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;

use crate::attention_bus::EventPublisher;
use crate::mcp_hub::store::{oauth_client_secret_key, oauth_tokens_secret_key};
use crate::mcp_hub::transport::{HttpClient, build_http_client};

/// Encrypted OAuth 2.1 token bundle persisted inside `ProviderVault` under `mcp:<id>:oauth:tokens`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpOAuthTokenBundle {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub token_endpoint: Option<String>,
    #[serde(default)]
    pub revocation_endpoint: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DiscoveredOAuthMetadata {
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub revocation_endpoint: Option<String>,
    pub registration_endpoint: Option<String>,
}

/// Manages active in-app loopback OAuth 2.1 PKCE sessions so users never leave Legato
/// except for the browser authorization consent step.
pub struct McpOAuthManager {
    sessions: Mutex<HashMap<String, ActiveOAuthHandle>>,
}

struct ActiveOAuthHandle {
    cancel_tx: Option<oneshot::Sender<()>>,
    view: McpOAuthSessionView,
}

impl std::fmt::Debug for McpOAuthManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthManager").finish_non_exhaustive()
    }
}

impl Default for McpOAuthManager {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
        }
    }
}

impl McpOAuthManager {
    pub async fn cancel(&self, server_id: &str) {
        if let Some(mut handle) = self.sessions.lock().await.remove(server_id)
            && let Some(tx) = handle.cancel_tx.take()
        {
            let _ = tx.send(());
        }
    }

    pub async fn cancel_all(&self) {
        let mut guard = self.sessions.lock().await;
        for (_, mut handle) in guard.drain() {
            if let Some(tx) = handle.cancel_tx.take() {
                let _ = tx.send(());
            }
        }
    }

    /// Start an OAuth 2.1 PKCE flow with automatic RFC 9728 / RFC 8414 metadata discovery,
    /// RFC 7591 Dynamic Client Registration (when `client_id` is absent), and an ephemeral
    /// loopback HTTP callback server (`http://127.0.0.1:<port>/callback`).
    #[allow(clippy::too_many_arguments)]
    pub async fn start_flow(
        self: &Arc<Self>,
        server_id: String,
        server_url: String,
        oauth_cfg: McpOAuthConfig,
        vault: Arc<ProviderVault>,
        publisher: EventPublisher,
        open_browser: bool,
    ) -> Result<McpOAuthSessionView, RpcError> {
        self.cancel(&server_id).await;

        let http = build_http_client()?;
        let discovered = discover_oauth_metadata(&http, &server_url, &oauth_cfg).await;

        let auth_endpoint = oauth_cfg
            .authorization_url
            .clone()
            .or(discovered.authorization_endpoint)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "未能自动发现 OAuth authorization_endpoint，请在配置中手动填写授权地址",
                )
            })?;
        let token_endpoint = oauth_cfg
            .token_url
            .clone()
            .or(discovered.token_endpoint)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "未能自动发现 OAuth token_endpoint，请在配置中手动填写令牌地址",
                )
            })?;
        let revocation_endpoint = oauth_cfg
            .revocation_url
            .clone()
            .or(discovered.revocation_endpoint);
        let registration_endpoint = oauth_cfg
            .registration_url
            .clone()
            .or(discovered.registration_endpoint);

        // Bind ephemeral loopback callback server.
        let bind_port = oauth_cfg.redirect_port.unwrap_or(0);
        let listener = TcpListener::bind(("127.0.0.1", bind_port))
            .await
            .map_err(|err| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed to bind OAuth loopback callback port: {err}"),
                )
            })?;
        let local_port = listener
            .local_addr()
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
            .port();
        let callback_url = format!("http://127.0.0.1:{local_port}/callback");

        // Resolve client_id (manual or RFC 7591 Dynamic Client Registration).
        let mut client_id = oauth_cfg
            .client_id
            .clone()
            .filter(|s| !s.trim().is_empty());
        let mut client_secret = vault.get_secret(&oauth_client_secret_key(&server_id));

        if client_id.is_none()
            && let Some(reg_url) = registration_endpoint.as_deref()
        {
            let (reg_id, reg_secret) =
                register_dynamic_client(&http, reg_url, &callback_url).await?;
            client_id = Some(reg_id);
            if let Some(sec) = reg_secret {
                let _ = vault.set_secret(&oauth_client_secret_key(&server_id), sec.clone());
                client_secret = Some(sec);
            }
        }
        let client_id = client_id.unwrap_or_else(|| "legato-mcp-client".to_owned());

        // Generate PKCE S256 verifier + challenge + CSRF state.
        let code_verifier = random_urlsafe(32);
        let code_challenge = pkce_s256(&code_verifier);
        let state = random_urlsafe(24);
        let session_id = format!("mcpoauth_{}", Uuid::new_v4().simple());

        let mut query = vec![
            ("response_type", "code".to_owned()),
            ("client_id", client_id.clone()),
            ("redirect_uri", callback_url.clone()),
            ("code_challenge", code_challenge),
            ("code_challenge_method", "S256".to_owned()),
            ("state", state.clone()),
        ];
        if !oauth_cfg.scopes.is_empty() {
            query.push(("scope", oauth_cfg.scopes.join(" ")));
        }
        let sep = if auth_endpoint.contains('?') { '&' } else { '?' };
        let authorize_url = format!("{auth_endpoint}{sep}{}", form_urlencoded(&query));

        let view = McpOAuthSessionView {
            server_id: server_id.clone(),
            session_id: session_id.clone(),
            status: McpOAuthStatus::Authorizing,
            authorize_url: Some(authorize_url.clone()),
            callback_url: Some(callback_url.clone()),
            error: None,
        };

        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        self.sessions.lock().await.insert(
            server_id.clone(),
            ActiveOAuthHandle {
                cancel_tx: Some(cancel_tx),
                view: view.clone(),
            },
        );
        publisher.emit(PushEvent::McpOAuthUpdated(view.clone()));

        if open_browser {
            open_system_browser(&authorize_url);
        }

        // Spawn single-shot loopback callback listener + token exchange task.
        let manager = Arc::clone(self);
        let srv_id = server_id.clone();
        let sess_id = session_id.clone();
        tokio::spawn(async move {
            let outcome = tokio::select! {
                _ = &mut cancel_rx => Err("OAuth 授权已取消".to_owned()),
                res = await_oauth_callback(
                    listener,
                    &state,
                    &http,
                    &token_endpoint,
                    revocation_endpoint.as_deref(),
                    &client_id,
                    client_secret.as_deref(),
                    &callback_url,
                    &code_verifier,
                ) => res,
                _ = tokio::time::sleep(Duration::from_secs(300)) => Err("OAuth 授权超时（5 分钟）".to_owned()),
            };

            let final_view = match outcome {
                Ok(bundle) => {
                    let encoded = serde_json::to_string(&bundle).unwrap_or_default();
                    if let Err(err) = vault.set_secret(&oauth_tokens_secret_key(&srv_id), encoded) {
                        McpOAuthSessionView {
                            server_id: srv_id.clone(),
                            session_id: sess_id,
                            status: McpOAuthStatus::Error,
                            authorize_url: None,
                            callback_url: Some(callback_url),
                            error: Some(format!("保存 OAuth 令牌失败: {err}")),
                        }
                    } else {
                        McpOAuthSessionView {
                            server_id: srv_id.clone(),
                            session_id: sess_id,
                            status: McpOAuthStatus::Authorized,
                            authorize_url: None,
                            callback_url: Some(callback_url),
                            error: None,
                        }
                    }
                }
                Err(err_msg) => McpOAuthSessionView {
                    server_id: srv_id.clone(),
                    session_id: sess_id,
                    status: McpOAuthStatus::Error,
                    authorize_url: None,
                    callback_url: Some(callback_url),
                    error: Some(err_msg),
                },
            };

            if let Some(entry) = manager.sessions.lock().await.get_mut(&srv_id) {
                entry.view = final_view.clone();
                entry.cancel_tx = None;
            }
            publisher.emit(PushEvent::McpOAuthUpdated(final_view));
        });

        Ok(view)
    }
}

/// Read a valid OAuth bearer token from `ProviderVault`, refreshing automatically if expiring soon.
pub async fn get_valid_oauth_access_token(
    server_id: &str,
    vault: &ProviderVault,
) -> Result<Option<String>, RpcError> {
    let Some(raw) = vault.get_secret(&oauth_tokens_secret_key(server_id)) else {
        return Ok(None);
    };
    let mut bundle: McpOAuthTokenBundle = serde_json::from_str(&raw).map_err(|err| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("corrupt OAuth token bundle: {err}"),
        )
    })?;

    let now_ms = Utc::now().timestamp_millis();
    let needs_refresh = bundle
        .expires_at_ms
        .is_some_and(|exp| exp <= now_ms + 60_000);

    if needs_refresh
        && let (Some(refresh_tok), Some(token_ep)) = (
            bundle.refresh_token.clone(),
            bundle.token_endpoint.clone(),
        )
    {
        let http = build_http_client()?;
        let client_secret = vault.get_secret(&oauth_client_secret_key(server_id));
        let mut form = vec![
            ("grant_type", "refresh_token".to_owned()),
            ("refresh_token", refresh_tok),
        ];
        if let Some(cid) = bundle.client_id.clone() {
            form.push(("client_id", cid));
        }
        if let Some(sec) = client_secret {
            form.push(("client_secret", sec));
        }
        if let Ok(refreshed) = post_token_form(&http, &token_ep, &form).await {
            bundle.access_token = refreshed.access_token;
            if refreshed.refresh_token.is_some() {
                bundle.refresh_token = refreshed.refresh_token;
            }
            bundle.expires_at_ms = refreshed.expires_at_ms;
            if let Ok(encoded) = serde_json::to_string(&bundle) {
                let _ = vault.set_secret(&oauth_tokens_secret_key(server_id), encoded);
            }
        }
    }

    Ok(Some(bundle.access_token))
}

/// Revoke OAuth tokens via RFC 7009 revocation endpoint (best-effort) and purge all OAuth
/// secrets from `ProviderVault`. Returns `true` if a token existed or revocation succeeded.
pub async fn revoke_and_purge_oauth(
    server_id: &str,
    oauth_cfg: &McpOAuthConfig,
    vault: &ProviderVault,
) -> bool {
    let raw_bundle = vault.get_secret(&oauth_tokens_secret_key(server_id));
    let client_secret = vault.get_secret(&oauth_client_secret_key(server_id));
    let mut had_token = false;
    let mut remote_revoked = false;

    if let Some(raw) = raw_bundle
        && let Ok(bundle) = serde_json::from_str::<McpOAuthTokenBundle>(&raw)
    {
        had_token = true;
        let rev_url = oauth_cfg
            .revocation_url
            .clone()
            .or(bundle.revocation_endpoint.clone());
        if let (Some(url), Ok(http)) = (rev_url, build_http_client()) {
            let token_to_revoke = bundle
                .refresh_token
                .as_deref()
                .unwrap_or(&bundle.access_token);
            let mut form = vec![("token", token_to_revoke.to_owned())];
            if let Some(cid) = oauth_cfg.client_id.clone().or(bundle.client_id) {
                form.push(("client_id", cid));
            }
            if let Some(sec) = client_secret {
                form.push(("client_secret", sec));
            }
            let body = form_urlencoded(&form);
            if let Ok(req) = Request::builder()
                .method(Method::POST)
                .uri(&url)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Full::new(Bytes::from(body)))
                && let Ok(Ok(resp)) =
                    tokio::time::timeout(Duration::from_secs(5), http.request(req)).await
                && resp.status().is_success()
            {
                remote_revoked = true;
            }
        }
    }

    let _ = vault.delete_secret(&oauth_tokens_secret_key(server_id));
    let _ = vault.delete_secret(&oauth_client_secret_key(server_id));
    had_token || remote_revoked
}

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
    if let Some(prm) = fetch_json(http, &format!("{origin}/.well-known/oauth-protected-resource")).await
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

async fn register_dynamic_client(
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
async fn await_oauth_callback(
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
    let (stream, _) = listener
        .accept()
        .await
        .map_err(|err| format!("OAuth callback accept error: {err}"))?;
    let io = TokioIo::new(stream);
    let expected = expected_state.to_owned();
    let (code_tx, code_rx) = oneshot::channel::<Result<String, String>>();
    let code_tx = Arc::new(Mutex::new(Some(code_tx)));

    let svc = service_fn(move |req: Request<Incoming>| {
        let expected = expected.clone();
        let code_tx = Arc::clone(&code_tx);
        async move {
            let query_map = parse_query(req.uri().query().unwrap_or(""));
            let outcome = if let Some(err_str) = query_map.get("error") {
                Err(format!("授权被拒绝：{err_str}"))
            } else if query_map.get("state").map(String::as_str) != Some(expected.as_str()) {
                Err("OAuth state 校验失败".to_owned())
            } else if let Some(code) = query_map.get("code").filter(|c| !c.is_empty()) {
                Ok(code.clone())
            } else {
                Err("回调缺少 authorization code".to_owned())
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
                    .status(if ok { StatusCode::OK } else { StatusCode::BAD_REQUEST })
                    .header("content-type", "text/html; charset=utf-8")
                    .body(Full::new(Bytes::from(html)))
                    .unwrap_or_else(|_| Response::new(Full::new(Bytes::from("ok")))),
            )
        }
    });

    let conn_task = tokio::spawn(async move {
        let _ = http1::Builder::new().serve_connection(io, svc).await;
    });

    let code = code_rx
        .await
        .map_err(|_| "OAuth 回调通道中断".to_owned())??;
    let _ = tokio::time::timeout(Duration::from_millis(250), conn_task).await;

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

async fn post_token_form(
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
        .map_err(|_| RpcError::new(ErrorCode::AgentExecutionFailed, "OAuth token exchange timed out"))?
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
    let scope = val
        .get("scope")
        .and_then(Value::as_str)
        .map(str::to_owned);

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

fn random_urlsafe(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn pkce_s256(verifier: &str) -> String {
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

fn form_urlencoded(pairs: &[(&str, String)]) -> String {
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

fn open_system_browser(url: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
}
