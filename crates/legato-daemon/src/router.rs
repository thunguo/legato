use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use legato_db::Store;
use legato_protocol::{
    AgentListResult, AgentSetupParams, AgentSetupResult, ApprovalListParams, ApprovalListResult,
    ApprovalResolveParams, ApprovalResolveResult, DaemonHelloParams, DaemonHelloResult,
    DaemonStatus, EntityReference, ErrorCode, IsolationMode, PROTOCOL_VERSION, PatchApplyParams,
    PatchCommentParams, PatchDispatchFixParams, PatchGetDiffParams, PatchGetDiffResult,
    PatchRevertParams, PatchVerifyParams, ProjectCreateParams, PushEvent, ReferenceKind, RpcError,
    RpcRequest, RpcResponse, RuleDeleteParams, RuleDeleteResult, RuleListParams, RuleListResult,
    RuleUpsertParams, RunCancelParams, RunCancelResult, RunShape, RunStartParams,
    ShutdownForUpgradeParams, ShutdownForUpgradeResult, SnapshotListParams, SnapshotListResult,
    SnapshotRestoreParams, ThreadCreateParams, ThreadGetParams, ThreadListParams, ThreadListResult,
    ThreadSearchParams, ThreadSearchResult, ThreadSnapshot, WorkflowDef, WorkflowListResult,
    WorkflowSaveParams, WorkflowValidateParams, WorkflowValidateResult, WorkspaceCreateParams,
    WorkspaceListFilesParams, WorkspaceListFilesResult, WorkspaceListResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{broadcast, watch};

use crate::adapter::{AgentRegistry, run_setup_command_streaming};
use crate::isolation::{
    apply_patch_to_workspace, restore_snapshot, revert_patch_in_workspace, verify_patch_command,
};
use crate::run_engine::RunEngine;
use crate::sandbox::list_safe_workspace_files;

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
    pub run_engine: Arc<RunEngine>,
    pub events_tx: broadcast::Sender<(u64, PushEvent)>,
    pub shutdown_tx: watch::Sender<bool>,
    pub runtime_info: DaemonRuntimeInfo,
    pub started_at: Instant,
}

impl DaemonState {
    #[must_use]
    pub fn new(
        store: Store,
        agents: Arc<AgentRegistry>,
        runtime_info: DaemonRuntimeInfo,
        shutdown_tx: watch::Sender<bool>,
    ) -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(1024);
        let event_seq = Arc::new(AtomicU64::new(0));
        let run_engine = Arc::new(RunEngine::new(
            store.clone(),
            Arc::clone(&agents),
            runtime_info.home_dir.clone(),
            events_tx.clone(),
            event_seq,
        ));
        Arc::new(Self {
            store,
            agents,
            run_engine,
            events_tx,
            shutdown_tx,
            runtime_info,
            started_at: Instant::now(),
        })
    }

    pub async fn status(&self) -> DaemonStatus {
        let active_runs = self.run_engine.active_run_count().await;
        let pending_approvals = self.store.count_pending_approvals().unwrap_or(0);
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
                let approvals = self
                    .store
                    .list_approvals(None, Some(&p.thread_id))
                    .map_err(RpcError::from)?;
                encode_result(ThreadSnapshot {
                    thread,
                    messages,
                    runs,
                    nodes,
                    patches,
                    approvals,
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
            "approval.list" => {
                let p: ApprovalListParams = if params.is_null() {
                    ApprovalListParams::default()
                } else {
                    decode_params(params)?
                };
                let approvals = self
                    .store
                    .list_approvals(p.status, p.thread_id.as_deref())
                    .map_err(RpcError::from)?;
                encode_result(ApprovalListResult { approvals })
            }
            "approval.resolve" => {
                let p: ApprovalResolveParams = decode_params(params)?;
                let decision_json = serde_json::to_string(&p)
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
                let approval = self
                    .store
                    .resolve_approval(&p.approval_id, p.approve, &decision_json, "user")
                    .map_err(RpcError::from)?;
                self.run_engine
                    .emit(PushEvent::ApprovalChanged(approval.clone()));
                self.run_engine
                    .notify_approval_resolved(&approval.id, p.approve)
                    .await;
                encode_result(ApprovalResolveResult { approval })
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
            "rule.delete" => {
                let p: RuleDeleteParams = decode_params(params)?;
                let deleted = self.store.delete_rule(&p.rule_id).map_err(RpcError::from)?;
                encode_result(RuleDeleteResult { deleted })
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
            "workflow.list" => {
                let workflows = self.store.list_workflows().map_err(RpcError::from)?;
                encode_result(WorkflowListResult { workflows })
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
            "patch.get_diff" => {
                let p: PatchGetDiffParams = decode_params(params)?;
                let patch = self.store.get_patch(&p.patch_id).map_err(RpcError::from)?;
                let bytes = self
                    .store
                    .get_blob(&patch.diff_blob_hash)
                    .map_err(RpcError::from)?;
                let diff_text = String::from_utf8_lossy(&bytes).into_owned();
                let comments = self
                    .store
                    .list_review_comments(&p.patch_id)
                    .map_err(RpcError::from)?;
                encode_result(PatchGetDiffResult {
                    patch,
                    diff_text,
                    comments,
                })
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
                        references: vec![EntityReference {
                            kind: ReferenceKind::Patch,
                            id: patch.id,
                            label: patch.title,
                        }],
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
            _ => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown RPC method '{method}'"),
            )),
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
}

fn decode_params<T: DeserializeOwned>(value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value)
        .map_err(|err| RpcError::new(ErrorCode::InvalidParams, err.to_string()))
}

fn encode_result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value)
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))
}
