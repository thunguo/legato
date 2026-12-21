mod protocol;

pub use self::protocol::discover_oauth_metadata;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use chrono::Utc;
use http::{Method, Request};
use http_body_util::Full;
use legato_gateway::SecretStore;
use legato_protocol::{
    ErrorCode, McpOAuthConfig, McpOAuthSessionView, McpOAuthStatus, PushEvent, RpcError,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;

use self::protocol::{
    await_oauth_callback, form_urlencoded, open_system_browser, pkce_s256, post_token_form,
    random_urlsafe, register_dynamic_client,
};
use crate::capabilities::mcp::store::{oauth_client_secret_key, oauth_tokens_secret_key};
use crate::capabilities::mcp::transport::build_http_client;
use crate::infra::EventPublisher;

/// Encrypted OAuth 2.1 token bundle persisted inside `SecretStore` under `mcp:<id>:oauth:tokens`.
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

pub type OnAuthorizedCallback =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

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
        secrets: Arc<SecretStore>,
        publisher: EventPublisher,
        open_browser: bool,
        on_authorized: Option<OnAuthorizedCallback>,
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
                    "failed to auto-discover OAuth authorization_endpoint; provide authorization_url manually",
                )
            })?;
        let token_endpoint = oauth_cfg
            .token_url
            .clone()
            .or(discovered.token_endpoint)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "failed to auto-discover OAuth token_endpoint; provide token_url manually",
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
        let mut client_id = oauth_cfg.client_id.clone().filter(|s| !s.trim().is_empty());
        let mut client_secret = secrets.get(&oauth_client_secret_key(&server_id));

        if client_id.is_none()
            && let Some(reg_url) = registration_endpoint.as_deref()
        {
            let (reg_id, reg_secret) =
                register_dynamic_client(&http, reg_url, &callback_url).await?;
            client_id = Some(reg_id);
            if let Some(sec) = reg_secret {
                let _ = secrets.set(&oauth_client_secret_key(&server_id), sec.clone());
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
        let sep = if auth_endpoint.contains('?') {
            '&'
        } else {
            '?'
        };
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
                _ = &mut cancel_rx => Err("OAuth authorization cancelled".to_owned()),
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
                _ = tokio::time::sleep(Duration::from_secs(300)) => Err("OAuth authorization timed out (5 minutes)".to_owned()),
            };

            let final_view = match outcome {
                Ok(bundle) => {
                    let encoded = serde_json::to_string(&bundle).unwrap_or_default();
                    if let Err(err) = secrets.set(&oauth_tokens_secret_key(&srv_id), encoded) {
                        McpOAuthSessionView {
                            server_id: srv_id.clone(),
                            session_id: sess_id,
                            status: McpOAuthStatus::Error,
                            authorize_url: None,
                            callback_url: Some(callback_url),
                            error: Some(format!("failed to save OAuth tokens: {err}")),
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
            if final_view.status == McpOAuthStatus::Authorized
                && let Some(cb) = on_authorized
            {
                (cb)().await;
            }
            publisher.emit(PushEvent::McpOAuthUpdated(final_view));
        });

        Ok(view)
    }
}

/// Read a valid OAuth bearer token from `SecretStore`, refreshing automatically if expiring soon.
pub async fn get_valid_oauth_access_token(
    server_id: &str,
    secrets: &SecretStore,
) -> Result<Option<String>, RpcError> {
    let Some(raw) = secrets.get(&oauth_tokens_secret_key(server_id)) else {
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
        && let (Some(refresh_tok), Some(token_ep)) =
            (bundle.refresh_token.clone(), bundle.token_endpoint.clone())
    {
        let http = build_http_client()?;
        let client_secret = secrets.get(&oauth_client_secret_key(server_id));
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
                let _ = secrets.set(&oauth_tokens_secret_key(server_id), encoded);
            }
        }
    }

    Ok(Some(bundle.access_token))
}

/// Revoke OAuth tokens via RFC 7009 revocation endpoint (best-effort) and purge all OAuth
/// secrets from `SecretStore`. Returns `true` if a token existed or revocation succeeded.
pub async fn revoke_and_purge_oauth(
    server_id: &str,
    oauth_cfg: &McpOAuthConfig,
    secrets: &SecretStore,
) -> bool {
    let raw_bundle = secrets.get(&oauth_tokens_secret_key(server_id));
    let client_secret = secrets.get(&oauth_client_secret_key(server_id));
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

    let _ = secrets.delete(&oauth_tokens_secret_key(server_id));
    let _ = secrets.delete(&oauth_client_secret_key(server_id));
    had_token || remote_revoked
}
