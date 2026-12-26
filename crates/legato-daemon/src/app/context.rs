use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use legato_db::Store;
use legato_gateway::GatewayRuntime;
use legato_protocol::{
    CapabilityImportParams, CapabilityImportResult, CapabilityScanParams, CapabilityScanResult,
    DaemonStatus, ErrorCode, PROTOCOL_VERSION, PushEvent, RpcError,
};
use tokio::sync::{broadcast, watch};

use crate::capabilities::{self, McpHub, SkillHub};
use crate::execution::engine::RunEngine;
use crate::execution::terminal::TerminalManager;
use crate::execution::{AgentRegistry, AuthFlowManager, SetupPtyManager};
use crate::infra::{
    AttentionBus, BudgetGuard, EventPublisher, OrchestrationStore, SmallModel, SubRunDelegateBridge,
};
use crate::services::{
    AttentionService, IntentService, MemoryService, OrchestrationService, PatchService, RunService,
    ThreadService, WorkspaceService,
};

#[derive(Debug, Clone)]
pub struct DaemonRuntimeInfo {
    pub home_dir: PathBuf,
    pub socket_path: PathBuf,
    pub ws_url: Option<String>,
    pub db_path: PathBuf,
}

#[derive(Debug)]
pub struct DaemonState {
    pub store: Store,
    pub agents: Arc<AgentRegistry>,
    pub gateway: Arc<GatewayRuntime>,
    pub orchestration: Arc<OrchestrationStore>,
    pub publisher: EventPublisher,
    pub(crate) board_tx: crate::services::run_board::Sender,
    pub(crate) preview_demand: watch::Sender<usize>,
    pub attention: Arc<AttentionBus>,
    pub budget_guard: Arc<BudgetGuard>,
    pub skill_hub: Arc<SkillHub>,
    pub mcp_hub: Arc<McpHub>,
    pub small_model: Arc<SmallModel>,
    pub auth_flow: Arc<AuthFlowManager>,
    pub setup_pty: Arc<SetupPtyManager>,
    pub run_engine: Arc<RunEngine>,
    pub terminals: Arc<TerminalManager>,
    pub events_tx: broadcast::Sender<(u64, PushEvent)>,
    pub shutdown_tx: watch::Sender<bool>,
    pub runtime_info: DaemonRuntimeInfo,
    pub started_at: Instant,

    // Domain service facades (single source of truth for RPC and built-in MCP tools)
    pub thread_service: Arc<ThreadService>,
    pub workspace_service: Arc<WorkspaceService>,
    pub patch_service: Arc<PatchService>,
    pub run_service: Arc<RunService>,
    pub attention_service: Arc<AttentionService>,
    pub memory_service: Arc<MemoryService>,
    pub intent_service: Arc<IntentService>,
    pub orchestration_service: Arc<OrchestrationService>,
}

impl DaemonState {
    pub(crate) fn new(
        board_tx: crate::services::run_board::Sender,
        store: Store,
        agents: Arc<AgentRegistry>,
        gateway: Arc<GatewayRuntime>,
        orchestration: Arc<OrchestrationStore>,
        runtime_info: DaemonRuntimeInfo,
        shutdown_tx: watch::Sender<bool>,
    ) -> Result<Arc<Self>, RpcError> {
        let (events_tx, _) = broadcast::channel(1024);
        let publisher = EventPublisher::new(store.clone(), events_tx.clone());
        crate::services::run_board::connect_inputs(&publisher, board_tx.clone());
        let attention = Arc::new(AttentionBus::new(store.clone(), publisher.clone()));
        let budget_guard = Arc::new(BudgetGuard::new(
            store.clone(),
            publisher.clone(),
            Arc::clone(&attention),
        ));
        // Reconcile non-terminal blocking items, interrupted runs, discussions, worktree leases,
        // and orphan worktree directories after restart / hot upgrade before accepting RPCs (G12).
        let _ = attention.reconcile_on_startup();
        store.reconcile_interrupted_runs()?;
        let mut retained = crate::execution::engine::capture_interrupted_runs(
            &store,
            &runtime_info.home_dir,
            &attention,
        )?;
        let _ = store.reconcile_interrupted_discussions();
        let _ = store.reconcile_interrupted_worktree_leases();
        if let Ok(all_leases) = store.list_all_worktree_leases() {
            retained.extend(
                all_leases
                    .into_iter()
                    .filter(|l| {
                        matches!(
                            l.status,
                            legato_protocol::WorktreeLeaseStatus::AwaitingDecision
                                | legato_protocol::WorktreeLeaseStatus::ParkedInDiscuss
                                | legato_protocol::WorktreeLeaseStatus::Running
                                | legato_protocol::WorktreeLeaseStatus::Fusing
                        )
                    })
                    .map(|l| PathBuf::from(l.worktree_path)),
            );
            let _ = crate::execution::isolation::reconcile_orphan_worktree_dirs(
                &runtime_info.home_dir,
                &retained,
            );
        }

        // Hydrate any user-registered custom ACP harnesses from SQLite into the live AgentRegistry.
        if let Ok(custom_specs) = store.list_custom_acp_harnesses() {
            agents.sync_custom_acp_harnesses(&custom_specs);
        }

        // L0 SmallModel initialized before L1/L2 so RunEngine & services receive it strictly downwards.
        let small_model = Arc::new(SmallModel::new(
            Arc::clone(&gateway),
            runtime_info.home_dir.clone(),
            if agents.is_live_cli_enabled() {
                agents.binary_path_for("codex")
            } else {
                None
            },
        ));

        // Construct core domain services first so McpHub's built-in tools reuse the exact same
        // service facades without any circular dependency.
        let thread_service = Arc::new(ThreadService::new(
            store.clone(),
            publisher.clone(),
            Arc::clone(&small_model),
        ));
        let patch_service = Arc::new(PatchService::new(
            store.clone(),
            publisher.clone(),
            Arc::clone(&small_model),
        ));
        let memory_service = Arc::new(MemoryService::new(
            store.clone(),
            publisher.clone(),
            Arc::clone(&small_model),
        ));
        let intent_service = Arc::new(IntentService::new(
            store.clone(),
            Arc::clone(&agents),
            Arc::clone(&small_model),
        ));

        let skill_hub = SkillHub::new(&runtime_info.home_dir, store.clone(), publisher.clone())
            .map_err(|err| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed to initialize SkillHub: {err}"),
                )
            })?;
        let mcp_hub = McpHub::open(
            &runtime_info.home_dir,
            crate::capabilities::mcp::McpHubDeps {
                db: store.clone(),
                gateway: Arc::clone(&gateway),
                attention: Arc::clone(&attention),
                skill_hub: Arc::clone(&skill_hub),
                threads: Arc::clone(&thread_service),
                patches: Arc::clone(&patch_service),
                memories: Arc::clone(&memory_service),
            },
        )?;

        let registry = Arc::clone(&agents);
        mcp_hub.set_list_changed_lookup(Arc::new(move |id: &str| {
            registry
                .info_for(id)
                .is_some_and(|info| info.capabilities.mcp_list_changed)
        }));

        let run_engine = Arc::new(RunEngine::new(
            store.clone(),
            Arc::clone(&agents),
            Arc::clone(&small_model),
            runtime_info.home_dir.clone(),
            runtime_info.socket_path.clone(),
            publisher.clone(),
            Arc::clone(&attention),
            Arc::clone(&budget_guard),
            Arc::clone(&mcp_hub) as Arc<dyn crate::infra::RunCapabilityBridge>,
        ));
        // L0 dependency inversion: attach RunEngine to L3 McpHub strictly via Weak pointer
        // so `legato_delegate` works with ZERO L3->L1 compile dependency and ZERO Arc cycles!
        mcp_hub.attach_delegate_bridge(
            Arc::downgrade(&run_engine) as std::sync::Weak<dyn SubRunDelegateBridge>
        );
        let auth_flow = Arc::new(AuthFlowManager::new(publisher.clone()));
        let setup_pty = Arc::new(SetupPtyManager::with_attention(
            publisher.clone(),
            Arc::clone(&attention),
        ));
        let terminals = Arc::new(TerminalManager::new(publisher.clone()));

        let workspace_service = Arc::new(WorkspaceService::new(
            store.clone(),
            runtime_info.home_dir.clone(),
            publisher.clone(),
            Arc::clone(&terminals),
            Arc::clone(&run_engine),
        ));
        let run_service = Arc::new(RunService::new(
            store.clone(),
            publisher.clone(),
            Arc::clone(&run_engine),
            Arc::clone(&thread_service),
        ));
        let attention_service = Arc::new(AttentionService::new(
            Arc::clone(&attention),
            store.clone(),
            Arc::clone(&run_engine),
            Arc::clone(&run_service),
        ));
        let orchestration_service = Arc::new(OrchestrationService::new(
            store.clone(),
            Arc::clone(&agents),
            Arc::clone(&gateway),
            Arc::clone(&orchestration),
            publisher.clone(),
            Arc::clone(&auth_flow),
            Arc::clone(&setup_pty),
            Arc::clone(&budget_guard),
            Arc::clone(&run_engine),
        ));

        Ok(Arc::new(Self {
            store,
            agents,
            small_model,
            gateway,
            orchestration,
            publisher,
            attention,
            budget_guard,
            skill_hub,
            mcp_hub,
            auth_flow,
            setup_pty,
            run_engine,
            terminals,
            events_tx,
            board_tx,
            preview_demand: watch::channel(0).0,
            shutdown_tx,
            runtime_info,
            started_at: Instant::now(),
            thread_service,
            workspace_service,
            patch_service,
            run_service,
            attention_service,
            memory_service,
            intent_service,
            orchestration_service,
        }))
    }

    pub async fn status(&self) -> DaemonStatus {
        let active_runs = self.run_engine.active_run_count().await;
        let (pending_approvals, unread_activity) = self
            .store
            .run_read(|s| {
                Ok((
                    s.count_actionable_attention().unwrap_or(0),
                    s.count_unread_activity().unwrap_or(0),
                ))
            })
            .await
            .unwrap_or((0, 0));
        let latest_event_seq = self.publisher.latest_seq();
        DaemonStatus {
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol_version: PROTOCOL_VERSION,
            pid: std::process::id(),
            socket_path: self.runtime_info.socket_path.display().to_string(),
            ws_url: self.runtime_info.ws_url.clone(),
            db_path: self.runtime_info.db_path.display().to_string(),
            uptime_secs: self.started_at.elapsed().as_secs(),
            active_runs,
            pending_approvals,
            unread_activity,
            latest_event_seq,
            ready_agents: self.agents.count_ready(),
        }
    }

    /// Unified read-only capability scan across all 7 Harnesses (global + project) for both MCPs and Skills.
    pub async fn scan_capabilities(
        &self,
        params: CapabilityScanParams,
        user_home_override: Option<&Path>,
    ) -> CapabilityScanResult {
        capabilities::scan_capabilities(&self.mcp_hub, &self.skill_hub, params, user_home_override)
            .await
    }

    /// Unified batch import for selected native/project MCP servers and Skills.
    pub async fn import_capabilities(
        &self,
        params: CapabilityImportParams,
        user_home_override: Option<&Path>,
    ) -> Result<CapabilityImportResult, RpcError> {
        capabilities::import_capabilities(
            &self.mcp_hub,
            &self.skill_hub,
            params,
            user_home_override,
        )
        .await
    }
}
