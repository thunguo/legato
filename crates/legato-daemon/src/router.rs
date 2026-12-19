use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use legato_db::Store;
use legato_protocol::{
    AgentListResult, AgentSelection, AgentSetupParams, AgentSetupResult, ApprovalListParams,
    ApprovalListResult, ApprovalResolveParams, ApprovalResolveResult, ApprovalStatus,
    DaemonHelloParams, DaemonHelloResult, DaemonStatus, EntityReference, ErrorCode, FuseStrategy,
    GitCommitParams, GitFetchForgeParams, GitGenerateCommitParams, GitPushParams, GitStageParams,
    GitStatusParams, IsolationMode, PROTOCOL_VERSION, PatchApplyHunksParams, PatchApplyParams,
    PatchCommentParams, PatchDispatchFixParams, PatchGetDiffParams, PatchGetDiffResult,
    PatchRevertParams, PatchVerifyParams, ProjectCreateParams, PushEvent, ReferenceKind, RpcError,
    RpcRequest, RpcResponse, RuleCategory, RuleDeleteParams, RuleDeleteResult, RuleListParams,
    RuleListResult, RulePromoteFromRunParams, RuleUpsertParams, RunCancelParams, RunCancelResult,
    RunCrossDiscussParams, RunFuseParams, RunFuseResult, RunInviteAgentParams, RunShape,
    RunStartParams, ShutdownForUpgradeParams, ShutdownForUpgradeResult, SnapshotListParams,
    SnapshotListResult, SnapshotRestoreParams, TerminalListParams, TerminalListResult,
    TerminalRunParams, TerminalTroubleshootParams, ThreadCreateParams, ThreadGetParams,
    ThreadListParams, ThreadListResult, ThreadSearchParams, ThreadSearchResult, ThreadSnapshot,
    WorkflowDef, WorkflowListResult, WorkflowRenderYamlParams, WorkflowRenderYamlResult,
    WorkflowSaveParams, WorkflowSaveRepoParams, WorkflowSaveRepoResult, WorkflowTemplatesParams,
    WorkflowTemplatesResult, WorkflowValidateParams, WorkflowValidateResult, WorkspaceCreateParams,
    WorkspaceListFilesParams, WorkspaceListFilesResult, WorkspaceListResult,
    WorkspaceOpenExternalParams, WorkspaceOpenExternalResult, WorkspaceReadFileParams,
    WorkspaceReadFileResult, WorkspaceWriteFileParams, WorkspaceWriteFileResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{broadcast, watch};

use crate::adapter::{AgentRegistry, run_setup_command_streaming};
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
use crate::run_engine::RunEngine;
use crate::sandbox::list_safe_workspace_files;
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
    pub run_engine: Arc<RunEngine>,
    pub terminals: Arc<TerminalManager>,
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
            Arc::clone(&event_seq),
        ));
        let terminals = Arc::new(TerminalManager::new(events_tx.clone(), event_seq));
        Arc::new(Self {
            store,
            agents,
            run_engine,
            terminals,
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
                        references: refs,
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
                        references: vec![],
                    })
                    .await?;
                encode_result(result)
            }
            "run.fuse" => {
                let p: RunFuseParams = decode_params(params)?;
                let result = self.handle_run_fuse(p).await?;
                encode_result(result)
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

                // Optional Linear-style Shift+Cmd+Enter: auto-approve similar pending items in same thread.
                let mut auto_resolved_ids = Vec::new();
                if p.approve && p.approve_similar_in_thread {
                    let peers = self
                        .store
                        .list_approvals(Some(ApprovalStatus::Pending), Some(&approval.thread_id))
                        .map_err(RpcError::from)?;
                    for peer in peers {
                        if peer.id != approval.id
                            && peer.kind == approval.kind
                            && let Ok(resolved_peer) = self.store.resolve_approval(
                                &peer.id,
                                true,
                                r#"{"auto_resolved_by":"approve_similar_in_thread"}"#,
                                "user",
                            )
                        {
                            self.run_engine
                                .emit(PushEvent::ApprovalChanged(resolved_peer.clone()));
                            self.run_engine
                                .notify_approval_resolved(&resolved_peer.id, true)
                                .await;
                            auto_resolved_ids.push(resolved_peer.id);
                        }
                    }
                }

                encode_result(ApprovalResolveResult {
                    approval,
                    auto_resolved_ids,
                })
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
                        references: vec![],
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
                        references: refs,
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
