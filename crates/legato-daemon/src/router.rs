use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use legato_db::{Store, estimate_memory_tokens};
use legato_gateway::{
    AgentGatewayBinding, GatewayRuntime, HealthState as GwHealthState, ProviderRecord,
    ProviderView, RoutingGroupRecord, RoutingMember as GwRoutingMember,
    RoutingStrategy as GwRoutingStrategy, WireProtocol as GwWireProtocol, builtin_presets,
    extract_host,
};
use legato_protocol::{
    AgentAuthCancelParams, AgentAuthCancelResult, AgentAuthStartParams, AgentAuthStartResult,
    AgentBinding, AgentBindingEntry, AgentBindingSetParams, AgentBindingsResult,
    AgentCliSyncParams, AgentCliSyncResult, AgentListResult, AgentSelection, AgentSetupParams,
    AgentSetupResult, AttentionAskParams, AttentionDecisionAction, AttentionGetParams,
    AttentionKind, AttentionListParams, AttentionMarkReadParams, AttentionResolveParams,
    AttentionRetrySummaryParams, AttentionStatus, AutoRoutingGetResult, AutoRoutingPreviewParams,
    AutoRoutingResetCooldownParams, AutoRoutingSetParams, CapabilityConflictAction,
    CapabilityImportParams, CapabilityImportResult, CapabilityKind, CapabilityScanParams,
    CapabilityScanResult, CapabilityScopeSetParams, CapabilityScopeSetResult, CapabilitySyncState,
    DaemonHelloParams, DaemonHelloResult,
    DaemonStatus, EntityReference, ErrorCode, EventsReplayParams, FailoverOfferEvent, FuseStrategy, GatewayStatus, GatewayWireProtocol, GitCommitParams,
    GitFetchForgeParams, GitGenerateCommitParams, GitPushParams, GitStageParams, GitStatusParams,
    IsolationMode, LocalEnginesResult, McpAuditListParams, McpBridgeRpcParams, McpBridgeRpcResult,
    McpCapabilityScope, McpConfirmStdioParams, McpDeleteParams, McpImportJsonParams, McpListParams,
    McpOAuthRevokeParams, McpOAuthStartParams, McpParseJsonParams, McpScanNativeParams,
    McpSetScopeParams, McpSetStrictModeParams, McpSetToolPolicyParams, McpTestParams,
    McpToolsParams, McpUpsertParams, MemoryDeleteParams, MemoryDeleteResult,
    MemoryExportToCliParams, MemoryImportApplyParams, MemoryImportApplyResult, MemoryImportScanParams, MemoryImportScanResult, MemoryKind,
    MemoryListParams, MemoryListResult, MemoryPreviewInjectionParams,
    MemoryResolveSuggestionParams, MemoryRevisionsParams, MemoryRevisionsResult, MemoryScope,
    MemorySource, MemoryState, MemoryStorage, MemoryUndoParams, MemoryUndoResult,
    MemoryUpdatedEvent, MemoryUpsertParams, NoteDeliveryMode, PROTOCOL_VERSION,
    PatchApplyHunksParams,
    PatchApplyParams, PatchCommentParams, PatchDispatchFixParams, PatchGetDiffParams,
    PatchGetDiffResult, PatchRevertParams, PatchVerifyParams, ProjectCreateParams,
    ProviderConfigView, ProviderDeleteParams, ProviderDeleteResult, ProviderHealthInfo,
    ProviderHealthState, ProviderListResult, ProviderPresetInfo, ProviderPresetsResult,
    ProviderResetHealthParams, ProviderTestParams, ProviderTestResult, ProviderUpsertParams,
    PushEvent, ReferenceKind, RoutingDeleteParams, RoutingDeleteResult, RoutingGroupInfo,
    RoutingListResult, RoutingMemberInfo, RoutingStrategy, RoutingUpsertParams, RpcError,
    RpcRequest, RpcResponse, RuleCategory, RuleDeleteParams, RuleDeleteResult, RuleListParams,
    RuleListResult, RulePromoteFromRunParams, RuleUpsertParams, RunCancelParams, RunCancelResult,
    RunCrossDiscussParams, RunFuseParams, RunFuseResult, RunHandoffContinueParams,
    RunInviteAgentParams, RunShape, RunStartParams, SetupAction, SetupPtyAckResult,
    SetupPtyCloseParams, SetupPtyResizeParams, SetupPtyStartParams, SetupPtyWriteParams,
    ShutdownForUpgradeParams, ShutdownForUpgradeResult, SkillDeleteParams, SkillHistoryParams,
    SkillInstallParams, SkillListParams, SkillPreviewParams, SkillReadParams, SkillRollbackParams,
    SkillSaveParams, SkillSetScopeParams, SkillSourceKind, SkillUpdateParams, SnapshotListParams,
    SnapshotListResult,
    SnapshotRestoreParams, TerminalListParams, TerminalListResult, TerminalRunParams,
    TerminalTroubleshootParams, ThreadCreateParams, ThreadGetParams, ThreadListParams,
    ThreadListResult, ThreadSearchParams, ThreadSearchResult, ThreadSnapshot, WorkflowDef,
    WorkflowListResult, WorkflowRenderYamlParams, WorkflowRenderYamlResult, WorkflowSaveParams,
    WorkflowSaveRepoParams, WorkflowSaveRepoResult, WorkflowTemplatesParams,
    WorkflowTemplatesResult, WorkflowValidateParams, WorkflowValidateResult, WorkspaceCreateParams,
    WorkspaceListFilesParams, WorkspaceListFilesResult, WorkspaceListResult,
    WorkspaceOpenExternalParams, WorkspaceOpenExternalResult, WorkspaceReadFileParams,
    WorkspaceReadFileResult, WorkspaceWriteFileParams, WorkspaceWriteFileResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

use crate::adapter::{AgentRegistry, run_setup_command_streaming};
use crate::attention_bus::{AttentionBus, EventPublisher, ExternalDeliveryFn};
use crate::auth_flow::{AuthFlowManager, SetupPtyManager};
use crate::auto_routing::{
    from_gw_auto_routing, from_gw_cooldown, from_gw_local_engine, resolve_auto_route,
    to_gw_auto_routing,
};
use crate::context_spine::{RULES_TOKEN_WARNING_THRESHOLD, preview_memory_injection};
use crate::diff_hunks::{extract_file_diff_section, parse_unified_diff};
use crate::git_ops::{
    git_commit, git_fetch_forge_context, git_generate_commit_message, git_push, git_stage_paths,
    git_status,
};
use crate::isolation::{
    apply_patch_hunks_to_workspace, apply_patch_to_workspace, open_in_external_editor,
    read_safe_workspace_file, restore_snapshot, revert_patch_in_workspace, verify_patch_command,
    write_safe_workspace_file,
};
use crate::mcp_hub::McpHub;
use crate::memory_sync::{
    export_memory_to_cli, flush_workspace_shared_rules_to_disk, scan_import_candidates,
    spawn_agents_md_watcher, sync_workspace_from_agents_md,
};
use crate::run_engine::RunEngine;
use crate::skill_hub::SkillHub;
use crate::sandbox::list_safe_workspace_files;
use crate::small_model::SmallModel;
use crate::terminal::{TerminalManager, redact_secrets};
use crate::workflows::{list_workflow_templates, next_cron_run_ms, save_repo_workflow};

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
    pub publisher: EventPublisher,
    pub attention: Arc<AttentionBus>,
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
}

impl DaemonState {
    pub fn new(
        store: Store,
        agents: Arc<AgentRegistry>,
        gateway: Arc<GatewayRuntime>,
        runtime_info: DaemonRuntimeInfo,
        shutdown_tx: watch::Sender<bool>,
    ) -> Result<Arc<Self>, RpcError> {
        let (events_tx, _) = broadcast::channel(1024);
        let publisher = EventPublisher::new(store.clone(), events_tx.clone());
        let attention = Arc::new(AttentionBus::new(store.clone(), publisher.clone()));
        // Reconcile non-terminal blocking items after restart / hot upgrade before accepting RPCs.
        let _ = attention.reconcile_on_startup();

        let skill_hub = SkillHub::new(
            &runtime_info.home_dir,
            store.clone(),
            publisher.clone(),
        )
        .map_err(|err| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("failed to initialize SkillHub: {err}"),
            )
        })?;
        let mcp_hub = McpHub::open(
            &runtime_info.home_dir,
            store.clone(),
            Arc::clone(&gateway),
            Arc::clone(&attention),
            Arc::clone(&skill_hub),
        )?;

        let run_engine = Arc::new(RunEngine::new(
            store.clone(),
            Arc::clone(&agents),
            runtime_info.home_dir.clone(),
            runtime_info.socket_path.clone(),
            publisher.clone(),
            Arc::clone(&attention),
            Arc::clone(&mcp_hub),
        ));
        let auth_flow = Arc::new(AuthFlowManager::new(publisher.clone()));
        let setup_pty = Arc::new(SetupPtyManager::new(publisher.clone()));
        let terminals = Arc::new(TerminalManager::new(publisher.clone()));
        spawn_agents_md_watcher(store.clone(), publisher.clone(), shutdown_tx.subscribe());
        Ok(Arc::new(Self {
            store,
            agents,
            small_model: Arc::new(SmallModel::new(
                Arc::clone(&gateway),
                runtime_info.home_dir.clone(),
            )),
            gateway,
            publisher,
            attention,
            skill_hub,
            mcp_hub,
            auth_flow,
            setup_pty,
            run_engine,
            terminals,
            events_tx,
            shutdown_tx,
            runtime_info,
            started_at: Instant::now(),
        }))
    }

    pub async fn status(&self) -> DaemonStatus {
        let active_runs = self.run_engine.active_run_count().await;
        let pending_approvals = self.store.count_actionable_attention().unwrap_or(0);
        let unread_activity = self.store.count_unread_activity().unwrap_or(0);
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

    pub async fn dispatch(self: &Arc<Self>, req: RpcRequest) -> RpcResponse {
        let id = req.id.clone();
        match self.dispatch_inner(&req.method, req.params).await {
            Ok(result) => RpcResponse::ok(id, result),
            Err(err) => RpcResponse::err(id, err),
        }
    }

    async fn dispatch_inner(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        match method {
            "daemon.hello" => {
                let p: DaemonHelloParams = decode_params(params)?;
                if p.protocol_version != PROTOCOL_VERSION {
                    return Err(RpcError::new(
                        ErrorCode::ProtocolMismatch,
                        format!(
                            "client protocol v{} incompatible with daemon protocol v{PROTOCOL_VERSION}",
                            p.protocol_version
                        ),
                    ));
                }
                let status = self.status().await;
                encode_result(DaemonHelloResult {
                    compatible: true,
                    daemon_version: status.daemon_version.clone(),
                    protocol_version: PROTOCOL_VERSION,
                    status,
                })
            }
            "daemon.status" => encode_result(self.status().await),
            "daemon.shutdown_for_upgrade" => {
                let p: ShutdownForUpgradeParams = if params.is_null() {
                    ShutdownForUpgradeParams::default()
                } else {
                    decode_params(params)?
                };
                let grace = Duration::from_millis(p.grace_period_ms.unwrap_or(2_000).min(15_000));
                let drained_runs = self.run_engine.drain(grace).await;
                let shutdown_tx = self.shutdown_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    let _ = shutdown_tx.send(true);
                });
                encode_result(ShutdownForUpgradeResult {
                    accepted: true,
                    drained_runs,
                })
            }
            "workspace.list" => {
                let workspaces = self.store.list_workspaces().map_err(RpcError::from)?;
                let projects = self.store.list_projects(None).map_err(RpcError::from)?;
                encode_result(WorkspaceListResult {
                    workspaces,
                    projects,
                })
            }
            "workspace.create" => {
                let p: WorkspaceCreateParams = decode_params(params)?;
                if p.name.trim().is_empty() || p.root_path.trim().is_empty() {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "workspace name and root_path are required",
                    ));
                }
                let ws = self
                    .store
                    .create_workspace(&p.name, &p.root_path, p.mode, p.default_isolation)
                    .map_err(RpcError::from)?;
                encode_result(ws)
            }
            "workspace.list_files" => {
                let p: WorkspaceListFilesParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let root = PathBuf::from(ws.root_path);
                let query = p.query;
                let limit = usize::try_from(p.limit.unwrap_or(50)).unwrap_or(50);
                let files = tokio::task::spawn_blocking(move || {
                    list_safe_workspace_files(&root, query.as_deref(), limit)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
                encode_result(WorkspaceListFilesResult { files })
            }
            "workspace.read_file" => {
                let p: WorkspaceReadFileParams = decode_params(params)?;
                let base = self
                    .resolve_workspace_or_worktree(&p.workspace_id, p.worktree_path.as_deref())?;
                let rel = p.rel_path.clone();
                let content =
                    tokio::task::spawn_blocking(move || read_safe_workspace_file(&base, &rel))
                        .await
                        .map_err(|err| {
                            RpcError::new(ErrorCode::InternalError, err.to_string())
                        })??;
                encode_result(WorkspaceReadFileResult {
                    rel_path: p.rel_path,
                    content,
                })
            }
            "workspace.write_file" => {
                let p: WorkspaceWriteFileParams = decode_params(params)?;
                let base = self
                    .resolve_workspace_or_worktree(&p.workspace_id, p.worktree_path.as_deref())?;
                let rel = p.rel_path.clone();
                let body = p.content;
                let bytes_written = tokio::task::spawn_blocking(move || {
                    write_safe_workspace_file(&base, &rel, &body)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                encode_result(WorkspaceWriteFileResult {
                    rel_path: p.rel_path,
                    bytes_written,
                })
            }
            "workspace.open_external" => {
                let p: WorkspaceOpenExternalParams = decode_params(params)?;
                let base = self
                    .resolve_workspace_or_worktree(&p.workspace_id, p.worktree_path.as_deref())?;
                let target = match &p.rel_path {
                    Some(rel) if !rel.trim().is_empty() => base.join(rel),
                    _ => base,
                };
                let target_str = target.display().to_string();
                let editor = p.editor;
                let line = p.line;
                let launched = tokio::task::spawn_blocking(move || {
                    open_in_external_editor(editor, &target, line)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                encode_result(WorkspaceOpenExternalResult {
                    launched,
                    target_path: target_str,
                })
            }
            "project.create" => {
                let p: ProjectCreateParams = decode_params(params)?;
                let proj = self
                    .store
                    .create_project(
                        &p.workspace_id,
                        &p.name,
                        &p.path,
                        p.git_remote.as_deref(),
                        p.default_branch.as_deref(),
                    )
                    .map_err(RpcError::from)?;
                encode_result(proj)
            }
            "thread.list" => {
                let p: ThreadListParams = if params.is_null() {
                    ThreadListParams::default()
                } else {
                    decode_params(params)?
                };
                let threads = self
                    .store
                    .list_threads(p.workspace_id.as_deref(), p.include_archived)
                    .map_err(RpcError::from)?;
                encode_result(ThreadListResult { threads })
            }
            "thread.create" => {
                let p: ThreadCreateParams = decode_params(params)?;
                let title = if p.title.trim().is_empty() {
                    "Untitled Thread"
                } else {
                    p.title.trim()
                };
                let thread = self
                    .store
                    .create_thread(&p.workspace_id, p.project_id.as_deref(), title, p.mode)
                    .map_err(RpcError::from)?;
                self.run_engine
                    .emit(PushEvent::ThreadUpdated(thread.clone()));
                encode_result(thread)
            }
            "thread.get" => {
                let p: ThreadGetParams = decode_params(params)?;
                let thread = self
                    .store
                    .get_thread(&p.thread_id)
                    .map_err(RpcError::from)?;
                let messages = self
                    .store
                    .list_messages(&p.thread_id)
                    .map_err(RpcError::from)?;
                let runs = self.store.list_runs(&p.thread_id).map_err(RpcError::from)?;
                let nodes = self
                    .store
                    .list_run_nodes_for_thread(&p.thread_id)
                    .map_err(RpcError::from)?;
                let patches = self
                    .store
                    .list_patches(&p.thread_id)
                    .map_err(RpcError::from)?;
                let attention_items = self
                    .store
                    .list_attention_items(&AttentionListParams {
                        thread_id: Some(p.thread_id.clone()),
                        include_resolved: true,
                        ..Default::default()
                    })
                    .map_err(RpcError::from)?;
                encode_result(ThreadSnapshot {
                    thread,
                    messages,
                    runs,
                    nodes,
                    patches,
                    attention_items,
                })
            }
            "thread.search" => {
                let p: ThreadSearchParams = decode_params(params)?;
                let hits = self
                    .store
                    .search_messages(&p.query, p.limit.unwrap_or(20))
                    .map_err(RpcError::from)?;
                encode_result(ThreadSearchResult { hits })
            }
            "run.start" => {
                let p: RunStartParams = decode_params(params)?;
                let result = self.run_engine.start_run(p).await?;
                encode_result(result)
            }
            "run.cancel" => {
                let p: RunCancelParams = decode_params(params)?;
                let status = self.run_engine.cancel_run(&p.run_id).await?;
                encode_result(RunCancelResult {
                    run_id: p.run_id,
                    status,
                })
            }
            "run.handoff_continue" => {
                let p: RunHandoffContinueParams = decode_params(params)?;
                let result = self.run_engine.handoff_continue(p).await?;
                encode_result(result)
            }
            "run.cross_discuss" => {
                let p: RunCrossDiscussParams = decode_params(params)?;
                let source_run = self
                    .store
                    .get_run(&p.source_run_id)
                    .map_err(RpcError::from)?;
                let source_nodes = self
                    .store
                    .list_run_nodes_for_run(&p.source_run_id)
                    .map_err(RpcError::from)?;
                let source_patches = self
                    .store
                    .list_patches_for_run(&p.source_run_id)
                    .map_err(RpcError::from)?;

                let agents = if !p.agents.is_empty() {
                    p.agents
                } else {
                    source_nodes
                        .iter()
                        .filter_map(|n| {
                            n.agent_id.as_ref().map(|aid| AgentSelection {
                                agent_id: aid.clone(),
                                model: n.model.clone(),
                                reasoning_effort: None,
                                role_tag: Some(n.label.clone()),
                                binding_override: None,
                            })
                        })
                        .collect()
                };

                let mut dossier = String::new();
                dossier.push_str("Cross-critique the independent candidate solutions below, identify concrete pros/cons, and converge on the strongest plan.\n\n");
                if let Some(focus) = &p.focus_prompt
                    && !focus.trim().is_empty()
                {
                    dossier.push_str(&format!("Focus: {}\n\n", focus.trim()));
                }
                dossier.push_str(&format!("Original task: {}\n\n", source_run.prompt));
                for node in &source_nodes {
                    let excerpt: String = node.output_md.chars().take(800).collect();
                    dossier.push_str(&format!("### {}\n{}\n\n", node.label, excerpt));
                }
                for patch in &source_patches {
                    dossier.push_str(&format!(
                        "- Patch `{}` ({}): {}\n",
                        patch.title, patch.id, patch.summary
                    ));
                }

                let refs: Vec<EntityReference> = source_patches
                    .iter()
                    .map(|patch| EntityReference {
                        kind: ReferenceKind::Patch,
                        id: patch.id.clone(),
                        label: patch.title.clone(),
                    })
                    .collect();

                let result = self
                    .run_engine
                    .start_run(RunStartParams {
                        thread_id: source_run.thread_id,
                        prompt: dossier,
                        shape: RunShape::Discuss,
                        agents,
                        isolation_mode: IsolationMode::ReadOnly,
                        workflow_yaml: None,
                        workflow_def_id: None,
                        permission_mode: None,
                        references: refs,
                        excluded_memory_ids: Vec::new(),
                    })
                    .await?;
                encode_result(result)
            }
            "run.invite_agent" => {
                let p: RunInviteAgentParams = decode_params(params)?;
                let source_run = self
                    .store
                    .get_run(&p.source_run_id)
                    .map_err(RpcError::from)?;
                let prompt = p
                    .prompt
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| source_run.prompt.clone());
                let result = self
                    .run_engine
                    .start_run(RunStartParams {
                        thread_id: source_run.thread_id,
                        prompt,
                        shape: RunShape::Single,
                        agents: vec![p.agent],
                        isolation_mode: source_run.isolation_mode,
                        workflow_yaml: None,
                        workflow_def_id: None,
                        permission_mode: None,
                        references: vec![],
                        excluded_memory_ids: Vec::new(),
                    })
                    .await?;
                encode_result(result)
            }
            "run.fuse" => {
                let p: RunFuseParams = decode_params(params)?;
                let result = self.handle_run_fuse(p).await?;
                encode_result(result)
            }
            "attention.list" => {
                let p: AttentionListParams = if params.is_null() {
                    AttentionListParams::default()
                } else {
                    decode_params(params)?
                };
                encode_result(self.attention.list(&p)?)
            }
            "attention.get" => {
                let p: AttentionGetParams = decode_params(params)?;
                encode_result(self.attention.get(&p.item_id)?)
            }
            "attention.resolve" => {
                let p: AttentionResolveParams = decode_params(params)?;
                let state = Arc::clone(self);
                let external: ExternalDeliveryFn = Box::new(move |item, decision| {
                    let st = Arc::clone(&state);
                    Box::pin(async move { st.deliver_external_attention(item, decision).await })
                });
                let result = self.attention.resolve(p, Some(external)).await?;

                // If delivery succeeded and the user's supplementary note could not be sent inline
                // with the protocol response, dispatch/queue it as the next user message in the thread.
                if !result.conflict
                    && !result.idempotent_replay
                    && result.item.status == AttentionStatus::Resolved
                    && let Some(dec) = &result.item.decision
                    && dec.note_delivery == NoteDeliveryMode::QueuedAsNextMessage
                    && let Some(note) = dec.note.as_deref()
                    && !note.trim().is_empty()
                {
                    self.run_engine
                        .enqueue_supplementary_note(
                            &result.item.thread_id,
                            note.to_owned(),
                            result.item.agent_id.clone(),
                            None,
                        )
                        .await;
                }
                encode_result(result)
            }
            "attention.ask" => {
                let p: AttentionAskParams = decode_params(params)?;
                encode_result(self.run_engine.ask_followup(p).await?)
            }
            "attention.mark_read" => {
                let p: AttentionMarkReadParams = decode_params(params)?;
                encode_result(self.attention.mark_read(&p.item_ids)?)
            }
            "attention.retry_summary" => {
                let p: AttentionRetrySummaryParams = decode_params(params)?;
                encode_result(self.run_engine.retry_item_summary(&p.item_id).await?)
            }
            "events.replay" => {
                let p: EventsReplayParams = if params.is_null() {
                    EventsReplayParams::default()
                } else {
                    decode_params(params)?
                };
                let limit = usize::try_from(p.limit.unwrap_or(500)).unwrap_or(500);
                let replay = self
                    .store
                    .replay_push_events(p.since_seq, limit)
                    .map_err(RpcError::from)?;
                encode_result(replay)
            }
            "rule.list" => {
                let p: RuleListParams = if params.is_null() {
                    RuleListParams::default()
                } else {
                    decode_params(params)?
                };
                let rules = self
                    .store
                    .list_rules(p.scope, p.scope_id.as_deref())
                    .map_err(RpcError::from)?;
                encode_result(RuleListResult { rules })
            }
            "rule.upsert" => {
                let p: RuleUpsertParams = decode_params(params)?;
                let rule = self
                    .store
                    .upsert_rule(
                        p.id.as_deref(),
                        p.scope,
                        p.scope_id.as_deref(),
                        p.category,
                        &p.title,
                        &p.content_md,
                        p.pinned,
                        None,
                    )
                    .map_err(RpcError::from)?;
                encode_result(rule)
            }
            "rule.promote_from_run" => {
                let p: RulePromoteFromRunParams = decode_params(params)?;
                let run = self.store.get_run(&p.run_id).map_err(RpcError::from)?;
                let content = p
                    .excerpt
                    .filter(|s| !s.trim().is_empty())
                    .or(run.summary_md)
                    .unwrap_or_else(|| run.prompt.clone());
                let rule = self
                    .store
                    .upsert_rule(
                        None,
                        p.scope,
                        p.scope_id.as_deref(),
                        RuleCategory::Decision,
                        &p.title,
                        &content,
                        true,
                        Some(&run.id),
                    )
                    .map_err(RpcError::from)?;
                encode_result(rule)
            }
            "rule.delete" => {
                let p: RuleDeleteParams = decode_params(params)?;
                let deleted = self.store.delete_rule(&p.rule_id).map_err(RpcError::from)?;
                encode_result(RuleDeleteResult { deleted })
            }
            "memory.list" => {
                let p: MemoryListParams = if params.is_null() {
                    MemoryListParams::default()
                } else {
                    decode_params(params)?
                };
                if let Some(ws_id) = p
                    .workspace_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Ok(ws) = self.store.get_workspace(ws_id) {
                        let _ = sync_workspace_from_agents_md(
                            &self.store,
                            &ws.id,
                            std::path::Path::new(&ws.root_path),
                        );
                    }
                } else if let Ok(workspaces) = self.store.list_workspaces() {
                    for ws in workspaces {
                        let _ = sync_workspace_from_agents_md(
                            &self.store,
                            &ws.id,
                            std::path::Path::new(&ws.root_path),
                        );
                    }
                }
                let items = self.store.list_memory_items(&p).map_err(RpcError::from)?;
                let global_rev = self.store.current_memory_rev().map_err(RpcError::from)?;
                let rules_tokens_est: usize = items
                    .iter()
                    .filter(|i| i.kind == MemoryKind::Rule && i.state == MemoryState::Active)
                    .map(|i| estimate_memory_tokens(&i.content_md))
                    .sum();
                encode_result(MemoryListResult {
                    items,
                    global_rev,
                    rules_tokens_est,
                    rules_over_budget: rules_tokens_est > RULES_TOKEN_WARNING_THRESHOLD,
                })
            }
            "memory.upsert" => {
                let p: MemoryUpsertParams = decode_params(params)?;
                let previous = p
                    .id
                    .as_deref()
                    .and_then(|id| self.store.get_memory_item(id).ok());
                let item = self
                    .store
                    .upsert_memory_item(&p, "user")
                    .map_err(RpcError::from)?;

                // Sync workspace AGENTS.md managed block whenever SharedAgentsMd is involved.
                let mut workspaces_to_flush: Vec<String> = Vec::new();
                if item.storage == MemoryStorage::SharedAgentsMd
                    && let Some(ref ws_id) = item.workspace_id
                {
                    workspaces_to_flush.push(ws_id.clone());
                }
                if let Some(ref prev) = previous
                    && prev.storage == MemoryStorage::SharedAgentsMd
                    && let Some(ref prev_ws) = prev.workspace_id
                    && !workspaces_to_flush.contains(prev_ws)
                {
                    workspaces_to_flush.push(prev_ws.clone());
                }
                for ws_id in &workspaces_to_flush {
                    if let Err(err) = flush_workspace_shared_rules_to_disk(&self.store, ws_id) {
                        // Roll back DB write so SQLite and AGENTS.md never diverge on read-only error.
                        if let Some(ref prev) = previous {
                            let _ = self.store.upsert_memory_item(
                                &MemoryUpsertParams {
                                    id: Some(prev.id.clone()),
                                    scope: prev.scope,
                                    workspace_id: prev.workspace_id.clone(),
                                    kind: prev.kind,
                                    storage: Some(prev.storage),
                                    content_md: prev.content_md.clone(),
                                    source: Some(prev.source.clone()),
                                },
                                "rollback_agents_md_error",
                            );
                        } else {
                            let _ = self
                                .store
                                .delete_memory_item(&item.id, "rollback_agents_md_error");
                        }
                        return Err(err);
                    }
                }

                let global_rev = self.store.current_memory_rev().unwrap_or(0);
                self.publisher.emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                    workspace_id: item.workspace_id.clone(),
                    memory_id: Some(item.id.clone()),
                    global_rev,
                }));
                encode_result(item)
            }
            "memory.delete" => {
                let p: MemoryDeleteParams = decode_params(params)?;
                let deleted_item = self
                    .store
                    .delete_memory_item(&p.id, "user")
                    .map_err(RpcError::from)?;
                let deleted = deleted_item.is_some();
                if let Some(ref item) = deleted_item {
                    if item.storage == MemoryStorage::SharedAgentsMd
                        && let Some(ref ws_id) = item.workspace_id
                    {
                        let _ = flush_workspace_shared_rules_to_disk(&self.store, ws_id);
                    }
                    let global_rev = self.store.current_memory_rev().unwrap_or(0);
                    self.publisher.emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                        workspace_id: item.workspace_id.clone(),
                        memory_id: Some(item.id.clone()),
                        global_rev,
                    }));
                }
                encode_result(MemoryDeleteResult {
                    deleted,
                    item: deleted_item,
                })
            }
            "memory.undo" => {
                let p: MemoryUndoParams = decode_params(params)?;
                let (item, restored_from_archive) = self
                    .store
                    .undo_memory_item(&p.id, "user")
                    .map_err(RpcError::from)?;
                if item.storage == MemoryStorage::SharedAgentsMd
                    && let Some(ref ws_id) = item.workspace_id
                {
                    let _ = flush_workspace_shared_rules_to_disk(&self.store, ws_id);
                }
                let global_rev = self.store.current_memory_rev().unwrap_or(0);
                self.publisher.emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                    workspace_id: item.workspace_id.clone(),
                    memory_id: Some(item.id.clone()),
                    global_rev,
                }));
                encode_result(MemoryUndoResult {
                    item,
                    restored_from_archive,
                })
            }
            "memory.revisions" => {
                let p: MemoryRevisionsParams = decode_params(params)?;
                let revisions = self
                    .store
                    .list_memory_revisions(&p.memory_id)
                    .map_err(RpcError::from)?;
                encode_result(MemoryRevisionsResult { revisions })
            }
            "memory.resolve_suggestion" => {
                let p: MemoryResolveSuggestionParams = decode_params(params)?;
                let item = self
                    .store
                    .resolve_memory_suggestion(&p)
                    .map_err(RpcError::from)?;
                if item.storage == MemoryStorage::SharedAgentsMd
                    && let Some(ref ws_id) = item.workspace_id
                {
                    let _ = flush_workspace_shared_rules_to_disk(&self.store, ws_id);
                }
                let global_rev = self.store.current_memory_rev().unwrap_or(0);
                self.publisher.emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                    workspace_id: item.workspace_id.clone(),
                    memory_id: Some(item.id.clone()),
                    global_rev,
                }));
                encode_result(item)
            }
            "memory.preview_injection" => {
                let p: MemoryPreviewInjectionParams = if params.is_null() {
                    MemoryPreviewInjectionParams::default()
                } else {
                    decode_params(params)?
                };
                let (ws_id, cwd) = if let Some(tid) =
                    p.thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    let thr = self.store.get_thread(tid).map_err(RpcError::from)?;
                    let ws = self
                        .store
                        .get_workspace(&thr.workspace_id)
                        .map_err(RpcError::from)?;
                    (ws.id, Some(PathBuf::from(ws.root_path)))
                } else if let Some(wid) =
                    p.workspace_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    let ws = self.store.get_workspace(wid).map_err(RpcError::from)?;
                    (ws.id, Some(PathBuf::from(ws.root_path)))
                } else {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "thread_id or workspace_id is required for memory.preview_injection",
                    ));
                };
                let res = preview_memory_injection(
                    &self.store,
                    &ws_id,
                    p.agent_id.as_deref(),
                    cwd.as_deref(),
                    &p.prompt,
                    &p.excluded_memory_ids,
                )?;
                encode_result(res)
            }
            "memory.import_scan" => {
                let p: MemoryImportScanParams = if params.is_null() {
                    MemoryImportScanParams::default()
                } else {
                    decode_params(params)?
                };
                let (ws_id, ws_root) = if let Some(wid) =
                    p.workspace_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    let ws = self.store.get_workspace(wid).map_err(RpcError::from)?;
                    (Some(ws.id), Some(PathBuf::from(ws.root_path)))
                } else {
                    (None, None)
                };
                let candidates = scan_import_candidates(
                    &self.store,
                    ws_id.as_deref(),
                    ws_root.as_deref(),
                    None,
                )?;
                let unimported_count = candidates.iter().filter(|c| !c.already_imported).count();
                encode_result(MemoryImportScanResult {
                    candidates,
                    unimported_count,
                })
            }
            "memory.import_apply" => {
                let p: MemoryImportApplyParams = decode_params(params)?;
                let mut imported = Vec::new();
                let mut skipped = 0usize;
                let mut shared_workspaces: Vec<String> = Vec::new();
                for item in p.items {
                    let ws = if item.scope == MemoryScope::Workspace {
                        item.workspace_id.clone().or_else(|| p.workspace_id.clone())
                    } else {
                        None
                    };
                    let storage = item.storage.unwrap_or(MemoryStorage::Local);
                    match self.store.upsert_memory_item(
                        &MemoryUpsertParams {
                            id: None,
                            scope: item.scope,
                            workspace_id: ws.clone(),
                            kind: item.kind,
                            storage: Some(storage),
                            content_md: item.content_md,
                            source: Some(MemorySource::Imported {
                                path: item.source_path,
                            }),
                        },
                        "import",
                    ) {
                        Ok(created) => {
                            if created.storage == MemoryStorage::SharedAgentsMd
                                && let Some(ref w) = created.workspace_id
                                && !shared_workspaces.contains(w)
                            {
                                shared_workspaces.push(w.clone());
                            }
                            imported.push(created);
                        }
                        Err(_) => skipped += 1,
                    }
                }
                for ws_id in &shared_workspaces {
                    let _ = flush_workspace_shared_rules_to_disk(&self.store, ws_id);
                }
                if !imported.is_empty() {
                    let global_rev = self.store.current_memory_rev().unwrap_or(0);
                    self.publisher.emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                        workspace_id: p.workspace_id,
                        memory_id: None,
                        global_rev,
                    }));
                }
                encode_result(MemoryImportApplyResult { imported, skipped })
            }
            "memory.export_to_cli" => {
                let p: MemoryExportToCliParams = decode_params(params)?;
                let res = export_memory_to_cli(&self.store, &p, None)?;
                encode_result(res)
            }
            "workflow.validate" => {
                let p: WorkflowValidateParams = decode_params(params)?;
                match WorkflowDef::from_yaml(&p.yaml_source) {
                    Ok(def) => {
                        let validation = def.validate();
                        encode_result(WorkflowValidateResult {
                            parsed: Some(def),
                            validation,
                        })
                    }
                    Err(err) => encode_result(WorkflowValidateResult {
                        parsed: None,
                        validation: legato_protocol::WorkflowValidation {
                            valid: false,
                            topological_order: Vec::new(),
                            issues: vec![legato_protocol::WorkflowIssue {
                                code: err.code,
                                node_id: None,
                                detail: err.detail,
                            }],
                        },
                    }),
                }
            }
            "workflow.save" => {
                let p: WorkflowSaveParams = decode_params(params)?;
                let def = WorkflowDef::from_yaml(&p.yaml_source)?;
                let validation = def.validate();
                if !validation.valid {
                    let detail = validation
                        .issues
                        .iter()
                        .map(|i| i.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("; ");
                    return Err(RpcError::new(ErrorCode::WorkflowInvalid, detail));
                }
                if let Some(cron) = &p.schedule_cron
                    && !cron.trim().is_empty()
                {
                    let _ = next_cron_run_ms(cron, chrono::Utc::now().timestamp_millis())?;
                }
                let record = self
                    .store
                    .save_workflow(
                        p.id.as_deref(),
                        p.workspace_id.as_deref(),
                        &def.name,
                        &def.description,
                        &p.yaml_source,
                        p.schedule_cron.as_deref(),
                        p.schedule_enabled,
                    )
                    .map_err(RpcError::from)?;
                encode_result(record)
            }
            "workflow.render_yaml" => {
                let p: WorkflowRenderYamlParams = decode_params(params)?;
                let validation = p.workflow.validate();
                let yaml_source = p.workflow.to_yaml()?;
                encode_result(WorkflowRenderYamlResult {
                    yaml_source,
                    validation,
                })
            }
            "workflow.templates" => {
                let p: WorkflowTemplatesParams = if params.is_null() {
                    WorkflowTemplatesParams::default()
                } else {
                    decode_params(params)?
                };
                let ws_root = match &p.workspace_id {
                    Some(id) => self
                        .store
                        .get_workspace(id)
                        .ok()
                        .map(|ws| PathBuf::from(ws.root_path)),
                    None => None,
                };
                let templates = list_workflow_templates(ws_root.as_deref());
                encode_result(WorkflowTemplatesResult { templates })
            }
            "workflow.save_repo" => {
                let p: WorkflowSaveRepoParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let root = PathBuf::from(ws.root_path);
                let slug = p.slug;
                let yaml = p.yaml_source;
                let (rel_path, workflow) =
                    tokio::task::spawn_blocking(move || save_repo_workflow(&root, &slug, &yaml))
                        .await
                        .map_err(|err| {
                            RpcError::new(ErrorCode::InternalError, err.to_string())
                        })??;
                encode_result(WorkflowSaveRepoResult { rel_path, workflow })
            }
            "workflow.list" => {
                let workflows = self.store.list_workflows().map_err(RpcError::from)?;
                encode_result(WorkflowListResult { workflows })
            }
            "terminal.run" => {
                let p: TerminalRunParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let block = self
                    .terminals
                    .run_command(p.workspace_id, PathBuf::from(ws.root_path), p.command)
                    .await?;
                encode_result(block)
            }
            "terminal.list" => {
                let p: TerminalListParams = decode_params(params)?;
                let blocks = self.terminals.list_blocks(&p.workspace_id).await;
                encode_result(TerminalListResult { blocks })
            }
            "terminal.troubleshoot" => {
                let p: TerminalTroubleshootParams = decode_params(params)?;
                let block = self.terminals.get_block(&p.block_id).await?;
                let redacted_cmd = redact_secrets(&block.command);
                let redacted_output = redact_secrets(&block.output);
                let tail: String = redacted_output
                    .chars()
                    .rev()
                    .take(4_000)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                let note = p
                    .extra_note
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!("\nAdditional context: {s}\n"))
                    .unwrap_or_default();
                let prompt = format!(
                    "Troubleshoot the following failed terminal command and suggest a concrete fix.\n\n\
                     Command: `{redacted_cmd}`\nExit code: {}\n{note}\nOutput (secrets redacted):\n```\n{tail}\n```",
                    block.exit_code.unwrap_or(-1)
                );
                let started = self
                    .run_engine
                    .start_run(RunStartParams {
                        thread_id: p.thread_id,
                        prompt,
                        shape: RunShape::Single,
                        agents: vec![p.agent],
                        isolation_mode: IsolationMode::DirectSnapshot,
                        workflow_yaml: None,
                        workflow_def_id: None,
                        permission_mode: None,
                        references: vec![],
                        excluded_memory_ids: Vec::new(),
                    })
                    .await?;
                encode_result(started)
            }
            "git.status" => {
                let p: GitStatusParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let root = PathBuf::from(ws.root_path);
                let summary = tokio::task::spawn_blocking(move || git_status(&root))
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                encode_result(summary)
            }
            "git.stage" => {
                let p: GitStageParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let root = PathBuf::from(ws.root_path);
                let paths = p.paths;
                let stage = p.stage;
                let summary =
                    tokio::task::spawn_blocking(move || git_stage_paths(&root, &paths, stage))
                        .await
                        .map_err(|err| {
                            RpcError::new(ErrorCode::InternalError, err.to_string())
                        })??;
                encode_result(summary)
            }
            "git.generate_commit" => {
                let p: GitGenerateCommitParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let root = PathBuf::from(ws.root_path);
                let generated =
                    tokio::task::spawn_blocking(move || git_generate_commit_message(&root))
                        .await
                        .map_err(|err| {
                            RpcError::new(ErrorCode::InternalError, err.to_string())
                        })??;
                encode_result(generated)
            }
            "git.commit" => {
                let p: GitCommitParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let root = PathBuf::from(ws.root_path);
                let msg = p.message;
                let committed = tokio::task::spawn_blocking(move || git_commit(&root, &msg))
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                encode_result(committed)
            }
            "git.push" => {
                let p: GitPushParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let root = PathBuf::from(ws.root_path);
                let remote = p.remote;
                let branch = p.branch;
                let pushed = tokio::task::spawn_blocking(move || {
                    git_push(&root, remote.as_deref(), branch.as_deref())
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                encode_result(pushed)
            }
            "git.fetch_forge" => {
                let p: GitFetchForgeParams = decode_params(params)?;
                let ws = self
                    .store
                    .get_workspace(&p.workspace_id)
                    .map_err(RpcError::from)?;
                let root = PathBuf::from(ws.root_path);
                let kind = p.kind;
                let number = p.number;
                let item = tokio::task::spawn_blocking(move || {
                    git_fetch_forge_context(&root, kind, &number)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                encode_result(item)
            }
            "agent.list" => encode_result(AgentListResult {
                agents: self.agents.list(),
            }),
            "agent.probe" => {
                let agents_ref = Arc::clone(&self.agents);
                let refreshed = tokio::task::spawn_blocking(move || agents_ref.refresh())
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
                for agent in &refreshed {
                    self.run_engine
                        .emit(PushEvent::AgentStatusChanged(agent.clone()));
                }
                encode_result(AgentListResult { agents: refreshed })
            }
            "agent.setup" => {
                let p: AgentSetupParams = decode_params(params)?;
                let command = self.agents.setup_command(&p.agent_id, p.action)?;
                let run_engine = Arc::clone(&self.run_engine);
                let agents_ref = Arc::clone(&self.agents);
                let cmd_clone = command.clone();
                let agent_id = p.agent_id;
                let action = p.action;
                tokio::task::spawn_blocking(move || {
                    run_setup_command_streaming(agent_id.clone(), action, cmd_clone, {
                        let engine = Arc::clone(&run_engine);
                        move |ev| engine.emit(PushEvent::AgentSetupProgress(ev))
                    });
                    let updated = agents_ref.refresh();
                    if let Some(info) = updated.into_iter().find(|a| a.id == agent_id) {
                        run_engine.emit(PushEvent::AgentStatusChanged(info));
                    }
                });
                encode_result(AgentSetupResult {
                    started: true,
                    command,
                })
            }
            "agent.auth_start" => {
                let p: AgentAuthStartParams = decode_params(params)?;
                let event = self
                    .auth_flow
                    .start_auth(
                        p.agent_id,
                        p.method_id,
                        p.api_key,
                        p.base_url,
                        Arc::clone(&self.gateway),
                        Arc::clone(&self.agents),
                    )
                    .await?;
                self.emit_gateway_updated();
                encode_result(AgentAuthStartResult {
                    started: true,
                    event,
                })
            }
            "agent.auth_cancel" => {
                let p: AgentAuthCancelParams = decode_params(params)?;
                let cancelled = self.auth_flow.cancel(&p.agent_id);
                encode_result(AgentAuthCancelResult { cancelled })
            }
            "agent.binding_list" => {
                let bindings = self
                    .gateway
                    .vault
                    .agent_bindings()
                    .into_iter()
                    .map(|(agent_id, b)| AgentBindingEntry {
                        agent_id,
                        binding: from_gw_binding(&b),
                    })
                    .collect();
                encode_result(AgentBindingsResult { bindings })
            }
            "agent.binding_set" => {
                let p: AgentBindingSetParams = decode_params(params)?;
                self.gateway
                    .vault
                    .set_agent_binding(&p.agent_id, to_gw_binding(&p.binding))
                    .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
                let info = self.agents.info_for(&p.agent_id).ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::NotFound,
                        format!("unknown agent '{}'", p.agent_id),
                    )
                })?;
                self.run_engine
                    .emit(PushEvent::AgentStatusChanged(info.clone()));
                self.emit_gateway_updated();
                encode_result(info)
            }
            "agent.cli_sync" => {
                let p: AgentCliSyncParams = decode_params(params)?;
                let binding = self.gateway.vault.binding_for_agent(&p.agent_id);
                let (target_url, default_model) = match binding {
                    AgentGatewayBinding::LegatoGateway {
                        target_id,
                        default_model,
                    } => (self.gateway.target_base_url(&target_id), default_model),
                    AgentGatewayBinding::NativeOfficial => {
                        return Err(RpcError::new(
                            ErrorCode::InvalidParams,
                            "请先将该执行者绑定到 Legato 网关供应商，再同步到本机 CLI 配置",
                        ));
                    }
                };
                let backup = self
                    .gateway
                    .vault
                    .sync_global_cli_config(
                        &p.agent_id,
                        &target_url,
                        &self.gateway.token,
                        default_model.as_deref(),
                    )
                    .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
                encode_result(AgentCliSyncResult {
                    synced: true,
                    backup_path: backup.display().to_string(),
                    message: format!("已备份原配置并同步 {} 到 Legato 网关", p.agent_id),
                })
            }
            "agent.cli_rollback" => {
                let p: AgentCliSyncParams = decode_params(params)?;
                let restored = self
                    .gateway
                    .vault
                    .rollback_global_cli_config(&p.agent_id)
                    .map_err(|e| RpcError::new(ErrorCode::NotFound, e.to_string()))?;
                encode_result(AgentCliSyncResult {
                    synced: false,
                    backup_path: restored.display().to_string(),
                    message: format!("已从备份恢复 {} 本机配置", p.agent_id),
                })
            }
            "gateway.status" => encode_result(self.gateway_status()),
            "gateway.detect_local_engines" => {
                let engines = self
                    .gateway
                    .detect_local_engines()
                    .await
                    .into_iter()
                    .map(from_gw_local_engine)
                    .collect();
                encode_result(LocalEnginesResult { engines })
            }
            "auto_routing.get" => {
                let config = from_gw_auto_routing(&self.gateway.vault.get_auto_routing());
                let cooldowns = self
                    .gateway
                    .slot_cooldowns
                    .snapshot_all()
                    .into_iter()
                    .map(from_gw_cooldown)
                    .collect();
                encode_result(AutoRoutingGetResult { config, cooldowns })
            }
            "auto_routing.set" => {
                let p: AutoRoutingSetParams = decode_params(params)?;
                let saved = self
                    .gateway
                    .vault
                    .set_auto_routing(to_gw_auto_routing(&p.config))
                    .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
                let cooldowns = self
                    .gateway
                    .slot_cooldowns
                    .snapshot_all()
                    .into_iter()
                    .map(from_gw_cooldown)
                    .collect();
                self.emit_gateway_updated();
                encode_result(AutoRoutingGetResult {
                    config: from_gw_auto_routing(&saved),
                    cooldowns,
                })
            }
            "auto_routing.preview" => {
                let p: AutoRoutingPreviewParams = decode_params(params)?;
                let decision = resolve_auto_route(
                    &self.agents,
                    &p.prompt,
                    p.isolation_mode.unwrap_or(IsolationMode::DirectSnapshot),
                );
                encode_result(decision)
            }
            "auto_routing.reset_cooldown" => {
                let p: AutoRoutingResetCooldownParams = if params.is_null() {
                    AutoRoutingResetCooldownParams { slot_key: None }
                } else {
                    decode_params(params)?
                };
                self.gateway.slot_cooldowns.reset(p.slot_key.as_deref());
                let config = from_gw_auto_routing(&self.gateway.vault.get_auto_routing());
                let cooldowns = self
                    .gateway
                    .slot_cooldowns
                    .snapshot_all()
                    .into_iter()
                    .map(from_gw_cooldown)
                    .collect();
                self.emit_gateway_updated();
                encode_result(AutoRoutingGetResult { config, cooldowns })
            }
            "provider.presets" => {
                let presets = builtin_presets()
                    .into_iter()
                    .map(|p| ProviderPresetInfo {
                        id: p.id,
                        name: p.name,
                        protocol: from_gw_protocol(p.protocol),
                        base_url: p.base_url,
                        default_models: p.default_models,
                        docs_hint: p.docs_hint,
                    })
                    .collect();
                encode_result(ProviderPresetsResult { presets })
            }
            "provider.list" => {
                let providers = self
                    .gateway
                    .vault
                    .list_providers()
                    .into_iter()
                    .map(from_gw_provider_view)
                    .collect();
                let health = self.gateway_status().health;
                encode_result(ProviderListResult { providers, health })
            }
            "provider.upsert" => {
                let p: ProviderUpsertParams = decode_params(params)?;
                let id = p.id.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                    format!("prov_{}", &Uuid::new_v4().simple().to_string()[..8])
                });
                let existing = self.gateway.vault.get_provider(&id).map(|(r, _)| r);
                let rec = ProviderRecord {
                    id: id.clone(),
                    name: p.name,
                    preset_id: p
                        .preset_id
                        .or_else(|| existing.as_ref().and_then(|e| e.preset_id.clone())),
                    protocol: to_gw_protocol(p.protocol),
                    base_url: p.base_url,
                    enabled: p
                        .enabled
                        .unwrap_or_else(|| existing.as_ref().is_none_or(|e| e.enabled)),
                    models: p.models,
                    default_model: p.default_model,
                    extra_headers: p.extra_headers.into_iter().collect(),
                    created_at: existing.as_ref().map_or(0, |e| e.created_at),
                    updated_at: 0,
                };
                // Only update stored secret if user passed a non-empty api_key (blank preserves existing key when editing).
                let secret_opt = p.api_key.filter(|k| !k.trim().is_empty());
                let saved = self
                    .gateway
                    .vault
                    .upsert_provider(rec, secret_opt)
                    .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
                self.emit_gateway_updated();
                self.emit_all_bound_agents_changed();
                encode_result(from_gw_provider_view(saved))
            }
            "provider.delete" => {
                let p: ProviderDeleteParams = decode_params(params)?;
                let deleted = self
                    .gateway
                    .vault
                    .delete_provider(&p.id)
                    .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
                self.emit_gateway_updated();
                self.emit_all_bound_agents_changed();
                encode_result(ProviderDeleteResult { deleted })
            }
            "provider.test" => {
                let p: ProviderTestParams = decode_params(params)?;
                let resolved_key = p.api_key.filter(|k| !k.trim().is_empty()).or_else(|| {
                    p.id.as_deref()
                        .and_then(|id| self.gateway.vault.get_provider(id))
                        .and_then(|(_, key)| key)
                });
                let headers: HashMap<String, String> = p.extra_headers.into_iter().collect();
                let res = self
                    .gateway
                    .probe_provider_models(
                        to_gw_protocol(p.protocol),
                        &p.base_url,
                        resolved_key.as_deref(),
                        &headers,
                    )
                    .await;
                encode_result(ProviderTestResult {
                    ok: res.ok,
                    latency_ms: res.latency_ms,
                    status_code: res.status_code,
                    models: res.models,
                    error: res.error,
                })
            }
            "provider.reset_health" => {
                let p: ProviderResetHealthParams = decode_params(params)?;
                if let Some((rec, _)) = self.gateway.vault.get_provider(&p.id) {
                    self.gateway
                        .resilience
                        .reset_provider(&rec.id, Some(&extract_host(&rec.base_url)));
                }
                let status = self.gateway_status();
                self.run_engine
                    .emit(PushEvent::GatewayUpdated(status.clone()));
                encode_result(status)
            }
            "routing.list" => {
                let groups = self
                    .gateway
                    .vault
                    .list_routing_groups()
                    .into_iter()
                    .map(from_gw_routing_group)
                    .collect();
                encode_result(RoutingListResult { groups })
            }
            "routing.upsert" => {
                let p: RoutingUpsertParams = decode_params(params)?;
                let id = p.id.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                    format!("grp_{}", &Uuid::new_v4().simple().to_string()[..8])
                });
                let rec = RoutingGroupRecord {
                    id,
                    name: p.name,
                    strategy: to_gw_strategy(p.strategy),
                    members: p
                        .members
                        .into_iter()
                        .map(|m| GwRoutingMember {
                            provider_id: m.provider_id,
                            model: m.model,
                        })
                        .collect(),
                };
                let saved = self
                    .gateway
                    .vault
                    .upsert_routing_group(rec)
                    .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
                self.emit_gateway_updated();
                self.emit_all_bound_agents_changed();
                encode_result(from_gw_routing_group(saved))
            }
            "routing.delete" => {
                let p: RoutingDeleteParams = decode_params(params)?;
                let deleted = self
                    .gateway
                    .vault
                    .delete_routing_group(&p.id)
                    .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
                self.emit_gateway_updated();
                self.emit_all_bound_agents_changed();
                encode_result(RoutingDeleteResult { deleted })
            }
            "setup_pty.start" => {
                let p: SetupPtyStartParams = decode_params(params)?;
                let command = match p.command.filter(|s| !s.trim().is_empty()) {
                    Some(c) => c,
                    None => self.agents.setup_command(&p.agent_id, SetupAction::Login)?,
                };
                let res = self.setup_pty.start(
                    p.agent_id,
                    command,
                    p.cols.unwrap_or(96),
                    p.rows.unwrap_or(24),
                    Arc::clone(&self.agents),
                )?;
                encode_result(res)
            }
            "setup_pty.write" => {
                let p: SetupPtyWriteParams = decode_params(params)?;
                let ok = self.setup_pty.write(&p.session_id, &p.data)?;
                encode_result(SetupPtyAckResult { ok })
            }
            "setup_pty.resize" => {
                let p: SetupPtyResizeParams = decode_params(params)?;
                let ok = self.setup_pty.resize(&p.session_id, p.cols, p.rows)?;
                encode_result(SetupPtyAckResult { ok })
            }
            "setup_pty.close" => {
                let p: SetupPtyCloseParams = decode_params(params)?;
                let ok = self.setup_pty.close(&p.session_id);
                encode_result(SetupPtyAckResult { ok })
            }
            "patch.get_diff" => {
                let p: PatchGetDiffParams = decode_params(params)?;
                let patch = self.store.get_patch(&p.patch_id).map_err(RpcError::from)?;
                let bytes = self
                    .store
                    .get_blob(&patch.diff_blob_hash)
                    .map_err(RpcError::from)?;
                let diff_text = String::from_utf8_lossy(&bytes).into_owned();
                let files = parse_unified_diff(&diff_text);
                let comments = self
                    .store
                    .list_review_comments(&p.patch_id)
                    .map_err(RpcError::from)?;
                encode_result(PatchGetDiffResult {
                    patch,
                    diff_text,
                    files,
                    comments,
                })
            }
            "patch.apply_hunks" => {
                let p: PatchApplyHunksParams = decode_params(params)?;
                let patch = self.store.get_patch(&p.patch_id).map_err(RpcError::from)?;
                let ws_root = self.workspace_root_for_thread(&patch.thread_id)?;
                let store = self.store.clone();
                let patch_id = p.patch_id;
                let hunk_ids = p.hunk_ids;
                let applied = tokio::task::spawn_blocking(move || {
                    apply_patch_hunks_to_workspace(&store, &patch_id, &hunk_ids, &ws_root)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                self.run_engine
                    .emit(PushEvent::PatchUpdated(applied.clone()));
                encode_result(applied)
            }
            "patch.verify" => {
                let p: PatchVerifyParams = decode_params(params)?;
                let patch = self.store.get_patch(&p.patch_id).map_err(RpcError::from)?;
                let ws_root = self.workspace_root_for_thread(&patch.thread_id)?;
                let store = self.store.clone();
                let patch_id = p.patch_id;
                let cmd = p.command;
                let verified = tokio::task::spawn_blocking(move || {
                    verify_patch_command(&store, &patch_id, &ws_root, &cmd)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                self.run_engine
                    .emit(PushEvent::PatchUpdated(verified.clone()));
                encode_result(verified)
            }
            "patch.apply" => {
                let p: PatchApplyParams = decode_params(params)?;
                let patch = self.store.get_patch(&p.patch_id).map_err(RpcError::from)?;
                let ws_root = self.workspace_root_for_thread(&patch.thread_id)?;
                let store = self.store.clone();
                let patch_id = p.patch_id;
                let applied = tokio::task::spawn_blocking(move || {
                    apply_patch_to_workspace(&store, &patch_id, &ws_root)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                self.run_engine
                    .emit(PushEvent::PatchUpdated(applied.clone()));
                encode_result(applied)
            }
            "patch.revert" => {
                let p: PatchRevertParams = decode_params(params)?;
                let patch = self.store.get_patch(&p.patch_id).map_err(RpcError::from)?;
                let ws_root = self.workspace_root_for_thread(&patch.thread_id)?;
                let store = self.store.clone();
                let patch_id = p.patch_id;
                let reverted = tokio::task::spawn_blocking(move || {
                    revert_patch_in_workspace(&store, &patch_id, &ws_root)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                self.run_engine
                    .emit(PushEvent::PatchUpdated(reverted.clone()));
                encode_result(reverted)
            }
            "patch.comment" => {
                let p: PatchCommentParams = decode_params(params)?;
                let author = p.author.as_deref().unwrap_or("user");
                let comment = self
                    .store
                    .add_review_comment(&p.patch_id, &p.file_path, p.line_number, author, &p.body)
                    .map_err(RpcError::from)?;
                encode_result(comment)
            }
            "patch.dispatch_fix" => {
                let p: PatchDispatchFixParams = decode_params(params)?;
                let patch = self.store.get_patch(&p.patch_id).map_err(RpcError::from)?;
                let comments = self
                    .store
                    .list_review_comments(&p.patch_id)
                    .map_err(RpcError::from)?;
                let focused_comment = p
                    .comment_id
                    .as_deref()
                    .and_then(|cid| comments.iter().find(|c| c.id == cid))
                    .map(|c| {
                        format!(
                            "Focused review comment at `{}:{}`: {}",
                            c.file_path, c.line_number, c.body
                        )
                    })
                    .unwrap_or_default();
                let prompt = if focused_comment.is_empty() {
                    format!(
                        "Review and fix patch `{}` ({}): {}",
                        patch.title, patch.id, p.instruction
                    )
                } else {
                    format!(
                        "Review and fix patch `{}` ({}):\n{}\n\nInstruction: {}",
                        patch.title, patch.id, focused_comment, p.instruction
                    )
                };
                let result = self
                    .run_engine
                    .start_run(RunStartParams {
                        thread_id: patch.thread_id.clone(),
                        prompt,
                        shape: RunShape::Single,
                        agents: vec![p.agent],
                        isolation_mode: IsolationMode::DirectSnapshot,
                        workflow_yaml: None,
                        workflow_def_id: None,
                        permission_mode: None,
                        references: vec![EntityReference {
                            kind: ReferenceKind::Patch,
                            id: patch.id,
                            label: patch.title,
                        }],
                        excluded_memory_ids: Vec::new(),
                    })
                    .await?;
                encode_result(result)
            }
            "snapshot.list" => {
                let p: SnapshotListParams = decode_params(params)?;
                let snapshots = self
                    .store
                    .list_snapshots(&p.thread_id)
                    .map_err(RpcError::from)?;
                encode_result(SnapshotListResult { snapshots })
            }
            "snapshot.restore" => {
                let p: SnapshotRestoreParams = decode_params(params)?;
                let store = self.store.clone();
                let snap_id = p.snapshot_id;
                let restored =
                    tokio::task::spawn_blocking(move || restore_snapshot(&store, &snap_id))
                        .await
                        .map_err(|err| {
                            RpcError::new(ErrorCode::InternalError, err.to_string())
                        })??;
                encode_result(restored)
            }
            "mcp.list" => {
                let p: McpListParams = if params.is_null() {
                    McpListParams::default()
                } else {
                    decode_params(params)?
                };
                encode_result(self.mcp_hub.list(p).await)
            }
            "mcp.upsert" => {
                let p: McpUpsertParams = decode_params(params)?;
                let view = self.mcp_hub.upsert(p).await?;
                encode_result(view)
            }
            "mcp.confirm_stdio" => {
                let p: McpConfirmStdioParams = decode_params(params)?;
                let view = self.mcp_hub.confirm_stdio(p).await?;
                encode_result(view)
            }
            "mcp.parse_json" => {
                let p: McpParseJsonParams = decode_params(params)?;
                let res = self.mcp_hub.parse_json(p)?;
                encode_result(res)
            }
            "mcp.import_json" => {
                let p: McpImportJsonParams = decode_params(params)?;
                let res = self.mcp_hub.import_json(p).await?;
                encode_result(res)
            }
            "mcp.delete" => {
                let p: McpDeleteParams = decode_params(params)?;
                let res = self.mcp_hub.delete_server(p).await?;
                encode_result(res)
            }
            "mcp.test" => {
                let p: McpTestParams = decode_params(params)?;
                let res = self.mcp_hub.test_server(p).await?;
                encode_result(res)
            }
            "mcp.tools" => {
                let p: McpToolsParams = if params.is_null() {
                    McpToolsParams {
                        server_id: None,
                        workspace_id: None,
                    }
                } else {
                    decode_params(params)?
                };
                encode_result(self.mcp_hub.list_tools(p).await)
            }
            "mcp.set_tool_policy" => {
                let p: McpSetToolPolicyParams = decode_params(params)?;
                let view = self.mcp_hub.set_tool_policy(p).await?;
                encode_result(view)
            }
            "mcp.set_scope" => {
                let p: McpSetScopeParams = decode_params(params)?;
                let view = self.mcp_hub.set_scope(p).await?;
                encode_result(view)
            }
            "mcp.set_strict_mode" => {
                let p: McpSetStrictModeParams = decode_params(params)?;
                let res = self.mcp_hub.set_strict_mode(p)?;
                encode_result(res)
            }
            "mcp.oauth_start" => {
                let p: McpOAuthStartParams = decode_params(params)?;
                let view = self.mcp_hub.start_oauth(p).await?;
                encode_result(view)
            }
            "mcp.oauth_revoke" => {
                let p: McpOAuthRevokeParams = decode_params(params)?;
                let view = self.mcp_hub.revoke_oauth(p).await?;
                encode_result(view)
            }
            "mcp.audit_list" => {
                let p: McpAuditListParams = if params.is_null() {
                    McpAuditListParams::default()
                } else {
                    decode_params(params)?
                };
                let res = self.mcp_hub.audit_list(p)?;
                encode_result(res)
            }
            "mcp.scan_native" => {
                let p: McpScanNativeParams = if params.is_null() {
                    McpScanNativeParams::default()
                } else {
                    decode_params(params)?
                };
                encode_result(self.mcp_hub.scan_native(p, None))
            }
            "mcp.bridge_rpc" => {
                let p: McpBridgeRpcParams = decode_params(params)?;
                let response = self
                    .mcp_hub
                    .handle_bridge_rpc(p.run_token.as_deref(), &p.request)
                    .await;
                encode_result(McpBridgeRpcResult { response })
            }
            "skill.list" => {
                let p: SkillListParams = if params.is_null() {
                    SkillListParams::default()
                } else {
                    decode_params(params)?
                };
                let strict = self.mcp_hub.strict_harnesses();
                encode_result(self.skill_hub.list(p, strict, None))
            }
            "skill.preview" => {
                let p: SkillPreviewParams = decode_params(params)?;
                let res = self.skill_hub.preview(p).await?;
                encode_result(res)
            }
            "skill.install" => {
                let p: SkillInstallParams = decode_params(params)?;
                let res = self.skill_hub.install(p, None).await?;
                encode_result(res)
            }
            "skill.read" => {
                let p: SkillReadParams = decode_params(params)?;
                let res = self.skill_hub.read(p, None)?;
                encode_result(res)
            }
            "skill.save" => {
                let p: SkillSaveParams = decode_params(params)?;
                let res = self.skill_hub.save(p, None)?;
                encode_result(res)
            }
            "skill.history" => {
                let p: SkillHistoryParams = decode_params(params)?;
                let res = self.skill_hub.history(p)?;
                encode_result(res)
            }
            "skill.rollback" => {
                let p: SkillRollbackParams = decode_params(params)?;
                let res = self.skill_hub.rollback(p, None)?;
                encode_result(res)
            }
            "skill.update" => {
                let p: SkillUpdateParams = decode_params(params)?;
                let res = self.skill_hub.update(p, None).await?;
                encode_result(res)
            }
            "skill.set_scope" => {
                let p: SkillSetScopeParams = decode_params(params)?;
                let res = self.skill_hub.set_scope(p, None)?;
                encode_result(res)
            }
            "skill.delete" => {
                let p: SkillDeleteParams = decode_params(params)?;
                let res = self.skill_hub.delete(p)?;
                encode_result(res)
            }
            "capability.scan" => {
                let p: CapabilityScanParams = if params.is_null() {
                    CapabilityScanParams::default()
                } else {
                    decode_params(params)?
                };
                encode_result(self.scan_capabilities(p, None))
            }
            "capability.import" => {
                let p: CapabilityImportParams = decode_params(params)?;
                let res = self.import_capabilities(p, None).await?;
                encode_result(res)
            }
            "capability.scope_set" => {
                let p: CapabilityScopeSetParams = decode_params(params)?;
                let res = match p.kind {
                    CapabilityKind::Mcp => {
                        let view = self
                            .mcp_hub
                            .set_scope(McpSetScopeParams {
                                server_id: p.id,
                                scope: p.scope,
                                workspace_ids: p.workspace_ids,
                                harnesses: p.harnesses,
                                enabled: p.enabled,
                                direct_mode: None,
                                instance_policy: None,
                            })
                            .await?;
                        CapabilityScopeSetResult {
                            kind: CapabilityKind::Mcp,
                            mcp: Some(view),
                            skill: None,
                        }
                    }
                    CapabilityKind::Skill => {
                        let view = self.skill_hub.set_scope(
                            SkillSetScopeParams {
                                skill_id: p.id,
                                scope: p.scope,
                                workspace_ids: p.workspace_ids,
                                harnesses: p.harnesses,
                                enabled: p.enabled,
                            },
                            None,
                        )?;
                        CapabilityScopeSetResult {
                            kind: CapabilityKind::Skill,
                            mcp: None,
                            skill: Some(view),
                        }
                    }
                };
                encode_result(res)
            }
            _ => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown RPC method '{method}'"),
            )),
        }
    }

    /// Unified read-only capability scan across all 7 Harnesses (global + project) for both MCPs and Skills.
    pub fn scan_capabilities(
        &self,
        params: CapabilityScanParams,
        user_home_override: Option<&std::path::Path>,
    ) -> CapabilityScanResult {
        let mcp_entries = self
            .mcp_hub
            .scan_native(
                McpScanNativeParams {
                    workspace_root: params.workspace_root.clone(),
                },
                user_home_override,
            )
            .entries;
        let ws_path = params.workspace_root.as_deref().map(std::path::Path::new);
        let skill_entries = self.skill_hub.scan_native(ws_path, user_home_override);

        let unimported_mcp_count = mcp_entries
            .iter()
            .filter(|e| e.sync_state == CapabilitySyncState::NativeOnly)
            .count();
        let unimported_skill_count = skill_entries
            .iter()
            .filter(|e| e.sync_state == CapabilitySyncState::NativeOnly)
            .count();
        let diverged_mcp_count = mcp_entries
            .iter()
            .filter(|e| e.sync_state == CapabilitySyncState::BothDiverged)
            .count();
        let diverged_skill_count = skill_entries
            .iter()
            .filter(|e| e.sync_state == CapabilitySyncState::BothDiverged)
            .count();

        CapabilityScanResult {
            mcp_entries,
            skill_entries,
            unimported_mcp_count,
            unimported_skill_count,
            diverged_mcp_count,
            diverged_skill_count,
        }
    }

    /// Unified batch import for selected native/project MCP servers and Skills.
    pub async fn import_capabilities(
        &self,
        params: CapabilityImportParams,
        user_home_override: Option<&std::path::Path>,
    ) -> Result<CapabilityImportResult, RpcError> {
        let mut imported_mcps = Vec::new();
        let mut imported_skills = Vec::new();
        let mut skipped = Vec::new();
        let mut warnings = Vec::new();

        for mcp_item in &params.mcp_items {
            match self
                .mcp_hub
                .import_native_item(
                    mcp_item,
                    params.scope,
                    params.workspace_id.clone(),
                    params.confirm_stdio,
                    params.conflict_action,
                )
                .await
            {
                Ok(Some(view)) => imported_mcps.push(view),
                Ok(None) => skipped.push(format!("mcp:{}", mcp_item.name)),
                Err(err) => warnings.push(format!("mcp:{}: {}", mcp_item.name, err.detail)),
            }
        }

        for skill_item in &params.skill_items {
            let src_path = std::path::Path::new(&skill_item.source_path);
            let slug_hint = src_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("skill");
            let existing = self
                .skill_hub
                .find_by_source_or_slug(&skill_item.source_path, slug_hint);

            if let Some(ref prev) = existing
                && let Ok(insp) = crate::skill_hub::store::inspect_skill_dir(src_path)
                && (prev.content_hash == insp.content_hash
                    || params.conflict_action == CapabilityConflictAction::KeepCurrent)
            {
                skipped.push(format!("skill:{}", prev.slug));
                continue;
            }

            let target_scope = params.scope.unwrap_or(
                if skill_item.is_project_level && params.workspace_id.is_some() {
                    McpCapabilityScope::Workspace
                } else {
                    McpCapabilityScope::Global
                },
            );
            let source_kind = if skill_item.is_project_level {
                SkillSourceKind::ProjectSkill
            } else {
                SkillSourceKind::NativeImport
            };

            match self
                .skill_hub
                .install(
                    SkillInstallParams {
                        source_kind,
                        path: Some(skill_item.source_path.clone()),
                        zip_path: None,
                        git_url: None,
                        git_ref: None,
                        git_subdir: None,
                        name: None,
                        description: None,
                        content_md: None,
                        scope: Some(target_scope),
                        workspace_id: params.workspace_id.clone(),
                        harnesses: None,
                        enabled: Some(true),
                        source_harness: Some(skill_item.harness_id.clone()),
                        overwrite_skill_id: existing.map(|e| e.id),
                    },
                    user_home_override,
                )
                .await
            {
                Ok(res) => {
                    for w in res.warnings {
                        warnings.push(format!("skill:{}: {w}", res.skill.slug));
                    }
                    imported_skills.push(res.skill);
                }
                Err(err) => warnings.push(format!("skill:{}: {}", skill_item.source_path, err.detail)),
            }
        }

        Ok(CapabilityImportResult {
            imported_mcps,
            imported_skills,
            skipped,
            warnings,
        })
    }

    fn gateway_status(&self) -> GatewayStatus {
        let snap = self.gateway.status_snapshot();
        GatewayStatus {
            running: snap.running,
            listen_url: snap.listen_url,
            port: snap.port,
            provider_count: snap.provider_count,
            enabled_provider_count: snap.enabled_provider_count,
            routing_group_count: snap.routing_group_count,
            health: snap
                .health
                .into_iter()
                .map(|h| {
                    let host = self
                        .gateway
                        .vault
                        .get_provider(&h.provider_id)
                        .map(|(p, _)| extract_host(&p.base_url))
                        .unwrap_or_default();
                    ProviderHealthInfo {
                        provider_id: h.provider_id,
                        host,
                        state: match h.state {
                            GwHealthState::Healthy => ProviderHealthState::Healthy,
                            GwHealthState::CoolingDown => ProviderHealthState::CoolingDown,
                            GwHealthState::CircuitOpen => ProviderHealthState::CircuitOpen,
                            GwHealthState::AuthFailed => ProviderHealthState::AuthInvalid,
                        },
                        cooldown_remaining_secs: h.cooldown_remaining_secs,
                        consecutive_failures: h.consecutive_failures,
                        ewma_ttfb_ms: h.ewma_ttfb_ms,
                        last_error: h.last_error,
                    }
                })
                .collect(),
        }
    }

    fn emit_gateway_updated(&self) {
        self.run_engine
            .emit(PushEvent::GatewayUpdated(self.gateway_status()));
    }

    fn emit_all_bound_agents_changed(&self) {
        for agent in self.agents.list() {
            self.run_engine.emit(PushEvent::AgentStatusChanged(agent));
        }
    }

    fn workspace_root_for_thread(&self, thread_id: &str) -> Result<PathBuf, RpcError> {
        let thread = self.store.get_thread(thread_id).map_err(RpcError::from)?;
        let ws = self
            .store
            .get_workspace(&thread.workspace_id)
            .map_err(RpcError::from)?;
        Ok(PathBuf::from(ws.root_path))
    }

    fn resolve_workspace_or_worktree(
        &self,
        workspace_id: &str,
        worktree_path: Option<&str>,
    ) -> Result<PathBuf, RpcError> {
        if let Some(wt) = worktree_path {
            let wt_path = PathBuf::from(wt);
            let managed_wt = self.runtime_info.home_dir.join("worktrees");
            let managed_sb = self.runtime_info.home_dir.join("sandboxes");
            if wt_path.is_dir()
                && (wt_path.starts_with(&managed_wt) || wt_path.starts_with(&managed_sb))
            {
                return Ok(wt_path);
            }
        }
        let ws = self
            .store
            .get_workspace(workspace_id)
            .map_err(RpcError::from)?;
        Ok(PathBuf::from(ws.root_path))
    }

    async fn deliver_external_attention(
        self: &Arc<Self>,
        item: legato_protocol::AttentionItem,
        decision: legato_protocol::AttentionDecision,
    ) -> Result<NoteDeliveryMode, String> {
        let has_note = decision
            .note
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        match item.kind {
            AttentionKind::HumanGate => {
                let run_id = item
                    .run_id
                    .as_deref()
                    .ok_or_else(|| "human_gate missing run_id".to_owned())?;
                let node_id = item
                    .node_id
                    .as_deref()
                    .or(item.resolver_ref.as_deref())
                    .ok_or_else(|| "human_gate missing node_id".to_owned())?;
                let approved = matches!(
                    decision.action,
                    AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
                );
                self.run_engine
                    .resume_reattached_dag_gate(run_id, node_id, approved, decision.note.as_deref())
                    .await
                    .map_err(|e| e.detail)?;
                Ok(if has_note {
                    NoteDeliveryMode::InlineWithResponse
                } else {
                    NoteDeliveryMode::None
                })
            }
            AttentionKind::FailoverOffer => {
                if matches!(
                    decision.action,
                    AttentionDecisionAction::AcceptFailover | AttentionDecisionAction::Allow
                ) {
                    let offer: FailoverOfferEvent = serde_json::from_str(&item.evidence_json)
                        .map_err(|e| format!("invalid failover_offer evidence: {e}"))?;
                    self.run_engine
                        .handoff_continue(RunHandoffContinueParams {
                            run_id: offer.run_id,
                            target_slot: offer.suggested_slot,
                        })
                        .await
                        .map_err(|e| e.detail)?;
                }
                Ok(if has_note {
                    NoteDeliveryMode::QueuedAsNextMessage
                } else {
                    NoteDeliveryMode::None
                })
            }
            AttentionKind::CandidatePick => {
                if decision.action == AttentionDecisionAction::ChooseCandidate
                    && let Some(run_id) = item.run_id.as_deref()
                {
                    let chosen_node = decision
                        .chosen_node_id
                        .clone()
                        .or_else(|| decision.selected_option_ids.first().cloned());
                    if let Some(node_id) = chosen_node {
                        let patches = self
                            .store
                            .list_patches_for_run(run_id)
                            .unwrap_or_default();
                        if let Some(patch) = patches
                            .into_iter()
                            .find(|p| p.node_id.as_deref() == Some(node_id.as_str()))
                        {
                            self.handle_run_fuse(RunFuseParams {
                                source_run_id: run_id.to_owned(),
                                strategy: FuseStrategy::AdoptCandidate,
                                adopt_patch_id: Some(patch.id),
                                file_picks: Vec::new(),
                                synthesizer: None,
                                instructions: None,
                                apply_immediately: true,
                            })
                            .await
                            .map_err(|e| e.detail)?;
                        }
                    }
                }
                Ok(if has_note {
                    NoteDeliveryMode::QueuedAsNextMessage
                } else {
                    NoteDeliveryMode::None
                })
            }
            AttentionKind::Permission
            | AttentionKind::Question
            | AttentionKind::McpToolApproval
            | AttentionKind::McpElicitation
            | AttentionKind::McpSampling => {
                Err("目标执行进程已不存在，无法投递决定".to_owned())
            }
            AttentionKind::RunCompleted
            | AttentionKind::RunFailed
            | AttentionKind::HandoffDone => Err("动态通知不需要审批决定".to_owned()),
        }
    }

    async fn handle_run_fuse(
        self: &Arc<Self>,
        p: RunFuseParams,
    ) -> Result<RunFuseResult, RpcError> {
        let source_run = self
            .store
            .get_run(&p.source_run_id)
            .map_err(RpcError::from)?;
        let ws_root = self.workspace_root_for_thread(&source_run.thread_id)?;

        match p.strategy {
            FuseStrategy::AdoptCandidate => {
                let patch_id = p.adopt_patch_id.ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "adopt_candidate requires adopt_patch_id",
                    )
                })?;
                let patch = if p.apply_immediately {
                    let store = self.store.clone();
                    let pid = patch_id.clone();
                    let applied = tokio::task::spawn_blocking(move || {
                        apply_patch_to_workspace(&store, &pid, &ws_root)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    self.run_engine
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    applied
                } else {
                    self.store.get_patch(&patch_id).map_err(RpcError::from)?
                };
                Ok(RunFuseResult {
                    strategy: FuseStrategy::AdoptCandidate,
                    patch: Some(patch),
                    run: None,
                })
            }
            FuseStrategy::MixByFile => {
                if p.file_picks.is_empty() {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "mix_by_file requires at least one file pick",
                    ));
                }
                let mut combined_diff = String::new();
                let mut summaries = Vec::new();

                for pick in &p.file_picks {
                    let candidate = self
                        .store
                        .get_patch(&pick.patch_id)
                        .map_err(RpcError::from)?;
                    let bytes = self
                        .store
                        .get_blob(&candidate.diff_blob_hash)
                        .map_err(RpcError::from)?;
                    let diff_str = String::from_utf8_lossy(&bytes);
                    let Some((section, summary)) =
                        extract_file_diff_section(&diff_str, &pick.file_path)
                    else {
                        return Err(RpcError::new(
                            ErrorCode::NotFound,
                            format!(
                                "file '{}' not found in candidate patch '{}'",
                                pick.file_path, pick.patch_id
                            ),
                        ));
                    };
                    combined_diff.push_str(&section);
                    summaries.push(summary);
                }

                let fused = self
                    .store
                    .create_patch(
                        &source_run.id,
                        None,
                        &source_run.thread_id,
                        &format!("Fused Patch ({} files)", summaries.len()),
                        &format!("Mixed {} file(s) from candidate patches", summaries.len()),
                        None,
                        None,
                        None,
                        &combined_diff,
                        &summaries,
                    )
                    .map_err(RpcError::from)?;
                self.run_engine.emit(PushEvent::PatchUpdated(fused.clone()));

                let final_patch = if p.apply_immediately {
                    let store = self.store.clone();
                    let pid = fused.id.clone();
                    let applied = tokio::task::spawn_blocking(move || {
                        apply_patch_to_workspace(&store, &pid, &ws_root)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    self.run_engine
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    applied
                } else {
                    fused
                };

                Ok(RunFuseResult {
                    strategy: FuseStrategy::MixByFile,
                    patch: Some(final_patch),
                    run: None,
                })
            }
            FuseStrategy::AgentSynthesize => {
                let synthesizer = p.synthesizer.ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "agent_synthesize requires a synthesizer agent",
                    )
                })?;
                let nodes = self
                    .store
                    .list_run_nodes_for_run(&p.source_run_id)
                    .map_err(RpcError::from)?;
                let patches = self
                    .store
                    .list_patches_for_run(&p.source_run_id)
                    .map_err(RpcError::from)?;

                let mut prompt = String::new();
                prompt.push_str("Synthesize the strongest unified solution from these candidate outputs and patches.\n\n");
                if let Some(inst) = &p.instructions
                    && !inst.trim().is_empty()
                {
                    prompt.push_str(&format!("Synthesis instructions: {}\n\n", inst.trim()));
                }
                for node in &nodes {
                    let excerpt: String = node.output_md.chars().take(800).collect();
                    prompt.push_str(&format!("### {}\n{}\n\n", node.label, excerpt));
                }
                let refs: Vec<EntityReference> = patches
                    .iter()
                    .map(|patch| EntityReference {
                        kind: ReferenceKind::Patch,
                        id: patch.id.clone(),
                        label: patch.title.clone(),
                    })
                    .collect();

                let started = self
                    .run_engine
                    .start_run(RunStartParams {
                        thread_id: source_run.thread_id,
                        prompt,
                        shape: RunShape::Single,
                        agents: vec![synthesizer],
                        isolation_mode: IsolationMode::WorktreeCow,
                        workflow_yaml: None,
                        workflow_def_id: None,
                        permission_mode: None,
                        references: refs,
                        excluded_memory_ids: Vec::new(),
                    })
                    .await?;
                Ok(RunFuseResult {
                    strategy: FuseStrategy::AgentSynthesize,
                    patch: None,
                    run: Some(started),
                })
            }
        }
    }
}

fn decode_params<T: DeserializeOwned>(value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value)
        .map_err(|err| RpcError::new(ErrorCode::InvalidParams, err.to_string()))
}

fn encode_result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value)
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))
}

fn to_gw_protocol(p: GatewayWireProtocol) -> GwWireProtocol {
    match p {
        GatewayWireProtocol::Anthropic => GwWireProtocol::Anthropic,
        GatewayWireProtocol::OpenAiChat => GwWireProtocol::OpenAiChat,
        GatewayWireProtocol::OpenAiResponses => GwWireProtocol::OpenAiResponses,
        GatewayWireProtocol::Gemini => GwWireProtocol::Gemini,
    }
}

fn from_gw_protocol(p: GwWireProtocol) -> GatewayWireProtocol {
    match p {
        GwWireProtocol::Anthropic => GatewayWireProtocol::Anthropic,
        GwWireProtocol::OpenAiChat => GatewayWireProtocol::OpenAiChat,
        GwWireProtocol::OpenAiResponses => GatewayWireProtocol::OpenAiResponses,
        GwWireProtocol::Gemini => GatewayWireProtocol::Gemini,
    }
}

fn to_gw_strategy(s: RoutingStrategy) -> GwRoutingStrategy {
    match s {
        RoutingStrategy::PriorityOrder => GwRoutingStrategy::PriorityOrder,
        RoutingStrategy::RoundRobin => GwRoutingStrategy::RoundRobin,
        RoutingStrategy::LeastLatency => GwRoutingStrategy::LeastLatency,
    }
}

fn from_gw_strategy(s: GwRoutingStrategy) -> RoutingStrategy {
    match s {
        GwRoutingStrategy::PriorityOrder => RoutingStrategy::PriorityOrder,
        GwRoutingStrategy::RoundRobin => RoutingStrategy::RoundRobin,
        GwRoutingStrategy::LeastLatency => RoutingStrategy::LeastLatency,
    }
}

fn to_gw_binding(b: &AgentBinding) -> AgentGatewayBinding {
    match b {
        AgentBinding::NativeOfficial => AgentGatewayBinding::NativeOfficial,
        AgentBinding::LegatoGateway {
            target_id,
            default_model,
        } => AgentGatewayBinding::LegatoGateway {
            target_id: target_id.clone(),
            default_model: default_model.clone(),
        },
    }
}

fn from_gw_binding(b: &AgentGatewayBinding) -> AgentBinding {
    match b {
        AgentGatewayBinding::NativeOfficial => AgentBinding::NativeOfficial,
        AgentGatewayBinding::LegatoGateway {
            target_id,
            default_model,
        } => AgentBinding::LegatoGateway {
            target_id: target_id.clone(),
            default_model: default_model.clone(),
        },
    }
}

fn from_gw_provider_view(v: ProviderView) -> ProviderConfigView {
    ProviderConfigView {
        id: v.id,
        name: v.name,
        preset_id: v.preset_id,
        protocol: from_gw_protocol(v.protocol),
        base_url: v.base_url,
        enabled: v.enabled,
        has_api_key: v.has_api_key,
        api_key_masked: v.api_key_masked,
        models: v.models,
        default_model: v.default_model,
        extra_headers: v.extra_headers.into_iter().collect::<BTreeMap<_, _>>(),
        created_at: v.created_at,
        updated_at: v.updated_at,
    }
}

fn from_gw_routing_group(g: RoutingGroupRecord) -> RoutingGroupInfo {
    RoutingGroupInfo {
        id: g.id,
        name: g.name,
        strategy: from_gw_strategy(g.strategy),
        members: g
            .members
            .into_iter()
            .map(|m| RoutingMemberInfo {
                provider_id: m.provider_id,
                model: m.model,
            })
            .collect(),
    }
}
