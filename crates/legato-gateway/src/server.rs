use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http_body_util::{Full, combinators::BoxBody};
use hyper::service::service_fn;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{debug, warn};

use crate::config::{ProviderVault, extract_host};
use crate::ir::WireProtocol;
use crate::resilience::{ProviderHealthSnapshot, ResilienceTracker};

mod completion;
mod local_engines;
mod probe;
mod proxy;
pub use completion::CompletionError;
use proxy::build_upstream_request;

pub(super) type HttpClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, Full<Bytes>>;
pub(super) type GatewayBody = BoxBody<Bytes, Infallible>;

pub(super) const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const UPSTREAM_FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("vault error: {0}")]
    Vault(#[from] crate::config::VaultError),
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
    pub listen_addr: SocketAddr,
    pub token: String,
    pub(super) client: HttpClient,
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
        listen_addr,
        token,
        client,
    });

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let rt = Arc::clone(&runtime);
    let task = tokio::spawn(async move {
        let mut connections = JoinSet::new();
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
                            connections.spawn(async move {
                                let svc = service_fn(move |req| {
                                    let rt_req = Arc::clone(&rt_conn);
                                    async move { Ok::<_, Infallible>(proxy::handle_request(rt_req, req).await) }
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
            while connections.try_join_next().is_some() {}
        }
        connections.abort_all();
        while connections.join_next().await.is_some() {}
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
