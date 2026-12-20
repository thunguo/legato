use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use legato_db::Store;
use legato_gateway::{GatewayHandle, ProviderVault, start_gateway};
use legato_protocol::PushEvent;
use rand::RngCore;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::adapter::AgentRegistry;
use crate::router::{DaemonRuntimeInfo, DaemonState};
use crate::transport::{bind_uds, serve_uds, serve_ws};

/// Configuration for starting a `legatod` instance.
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub home_dir: PathBuf,
    pub socket_path: PathBuf,
    pub db_path: PathBuf,
    /// Optional loopback WebSocket port (`Some(0)` picks an ephemeral port; `None` disables WS).
    pub ws_port: Option<u16>,
    /// Allow falling back to deterministic local streaming when external CLIs are absent.
    pub allow_mock_fallback: bool,
    /// Execute real local CLI binaries (`claude`, `codex`, `agy`, ...) when ready.
    pub live_cli_execution: bool,
    /// Per-chunk streaming pacing for demo/mock adapter (zero in fast tests).
    pub mock_chunk_delay: Duration,
}

impl DaemonConfig {
    /// Default configuration rooted under `LEGATO_HOME` (or `~/.legato-v2`).
    #[must_use]
    pub fn default_home() -> Self {
        let home_dir = std::env::var_os("LEGATO_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".legato-v2")))
            .unwrap_or_else(|| PathBuf::from(".legato-v2"));
        let socket_path = home_dir.join("legatod.sock");
        let db_path = home_dir.join("legato.sqlite3");
        Self {
            home_dir,
            socket_path,
            db_path,
            ws_port: None,
            allow_mock_fallback: true,
            live_cli_execution: true,
            mock_chunk_delay: Duration::from_millis(20),
        }
    }
}

/// Handle to a running daemon server instance.
#[derive(Debug)]
pub struct DaemonHandle {
    pub socket_path: PathBuf,
    pub ws_url: Option<String>,
    pub ws_token: Option<String>,
    pub db_path: PathBuf,
    pub state: Arc<DaemonState>,
    shutdown_tx: watch::Sender<bool>,
    gateway: Option<GatewayHandle>,
    tasks: Vec<JoinHandle<()>>,
}

impl DaemonHandle {
    /// Obtain a clone of the shutdown signal sender so callers can trigger shutdown
    /// while awaiting `wait()`.
    #[must_use]
    pub fn shutdown_handle(&self) -> watch::Sender<bool> {
        self.shutdown_tx.clone()
    }

    /// Signal graceful shutdown and await all server listeners and the embedded local gateway.
    pub async fn shutdown(self) {
        self.state.auth_flow.cancel_all();
        self.state.setup_pty.shutdown_all();
        self.state.mcp_hub.shutdown_all().await;
        let _ = self.shutdown_tx.send(true);
        if let Some(gw) = self.gateway {
            gw.shutdown().await;
        }
        for task in self.tasks {
            let _ = task.await;
        }
    }

    /// Wait until the daemon exits (e.g. via `daemon.shutdown_for_upgrade` or signal).
    pub async fn wait(self) {
        for task in self.tasks {
            let _ = task.await;
        }
        self.state.auth_flow.cancel_all();
        self.state.setup_pty.shutdown_all();
        self.state.mcp_hub.shutdown_all().await;
        if let Some(gw) = self.gateway {
            gw.shutdown().await;
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("database error: {0}")]
    Db(#[from] legato_db::DbError),
    #[error("gateway error: {0}")]
    Gateway(#[from] legato_gateway::GatewayError),
    #[error("vault error: {0}")]
    Vault(#[from] legato_gateway::VaultError),
    #[error("rpc error: {0}")]
    Rpc(#[from] legato_protocol::RpcError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Start `legatod` with UDS listener, independent loopback AI gateway, and optional WS listener.
pub async fn start_server(config: DaemonConfig) -> Result<DaemonHandle, ServerError> {
    std::fs::create_dir_all(&config.home_dir)?;
    let store = Store::open(&config.db_path)?;
    let vault = Arc::new(ProviderVault::open(&config.home_dir)?);
    let gateway = start_gateway(vault).await?;
    let gateway_rt = Arc::clone(&gateway.runtime);

    let agents = Arc::new(AgentRegistry::discover(
        config.allow_mock_fallback,
        config.live_cli_execution,
        config.mock_chunk_delay,
        Some(Arc::clone(&gateway_rt)),
    ));

    let uds_listener = bind_uds(&config.socket_path)?;

    let (ws_listener, ws_url, ws_token) = if let Some(port) = config.ws_port {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let local_addr = listener.local_addr()?;
        let token = generate_ws_token();
        let url = format!("ws://127.0.0.1:{}/ws", local_addr.port());
        (Some(listener), Some(url), Some(token))
    } else {
        (None, None, None)
    };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let provider_changes = gateway_rt.vault.subscribe_config_changes();
    let state = DaemonState::new(
        store,
        Arc::clone(&agents),
        gateway_rt,
        DaemonRuntimeInfo {
            home_dir: config.home_dir.clone(),
            socket_path: config.socket_path.clone(),
            ws_url: ws_url.clone(),
            db_path: config.db_path.clone(),
        },
        shutdown_tx.clone(),
    )?;

    if config.live_cli_execution {
        let bg_agents = Arc::clone(&agents);
        let bg_state = Arc::clone(&state);
        tokio::spawn(async move {
            if let Ok(refreshed) = tokio::task::spawn_blocking(move || bg_agents.refresh()).await {
                for agent in refreshed {
                    bg_state
                        .run_engine
                        .emit(PushEvent::AgentStatusChanged(agent));
                }
            }
        });
    }

    let mut tasks = Vec::new();
    tasks.push(tokio::spawn(
        Arc::clone(&state.small_model).monitor(provider_changes, shutdown_rx.clone()),
    ));
    {
        let st = Arc::clone(&state);
        let sock = config.socket_path.clone();
        let rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            serve_uds(uds_listener, sock, st, rx).await;
        }));
    }

    if let (Some(listener), Some(token)) = (ws_listener, ws_token.clone()) {
        let st = Arc::clone(&state);
        let rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            serve_ws(listener, token, st, rx).await;
        }));
    }

    Ok(DaemonHandle {
        socket_path: config.socket_path,
        ws_url,
        ws_token,
        db_path: config.db_path,
        state,
        shutdown_tx,
        gateway: Some(gateway),
        tasks,
    })
}

fn generate_ws_token() -> String {
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
