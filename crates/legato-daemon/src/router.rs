use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use legato_db::Store;
use legato_protocol::{
    AgentListResult, ApprovalListParams, ApprovalListResult, ApprovalResolveParams,
    ApprovalResolveResult, DaemonHelloParams, DaemonHelloResult, DaemonStatus, ErrorCode,
    PROTOCOL_VERSION, PatchGetDiffParams, PatchGetDiffResult, ProjectCreateParams, PushEvent,
    RpcError, RpcRequest, RpcResponse, RuleListParams, RuleListResult, RuleUpsertParams,
    RunCancelParams, RunCancelResult, RunStartParams, ShutdownForUpgradeParams,
    ShutdownForUpgradeResult, ThreadCreateParams, ThreadGetParams, ThreadListParams,
    ThreadListResult, ThreadSearchParams, ThreadSearchResult, ThreadSnapshot, WorkflowDef,
    WorkflowListResult, WorkflowSaveParams, WorkflowValidateParams, WorkflowValidateResult,
    WorkspaceCreateParams, WorkspaceListResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{broadcast, watch};

use crate::adapter::AgentRegistry;
use crate::run_engine::RunEngine;

#[derive(Debug, Clone)]
pub struct DaemonRuntimeInfo {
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
                // Trigger server exit right after response is flushed.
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
            _ => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown RPC method '{method}'"),
            )),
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
