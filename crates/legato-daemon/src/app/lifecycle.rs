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

use super::context::{DaemonRuntimeInfo, DaemonState};
use super::transport::{RpcDispatcher, bind_uds, serve_uds, serve_ws};
use crate::execution::AgentRegistry;
use crate::infra::memory_support::agents_md::spawn_agents_md_watcher;
use crate::infra::{OrchestrationError, OrchestrationStore};

/// Tracks every daemon-owned background task so shutdown is deterministic with zero orphan tasks.
#[derive(Debug, Default)]
pub(crate) struct TaskTracker {
    /// Cooperative tasks that listen to `shutdown_rx` and flush/clean up before exiting.
    cooperative: Vec<JoinHandle<()>>,
    /// Best-effort one-shot startup tasks (e.g. live CLI refresh) aborted immediately on shutdown.
    abort_on_shutdown: Vec<JoinHandle<()>>,
}

impl TaskTracker {
    pub(crate) fn track_cooperative(&mut self, handle: JoinHandle<()>) {
        self.cooperative.push(handle);
    }

    pub(crate) fn track_abortable(&mut self, handle: JoinHandle<()>) {
        self.abort_on_shutdown.push(handle);
    }

    pub(crate) async fn finish_all(&mut self) {
        for task in self.abort_on_shutdown.drain(..) {
            task.abort();
            let _ = task.await;
        }
        for task in self.cooperative.drain(..) {
            let _ = task.await;
        }
    }
}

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
        let home_dir = legato_client::default_home_dir();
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
    signal: (watch::Sender<bool>, watch::Receiver<bool>),
    gateway: Option<GatewayHandle>,
    tasks: TaskTracker,
}

impl DaemonHandle {
    /// Obtain a clone of the shutdown signal sender so callers (including OS signal handlers)
    /// can trigger graceful shutdown while awaiting `wait()`.
    #[must_use]
    pub fn shutdown_handle(&self) -> watch::Sender<bool> {
        self.signal.0.clone()
    }

    /// Signal graceful shutdown and run unified idempotent teardown.
    pub async fn shutdown(mut self) {
        self.teardown_once().await;
    }

    /// Wait until shutdown is triggered (e.g. via `daemon.shutdown_for_upgrade`, `SIGINT`, or `SIGTERM`),
    /// then execute the exact same unified teardown sequence.
    pub async fn wait(mut self) {
        let mut rx = self.shutdown_tx.subscribe();
        let signal = &mut self.signal.1;
        tokio::select! {
            _ = rx.wait_for(|v| *v) => {},
            _ = signal.wait_for(|v| *v) => {},
        }
        self.teardown_once().await;
    }

    /// Single deterministic teardown path shared by `shutdown()` and `wait()`.
    async fn teardown_once(&mut self) {
        // Keep transports and their in-flight workers alive until checkpoint capture.
        self.state.mcp_hub.drain_code().await;
        if let Err(err) = self.state.run_engine.drain(Duration::from_secs(15)).await {
            tracing::error!("shutdown checkpoint failed, recovery will retry at startup: {err}");
        }
        self.shutdown_tx.send_replace(true);
        self.state.auth_flow.cancel_all();
        self.state.setup_pty.shutdown_all();
        self.state.run_service.stop_title_tasks().await;
        self.state.mcp_hub.shutdown_all().await;
        self.tasks.finish_all().await;
        crate::execution::protocol::shutdown_warm_acp_pool().await;
        crate::execution::git_ops::shutdown_git_batch_readers();
        crate::execution::isolation::global_worktree_pool().shutdown_all();
        crate::execution::harness::global_harness_standby_pool().clear();
        if let Some(gw) = self.gateway.take() {
            gw.shutdown().await;
        }
        if self.socket_path.exists() {
            let _ = std::fs::remove_file(&self.socket_path);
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
    #[error("orchestration error: {0}")]
    Orchestration(#[from] OrchestrationError),
    #[error("rpc error: {0}")]
    Rpc(#[from] legato_protocol::RpcError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Start `legatod` with UDS listener, independent loopback AI gateway, and optional WS listener.
pub async fn start_server_with_dispatcher(
    config: DaemonConfig,
    dispatcher: RpcDispatcher,
) -> Result<DaemonHandle, ServerError> {
    std::fs::create_dir_all(&config.home_dir)?;
    let store = Store::open(&config.db_path)?;
    let vault = Arc::new(ProviderVault::open(&config.home_dir)?);
    let orchestration = Arc::new(OrchestrationStore::open(&config.home_dir)?);
    let gateway = start_gateway(vault).await?;
    let gateway_rt = Arc::clone(&gateway.runtime);

    let agents = Arc::new(AgentRegistry::discover(
        config.allow_mock_fallback,
        config.live_cli_execution,
        config.mock_chunk_delay,
        Some(Arc::clone(&gateway_rt)),
        Some(Arc::clone(&orchestration)),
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
    let (board_tx, board_rx) = tokio::sync::mpsc::unbounded_channel();
    let state = DaemonState::new(
        board_tx,
        store,
        Arc::clone(&agents),
        gateway_rt,
        orchestration,
        DaemonRuntimeInfo {
            home_dir: config.home_dir.clone(),
            socket_path: config.socket_path.clone(),
            ws_url: ws_url.clone(),
            db_path: config.db_path.clone(),
        },
        shutdown_tx.clone(),
    )?;

    let mut tasks = TaskTracker::default();

    if config.live_cli_execution {
        let bg_agents = Arc::clone(&agents);
        let bg_publisher = state.publisher.clone();
        tasks.track_abortable(tokio::spawn(async move {
            if let Ok(refreshed) = tokio::task::spawn_blocking(move || bg_agents.refresh()).await {
                for agent in refreshed {
                    bg_publisher.emit(PushEvent::AgentStatusChanged(agent));
                }
            }
        }));
    }

    tasks.track_cooperative(spawn_agents_md_watcher(
        state.store.clone(),
        state.publisher.clone(),
        shutdown_rx.clone(),
    ));
    tasks.track_cooperative(tokio::spawn(
        Arc::clone(&state.small_model).monitor(provider_changes, shutdown_rx.clone()),
    ));
    tasks.track_cooperative(tokio::spawn(crate::services::run_board::run(
        state.store.clone(),
        state.publisher.clone(),
        Arc::clone(&state.small_model),
        board_rx,
        crate::services::run_board::Runtime::new(
            state.board_tx.clone(),
            agents.clone(),
            state.gateway.clone(),
            &config.home_dir,
        ),
        shutdown_rx.clone(),
    )));
    tasks.track_cooperative(tokio::spawn(crate::services::stage_summary::run(
        Arc::clone(&state.thread_service),
        Arc::clone(&state.small_model),
        state.publisher.clone(),
        state.preview_demand.subscribe(),
        shutdown_rx.clone(),
        crate::services::stage_summary::cooldown(&config.home_dir),
    )));
    tasks.track_cooperative(spawn_memory_background_worker(
        Arc::clone(&state.memory_service),
        state.publisher.subscribe_durable(),
        shutdown_rx.clone(),
        config.live_cli_execution,
    ));
    tasks.track_cooperative(spawn_attention_outbox_retry_worker(
        Arc::clone(&state.attention_service),
        shutdown_rx.clone(),
    ));
    tasks.track_cooperative(spawn_process_tree_rss_guard(
        Arc::clone(&state.run_engine),
        state.publisher.clone(),
        shutdown_rx.clone(),
    ));
    tasks.track_cooperative(spawn_pool_maintenance_worker(shutdown_rx.clone()));
    tasks.track_cooperative(spawn_session_goals_patrol_worker(
        Arc::clone(&state.run_engine),
        state.store.clone(),
        state.publisher.clone(),
        shutdown_rx.clone(),
    ));
    tasks.track_cooperative(super::reconciler::spawn(
        Arc::clone(&state.run_service),
        state.publisher.clone(),
        shutdown_rx.clone(),
    ));
    tasks.track_cooperative(spawn_cron_scheduler_worker(
        Arc::clone(&state.run_service),
        state.store.clone(),
        shutdown_rx.clone(),
    ));
    #[cfg(target_os = "macos")]
    tasks.track_cooperative(spawn_active_run_sleep_guard(
        Arc::clone(&state.run_engine),
        shutdown_rx.clone(),
    ));

    {
        let st = Arc::clone(&state);
        let disp = Arc::clone(&dispatcher);
        let sock = config.socket_path.clone();
        let rx = shutdown_rx.clone();
        tasks.track_cooperative(tokio::spawn(async move {
            serve_uds(uds_listener, sock, st, disp, rx).await;
        }));
    }

    if let (Some(listener), Some(token)) = (ws_listener, ws_token.clone()) {
        let st = Arc::clone(&state);
        let disp = Arc::clone(&dispatcher);
        let rx = shutdown_rx.clone();
        tasks.track_cooperative(tokio::spawn(async move {
            serve_ws(listener, token, st, disp, rx).await;
        }));
    }

    Ok(DaemonHandle {
        socket_path: config.socket_path,
        ws_url,
        ws_token,
        db_path: config.db_path,
        state,
        shutdown_tx,
        signal: watch::channel(false),
        gateway: Some(gateway),
        tasks,
    })
}

fn generate_ws_token() -> String {
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// L4 cooperative background worker subscribing EXCLUSIVELY to durable `ThreadLedgerUpdated`
/// events (never woken by streaming bytes) with bounded concurrency = 2, plus periodic Dreaming ticks.
fn spawn_memory_background_worker(
    memory_service: Arc<crate::services::MemoryService>,
    mut events_rx: tokio::sync::broadcast::Receiver<(u64, PushEvent)>,
    mut shutdown_rx: watch::Receiver<bool>,
    use_small_model: bool,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let concurrency = Arc::new(tokio::sync::Semaphore::new(2));
        let mut inflight = tokio::task::JoinSet::new();
        let mut dreaming_interval = tokio::time::interval(Duration::from_secs(15 * 60));
        dreaming_interval.tick().await;
        loop {
            while inflight.try_join_next().is_some() {}
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                ev = events_rx.recv() => {
                    match ev {
                        Ok((_seq, PushEvent::ThreadLedgerUpdated(ledger))) => {
                            let sem = Arc::clone(&concurrency);
                            let svc = Arc::clone(&memory_service);
                            inflight.spawn(async move {
                                let Ok(_permit) = sem.acquire_owned().await else {
                                    return;
                                };
                                let _ = svc
                                    .extract_from_committed_ledger_with_mode(&ledger, use_small_model)
                                    .await;
                            });
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = dreaming_interval.tick() => {
                    if memory_service.settings_get().await.is_ok_and(|s| s.dreaming_enabled) {
                        let _ = memory_service
                            .run_dreaming(legato_protocol::MemoryRunDreamingParams::default())
                            .await;
                    }
                }
            }
        }
        inflight.abort_all();
        while inflight.join_next().await.is_some() {}
    })
}

/// L4 cooperative worker retrying pending/failed `attention_outbox` deliveries with bounded attempts.
fn spawn_attention_outbox_retry_worker(
    attention_service: Arc<crate::services::AttentionService>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    let _ = attention_service.retry_pending_outbox().await;
                }
            }
        }
    })
}

/// L4 cooperative 2-second process-tree RSS guard (`sysinfo`, zero `unsafe`):
/// monitors descendant processes of `legatod` and terminates any runaway child exceeding
/// `LEGATO_MAX_CHILD_RSS_MB` (default 8192 MiB) so a leaking subprocess never OOMs the Mac.
fn spawn_process_tree_rss_guard(
    run_engine: Arc<crate::execution::engine::RunEngine>,
    publisher: crate::infra::EventPublisher,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let max_child_mb: u64 = std::env::var("LEGATO_MAX_CHILD_RSS_MB")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|&mb| mb >= 512)
            .unwrap_or(8192);
        let max_child_bytes = max_child_mb.saturating_mul(1024 * 1024);
        let warn_total_bytes: u64 = 2 * 1024 * 1024 * 1024;
        let root_pid = sysinfo::Pid::from_u32(std::process::id());

        let mut sys = sysinfo::System::new();
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        interval.tick().await;

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    sys.refresh_processes_specifics(
                        sysinfo::ProcessesToUpdate::All,
                        true,
                        sysinfo::ProcessRefreshKind::nothing().with_memory(),
                    );
                    let mut descendants = std::collections::HashSet::new();
                    let mut frontier = vec![root_pid];
                    while let Some(parent_pid) = frontier.pop() {
                        for (pid, proc_info) in sys.processes() {
                            if proc_info.parent() == Some(parent_pid) && descendants.insert(*pid) {
                                frontier.push(*pid);
                            }
                        }
                    }

                    let mut total_bytes: u64 = 0;
                    for pid in descendants {
                        if let Some(proc_info) = sys.process(pid) {
                            let rss = proc_info.memory();
                            total_bytes = total_bytes.saturating_add(rss);
                            if rss > max_child_bytes {
                                tracing::warn!(
                                    pid = pid.as_u32(),
                                    rss_mb = rss / (1024 * 1024),
                                    limit_mb = max_child_mb,
                                    "terminating runaway descendant process exceeding RSS guard"
                                );
                                let _ = proc_info.kill();
                            }
                        }
                    }
                    let total_mb = total_bytes / (1024 * 1024);
                    let prev_mb = run_engine.resources().update_rss_mb(total_mb);
                    if total_mb.abs_diff(prev_mb) >= 64 {
                        let snap = run_engine.resource_guard_snapshot().await;
                        publisher.emit(PushEvent::ResourceGuardUpdated(snap));
                    }
                    if total_bytes > warn_total_bytes {
                        tracing::debug!(
                            total_rss_mb = total_mb,
                            "daemon descendant process tree memory elevated"
                        );
                    }
                }
            }
        }
    })
}

/// L4 deterministic 15s patrol checking active `SessionGoalConfig` rows once quiet for `silence_check_secs`.
fn spawn_session_goals_patrol_worker(
    run_engine: Arc<crate::execution::engine::RunEngine>,
    store: Store,
    publisher: crate::infra::EventPublisher,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    crate::execution::engine::subrun::patrol_active_session_goals(
                        &run_engine,
                        &store,
                        &publisher,
                    )
                    .await;
                }
            }
        }
    })
}

/// L4 cooperative Cron scheduler with slot-overwrite anti-pileup (at most 1 catch-up after wake)
/// and workspace Git fingerprint 0-token skip when nothing changed since the last run.
fn spawn_cron_scheduler_worker(
    run_service: Arc<crate::services::RunService>,
    store: Store,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    let now = chrono::Utc::now().timestamp_millis();
                    let Ok(workflows) = store.run_read(Store::list_workflows).await else {
                        continue;
                    };
                    for wf in workflows {
                        if !wf.schedule_enabled {
                            continue;
                        }
                        let Some(next_at) = wf.next_run_at else {
                            continue;
                        };
                        if next_at > now {
                            continue;
                        }
                        let Some(ws_id) = wf.workspace_id.clone() else {
                            continue;
                        };
                        // Slot-overwrite anti-pileup: immediately advance next_run_at past `now`.
                        if let Some(ref cron_expr) = wf.schedule_cron
                            && let Ok(upcoming) =
                                crate::infra::workflows::next_cron_run_ms(cron_expr, now)
                        {
                            let wfid = wf.id.clone();
                            let _ = store
                                .run_write(move |s| s.update_workflow_next_run(&wfid, Some(upcoming)))
                                .await;
                        }
                        let ws_id_lookup = ws_id.clone();
                        let Ok(ws) = store
                            .run_read(move |s| s.get_workspace(&ws_id_lookup))
                            .await
                        else {
                            continue;
                        };
                        // Zero-token fingerprint gate: compute git HEAD + status fingerprint.
                        let root_for_fp = ws.root_path.clone();
                        let current_fp = tokio::task::spawn_blocking(move || {
                            compute_workspace_cron_fingerprint(&root_for_fp)
                        })
                        .await
                        .unwrap_or_default();
                        let wfid_fp = wf.id.clone();
                        let (last_fp, skip_unchanged) = store
                            .run_read(move |s| s.get_workflow_last_fingerprint(&wfid_fp))
                            .await
                            .unwrap_or((None, true));
                        if skip_unchanged
                            && !current_fp.is_empty()
                            && last_fp.as_deref() == Some(current_fp.as_str())
                        {
                            continue;
                        }
                        let wfid_save = wf.id.clone();
                        let fp_save = current_fp.clone();
                        let _ = store
                            .run_write(move |s| s.set_workflow_last_fingerprint(&wfid_save, &fp_save))
                            .await;
                        let _ = run_service.trigger_scheduled_workflow(&wf, &ws).await;
                    }
                }
            }
        }
    })
}

fn compute_workspace_cron_fingerprint(root: &str) -> String {
    let head = std::process::Command::new("git")
        .args(["-C", root, "rev-parse", "HEAD"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let status = std::process::Command::new("git")
        .args(["-C", root, "status", "--porcelain=v1"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if head.is_empty() && status.is_empty() {
        return String::new();
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in head.as_bytes().iter().chain(b"|").chain(status.as_bytes()) {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// L4 cooperative maintenance worker pruning expired warm worktrees & standby harness slots.
fn spawn_pool_maintenance_worker(mut shutdown_rx: watch::Receiver<bool>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    let _ = tokio::task::spawn_blocking(|| {
                        crate::execution::isolation::global_worktree_pool().prune_stale();
                        crate::execution::harness::global_harness_standby_pool().maintain();
                    })
                    .await;
                }
            }
        }
    })
}

/// L4 cooperative macOS sleep-prevention guard: keeps `/usr/bin/caffeinate -i -w <pid>` alive
/// ONLY while `run_engine.active_run_count() > 0`, dropping it immediately when idle or shutting down.
#[cfg(target_os = "macos")]
fn spawn_active_run_sleep_guard(
    run_engine: Arc<crate::execution::engine::RunEngine>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut caffeinate: Option<tokio::process::Child> = None;
        let daemon_pid = std::process::id().to_string();
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        interval.tick().await;

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    let active = run_engine.active_run_count().await;
                    if active > 0 {
                        let needs_spawn = match caffeinate.as_mut() {
                            Some(child) => child.try_wait().ok().flatten().is_some(),
                            None => true,
                        };
                        if needs_spawn {
                            caffeinate = tokio::process::Command::new("/usr/bin/caffeinate")
                                .args(["-i", "-w", &daemon_pid])
                                .stdin(std::process::Stdio::null())
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .kill_on_drop(true)
                                .spawn()
                                .ok();
                        }
                        run_engine
                            .resources()
                            .set_caffeinate_active(caffeinate.is_some());
                    } else if let Some(mut child) = caffeinate.take() {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        run_engine.resources().set_caffeinate_active(false);
                    }
                }
            }
        }

        if let Some(mut child) = caffeinate.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    })
}
